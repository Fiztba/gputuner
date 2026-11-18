//! Message envelopes: requests, responses and events.

use gt_core::GpuError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Protocol version reported by `hello`. Bumped on any incompatible change.
pub const PROTOCOL_VERSION: u32 = 1;

/// Name of the service's named pipe.
pub const PIPE_NAME: &str = r"\\.\pipe\GPUTuner2.Service";

/// A client call: `{ "id": 1, "method": "hello", "params": { ... } }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// Chosen by the client and echoed in the matching response.
    pub id: u64,
    /// Method name, for example `get_system`.
    pub method: String,
    /// Method arguments. Absent on the wire means `null`.
    #[serde(default)]
    pub params: Value,
}

impl Request {
    /// Builds a request.
    pub fn new(id: u64, method: impl Into<String>, params: Value) -> Self {
        Self { id, method: method.into(), params }
    }
}

/// Machine-readable failure category, a `snake_case` string on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The message was not a well-formed request.
    InvalidRequest,
    /// The method name is not known to this service.
    UnknownMethod,
    /// The parameters did not match what the method expects.
    InvalidParams,
    /// The client speaks a protocol version the service cannot serve.
    UnsupportedProtocol,
    /// The GPU or item asked for does not exist: for the profile methods,
    /// and for `apply` with a profile id, no profile has that id.
    NotFound,
    /// The hardware or driver does not support this.
    NotSupported,
    /// The caller lacks the rights for this method.
    AccessDenied,
    /// The data exists in principle but is not available right now.
    Unavailable,
    /// The operation took too long.
    Timeout,
    /// The reply would not fit in one frame.
    TooLarge,
    /// The service itself is not running with administrator rights, so it
    /// cannot store machine settings.
    ServiceNotElevated,
    /// Hardware discovery has not finished, so the service cannot answer
    /// yet. Any method but `hello` can return it; try again shortly.
    Starting,
    /// Every client slot of the service is taken; try again shortly.
    Busy,
    /// A value to apply is outside the range the machine allows now, above
    /// the factory value of a reduce-only control, or not on the control's
    /// step. Nothing was written.
    OutOfRange,
    /// The control cannot be written here: it is unavailable or read-only
    /// on this GPU, or the service has no data folder to keep its journal
    /// in. Also: what is applied to the GPU is not known, profiles cannot
    /// be stored here, a profile that is applied cannot be deleted, or
    /// there is no applied profile to keep. Nothing was written.
    NotAvailable,
    /// A value did not read back as it was written. It was put back and
    /// nothing stays applied.
    ReadbackMismatch,
    /// The values, or the profile, were made for a different GPU model and
    /// were not applied to this one.
    GpuMismatch,
    /// An override cannot be written: there is no map of a firmware image
    /// for the GPU. Nothing was written.
    NoMap,
    /// An override cannot be written: the GPU's driver key holds override
    /// values this app did not write. Nothing was written.
    ForeignValues,
    /// A ceiling cannot be written: no proof has passed on this GPU model,
    /// firmware version and driver. Nothing was written.
    ProofNeeded,
    /// What was asked for cannot be done before Windows has been restarted.
    RestartNeeded,
    /// The request passes a soft limit that it does not acknowledge. The
    /// message is the warning. Nothing was written.
    UnacknowledgedWarning,
    /// Anything else; the message says more.
    Internal,
}

impl From<&GpuError> for ErrorCode {
    fn from(error: &GpuError) -> Self {
        match error {
            GpuError::DeviceNotFound => Self::NotFound,
            GpuError::NotSupported { .. } => Self::NotSupported,
            GpuError::AccessDenied { .. } | GpuError::NeedsPrivilegedModule { .. } => {
                Self::AccessDenied
            }
            GpuError::LibraryUnavailable { .. } => Self::Unavailable,
            GpuError::Timeout { .. } => Self::Timeout,
            GpuError::InvalidArgument { .. } => Self::InvalidParams,
            _ => Self::Internal,
        }
    }
}

/// The `error` object of a failed response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    /// Category for programs.
    pub code: ErrorCode,
    /// Explanation for people.
    pub message: String,
}

/// Reply to a [`Request`]. On the wire the `ok` flag selects the form:
/// `{ "id": 1, "ok": true, "result": ... }` or
/// `{ "id": 1, "ok": false, "error": { "code": "...", "message": "..." } }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(into = "RawResponse", try_from = "RawResponse")]
pub struct Response {
    /// The id of the request being answered.
    pub id: u64,
    /// Result value on success, error body on failure.
    pub outcome: Result<Value, ErrorBody>,
}

impl Response {
    /// A success reply.
    pub fn ok(id: u64, result: Value) -> Self {
        Self { id, outcome: Ok(result) }
    }

    /// A failure reply.
    pub fn error(id: u64, code: ErrorCode, message: impl Into<String>) -> Self {
        Self { id, outcome: Err(ErrorBody { code, message: message.into() }) }
    }

    /// True for the success form.
    pub fn is_ok(&self) -> bool {
        self.outcome.is_ok()
    }
}

/// Flat wire shape of a response; validated when converted to [`Response`].
#[derive(Serialize, Deserialize)]
struct RawResponse {
    id: u64,
    ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<ErrorBody>,
}

impl From<Response> for RawResponse {
    fn from(r: Response) -> Self {
        match r.outcome {
            Ok(v) => Self { id: r.id, ok: true, result: Some(v), error: None },
            Err(e) => Self { id: r.id, ok: false, result: None, error: Some(e) },
        }
    }
}

impl TryFrom<RawResponse> for Response {
    type Error = &'static str;

