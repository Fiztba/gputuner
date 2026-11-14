//! Wire protocol for GPUTuner: message envelopes and length-prefixed framing.
//!
//! Each message on the pipe is a 4-byte little-endian length followed by that
//! many bytes of UTF-8 JSON (see [`frame`]). The JSON is one of the envelope
//! forms in [`envelope`]. This crate does no OS calls; opening the pipe is the
//! job of `gt-platform`.

pub mod envelope;
pub mod frame;
pub mod methods;

pub use envelope::{
    ErrorBody, ErrorCode, Event, Request, Response, ServerMessage, PIPE_NAME, PROTOCOL_VERSION,
};
pub use frame::{read_frame, read_message, write_frame, write_message, FrameError, MAX_FRAME_LEN};
pub use methods::{
    Access, Method, MethodSpec, ProfilesEvent, SystemTelemetryEvent, TelemetryEvent, TuningEvent,
    PROFILES_EVENT, SYSTEM_TELEMETRY_EVENT, TELEMETRY_EVENT, TUNING_EVENT,
};
