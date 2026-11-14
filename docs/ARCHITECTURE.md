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
   or the old app's files.** It only reads. Service install belongs to it: it writes
   only the app's own service registration, through the service control manager, and
   the app's own two folders.
9. **Budgets only lower.** The adapter power budget is a ceiling. It can lower the
   effective CPU and GPU limits a profile asks for, and never raises any limit.

## Processes

| Process | Language | Role |
|---|---|---|
| `gputuner-service.exe` | Rust | Owns all hardware access. Samples telemetry in the background, keeps the baseline, serves clients over a named pipe. Installed, it is a Windows service that runs as LocalSystem and starts with Windows; `--console` runs it in the foreground for development. |
| `gputuner.exe` | Rust | Command line client. Talks to the service; with `--direct` it runs the same engine in-process for read-only commands when no service is running. `gputuner service ...` installs and manages the service. |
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
                           the app's two folders and their access control, pipe peer checks.
  gt-svcctl/               Client of the Windows service control manager: query, create,
                           configure, start, stop, delete. Used by the CLI only, so the
                           always-on service does not carry it.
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

| What | Where | Who can touch it |
|---|---|---|
| Machine state: baseline, machine settings, service log (later profiles) | Data folder: `\ProgramData\GPUTuner2\` on the Windows volume | SYSTEM and Administrators only. Everyone else reaches the data through the service. |
| Installed programs | Program folder: `GPUTuner2` in the Program Files folder | SYSTEM and Administrators write; Users read and run |
| The window's per-user settings (warning acknowledged, layout) | `%LocalAppData%\GPUTuner2\` | That user |

The folder name is one constant in `gt-platform` and one in `GpuTuner.Ipc`. Machine
settings (the adapter rating) are `settings.json` in the data folder, written only by the
service. There is no per-user fallback for machine state.

**No path of the service or the CLI comes from an environment variable.** An unprivileged
process can change the environment of a later elevated one. One function in `gt-platform`
gives each folder; the service, the CLI (`--direct` included) and install all use it:

- The data folder is `\ProgramData\GPUTuner2` on the volume of the Windows directory as
  `GetSystemWindowsDirectoryW` returns it. The known-folder API is not used for it,
  because it expands `%SystemDrive%` from the caller's environment. The old app's folders
  are found the same way.
- The program folder is under the known folder `FOLDERID_ProgramFiles`.
- The folder each of them sits in must be a real directory (not a junction or link),
  owned by SYSTEM, Administrators or TrustedInstaller, in which no other account may
  delete or rename entries. Otherwise the path is refused.

A path that cannot be resolved is an error, never a fallback: the service then keeps its
state in memory and says so, and the CLI stops.

**The trust check.** `\ProgramData` lets any user create folders and files. A folder or
file there is used only when it passes:

- Folder: a real directory (not a junction or link), owned by SYSTEM or Administrators,
  whose DACL gives no other account any right to change it or its contents.
- File: opened without following a link and at an identification-only security level,
  then judged on the open handle: a plain disk file with exactly one name (no further
  hard links), owned by SYSTEM or Administrators, that no other account can write. Its
  size is capped before a byte is read: settings 64 KiB, baselines 1 MiB, the old app's
  journal 1 MiB, the log tail 8 KiB.

One set of functions in `gt-platform` does every read and write under the two folders,
for the service, the CLI and install alike:

- The folder is checked before every read and every write, not once at start.
- A folder is only ever created in one step, with its owner and a protected DACL
  (nothing inherited). Data folder: SYSTEM and Administrators full control; Users may
  read the folder's own attributes and security, so that `status` can judge it, and
  nothing inside it. Program folder: SYSTEM and Administrators full control, Users read
  and run.
- Every file is created new, with its owner and a protected DACL set in the creating
  call, never by opening a name that is already there. A change is written to a new
  temporary file, flushed, and moved over the old file.
- What fails the check is not read, not written, not created and not repaired in place.
  The service then runs with empty settings and a baseline held in memory, writes no log
  file, and reports why; `set_adapter_rating` fails instead of storing the rating
  somewhere else.

"Administrator rights" in this document means exactly this: the process runs as SYSTEM,
or its token is elevated and has the Administrators group enabled. Only such a process
can create or write the two folders. When a save fails for want of those rights and the
service's own token has neither, the service answers `service_not_elevated` ("the service
is not running with administrator rights, so machine settings cannot be stored") and
keeps the technical cause in its log. The CLI and the window then say that the service
has to be installed: `gputuner service install` from an administrator terminal.

A folder that exists and is not trusted is a different failure, which administrator
rights do not cure. An administrator has to remove that folder, or run `gputuner service
install`, which sets it aside. It is never fixed by resetting its permissions: whatever
another account put in it would then pass the check.

## Service install

`gputuner service <action>` manages the Windows service. These actions never start the
in-process engine.

| Action | Rights | What it does |
|---|---|---|
| `status` | none | Reports the registration, the state, who serves the pipe, and whether the folders and the installed programs pass the trust check. Changes nothing. `--json` for scripts. |
| `install` | administrator | Copies the programs into the program folder, writes the registration, starts the service and checks that it is the one answering. Also the upgrade and the repair: safe to repeat. |
| `uninstall` | administrator | Stops the service, removes the registration and the installed programs. Keeps the data folder. Safe to repeat. |
| `start`, `stop` | administrator | Starts or stops the installed service. |

Without the rights an action needs it refuses before changing anything, prints the
command to run from an administrator terminal, and exits with code 3. The CLI never
raises its own rights.

| What | Value |
|---|---|
| Installed programs | `gputuner-service.exe` and `gputuner.exe` in the program folder |
| Registration | Service `GPUTuner2Service`, display name "GPUTuner Service" |
| Service log | `service.log` in the data folder |

**Why install copies.** Windows starts the registered program as LocalSystem, so whoever
can replace that file becomes LocalSystem. The service is never registered from where it
was built or unpacked. Install copies the programs into the program folder and registers
that copy, with the path in quotes and no arguments.

**The folder install is run from** is the root of trust, and nothing in this stage can
fully protect it; code signing comes later. Install refuses the obvious mistake: unless
it is the program folder itself, that folder and both programs in it must be real (not a
junction or symbolic link), owned by SYSTEM, Administrators or the caller, and writable by
no other account. Otherwise install stops and says to move the files to a folder only the
caller can write. A program there may have a second name (a hard link), as every build
tool's output has: that does not let another account change it. The single-name rule of
the file check applies in the data and program folders.

**Every wait has a limit:** 30 s for a stop and for the service's process to exit, 60 s
to reach "running", 5 s for an answer on the pipe, 60 s for hardware discovery. When a
limit passes, the action stops and reports the state and the process id. It never ends a
process itself.

**Install steps.** A failed step stops the install and says what was and was not done.

1. *Checks; nothing is changed yet.* Rights. The paths of both folders. The folder
   install runs from, compared with the program folder by file identity, not by text.
   The service control manager and an existing registration are opened with every right
   the later steps need. A registration that is marked for deletion, or that is not an
   own-process service, stops the install here with what to do about it.
2. *Program folder.* Created protected. An existing one must pass the trust check and
   hold nothing but the two programs and install's own leftovers; anything else stops the
   install with the list. Install then holds a lock file in the folder (opened with no
   sharing, deleted on close) until it ends, so that two installs cannot interleave.
   `uninstall`, `start` and `stop` take the same lock.
3. *Data folder.* Created protected when missing. An entry of any kind that fails the
   trust check, or cannot be inspected, is renamed (the entry itself: never through a
   link, never replacing anything) to `GPUTuner2.untrusted-<unix seconds>-<random>`. A
   new protected folder is made and checked again. After three failed attempts install
   stops, names the entry's owner, and says that a process of that account may be holding
   it. From a folder that was set aside, `baselines.json` and `settings.json` are carried
   over only when that folder was owned by SYSTEM or Administrators and the file itself
   passes the file check. Install says what it set aside and what it carried over.
4. *Stop the old service.* An existing registration is first set to disabled, because a
   restart that Windows has already queued cannot be cancelled any other way, and its
   failure actions are cleared. If it is running, its process is opened before the stop
   is sent, and install waits for "stopped" and then for that process to exit. After
   that the pipe name must be free. If another process serves it, install stops and names
   that process and the pipe's owner.
5. *Programs.* Each is read once into memory and written to a new file `<name>.new` in the
   program folder, created new with its owner and a protected DACL and with no sharing,
   then flushed and read back. Only when both are written is each moved over the old
   file. A file that is in use is first renamed aside to `<name>.old.<unix ms>`. Leftover
   `.new` and `.old.*` files are removed at the start of every install and uninstall that
   can remove them. When install runs from the program folder nothing is copied. In every
   case the installed service program must pass the file check before it is registered.
6. *Registration.* Created, or rewritten with every field written and none kept: own
   process; automatic start, not delayed; error control normal; LocalSystem; the quoted
   path of the installed service program; no load-order group; no dependencies; no
   triggers; display name and description; failure command and reboot message deleted.
   The service's own security descriptor stays at the Windows default.
7. *Start and verify.* The service is started and install waits for "running", which the
   service reports only once it owns the pipe. Install takes the process id from the
   service control manager, opens the pipe at the identification level and, before
   writing anything, checks on that handle that the pipe's owner is SYSTEM or
   Administrators and that its server process is that process id. Only then does it call
   `hello`, wait for hardware discovery to finish, and print the versions and the GPUs
   found.
8. *Failure actions,* set last so that a failed first start is not retried behind the
   report: restart after 5 s, then after 30 s, then every 5 minutes. The count resets
   after a day without a failure. They also apply when the service stops itself with an
   error; Windows documents that this part takes effect at its next restart.

When a step after step 3 fails, install puts back what it can (automatic start, the
failure actions, a start of whichever service program is in place) and reports the
state, the exit codes by name, who holds the pipe, and the end of the service log. The
log is read through the trust check, at most its last 8 KiB, with control characters
replaced.

**Uninstall** makes the same checks, then disables the service, clears its failure
actions, stops it and waits as in step 4, deletes the registration, closes its handles
and looks again. If Windows still lists the service, it is only marked for deletion:
uninstall says that another program has it open and that closing that program or
restarting Windows completes the removal. It then removes, by name and only inside a
program folder that passes the trust check, the two programs and install's leftovers,
and then the folder if it is empty. `gputuner.exe` cannot delete itself when it runs
from the program folder; it lists what is left and the command that finishes the job.
The data folder is never removed: the baseline in it is the record of the machine before
anything was changed.

**Status** also compares the registration with what install writes and lists every
difference (path, account, type, start mode, failure actions). It always shows the start
type, names the exit codes, and says which process serves the pipe and who owns it.

**Not in this stage:** a packaged installer (it will run the same steps), installing the
window, adding anything to PATH, trimming LocalSystem's privileges, code signing, and a
pinned hash of the service program.

## The service at run time

**Start.** The service registers its control handler, reports "start pending", restricts
its DLL search to the system directory, and claims the pipe name. A name held by another
process is retried for 10 s; then the service logs who holds it and stops with exit
code 2, and the failure actions try again later. Once it owns the pipe it reports
"running". That state means "owns the pipe" and is reached without touching any
hardware, so Windows start-up never waits on a driver. No helper thread reports progress
on behalf of work that might hang.

**Discovery** then runs in the background. Until the first engine exists, every method
but `hello` answers `starting`. Discovery has 60 s. Past that the service logs the phase,
reports "stopped" with exit code 4 and ends its own process, because a thread stuck in a
vendor call cannot be cancelled. A result is *degraded* when no GPU was found, when a GPU
fell back to the generic backend, or when a vendor library failed to load or start.
While degraded, discovery is repeated after 5 s, 15 s and 60 s, and then every 5 minutes.
A better result replaces the engine, and connected clients are disconnected so that they
reconnect and read the system again. Repeating discovery on device-change and resume
notifications is a follow-up.

**Stop.** A stop or shutdown request sets one flag. Sessions get 2 s to leave and the
engine 5 s to stop its sampler. If that is exceeded the service logs it, reports
"stopped" and ends its own process. A stop that was requested always reports exit code 0,
so that Windows does not treat it as a failure. Nothing is reported after "stopped", and
an interrogate request is answered without reporting again. A stop that is not a Windows
shutdown first puts back what the service applied (see milestone 2), inside the engine's
5 s; from the moment a stop begins, `apply`, `revert`, `keep`, `put_profile` and
`delete_profile` from clients are answered `unavailable`. A requested stop or a Windows
shutdown first settles a start-up apply that is still inside its two minutes as "stopped"
(see milestone 2); that writes only the service's own file.

**Watchdog.** A sampling pass that panics is caught, logged once per streak and tried
again. If no pass completes for 30 s (or ten intervals, whichever is longer) the service
logs "sampler stalled" and stops with exit code 5, so that Windows restarts it.

**Acting as a client.** The service takes on a client's identity only for the one call
that reads the client's token. If it cannot return to its own identity it ends its own
process with exit code 6.

| Exit code | Meaning |
|---|---|
| 1 | The engine could not be started |
| 2 | The pipe name is held by another process |
| 3 | Panic |
| 4 | Hardware discovery did not finish in time |
| 5 | The sampler stalled |
| 6 | Could not stop acting as a client |
| 7 | A pipe instance could not be created while running |

**Log.** `service.log` in the data folder, written through the trust check; when the
folder is not trusted, nothing is written there. One line per event, written in one
call, with a UTC date and time. At 256 KiB the file is renamed to `service.log.1` and a
new one is started. Logged: start (version, process id, account, the data folder's
state), each discovery (per GPU: id, backend, fallback reason, errors; what happened to
the baseline), settings and baseline failures, who holds a pipe name the service wanted,
panics (thread, message, location), every apply and revert (the client's account, the
GPU, the values, the outcome), every profile stored, deleted, applied and kept (the
client's account, the profile's name and id, the outcome), every decision about a start-up
apply, and stop (reason, exit code). With `--console` the
same lines also go to standard error. Under the service control manager, the reason the
service stops with an error is also written to the Windows Application event log, so
that a trace exists when the data folder cannot be used; a `--console` run does not
write there.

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

A baseline is stored only when everything it is built from could be read. One built
while a vendor library was unavailable, or while any read failed, stays in memory and is
built again later, so a start that raced the GPU driver never becomes the permanent
record. A GPU that runs on the generic backend because its vendor backend failed gets an
untrusted baseline: the check for modifications did not run. The service stores baselines
in the data folder only; when that folder cannot be used they stay in memory.

The old app's journal is read only from a folder that passes the trust check, as a file
that passes the file check, and within 2 s. A journal that is there but cannot be read
still marks the baseline as modified. A folder of that name that fails the check is never
opened and proves nothing: it is logged and does not mark a baseline.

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
| `tune` | The same accounts as `configure` (owner's decision, 2026-11-12: no elevation prompt for ordinary tuning) | Changes to hardware that stay within the machine's own limits, and profiles (milestone 2) |
| `override` | An elevated administrator: the Administrators group enabled in the token (not deny-only) and the token elevated | Changes beyond factory limits (milestone 6) |

The price of `tune` without elevation is that any program running as an administrator
account can change the tuning. It can do so only within the ranges the hardware reports,
through the same validation and journal as the window.

A token the client offers below the impersonation level (identification or anonymous)
is treated as unreadable and holds `read` only.

Two error codes any method can return: `starting` (hardware discovery has not finished;
try again shortly; `hello` never returns it) and `busy` (every client slot is taken).

Pipe security. Local connections only. While it runs, the service always holds one
listening instance of the pipe, so the name never becomes free: the next instance is
created before a connected one is handed to its session, and a connection beyond the
client limit (16) is answered `busy` and closed. A client has 5 s to send its first
request. Running as LocalSystem, the service names SYSTEM as the pipe's owner.

Both clients check who serves the pipe before they write anything to it: on the
connected handle, the pipe's owner must be SYSTEM, Administrators or the client's own
account. Otherwise the client closes the pipe and reports who owns it. The CLI connects
at the identification level, which is enough for everything that only reads, and at the
impersonation level only for a method that needs `configure` or `tune`. The window needs the
impersonation level for its Save button and relies on the owner check. Limits per
account, and slots kept for administrators, are a follow-up: until then one local user
can occupy every client slot.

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
Sample timestamps never go backwards: when the clock is set back, a sample is stamped one
millisecond after the one before it. A counter that has no instance for the adapter reads
as `null`, never as zero.

Not yet enforced: the sampler does not check whether a discrete GPU is powered down
before it polls it, so the promise above about not waking one is a follow-up. It has to
be measured on a laptop in hybrid graphics mode.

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

Not in milestone 1: any write to hardware; AMD and Intel vendor backends (they follow immediately after, on top
of the generic backend); CPU power limits and CPU temperature limit control (milestone 4,
needs a privileged kernel component, which is a separate decision).

## Milestone 2: core tuning with crash-safe apply

The first milestone that writes to hardware. Design agreed 2026-11-12; built in slices,
each of which leaves something to run.

**Controls.** A control is one hardware value, or one table, that the app can set. Each
has one owner (rule 5), a range read from the machine at the time of use (rule 1), a
current value, and the value this app applied, if any.

| Control | Unit | Range and rule | On the development laptop |
|---|---|---|---|
| GPU temperature limit | m°C | From the lowest value the GPU reports up to its factory value; never above (rule 6) | 75 to 87 °C |
| V/F curve | kHz of offset per curve point | Per point, the offsets the GPU reports as allowed, for the points it marks as adjustable. The curve owns core frequency: there is no separate core clock slider, and a uniform shift is an edit of the curve. | 127 points |
| Memory clock offset | kHz | As the GPU reports | To be read |
| Power limit | mW | As the GPU reports | Not settable (laptop) |
| Fans | percent or curve | As the GPU reports | Not exposed (laptop firmware owns them) |

Power limit and fan control are written only when there is hardware to test them on.
Until then they stay as they are in milestone 1.

*Factory value when the baseline is not trusted.* A reported default is then not a
factory value (rule 2). The upper bound of a reduce-only control is the lowest of the
reported default, the reported maximum, and the value observed when the baseline was
taken. "Reset to default" is not offered; "put back what was there before this app's
first change" always is.

**Confirmed writes.** A control with a write path starts as `unverified` on a GPU model
and driver branch on which this app has never completed a write that read back correctly.
The first such write is announced as a test. After it the control is `available`, and
that fact is stored in the data folder. A control whose write fails or does not read
back falls to `read_only` with the reason.

**Apply.** One function in the engine applies a set of values, for the window, the CLI
and start-up alike:

1. *Validate* against ranges read now, the reduce-only rule, the control's state and the
   GPU's identity. Nothing is written if any value fails.
2. *Read* the present value of every control that will be touched (rule 4: buffers are
   read again immediately before each write and only the fields this app owns change).
3. *Journal first.* Before any write, a journal entry is stored and flushed in the data
   folder: what is about to be applied, what was there before, and the boot session.
4. *Write and read back,* control by control in a fixed order (temperature limit, curve,
   memory clock). A value that does not read back as written, or a call that fails,
   stops the apply; the controls already written are put back, and the result says which
   control failed and how.
5. *On trial.* The journal entry is marked applied. While something is applied, the
   service reads the applied controls back every few seconds. If the values are gone
   (the driver was reset, or another program changed them) the apply is marked dropped
   and is not repeated by itself.

**Revert** writes back what the journal recorded as "before", with the same read-back,
and clears the journal. It needs no profile and is always available while something is
applied. When the service is asked to stop, it first puts back what it applied, so the
GPU is never left tuned with nobody watching; an upgrade of the service therefore ends
with nothing applied. At a Windows shutdown it writes nothing: the values go with the
driver.

**After a crash.** The settings these controls change live in the driver and are lost
when Windows or the driver restarts, so the hardware reverts by itself. What the journal
prevents is the same values being applied again. At start the service reads the controls
a journal entry names, and decides from what the hardware holds, not from clocks:

- The applied values are gone (Windows or the driver restarted): the entry is closed as
  lost. If it was still on trial, its profile is marked `failed`.
- The applied values are still there (only the service was restarted, so nobody was
  watching them): they are put back and the profile is marked `suspect`.
- Something else is there: nothing is written, the entry is closed and the incident is
  recorded.

Without a data folder it can use, the service cannot write the journal first, so it
refuses to apply anything (`not_available`). Tuning therefore needs the installed service
or a foreground run with administrator rights.

**Profiles.** A named set of values for one GPU model (matched by PCI ids, so a profile
is never applied to a different card). A control a profile does not mention is left as
it is. Profiles live in `profiles.json` in the data folder and are changed only through
the service. A profile's state: `untested`, `on_trial` (applied, not yet kept), `kept`
(the user confirmed it after using it), `failed` (the machine or driver went down while
it was on trial), `suspect` (see above, and the boot guard).

- A name is 1 to 64 characters and unique among the profiles of one GPU model; there are
  at most 64 profiles.
- Changing a profile's values makes it `untested` again. Renaming it does not.
- `apply` takes either values or a profile id. Applying a profile that is not `kept`
  puts it `on_trial`; `keep` marks the profile that is applied to a GPU as `kept`.
- Values dropped while a profile is on trial make it `failed`. Dropped when it is kept,
  it stays kept and the incident is recorded.
- The tuning state names its source: `manual`, `profile` or `start_up`, and the profile's
  id. When the journal cannot be read, the state is `unknown`, not "nothing applied".

**Start-up and the boot guard.** A profile marked "apply at start" is applied when the
service starts, once per boot session at most, and only if all of this holds:

- every value in it is one that cannot make the GPU unstable (a lower temperature limit;
  later a lower power limit and fan settings). Profiles that change clocks or voltage
  apply at start only once validation exists (milestone 3) and they have passed it;
- its state is `kept`;
- the boot guard is clear. Before a start-up apply the service records that one is in
  progress; two minutes after it, with the values still in place, it records that the
  apply survived. A record still "in progress" at the next start means the last start-up
  apply may have brought the machine down: nothing is applied, the profile becomes
  `suspect`, and the user has to apply and keep it again by hand.

At most one profile per GPU model is marked "apply at start", and the mark is refused on
a profile whose values are not all of the safe kind. A stop request or a Windows shutdown
that arrives inside the two minutes settles the record as "stopped", so an ordinary
shutdown soon after start is not mistaken for a crash. The boot session is identified by
the creation time of the Windows System process, not by the clock; when that cannot be
read, nothing is applied at start. Start-up apply never waits on the window (rule 7).

Not yet known: what a Fast Startup power-on does. The service is then resumed, not
started, so no start-up apply runs; whether the driver keeps the values across it has to
be observed.

**IPC.** New methods; reading needs `read`, everything else `tune`: `get_controls`
(per GPU: range, current, applied, state, reason), `apply` (values or a profile id),
`revert`, `keep`, `get_tuning_state` (what is applied, journal, incidents),
`list_profiles`, `put_profile`, `delete_profile`. New events: `tuning` on every change of
state, and `profiles` (the whole list) whenever a profile is added, changed or removed. New error codes: `out_of_range`, `not_available` (the control cannot be written
here), `readback_mismatch`, `gpu_mismatch`.

**Slices.**

1. Access level, the control model, apply with journal and revert, the GPU temperature
   limit (the first write), CLI and a slider in the window.
2. Profiles, on trial and kept, dropped-value detection, start-up apply and the boot
   guard.
3. The V/F curve (write path and the editor in the window) and the memory clock offset.
4. Power limit and fan control, when there is hardware to test them on.

Slice 1 is built (2026-11-12), and its first real writes were made on the development
laptop the same day, through the upgraded installed service: the GPU temperature limit
was lowered to 86 °C from the CLI and to 85 °C from the window, read back through the
control and through telemetry, held across the 5 s checks, and put back to 87 °C each
time. Values outside 75 to 87 °C were refused with nothing written. The first write moved
the control from `unverified` to `available`. Not yet seen for real: a dropped value, the
put-back at a stop, and recovery at start.

Slice 2 is built (2026-11-14): profiles with their states, apply by profile, keep, the
`profiles` event, recovery that can be repeated on a better engine, and start-up apply with
the boot guard and its settling, in the engine, the service, the command line (`gputuner
profile`) and the window. It has run against fakes only: the installed service is slice 1
until the owner upgrades it. Not yet seen for real: any profile call, a start-up apply, the
boot guard, and whether the service, as LocalSystem, can read the start time of the Windows
System process (without it nothing is applied at start).

As built, where the text above does not say:

- `list_profiles` answers `not_available` (or `service_not_elevated`) when the stored
  profiles cannot be read. It does not answer an empty list.
- A start-up apply is made once per run of the service, on the first engine. It is not
  repeated on a better engine later in that run, so a first discovery that ran before the
  driver was ready means no start-up apply in that run. To be judged after a real start of
  Windows.
- The two minutes are counted while the machine is awake.
- A run of the service that is abandoned with a thread stuck in a vendor call does not
  settle the record. The boot guard then trips at the next start of Windows.
- Changing the values of a profile that is applied ends its hold on what is applied: the
  source of the state becomes `manual`.
- A profile that is still on trial when Windows shuts down in an orderly way is `failed` at
  the next start: its values are gone, and the engine cannot tell a shutdown from a crash.
  Whether the service should tell it is open.

Left open, to be settled before slice 3 lets clocks or voltage be applied:

- A control whose write failed stays `read_only` until the service restarts.
- A journal file this build cannot read blocks applying until an administrator removes it.
  `get_tuning_state` now says that what is applied is unknown, and why.
- A record left "in progress" by a service that ended inside the two minutes is not cleared
  when the profile is applied and kept again in the same run of Windows, so the boot guard
  may trip once more at the next start. Read from the code, not tested.

**Live tests on the development laptop** (owner's rule, 2026-11-12): tests that cannot
make the GPU unstable (lowering the temperature limit and putting it back, writes that
change nothing, read-backs) may be run without asking. The first test of anything that
changes clocks or voltage is asked for first.

**Laptop fans.** On this laptop the fans belong to the embedded controller, and the
manufacturer's control center reaches it through its own kernel driver attached to a
manufacturer-specific ACPI device. That driver's interface and the meaning of the
controller's values are not documented. Driving the fans from this app therefore needs a
privileged component and a source for that map that the provenance rules allow; it is a
milestone 4 question, listed with the other open ones.

## Build order

Each milestone leaves something that can be run and judged.

1. **Read-only foundation.** Built and running on the laptop (2026-11-11). Follow-ups
   that still write nothing to hardware: battery and adapter telemetry (built), service
   install and the service's life as a LocalSystem service (built; see the list of things
   to check on its first run below), AMD and Intel vendor backends, the move to the
   .NET 10 and MSVC toolchains, and:
   - *Idle GPU.* The sampler must not keep a powered-down discrete GPU awake when no
     client is subscribed. To be built as its own step and measured with the laptop
     switched to hybrid graphics mode.
   - *Discovery on events.* Repeat discovery on device-change and resume notifications,
     not only on a timer while degraded.
   - *Pipe fairness.* A limit per account and slots kept for administrators.
   - *Baseline key.* One source for the driver version in the key on every backend.
   - *Stable ids* for GPUs on the generic backend.
   - *Client verification of the service program* beyond the pipe's owner, a pinned hash
     of the service program, code signing, and loading the programs' own imports from the
     system directory only (needs the MSVC toolchain).
   - *An independent security review* of the trust check and of the service's start,
     stop and pipe code as built. The design was reviewed before it was written; the
     code has only been read by its authors. Owed before any public release.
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
- How laptop fans can be driven (milestone 4). On the development laptop they belong to
  the embedded controller behind the manufacturer's own driver, and neither that driver's
  interface nor the controller's values are documented. It needs the privileged
  component above and a source for that map which the provenance rules allow:
  manufacturer documentation, or a description of the interface written by the owner.
- How the laptop power-budget module and the power-ceiling override get built. The
  assistant's safety filter refused to process the old-app spec pages that describe
  them (pages 9 to 16), so their design from requirements is not yet started.

First run as LocalSystem (2026-11-11, installed from an administrator terminal on the
laptop while a user was logged in). Checked afterwards from an unelevated terminal:

- Install ran all eight steps on its first real run. The registration, the failure
  actions and both folders' owners and DACLs are as this document says.
- As LocalSystem in session 0 the service found the RTX 4090 on the NVIDIA backend and
  reads everything the foreground run reads: NVML, the NVAPI queries (hotspot
  temperature, voltage, V/F curve) and the Windows-side adapter queries all answer.
- The pipe's owner is SYSTEM, and both clients' owner check accepts it. Reads at the
  identification level work, and `set_adapter_rating` works from an unelevated member of
  Administrators, from the CLI and from the window's Save and Clear buttons.

Still unknown, because they need a restart of Windows; to be checked and written down
here:

- whether the GPU driver, NVML and NVAPI answer when automatic services start, before
  anyone has logged in, and what discovery reports when they do not;
- whether a stop with an error is restarted before Windows itself has been restarted
  once after install;
- what a Fast Startup power-on does (the service is resumed, not started).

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
- Service install: the install, uninstall, start and stop steps are tested against a fake
  service control manager and temporary folders. Tests only ever query the real service
  control manager; they never create, change, start, stop or delete a service, and never
  write under `\ProgramData` or the Program Files folder. The run as LocalSystem is done
  by the owner from an administrator terminal and then checked through `status`.