    fn try_from(raw: RawResponse) -> Result<Self, Self::Error> {
        let outcome = match (raw.ok, raw.result, raw.error) {
            (true, result, None) => Ok(result.unwrap_or(Value::Null)),
            (true, _, Some(_)) => return Err("response with ok=true carries an error"),
            (false, None, Some(error)) => Err(error),
            (false, Some(_), _) => return Err("response with ok=false carries a result"),
            (false, None, None) => return Err("response with ok=false has no error"),
        };
        Ok(Self { id: raw.id, outcome })
    }
}

/// Unsolicited message sent after `subscribe`: `{ "event": "...", "data": ... }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// Event name, for example `telemetry`.
    pub event: String,
    /// Event payload. Absent on the wire means `null`.
    #[serde(default)]
    pub data: Value,
}

impl Event {
    /// Builds an event.
    pub fn new(event: impl Into<String>, data: Value) -> Self {
        Self { event: event.into(), data }
    }
}

/// Anything the service can send: a subscribed client must be ready for an
/// event to arrive between a request and its response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ServerMessage {
    /// Reply to a request (has `id` and `ok`).
    Response(Response),
    /// Subscription event (has `event`).
    Event(Event),
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn constants_match_contract() {
        // Built without escapes so the check is independent of the constant's spelling.
        let sep = char::from(92u8);
        let expected: String =
            [sep, sep, '.', sep].iter().collect::<String>() + "pipe" + &sep.to_string() + "GPUTuner2.Service";
        assert_eq!(PIPE_NAME, expected);
        assert_eq!(PROTOCOL_VERSION, 1);
    }

    #[test]
    fn request_shape() {
        let r = Request::new(7, "get_history", json!({"gpu": 0}));
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v, json!({"id": 7, "method": "get_history", "params": {"gpu": 0}}));
        assert_eq!(serde_json::from_value::<Request>(v).unwrap(), r);
        let bare: Request = serde_json::from_str(r#"{"id":1,"method":"hello"}"#).unwrap();
        assert_eq!(bare.params, Value::Null);
        assert!(serde_json::from_str::<Request>(r#"{"method":"hello"}"#).is_err());
    }

    #[test]
    fn response_ok_shape() {
        let r = Response::ok(3, json!({"protocol": 1}));
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v, json!({"id": 3, "ok": true, "result": {"protocol": 1}}));
        let back: Response = serde_json::from_value(v).unwrap();
        assert!(back.is_ok());
        assert_eq!(back, r);
    }

    #[test]
    fn response_error_shape() {
        let r = Response::error(4, ErrorCode::UnknownMethod, "no such method");
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(
            v,
            json!({"id": 4, "ok": false,
                   "error": {"code": "unknown_method", "message": "no such method"}})
        );
        assert_eq!(serde_json::from_value::<Response>(v).unwrap(), r);
    }

    #[test]
    fn inconsistent_responses_rejected() {
        for bad in [
            r#"{"id":1,"ok":false}"#,
            r#"{"id":1,"ok":false,"result":{}}"#,
            r#"{"id":1,"ok":true,"error":{"code":"internal","message":"x"}}"#,
            r#"{"id":1,"ok":false,"error":{"code":"NoSuchCode","message":"x"}}"#,
        ] {
            assert!(serde_json::from_str::<Response>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn error_codes_are_snake_case() {
        let s = |c: ErrorCode| serde_json::to_string(&c).unwrap();
        assert_eq!(s(ErrorCode::InvalidRequest), "\"invalid_request\"");
        assert_eq!(s(ErrorCode::UnsupportedProtocol), "\"unsupported_protocol\"");
        assert_eq!(s(ErrorCode::AccessDenied), "\"access_denied\"");
        assert_eq!(s(ErrorCode::TooLarge), "\"too_large\"");
        assert_eq!(s(ErrorCode::ServiceNotElevated), "\"service_not_elevated\"");
        assert_eq!(
            serde_json::from_str::<ErrorCode>("\"service_not_elevated\"").unwrap(),
            ErrorCode::ServiceNotElevated
        );
        assert_eq!(s(ErrorCode::Starting), "\"starting\"");
        assert_eq!(s(ErrorCode::Busy), "\"busy\"");
        for (text, code) in [("\"starting\"", ErrorCode::Starting), ("\"busy\"", ErrorCode::Busy)] {
            assert_eq!(serde_json::from_str::<ErrorCode>(text).unwrap(), code);
        }
        for (text, code) in [
            ("\"out_of_range\"", ErrorCode::OutOfRange),
            ("\"not_available\"", ErrorCode::NotAvailable),
            ("\"readback_mismatch\"", ErrorCode::ReadbackMismatch),
            ("\"gpu_mismatch\"", ErrorCode::GpuMismatch),
        ] {
            assert_eq!(s(code), text);
            assert_eq!(serde_json::from_str::<ErrorCode>(text).unwrap(), code);
        }
        assert_eq!(ErrorCode::from(&GpuError::DeviceNotFound), ErrorCode::NotFound);
        assert_eq!(
            ErrorCode::from(&GpuError::Timeout { what: "x".into() }),
            ErrorCode::Timeout
        );
    }

    #[test]
    fn event_and_server_message() {
        let e = Event::new("telemetry", json!({"power_mw": null}));
        let text = serde_json::to_string(&e).unwrap();
        assert_eq!(text, r#"{"event":"telemetry","data":{"power_mw":null}}"#);
        match serde_json::from_str::<ServerMessage>(&text).unwrap() {
            ServerMessage::Event(back) => assert_eq!(back, e),
            other => panic!("expected event, got {other:?}"),
        }
        let r = serde_json::to_string(&Response::ok(9, Value::Null)).unwrap();
        assert!(matches!(
            serde_json::from_str::<ServerMessage>(&r).unwrap(),
            ServerMessage::Response(Response { id: 9, .. })
        ));
    }
}
