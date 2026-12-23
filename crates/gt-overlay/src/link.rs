//! The connection to the service.
//!
//! As the command line does it (`gt-cli/src/pipe.rs`): the pipe is opened at
//! the identification level, so that whoever serves it can see who asks and
//! cannot act as them, and before anything is written its owner is looked
//! at, which must be SYSTEM, Administrators or this user. The overlay only
//! reads, and never asks for more than that.

use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsHandle;

use gt_ipc::{Method, Request, ServerMessage, PIPE_NAME, PROTOCOL_VERSION};
use gt_platform::pipe_peer::{is_trusted_pipe_owner, pipe_peer};
use serde_json::{json, Value};

use crate::follow::{Ask, Refusal};

/// `SECURITY_IDENTIFICATION`.
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;

/// A connection that has said hello.
pub struct Link {
    pipe: File,
    next: u64,
}

impl Link {
    /// Connects; `None` when the service does not run, has no place free, or
    /// is of another version. It is tried again later.
    pub fn open() -> Option<Self> {
        Self::open_named(PIPE_NAME)
    }

    fn open_named(name: &str) -> Option<Self> {
        let pipe = OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(name)
            .ok()?;
        let owner = pipe_peer(pipe.as_handle()).ok()?.owner_sid;
        // An elevated program does not take its own account as proof: any
        // program of the user could have made that pipe.
        let own = gt_platform::token::current_process_token_facts()
            .map(|facts| if facts.is_elevated { String::new() } else { facts.user_sid })
            .unwrap_or_default();
        if !is_trusted_pipe_owner(&owner, &own) {
            return None;
        }
        let mut link = Self { pipe, next: 1 };
        let hello = json!({
            "protocol_version": PROTOCOL_VERSION,
            "client": concat!("gputuner-overlay ", env!("CARGO_PKG_VERSION")),
        });
        let theirs = link.ask(Method::Hello, hello).ok()?;
        (theirs["protocol_version"] == json!(PROTOCOL_VERSION)).then_some(link)
    }
}

impl Ask for Link {
    fn ask(&mut self, method: Method, params: Value) -> Result<Value, Refusal> {
        let id = self.next;
        self.next += 1;
        gt_ipc::write_message(&mut self.pipe, &Request::new(id, method.name(), params))
            .map_err(|_| Refusal::Gone)?;
        loop {
            match gt_ipc::read_message(&mut self.pipe).map_err(|_| Refusal::Gone)? {
                ServerMessage::Response(answer) if answer.id == id => {
                    return answer.outcome.map_err(|no| Refusal::Said(no.code, no.message));
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_service_there_is_no_link() {
        // A name of the test's own, never the service's.
        let name = format!(r"\\.\pipe\gt-overlay-test-{}", std::process::id());
        assert!(Link::open_named(&name).is_none());
    }
}
