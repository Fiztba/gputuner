# Dependencies

Every third-party crate the workspace depends on directly, with its licence and
the reason it is here. Add a row before adding a dependency.

| Crate | Version | Licence | Reason |
|-------|---------|---------|--------|
| `serde` | 1 | MIT OR Apache-2.0 | Derive-based serialisation for the core data types and IPC messages. |
| `serde_json` | 1 | MIT OR Apache-2.0 | JSON encoding for the IPC wire format, profiles and CLI output. |
| `thiserror` | 2 | MIT OR Apache-2.0 | Derives `std::error::Error` for the typed error enums without boilerplate. |
| `windows` | 0.62 | MIT OR Apache-2.0 | Microsoft's official Rust bindings for the Win32 APIs (DXGI, registry, SetupAPI, services); features are enabled per crate. |

No crate was added for service install. The `windows` features in use grew with it:
service control (`gt-svcctl`, and the dispatcher side in `gt-service`), the known-folder
call and the event log (`gt-platform`), pipe peer information (`gt-platform`), the DLL
search setting (`gt-service`) and the sleep-free clock (`gt-engine`).

Transitive dependencies (`windows-core`, `syn`, `proc-macro2`, `serde_derive`,
`thiserror-impl` and similar) come in through the crates above and carry the
same MIT OR Apache-2.0 terms.
