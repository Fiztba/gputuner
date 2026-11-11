# GPUTuner architecture

This is the build contract. Code and this file must agree; change both together.

## Product

A Windows GPU tuning app, laptop-first, for public release. NVIDIA is first-class.
AMD and Intel GPUs get every feature that is viable on them; the rest is shown as
unavailable, never hidden failures. Closed source for now, with a no-warranty notice.

The headline feature is raising power and current ceilings beyond factory limits
(late milestone). Everything else exists to make that safe and worth using:
validation, crash-safe revert, a boot guard, good telemetry and an overlay.

## Hard rules

1. **No hardcoded hardware values.** Limits, ranges and defaults come from the
   machine. A "reset to default" restores that machine's own default or is unavailable.
2. **Baseline honesty.** If another tool has already modified the machine (for example
   `romOverride` registry values are present), reported defaults are marked *modified*
   and are never stored or used as factory values.
3. **Fail closed.** Anything that cannot be confirmed is read-only. Every write is
   validated before, and read back after.
4. **Read-modify-write.** Multi-field driver packets are re-read immediately before a
   write so unknown fields are preserved.
5. **One owner per control.** Two controls never own the same hardware value.
6. **Reduce-only temperature limits.** CPU and GPU maximum-temperature controls can
   only go down from the machine's own factory value, never up.
7. **The service never waits on the window.** Warnings and confirmations belong to
   the window. The service, CLI and boot-apply never block on them.
8. **Milestone 1 writes nothing to hardware, the registry (outside its own keys),
   or the old app's files.** It only reads.

## Processes

| Process | Language | Role |
|---|---|---|
| `gputuner-service.exe` | Rust | Owns all hardware access. Samples telemetry in the background, keeps the baseline, serves clients over a named pipe. Runs as a Windows service (LocalSystem) or in the foreground with `--console` for development. |
| `gputuner.exe` | Rust | Command line client. Talks to the service; with `--direct` it runs the same engine in-process for read-only commands when no service is running. |
| `GPUTuner.exe` | C# / WPF / .NET 10 | The window. A pipe client only: no hardware access, runs unelevated. |
| overlay hook (later) | Rust | Native code drawn inside games. Reads draw data the service publishes. |

The service is small and native because it runs during games: no runtime to load,
no garbage-collection pauses, a few MB of memory.

## Repository layout

```
Cargo.toml                 Rust workspace
crates/
  gt-core/                 Vendor-neutral model and pure logic. No OS calls. Heavily unit tested.
  gt-ipc/                  Wire protocol types and pipe framing (shared by service and CLI).
  gt-platform/             Windows plumbing: device enumeration, registry reads, power source,
                           data directories, ACLs, service control, named pipes.
  gt-gpu-generic/          Any-vendor GPU backend built on Windows itself (DXGI, D3DKMT, PDH).
  gt-gpu-nvidia/           NVIDIA backend (NVML and NVAPI, loaded at runtime).
  gt-gpu-intel/            Intel backend (after milestone 1 core).
  gt-gpu-amd/              AMD backend (after milestone 1 core; unverified hardware).
  gt-engine/               Ties backends together: discovery, sampling, baseline, reports.
  gt-service/              gputuner-service.exe
  gt-cli/                  gputuner.exe
app/
  GpuTuner.Ipc/            C# protocol types and pipe client.
  GpuTuner.App/            C# WPF window.
schemas/                   JSON examples of every message; both languages test against them.
docs/                      This file, the handoff, and (untracked) the old-app spec.
```

## Data locations

The old app owns `%ProgramData%\GPUTuner` and `%ProgramData%\NvVoltApp`. The new app
never writes there. It may read the old journal only to *suggest* factory values, which
are labelled as unverified.

