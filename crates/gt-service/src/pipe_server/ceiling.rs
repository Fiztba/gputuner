//! The methods of the power-ceiling override, as far as they are built
//! ("Service, command line and window" in "Milestones 4 and 6" of
//! `docs/ARCHITECTURE.md`): `get_override` and `plan_override`, which only
//! read and need `read`, and `put_firmware_image`, `read_firmware_image`,
//! `apply_override`, `remove_override`, `keep_override` and
//! `set_allow_unvalidated_overrides`, which need `override`.
//! `read_firmware_image`, in `read`, has the service read the image from the
//! driver itself and keep it as a file's would be kept. `apply_override` and `remove_override` write the
//! registry and are in `write`, with `keep_override`, which writes the
//! override journal only; the machine switch is in `switch`.
//!
//! None of the others writes to hardware, the driver or the registry. `get_override` and
//! `plan_override` are a fresh read for the request, made on the session's
//! thread like `get_power_policies`, and are answered while the service
//! stops like every other read. A plan writes nothing, so it is not logged
//! as a change. `put_firmware_image` takes one piece of a firmware image file
//! per request (see `image`); with the last piece the service checks the
//! file's SHA-256 and hands the bytes to the engine, which keeps the app's
//! own copy of the file and nothing else. It is refused once a stop has
//! begun, like `put_profile`.
//!
//! Every image taken or refused leaves one line in the log: the client's
//! account, the GPU, the size and the hash, and what came of it. Pieces
//! before the last that are accepted leave none, and `get_override` and
//! `plan_override` none. Every read from the driver asked for leaves one
//! line too, whatever came of it.

use gt_core::{KeyEffect, OverrideState};
use gt_engine::{CeilingError, CeilingFault, Engine, PlanError, TuningError};
use gt_ipc::methods as m;
use gt_ipc::ErrorCode;
use serde_json::Value;

use super::dispatch::{parse, reply, starting};
use super::image::{take_piece, ImageInMaking, Piece};
use super::session::{Failure, Session};
use super::tuning::{
    code_name, failure_for, shown, STOPPING_MESSAGE, SHOWN_ID_CHARS, SHOWN_TEXT_CHARS,
};
use crate::log;

mod read;
pub(crate) mod reload;
mod switch;
mod write;

/// What is added to the sentence of an image that could not be kept when
/// administrator rights would cure it, as `put_profile` adds it.
const NEEDS_SERVICE: &str = ". A firmware image is kept only by the installed service, or a \
    foreground run of it with administrator rights";

/// Answers `get_override` from `engine`: the override's state, from a fresh
/// read. Changes nothing. A GPU the engine does not know is a mistake in the
/// request, answered the way `get_power_policies` answers it.
pub(super) fn get_override(engine: &Engine, params: Value) -> Result<Value, Failure> {
    let p = parse::<m::GetOverride>(params)?;
    match engine.override_state(&p.gpu) {
        Ok(state) => reply::<m::GetOverride>(m::GetOverrideResult { state }),
        Err(CeilingError::UnknownGpu(gpu)) => {
            Err(failure_for(&TuningError::UnknownGpu(gpu), None))
        }
        Err(other) => Err(ceiling_failure(&other)),
    }
}

/// Answers `plan_override` from `engine`: what the request would write on
/// the GPU, with every warning and everything that stands in the way, from
/// a fresh read. Writes nothing and logs nothing.
pub(super) fn plan_override(engine: &Engine, params: Value) -> Result<Value, Failure> {
    let p = parse::<m::PlanOverride>(params)?;
    match engine.plan_override(&p.gpu, &p.request) {
        Ok(plan) => reply::<m::PlanOverride>(m::PlanOverrideResult { plan }),
        Err(error) => Err(plan_failure(&error)),
    }
}

/// The answer on the wire for a request the engine could not plan. Pure.
///
/// - A GPU the engine does not know is answered as `get_override` answers
///   it: `invalid_params`, with the same sentence.
/// - A request that cannot be worked out on this GPU is `invalid_params`.
/// - A ceiling that is not above the factory maximum, or not on its step,
///   is `out_of_range`.
pub fn plan_failure(error: &PlanError) -> Failure {
    match error {
        PlanError::UnknownGpu(gpu) => failure_for(&TuningError::UnknownGpu(gpu.clone()), None),
        PlanError::Invalid(why) => (ErrorCode::InvalidParams, why.clone()),
        PlanError::OutOfRange(why) => (ErrorCode::OutOfRange, why.clone()),
    }
}

