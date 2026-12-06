# Dependencies

Every third-party crate the workspace depends on directly, with its licence and
the reason it is here. Add a row before adding a dependency.

| Crate | Version | Licence | Reason |
|-------|---------|---------|--------|
| `serde` | 1 | MIT OR Apache-2.0 | Derive-based serialisation for the core data types and IPC messages. |
| `serde_json` | 1 | MIT OR Apache-2.0 | JSON encoding for the IPC wire format, profiles and CLI output. |
| `thiserror` | 2 | MIT OR Apache-2.0 | Derives `std::error::Error` for the typed error enums without boilerplate. |
| `windows` | 0.62 | MIT OR Apache-2.0 | Microsoft's official Rust bindings for the Win32 APIs (DXGI, registry, SetupAPI, services); features are enabled per crate. |
| `embed-manifest` | 1.5 (1.5.1) | MIT | Build-dependency of `gt-setup` only: embeds the setup's and its preview's application manifests (administrator rights, common controls 6, DPI awareness) on the GNU toolchain, which has no resource compiler the build may rely on. Nothing of it is in any program's code. Licence read with `cargo metadata` on 2026-12-06; it has no dependencies of its own. |

No crate was added for service install. The `windows` features in use grew with it:
service control (`gt-svcctl`, and the dispatcher side in `gt-service`), the known-folder
call and the event log (`gt-platform`), pipe peer information (`gt-platform`), the DLL
search setting (`gt-service`) and the sleep-free clock (`gt-engine`).

No crate was added for the firmware image's hash either: SHA-256 is Windows' own
(`Win32_Security_Cryptography` in `gt-platform`). Hexadecimal text is encoded and decoded
by a few lines of the app's own code.

No crate was added for the setup's SHA-256 or its decompression either: SHA-256 is the
setup's own code (`gt-setup/src/sha256.rs`, from FIPS 180-4), because Windows' `bcrypt.dll`
is not a known library; decompression is Windows' Compression API, taken from `cabinet.dll`
at run time. The `windows` features `gt-setup` enables are in its own `Cargo.toml`.

Transitive dependencies (`windows-core`, `syn`, `proc-macro2`, `serde_derive`,
`thiserror-impl` and similar) come in through the crates above and carry the
same MIT OR Apache-2.0 terms.
