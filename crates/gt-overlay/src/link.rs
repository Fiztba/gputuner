//! The connection to the service.
//!
//! As the command line does it (`gt-cli/src/pipe.rs`): before anything is
//! written the pipe's owner is looked at, which must be SYSTEM,
//! Administrators or this user. A connection that only reads is opened at the
//! identification level, so that whoever serves the pipe can see who asks
//! and cannot act as them. The service takes that as a wish to read and
//! grants nothing else, whoever asks, so a change goes over a connection of
//! its own at the impersonation level, opened for that one change.

use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsHandle;

use gt_ipc::{Method, Request, ServerMessage, PIPE_NAME, PROTOCOL_VERSION};
use gt_platform::pipe_peer::{is_trusted_pipe_owner, pipe_peer};
use serde_json::{json, Value};

use crate::follow::{Ask, Refusal};

/// `SECURITY_IDENTIFICATION`.
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
/// `SECURITY_IMPERSONATION`.
const SECURITY_IMPERSONATION: u32 = 0x0002_0000;

/// A connection that has said hello.
pub struct Link {
    pipe: File,
    next: u64,
}

impl Link {
    /// Connects to read; `None` when the service does not run, has no place
    /// free, or is of another version. It is tried again later.
    pub fn open() -> Option<Self> {
        Self::open_named(PIPE_NAME, SECURITY_IDENTIFICATION)
    }

    /// Connects to change something, with the rights of this user.
    pub fn open_to_change() -> Option<Self> {
        Self::open_named(PIPE_NAME, SECURITY_IMPERSONATION)
    }

    fn open_named(name: &str, level: u32) -> Option<Self> {
        let pipe = OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(level)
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
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

    use gt_ipc::Response;
    use gt_platform::token::{impersonation_level, token_facts, ImpersonationLevel};
    use windows::core::HSTRING;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Security::{RevertToSelf, TOKEN_QUERY};
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{
        CreateNamedPipeW, ImpersonateNamedPipeClient, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    };
    use windows::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};

    /// A pipe name of this test's own, never the service's.
    fn name(what: &str) -> String {
        format!(r"\\.\pipe\gt-overlay-test-{what}-{}", std::process::id())
    }

    #[test]
    fn without_a_service_there_is_no_link() {
        for level in [SECURITY_IDENTIFICATION, SECURITY_IMPERSONATION] {
            assert!(Link::open_named(&name("none"), level).is_none());
        }
    }

    /// What the server of `pipe` learns of its client: the level its token
    /// is offered at, and with it the user, where that may be read.
    fn client_of(pipe: &File) -> (ImpersonationLevel, Option<String>) {
        let mut raw = HANDLE::default();
        // SAFETY: the pipe is the open server end, `raw` is written to, and
        // the thread is itself again before anything else is done.
        let token = unsafe {
            ImpersonateNamedPipeClient(HANDLE(pipe.as_raw_handle())).unwrap();
            let opened = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut raw);
            RevertToSelf().unwrap();
            opened.unwrap();
            OwnedHandle::from_raw_handle(raw.0)
        };
        let level = impersonation_level(token.as_handle()).unwrap().unwrap();
        (level, token_facts(token.as_handle()).ok().map(|facts| facts.user_sid))
    }

    /// The service classifies a client by its token, and only by one at the
    /// impersonation level: any other may read and nothing else.
    #[test]
    fn a_change_is_asked_for_with_this_users_rights_and_a_look_is_not() {
        let own = gt_platform::token::current_process_token_facts().unwrap().user_sid;
        for (what, level, offered) in [
            ("look", SECURITY_IDENTIFICATION, ImpersonationLevel::Identification),
            ("change", SECURITY_IMPERSONATION, ImpersonationLevel::Impersonation),
        ] {
            let name = name(what);
            // SAFETY: the name outlives the call; no security attributes.
            let server = unsafe {
                CreateNamedPipeW(
                    &HSTRING::from(&name),
                    PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                    PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS,
                    1,
                    4096,
                    4096,
                    0,
                    None,
                )
            };
            assert!(!server.is_invalid(), "{}", std::io::Error::last_os_error());
            // SAFETY: a valid handle this test owns; closed once, by the `File`.
            let mut server = unsafe { File::from_raw_handle(server.0) };
            let serving = std::thread::spawn(move || {
                let mut met = Vec::new();
                for answer in [json!({ "protocol_version": PROTOCOL_VERSION }), json!({ "done": 1 })] {
                    let asked: Request = gt_ipc::read_message(&mut server).unwrap();
                    met.push((asked.method.clone(), client_of(&server)));
                    gt_ipc::write_message(&mut server, &Response::ok(asked.id, answer)).unwrap();
                }
                met
            });
            let mut link = Link::open_named(&name, level).unwrap();
            assert_eq!(link.ask(Method::Apply, json!({})), Ok(json!({ "done": 1 })));
            for (at, method) in serving.join().unwrap().into_iter().zip(["hello", "apply"]) {
                let (asked, (level, user)) = at;
                assert_eq!((asked.as_str(), level), (method, offered));
                if level == ImpersonationLevel::Impersonation {
                    assert_eq!(user.as_ref(), Some(&own));
                }
            }
        }
    }
}
