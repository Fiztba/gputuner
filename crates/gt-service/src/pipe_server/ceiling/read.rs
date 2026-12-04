//! `read_firmware_image`: the service reads the GPU's firmware image from
//! the driver itself and keeps it ("The service reads the firmware image
//! itself" in `docs/ARCHITECTURE.md`). It needs `override`, is refused once a
//! stop has begun, like `put_firmware_image`, and is answered `starting`
//! while there is no engine.
//!
//! The read sets nothing in the driver. The engine decides whether it may be
//! made at all and keeps what came exactly as it keeps a file
//! ([`gt_engine::Engine::read_firmware_image`]). Every request that was
//! looked at leaves one line in the log: the client's account, the GPU and
//! what came of it, in the words `put_firmware_image` uses for an image
//! taken.

use gt_core::{GpuId, OverrideState};
use gt_engine::{CeilingError, Engine, FirmwareRead, TuningError};
use gt_ipc::methods as m;
use gt_ipc::ErrorCode;
use serde_json::Value;

use super::super::dispatch::{parse, reply, starting};
use super::super::session::{Failure, Session};
use super::super::tuning::{
    code_name, failure_for, shown, STOPPING_MESSAGE, SHOWN_ID_CHARS,
};
use super::{ceiling_failure, refused, taken_text};
use crate::log;

impl Session {
    /// Answers `read_firmware_image`. Reached only by a client found to hold
    /// `override`. Reads the firmware image from the driver, through the
    /// engine in use, and keeps the app's own copy of it; writes nothing
    /// else.
    pub(in super::super) fn read_firmware_image(&self, params: Value) -> Result<Value, Failure> {
        let call = format!("read_firmware_image by {}", self.who());
        let Some(engine) = self.engine() else {
            return Err(starting());
        };
        let (line, answer) = match parse::<m::ReadFirmwareImage>(params) {
            Ok(p) => {
                let asked = format!("{call} for GPU {}", shown(p.gpu.as_str(), SHOWN_ID_CHARS));
                match self.ctx.slot.tune(|| read(&engine, &asked, &p.gpu)) {
                    Some(done) => done,
                    None => {
                        let line = format!("{asked}: refused: the service is stopping");
                        (line, Err((ErrorCode::Unavailable, STOPPING_MESSAGE.to_owned())))
                    }
                }
            }
            Err(failure) => not_read(&format!("{call}, a request that could not be read"), failure),
        };
        match answer.as_ref().err() {
            Some(failure) => {
                log::line(&format!("firmware image: {line} ({})", code_name(failure.0)));
            }
            None => log::line(&format!("firmware image: {line}")),
        }
        let result = answer?;
        reply::<m::ReadFirmwareImage>(result)
    }
}

/// What came of a read that was made or found not needed, for its log line.
/// Pure.
pub fn read_text(read: bool, state: &OverrideState) -> String {
    if !read {
        return "nothing was read: a firmware image that is this GPU's is already held".to_owned();
    }
    let image = match &state.image {
        Some(image) => {
            format!("{} bytes, SHA-256 {}", image.bytes, shown(&image.sha256, SHOWN_ID_CHARS))
        }
        None => "no image held afterwards".to_owned(),
    };
    format!("read from the driver, {image}, {}", taken_text(state))
}

/// The read on `engine`, with the gate for changes held: the log line and
/// the answer.
fn read(
    engine: &Engine,
    asked: &str,
    gpu: &GpuId,
) -> (String, Result<m::ReadFirmwareImageResult, Failure>) {
    match engine.read_firmware_image(gpu) {
        Ok(FirmwareRead { read, state }) => {
            let line = format!("{asked}: {}", read_text(read, &state));
            (line, Ok(m::ReadFirmwareImageResult { read, state }))
        }
        Err(CeilingError::UnknownGpu(gpu)) => {
            not_read(asked, failure_for(&TuningError::UnknownGpu(gpu), None))
        }
        Err(error) => not_read(asked, ceiling_failure(&error)),
    }
}

/// The log line of a request refused, and the answer.
fn not_read<T>(asked: &str, failure: Failure) -> (String, Result<T, Failure>) {
    let (line, failure) = refused(asked, failure);
    (line, Err(failure))
}

#[cfg(test)]
#[path = "read_tests.rs"]
mod tests;
