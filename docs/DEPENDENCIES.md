# Dependencies

Every third-party crate the workspace depends on directly, with its licence and
the reason it is here. Add a row before adding a dependency.

| Crate | Version | Licence | Reason |
|-------|---------|---------|--------|
| `serde` | 1 | MIT OR Apache-2.0 | Derive-based serialisation for the core data types and IPC messages. |
| `serde_json` | 1 | MIT OR Apache-2.0 | JSON encoding for the IPC wire format, profiles and CLI output. |
| `thiserror` | 2 | MIT OR Apache-2.0 | Derives `std::error::Error` for the typed error enums without boilerplate. |
| `windows` | 0.62 | MIT OR Apache-2.0 | Microsoft's official Rust bindings for the Win32 APIs (DXGI, registry, SetupAPI, services); features are enabled per crate. |
| `windows-numerics` | 0.3 | MIT OR Apache-2.0 | Microsoft's companion to `windows`: the vector and matrix types that Direct2D's functions take (`gt-overlay`). `windows` already brought it in. |

`embed-manifest` (MIT) was a build-dependency of `gt-setup` for one day, 2026-12-06, to
embed the setup's manifest. It is gone: the build script now writes each program's
resources itself (manifest, version, icon) as an object file, from Microsoft Learn's
"PE Format" and resource reference (`gt-setup/build/`).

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

No crate was added for the load (`gt-load`) either: Direct3D 12 and DXGI are features of
`windows`, and its shaders are compiled when it is built by Windows' own
`d3dcompiler_47.dll`, reached through the same crate as a build dependency.

The overlay (`gt-overlay`) draws with Direct2D and DirectWrite and the frame times come from
Windows' event tracing (`gt-platform`), all features of `windows`.

Transitive dependencies (`windows-core`, `syn`, `proc-macro2`, `serde_derive`,
`thiserror-impl` and similar) come in through the crates above and carry the
same MIT OR Apache-2.0 terms.
