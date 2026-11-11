//! Client side of the service pipe: length-prefixed JSON over a byte stream.

use std::fs::{File, OpenOptions};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gt_ipc::{
    Method, Request, ServerMessage, PIPE_NAME, SYSTEM_TELEMETRY_EVENT, TELEMETRY_EVENT,
};
use serde_json::{json, Value};

use crate::source::{CliError, OnSample, Sampled, Source};

/// Win32 `ERROR_PIPE_BUSY`: every pipe instance is serving another client.
const ERROR_PIPE_BUSY: i32 = 231;

/// A connection to the running service.
pub struct Service {
    pipe: File,
    next_id: u64,
}

impl Service {
    /// Connects and checks the protocol version.
    pub fn connect() -> Result<Self, CliError> {
        let deadline = Instant::now() + Duration::from_secs(2);
        let pipe = loop {
            match OpenOptions::new().read(true).write(true).open(PIPE_NAME) {
                Ok(pipe) => break pipe,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Err(CliError::ServiceNotRunning)
                }
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(CliError::Pipe(e.to_string())),
            }
        };
        let mut service = Self { pipe, next_id: 1 };
        let params = json!({ "protocol_version": gt_ipc::PROTOCOL_VERSION, "client": "gputuner-cli" });
        let hello = service.call(Method::Hello, params)?;
        let theirs = hello.get("protocol_version").and_then(Value::as_u64);
        if theirs != Some(u64::from(gt_ipc::PROTOCOL_VERSION)) {
            return Err(CliError::Pipe(format!(
                "protocol mismatch: the service speaks version {}, this client version {}",
                theirs.map_or_else(|| "unknown".to_owned(), |v| v.to_string()),
                gt_ipc::PROTOCOL_VERSION
            )));
        }
        Ok(service)
    }
}

fn pipe_error(e: gt_ipc::FrameError) -> CliError {
    CliError::Pipe(e.to_string())
}

impl Source for Service {
    fn name(&self) -> &'static str {
        "service"
    }

    fn call(&mut self, method: Method, params: Value) -> Result<Value, CliError> {
        let id = self.next_id;
        self.next_id += 1;
        gt_ipc::write_message(&mut self.pipe, &Request::new(id, method.name(), params))
            .map_err(pipe_error)?;
        loop {
            // Events may arrive between a request and its response; skip them.
            let ServerMessage::Response(response) =
                gt_ipc::read_message(&mut self.pipe).map_err(pipe_error)?
            else {
                continue;
            };
            if response.id != id {
                continue;
            }
            return response.outcome.map_err(|e| CliError::Service {
                method: method.name().to_owned(),
                code: json!(e.code).as_str().unwrap_or("unknown").to_owned(),
                message: e.message,
            });
        }
    }

    fn stream(&mut self, duration: Duration, on_sample: OnSample<'_>) -> Result<u64, CliError> {
        let subscribed = self.call(Method::Subscribe, json!({}))?;
        let interval = subscribed.get("interval_ms").and_then(Value::as_u64).unwrap_or(0);
        // A blocking pipe read cannot time out, so a helper thread reads and
        // this one watches the clock. The helper ends when the pipe closes.
        let mut reader = self.pipe.try_clone().map_err(|e| CliError::Pipe(e.to_string()))?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || loop {
            let message = gt_ipc::read_message::<_, ServerMessage>(&mut reader);
            let failed = message.is_err();
            if tx.send(message).is_err() || failed {
                break;
            }
        });
        let end = Instant::now() + duration;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(Ok(ServerMessage::Event(event))) if event.event == TELEMETRY_EVENT => {
                    let gpu = event.data.get("gpu").and_then(Value::as_str).unwrap_or("unknown");
                    on_sample(Sampled::Gpu(gpu, &event.data["sample"]));
                }
                Ok(Ok(ServerMessage::Event(event))) if event.event == SYSTEM_TELEMETRY_EVENT => {
                    on_sample(Sampled::System(&event.data["sample"]));
                }
                Ok(Ok(_)) => {}
                Ok(Err(e)) => return Err(pipe_error(e)),
                Err(_) => break,
            }
        }
        Ok(interval)
    }
}
