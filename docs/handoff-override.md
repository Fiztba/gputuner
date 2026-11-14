# Handoff: the laptop power-budget module and the power-ceiling override

Written 2026-11-13 for the model that picks this up (the owner plans Claude Mythos 5.2
through the API). It is self-contained: do not rely on any earlier conversation.

## What this is, and why it is not done

GPUTuner (this repository) is a Windows GPU tuning app, laptop-first, for public release,
closed source for now. The owner's stated reason for the app is raising GPU power and
current ceilings beyond factory limits; everything else exists to make that safe and
worth using. The build contract is `docs/ARCHITECTURE.md`. Read all of it first: code
and contract must agree.

Two parts have never been designed:

1. **The laptop power-budget module**: reading and later setting the laptop's platform
   power budget (contract: milestone 4). Today the capability `platform_power_budget` is
   always reported unavailable.
2. **The power-ceiling override and raised amperage limits** (contract: milestone 6).

The old app's spec describes how the old app did both, on its pages 9 to 16. The
assistant that built this project so far (Claude Fable 5.2) was stopped by its safety
filter whenever it transcribed or discussed those pages, so nothing in this repository was
written from them, and this handoff deliberately does not summarize them. The contract
records the gap under "Build order", in the open questions.

## What to do, in order

1. Read `docs/ARCHITECTURE.md`, `docs/reference/handoff-2026-11-10.md` (the owner's
   planning notes, including the safety warning text), and spec pages 9 to 16 (the
   images listed below). Spec pages 5 to 8 are already transcribed and verified in
   `docs/reference/spec/text/pages-005-008.md`: the NVAPI function-id table, including
   the power-policy, client-power-policy, voltage-rail and platform-controller entries.
2. Design both parts from requirements, and write the design into `docs/ARCHITECTURE.md`
   in place of that open question, in the style of its "Milestone 2" section: what is
   read and written, where every range and default comes from, how a value is validated,
   journaled, read back and put back, what happens after a crash and at boot, what the
   service, CLI and window show, and what is unknown until tried on hardware.
3. List the decisions only the owner can make (at least: how the new override relates to
   the old app's override that is active on this laptop, see below; and whether a raised
   ceiling may be applied before validation, milestone 3, exists). Then stop and go
   through the design with the owner before writing any code.
4. After the owner agrees, build it in slices, as milestone 2 was built: wire examples in
   `schemas/` first, then backend and engine, then service, CLI and window, each with
   tests against fakes, then a live test that the owner has agreed to.

## Rules that bind this work (all in the contract)

- **Provenance.** The override is the part of the old app that derived from another
  project; that is why this is a rewrite. Use the spec only as a description of
  behaviour and of vendor interface facts (function ids, buffer sizes). Write all code
  fresh. Never open, copy or adapt the source of other tuning, overclocking or monitoring
  tools, or of wrappers around vendor APIs. New dependencies: MIT, Apache-2.0, BSD or
  Zlib only, recorded in `docs/DEPENDENCIES.md`.
- **Hard rules 1 to 9,** in particular: no hardcoded hardware values (this laptop's
  reported power defaults are not factory values, see below); baseline honesty; fail
  closed; read-modify-write of every driver buffer; one owner per control; the service
  never waits on the window; budgets only lower.
- **One apply path.** Every hardware write goes through the milestone 2 engine
  (`crates/gt-engine/src/tuning/`): validated against ranges read at that moment,
  journaled before the driver is called, read back, revertible, watched for drops,
  recovered after a crash, and applied at start only through the boot guard.
- **Access.** Changes beyond factory limits need the `override` level, an elevated
  administrator. It exists in `gt-ipc`; the service refuses it for everyone until a
  method needs it (`crates/gt-service/src/access.rs`). Tuning within the machine's own
  limits is the `tune` level (members of Administrators, no elevation).
- **New kinds of writes.** If the design writes anything other than driver values
  through the vendor interface (the registry, firmware, a driver or kernel component),
  the contract must say so explicitly. A kernel-mode component is the same open owner
  decision as for CPU limits (contract, open questions).
- **Adapter budget.** Before a raised GPU power ceiling is applied, the app warns if that
  ceiling plus the CPU minimum plus the system reserve exceeds the stored adapter rating.
- **Safety warning.** A release that adds a setting able to exceed factory limits shows
  the window's safety warning again.
- **The old app's files.** Never write to `C:\ProgramData\GPUTuner` or
  `C:\ProgramData\NvVoltApp`.

## The machine (the owner's laptop, also the test machine)

- Eluktronics Hydroc 16 (Prema Mod BIOS), Intel i9-14900HX, NVIDIA GeForce RTX 4090
  Laptop GPU, driver 621.14, normally in dGPU-only mode (the owner can switch to hybrid
  mode for a test).
- The old app's power-ceiling override is active: seven `romOverride00` to
  `romOverride06` values on the GPU's driver registry key, 250 W. The old app's own
  journal names 150 W default and 175 W maximum as factory (unverified). The owner chose
  to leave it on and have it flagged, so the driver's reported power defaults are not
  factory values and the stored baseline is untrusted. Detection lives in
  `crates/gt-gpu-nvidia/src/backend.rs` (`detect_modifications`) and
  `crates/gt-platform/src/adapter_registry.rs` (read-only).
- NVML reports the power limit as not supported on this machine.
- GPUTuner runs as an installed Windows service (LocalSystem) from
  `C:\Program Files\GPUTuner2`, with its data in `C:\ProgramData\GPUTuner2`. A new build
  reaches it only when the owner runs `target\release\gputuner.exe service install` from
  an administrator terminal. Never run anything elevated yourself.

## Testing on the laptop

The owner's rule (2026-11-12): tests that cannot make the GPU unstable may run without
asking; ask before the first test of anything that changes clocks or voltage. Treat
raising a power or current ceiling the same way: before each such test, say exactly what
will be written, how it will be put back, and what to do if the machine does not come
back.

## Where things are

- Spec (untracked, local only): `docs/reference/spec/GPU-Tuner-Spec.pdf` (no text layer),
  rendered pages `docs/reference/spec/pages/page-009.png` to `page-016.png`. Scratch
  folders from an abandoned first transcription may exist in `%TEMP%`
  (`gputuner-ocr-*`, `gputuner-crops-*`); do not rely on them.
- The capability and telemetry types for the platform budget:
  `crates/gt-core/src/capability.rs` (`PlatformPowerBudget`) and
  `crates/gt-core/src/telemetry.rs`.
- The one hardware write so far, the pattern to follow:
  `crates/gt-gpu-nvidia/src/nvapi_tuning.rs` (read-modify-write of the temperature-limit
  buffer) and `crates/gt-engine/src/tuning/`.
- Working rules used for subagents (toolchain, per-agent target folders, what never to
  touch): `local/briefs/common-m2.md` (untracked).

## State of the working tree

Milestone 2 slice 2 (profiles and the boot guard) was being built when this was written
and stopped part-way: uncommitted edits in `crates/gt-core`, `crates/gt-ipc`, `app/`,
`schemas/` and `docs/ARCHITECTURE.md`, and some crates may not compile. Do not edit or
revert those files. The design step only adds its own section to `docs/ARCHITECTURE.md`.
Check `git status`, and ask the owner whether slice 2 is finished before building
anything.

## Not part of this

Laptop fan control is a separate open question with a different cause: on this laptop
the fans belong to the embedded controller behind the manufacturer's own undocumented
driver, and the project's provenance rules rule out reverse-engineering that software.
It is recorded in the contract's open questions.