/// The answer on the wire for an image the engine refused or could not
/// keep. Pure.
///
/// - A refusal that is the request's fault ([`CeilingFault::Request`]: an
///   unknown GPU, an empty or too large image, a GPU whose backend builds
///   no map, an image that is not this GPU's) is `invalid_params` with the
///   engine's sentence.
/// - A data folder that cannot be written is answered as `put_profile`
///   answers it: `not_available` with the sentence, which says that the
///   installed service is needed when administrator rights would cure it.
/// - A read from the driver that the machine stands in the way of
///   ([`CeilingFault::Machine`]: override values that the driver may hold,
///   a key or a journal that cannot be read, a read that failed or an image
///   that came beside values) is `not_available` with the engine's
///   sentence, which ends in the file as the other way in.
/// - Anything else (the hash could not be computed) is `internal`.
pub fn ceiling_failure(error: &CeilingError) -> Failure {
    match (error.fault(), error) {
        (CeilingFault::Request, _) => (ErrorCode::InvalidParams, error.to_string()),
        (CeilingFault::Machine, _) => (ErrorCode::NotAvailable, error.to_string()),
        (CeilingFault::Service, CeilingError::NotKept(_)) => {
            let hint = if error.needs_administrator_rights() { NEEDS_SERVICE } else { "" };
            (ErrorCode::NotAvailable, format!("{error}{hint}"))
        }
        (CeilingFault::Service, _) => (ErrorCode::Internal, error.to_string()),
    }
}

/// Whether the values in the key are in effect, in the words of a log line.
/// Pure.
pub fn key_effect_words(effect: KeyEffect) -> &'static str {
    match effect {
        KeyEffect::NoValues => "the key holds no values",
        KeyEffect::InEffect => "the values in the key are in effect",
        KeyEffect::NotInEffect => "the values in the key are not in effect",
        KeyEffect::UnversionedOnly => {
            "of the values in the key only those that name no version are in effect"
        }
        KeyEffect::Undecided => "whether the values in the key are in effect cannot be told",
    }
}

/// What came of an image the engine took, for its log line: where it is
/// kept, and the map with how many policies and whether the values in the
/// key are in effect, or why there is no map. Pure.
pub fn taken_text(state: &OverrideState) -> String {
    let kept = match &state.image {
        Some(image) if image.stored => "kept on disk",
        Some(_) => "kept in memory",
        None => "taken, but the engine holds no image now",
    };
    let map = match (&state.map, &state.no_map_reason) {
        (Some(map), _) => {
            let count = map.policies.len();
            let policies = if count == 1 { "policy" } else { "policies" };
            format!("a map with {count} {policies}; {}", key_effect_words(map.key_effect))
        }
        (None, Some(why)) => format!("no map: {}", shown(why, SHOWN_TEXT_CHARS)),
        (None, None) => "no map, and no reason was given".to_owned(),
    };
    format!("{kept}; {map}")
}

/// What a request names about the whole file, for its log line: the GPU,
/// the size and the hash, as far as they are shown. Pure.
fn named_text(p: &m::PutFirmwareImageParams) -> String {
    format!(
        "for GPU {}, {} bytes, SHA-256 {}",
        shown(p.gpu.as_str(), SHOWN_ID_CHARS),
        p.total_bytes,
        shown(&p.sha256, SHOWN_ID_CHARS)
    )
}

/// The log line of an image refused, and the answer.
fn refused(asked: &str, failure: Failure) -> (String, Failure) {
    (format!("{asked}: refused: {}", shown(&failure.1, SHOWN_TEXT_CHARS)), failure)
}

/// What one piece came to: the log line (`None` for an accepted piece
/// before the last) and the answer.
type Taken = (Option<String>, Result<Value, Failure>);