| What | Where |
|---|---|
| Machine state (baseline, logs, later profiles) | `%ProgramData%\GPUTuner2\` (admin-write, users-read) |
| Per-user settings (warning acknowledged, window layout) | `%LocalAppData%\GPUTuner2\` |

The folder name is one constant in `gt-platform` and one in `GpuTuner.Ipc`.

## Capability model

Nothing in the UI or CLI assumes a feature exists. Each GPU reports a list of
capabilities, and every capability has a state:

| State | Meaning |
|---|---|
| `available` | Detected and confirmed on this machine. |
| `read_only` | Can be read; writing is not confirmed or not yet built. |
| `unavailable` | Not supported here. Carries a short human-readable reason. |
| `unverified` | Works by the book but this hardware family has not been tested. |

Capabilities in milestone 1 (all read-only at most): identity, power draw, power
limit, thermal limit, temperatures (core, hotspot, memory where exposed), clocks,
voltage, utilisation, memory use, fans, limiter reasons, platform power budget,
V/F curve, external modifications.

Every value in the model is an `Option`: a missing sensor is `null` on the wire and
shown as "n/a", never as zero.

## Baseline

On first run on a machine, before anything is changed, the engine records a baseline
keyed by GPU PCI ids, VBIOS version and driver version:

- defaults the hardware itself reports (power limit default/min/max, thermal
  default/min/max, clock ranges, fan ranges);
- current values where only a current value exists;
- a `provenance` for each value: `hardware_default`, `observed_current` or `unknown`;
- a `modifications` list: anything showing the machine is not at factory state.

If `modifications` is not empty the baseline is stored with `trusted: false`. An
untrusted baseline is never used for "reset to default"; the app says so and explains
what was found. A new baseline is taken automatically when the key changes (new driver
or VBIOS) and the old one is kept.

## IPC

Named pipe `\\.\pipe\GPUTuner2.Service`, message mode not required: each message is a
4-byte little-endian length followed by UTF-8 JSON, maximum 1 MiB.

- Request: `{ "id": <u64>, "method": "<name>", "params": { ... } }`
- Response: `{ "id": <u64>, "ok": true, "result": { ... } }` or
  `{ "id": <u64>, "ok": false, "error": { "code": "<snake_case>", "message": "..." } }`
- Event (after `subscribe`): `{ "event": "<name>", "data": { ... } }`

Milestone 1 methods, all read-only: `hello` (protocol and build versions),
`get_system` (machine, CPU, power source, GPUs with capabilities), `get_baseline`,
`get_telemetry` (latest sample per GPU), `get_history` (ring buffer),
`subscribe`/`unsubscribe` (telemetry events), `get_report` (compatibility report as JSON).

Pipe security: local connections only. Authenticated local users may call read-only
methods. Mutating methods (later milestones) require the caller to be an elevated
administrator; the service checks the client's token itself and never trusts the client.

JSON field names are `snake_case`. Units are in the field name (`power_mw`,
`temp_mc` for milli-degrees C, `clock_khz`, `voltage_uv`). `schemas/` holds one example
of every message; Rust and C# tests both parse and re-emit them.

Forward compatibility in the window: an enum string it does not know reads as that enum's
`other` (or `unknown`) member; enums with neither stay strict. An event it cannot read is
skipped without dropping the connection. Any call unanswered for 5 s counts as a lost
connection, and readings are marked stale when no event arrives for three intervals
(at least 3 s).

## Sampling

The service samples each GPU once a second by default (configurable 250 ms to 5 s)
whether or not a window is open, into a ring buffer of the last 30 minutes. Sampling
must stay cheap: no allocation in the steady state where practical, no call that is
known to wake a sleeping discrete GPU on a hybrid laptop unless a client is subscribed.
A sample that takes too long is recorded as late rather than blocking the next one.

Limiter reasons are decoded into a vendor-neutral set (`none`, `power`, `thermal`,
`thermal_hardware`, `power_brake`, `voltage_reliability`, `locked_clocks`, `sync`,
`display_clock`, `idle`, `other`) plus the raw vendor mask.

## Safety warning (window)

Shown at launch until acknowledged with "Don't show this again", remembered per
Windows user, shown again when the hardware changes or a release adds a new setting
that can exceed factory limits. The hardware is re-checked each time the window connects
to the service, not only at launch. Always readable from Help. Text is in the handoff.
The service, CLI and boot-apply never depend on it.

## Milestone 1: read-only foundation

Delivers something safe to run on any machine:

1. Device discovery for every GPU (any vendor) and GPU selection.
2. NVIDIA telemetry: power and limit, temperatures, clocks, voltage, utilisation,
   memory, fans, limiter reasons, laptop platform power budget where readable, V/F curve.
3. Generic telemetry for any other GPU from Windows itself.
4. Detection of external modifications (existing `romOverride` values, the old app's
   journal) and the per-machine baseline with provenance.
5. Current CPU and GPU temperature limits shown read-only where they can be read
   without a privileged driver; otherwise an explicit "needs the privileged module".
6. Service, CLI (`status`, `monitor`, `baseline`, `report`) and the window with the
   safety warning, live dashboard, capability list and report export.
7. "Unverified hardware" notice and an exportable compatibility report.

Not in milestone 1: any write to hardware; service auto-install (a documented manual
command instead); AMD and Intel vendor backends (they follow immediately after, on top
of the generic backend); CPU power limits and CPU temperature limit control (milestone 4,
needs a privileged kernel component, which is a separate decision).

## Provenance rules

This is a rewrite because a small part of the old app derived from another project.

- Write everything fresh. Never copy or adapt source code from other tuning,
  overclocking or monitoring tools, or from wrappers around vendor APIs, whatever
  their licence. Do not open such projects' source while implementing.
- Allowed sources: vendor documentation and vendor-published headers (NVML reference,
  the NVAPI SDK, Intel IGCL, AMD ADLX, Microsoft Learn), and the old-app spec as a
  description of behaviour and of vendor interface facts (function ids, buffer sizes).
- The power-ceiling override is the part that held the derived code. Its design must
  come from requirements; milestone 1 only *detects* an existing override.
- Dependencies: MIT, Apache-2.0, BSD or Zlib licences only, from crates.io or NuGet,
  kept to a short list recorded in `docs/DEPENDENCIES.md` with the reason for each.

## Testing

- `gt-core`: unit tests for every decoder and every rule above, using recorded byte
  buffers and JSON fixtures. No hardware needed.
- Backends: a `probe` example per backend that dumps what it reads; run on this laptop.
- Protocol: schema round-trip tests in both languages.
- End to end: service in `--console` mode, CLI `status` and `monitor`, then the window.
