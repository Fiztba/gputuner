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
9. **Budgets only lower.** The adapter power budget is a ceiling. It can lower the
   effective CPU and GPU limits a profile asks for, and never raises any limit.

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
| Machine settings (adapter rating) | `%ProgramData%\GPUTuner2\settings.json`, written only by the service, with no per-user fallback |
| Per-user settings (warning acknowledged, window layout) | `%LocalAppData%\GPUTuner2\` |

The folder name is one constant in `gt-platform` and one in `GpuTuner.Ipc`.

`%ProgramData%` lets any user create folders, so the machine folder is created in one
step with a protected DACL (SYSTEM and Administrators full control, Users read) and is
never created any other way. Machine settings are read and written only when the folder
is a real directory (not a junction or link), owned by SYSTEM or Administrators, that no
other account can write to, and `settings.json` is a plain file with such an owner, at
most 64 KiB. Anything else is refused and left untouched: settings then start empty, the
reason is logged, and `set_adapter_rating` fails instead of storing the rating elsewhere.

Only a process running as SYSTEM or elevated can create or write that folder. When a save
fails for want of those rights (Windows refuses to create the protected folder, or denies
the write) and the service's own token is neither, the service answers
`service_not_elevated` ("the service is not running with administrator rights, so machine
settings cannot be stored") and keeps the technical cause in its own log. The CLI and the
window then say that the service must run with administrator rights: the installed Windows
service, or `gputuner-service --console` started from an administrator terminal.

A folder that already exists and is not trusted is a different failure: elevation does not
cure it, so the answer says that an administrator has to remove or repair that folder.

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
`get_system` (machine, CPU, power source as of the latest system sample, GPUs with
capabilities), `get_baseline`,
`get_telemetry` (latest sample per GPU), `get_history` (ring buffer),
`subscribe`/`unsubscribe` (telemetry events), `get_report` (compatibility report as JSON).

System-level additions (battery and adapter telemetry), also read-only toward hardware:

- `get_system` also returns `system_capabilities` (`battery_telemetry`, `adapter_budget`).
  These two ids are system-scoped and never appear in a GPU's capability list; the
  engine drops them from whatever a backend reports. With a battery both are
  `read_only`; otherwise `unavailable` with the reason "no battery", "battery presence
  unknown" (Windows did not say) or the read error.
- `get_telemetry` also returns `system`, the latest system sample (or `null`).
- `get_system_history` returns system samples from the ring buffer plus how many of them
  had `battery_assist` set.
- After `subscribe`, a `system_telemetry` event carries one system sample per sampling
  pass, alongside the per-GPU `telemetry` events.
- `get_settings` returns the machine settings; `set_adapter_rating` stores or clears the
  adapter rating (`rating_mw`, `null` to clear). It changes only the service's own
  settings file. Accepted range 20 W to 1000 W: input sanity bounds, not hardware values.
  Error codes of its own: `invalid_params` (out of range), `access_denied` (the client lacks
  `configure`), `service_not_elevated` (the service itself lacks administrator rights; see
  Data locations).

Access levels. The service decides from the client's token and never trusts the client:

| Level | Who | Methods |
|---|---|---|
| `read` | Any authenticated local user | Everything that only reads |
| `configure` | SYSTEM, the account the service runs as, or a member of the local Administrators group (elevated or not) | Changes to the app's own stored settings that cannot raise a hardware limit: `set_adapter_rating` |
| `tune` | An elevated administrator: the Administrators group enabled in the token (not deny-only) and the token elevated | Anything that changes hardware (later milestones) |

A token the client offers below the impersonation level (identification or anonymous)
is treated as unreadable and holds `read` only.

Pipe security: local connections only.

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

Each sampling pass also takes one system sample: `timestamp_ms`, `on_ac`,
`battery_present`, `charging`, `discharging`, `battery_rate_mw` (signed, negative while
discharging), `battery_percent` and `battery_assist`. `battery_assist` is `true` only
when the machine is on AC and the battery is discharging, `false` when both are known
and that is not the case, and `null` when either is unknown. System samples have their
own 30-minute ring buffer.

Limiter reasons are decoded into a vendor-neutral set (`none`, `power`, `thermal`,
`thermal_hardware`, `power_brake`, `voltage_reliability`, `board_limit`, `locked_clocks`,
`sync`, `display_clock`, `idle`, `other`) plus the raw vendor mask. A vendor bit with no
known meaning becomes `other`.

## Safety warning (window)

Shown at launch until acknowledged with "Don't show this again", remembered per
Windows user, shown again when the hardware changes or a release adds a new setting
that can exceed factory limits. The hardware is re-checked each time the window connects
to the service, not only at launch. Always readable from Help. Text is in the handoff.
The service, CLI and boot-apply never depend on it.

## Adapter power budget

Keeps the whole system's draw within what the power adapter can supply, so the battery
does not drain while the laptop is plugged in. Laptop-only: unavailable on a machine
with no battery.

**Inputs**

- *Adapter rating* in watts, typed by the user from the label on the adapter. Never
  guessed and never defaulted (rule 1): the feature is off until it is entered.
- *System reserve*: the power used by everything that is not the CPU package or the GPU
  (screen, fans and pumps, drives, memory, USB devices, conversion losses). Measured per
  machine by a short guided calibration on battery, where the battery's discharge rate
  is the whole system's draw. The user can also enter or adjust it. With no reserve
  known, layer 1 is off and only the drain guard acts.

**Layer 1: the clamp.** `allowance = adapter rating - system reserve`. One function in
the engine's apply path computes the effective limits from what the active profile asks
for:

- split policy `gpu_first` (default): the GPU keeps its requested limit and the CPU's
  sustained limit is lowered to what is left; `cpu_first` is the reverse; `manual` is a
  fixed split chosen by the user;
- each result is clamped to that component's own allowed range;
- if the allowance cannot be met even at the minimums, or a lever is missing on this
  machine, nothing is silently exceeded: the app reports that the budget cannot be met
  and by how much.

The profile still owns each control (rule 5). The clamp is the only place the budget is
applied, and the UI shows when it is holding a value down.

**Layer 2: the drain guard.** The service reads the battery with every sample: on AC or
not, charging, discharging, and the rate in mW. "On AC and discharging" for longer than
a short window means the adapter is being exceeded whatever the arithmetic says (a wrong
rating typed in, an ageing adapter, USB devices, a charging circuit that starts using
the battery below the label rating). The guard then lowers the CPU's sustained limit in
steps until the discharge stops, holds, and restores it slowly with hysteresis. It never
goes above the layer-1 result. A battery that is only charging more slowly is not a
trigger. Window, step size and hysteresis are tunable settings, chosen by testing in
milestone 4.

**Bursts.** By default only sustained limits are capped, and the battery may cover brief
CPU bursts. A strict option caps the short-term limit too.

**What it needs.** Lowering the CPU share needs the privileged CPU component
(milestone 4). Lowering the GPU share needs a settable GPU power limit: the public
vendor interface where the driver allows it, otherwise the laptop power-budget module.
Where a lever is missing the feature degrades to what remains, down to detect-and-report
only, and says which.

**Read-only part (no hardware writes).** Battery readings in every sample (`on_ac`,
`charging`, `discharging`, `battery_rate_mw`, `battery_percent`), a `battery_assist`
flag (on AC and discharging), the share of a session spent in battery assist, and the
stored adapter rating. Capabilities: `battery_telemetry` and `adapter_budget`.

**Ties to other features.** The thermal soak reports battery assist as a failure. Before
a raised GPU power ceiling is applied, the app warns if that ceiling plus the CPU minimum
plus the reserve exceeds the adapter rating. The budget applies at boot-apply and from
the CLI like any other limit (rule 7).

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

## Build order

Each milestone leaves something that can be run and judged.

1. **Read-only foundation.** Built and running on the laptop (2026-11-11). Follow-ups
   that still write nothing: battery and adapter telemetry (the read-only part of the
   adapter budget), AMD and Intel vendor backends, service install, and the move to the
   .NET 10 and MSVC toolchains.
2. **Core tuning with crash-safe apply.** Power limit, GPU temperature limit
   (reduce-only), V/F curve editor, memory clock offset, fan control, profiles and the
   boot guard.
3. **Validation.** Scored run, stability run, thermal soak (which flags battery assist),
   frame-time measurement, and results stored on the profile.
4. **Laptop features.** Platform power budget, CPU power limits and CPU temperature
   limit (reduce-only; both need the privileged component), adapter budget enforcement
   (clamp and drain guard), and switching profiles on AC versus battery.
5. **Overlay.** Layouts, then drawing inside the game, then the window fallback.
6. **Beyond factory limits.** The power-ceiling override and raised amperage limits
   (with the adapter-budget warning), the auto-tuner, and XBAR if testing shows a gain.

Open questions that block later milestones:

- Which privileged kernel component reads and sets CPU limits (milestone 4). Bundling
  someone else's signed driver is the owner's decision.
- How the laptop power-budget module and the power-ceiling override get built. The
  assistant's safety filter refused to process the old-app spec pages that describe
  them (pages 9 to 16), so their design from requirements is not yet started.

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