impl Session {
    /// Answers `put_firmware_image`: takes one piece of a firmware image
    /// into this session's image in the making, and with the last piece
    /// hands the whole file to the engine. Reached only by a client found to
    /// hold `override`. Writes nothing but, through the engine, the app's
    /// own copy of the file.
    pub(super) fn put_firmware_image(&mut self, params: Value) -> Result<Value, Failure> {
        let call = format!("put_firmware_image by {}", self.who());
        let Some(engine) = self.engine() else {
            self.image = None;
            return Err(starting());
        };
        let (line, answer) = match parse::<m::PutFirmwareImage>(params) {
            Ok(p) => {
                let asked = format!("{call} {}", named_text(&p));
                let slot = std::sync::Arc::clone(&self.ctx.slot);
                let image = &mut self.image;
                match slot.tune(|| take(&engine, image, &asked, &p)) {
                    Some(taken) => taken,
                    None => {
                        self.image = None;
                        let line = format!("{asked}: refused: the service is stopping");
                        (Some(line), Err((ErrorCode::Unavailable, STOPPING_MESSAGE.to_owned())))
                    }
                }
            }
            Err(failure) => {
                self.image = None;
                let asked = format!("{call}, a request that could not be read");
                let (line, failure) = refused(&asked, failure);
                (Some(line), Err(failure))
            }
        };
        if let Some(line) = line {
            let code = answer.as_ref().err().map(|failure| failure.0);
            match code {
                Some(code) => log::line(&format!("firmware image: {line} ({})", code_name(code))),
                None => log::line(&format!("firmware image: {line}")),
            }
        }
        answer
    }
}

/// Takes one piece into `image`, the session's image in the making, and
/// with the last piece checks the hash and hands the file to `engine`.
fn take(
    engine: &Engine,
    image: &mut Option<ImageInMaking>,
    asked: &str,
    p: &m::PutFirmwareImageParams,
) -> Taken {
    if engine.system().gpu(&p.gpu).is_none() {
        *image = None;
        let failure = failure_for(&TuningError::UnknownGpu(p.gpu.clone()), None);
        let (line, failure) = refused(asked, failure);
        return (Some(line), Err(failure));
    }
    let whole = match take_piece(image, p) {
        Ok(Piece::Owed { received, total }) => {
            let result = m::PutFirmwareImageResult {
                received_bytes: u32::try_from(received).unwrap_or(u32::MAX),
                total_bytes: u32::try_from(total).unwrap_or(u32::MAX),
                state: None,
            };
            return (None, reply::<m::PutFirmwareImage>(result));
        }
        Ok(Piece::Complete(whole)) => whole,
        Err(why) => {
            let (line, failure) = refused(asked, (ErrorCode::InvalidParams, why));
            return (Some(line), Err(failure));
        }
    };
    let (line, answer) = hand_on(engine, asked, whole);
    (Some(line), answer)
}

/// Checks the whole file against the hash its pieces named, and hands it to
/// `engine`. Returns the log line and the answer.
fn hand_on(engine: &Engine, asked: &str, whole: ImageInMaking) -> (String, Result<Value, Failure>) {
    let hash = match gt_platform::hash::sha256_hex(&whole.bytes) {
        Ok(hash) => hash,
        Err(error) => {
            let why = format!("the firmware image's SHA-256 could not be computed: {error}");
            let (line, failure) = refused(asked, (ErrorCode::Internal, why));
            return (line, Err(failure));
        }
    };
    if !hash.eq_ignore_ascii_case(&whole.sha256) {
        let why = format!(
            "the SHA-256 of the {} bytes received is {hash}, not the one the request named; \
             nothing was taken",
            whole.bytes.len()
        );
        let (line, failure) = refused(asked, (ErrorCode::InvalidParams, why));
        return (line, Err(failure));
    }
    match engine.put_firmware_image(&whole.gpu, &whole.bytes) {
        Ok(state) => {
            let line = format!("{asked}: taken, {}", taken_text(&state));
            let total = u32::try_from(whole.total).unwrap_or(u32::MAX);
            let (received_bytes, total_bytes, state) = (total, total, Some(state));
            let result = m::PutFirmwareImageResult { received_bytes, total_bytes, state };
            (line, reply::<m::PutFirmwareImage>(result))
        }
        Err(error) => {
            let (line, failure) = refused(asked, ceiling_failure(&error));
            (line, Err(failure))
        }
    }
}

#[cfg(test)]
mod keep_tests;
#[cfg(test)]
mod plan_tests;
#[cfg(test)]
mod put_tests;
#[cfg(test)]
mod tests;
