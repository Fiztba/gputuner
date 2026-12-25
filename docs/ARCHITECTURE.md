# GPUTuner architecture

This is the build contract. Code and this file must agree; change both together.

## Product

A Windows GPU tuning app, laptop-first, for public release. NVIDIA is first-class.
AMD and Intel GPUs get every feature that is viable on them; the rest is shown as
unavailable, never hidden failures. Open source under the GNU GPL, version 3 or later;
the packaged installer is sold.

**Open source, and the installer sold (owner, 2026-12-06).** Until this date this
paragraph said "Closed source for now". The owner: "I intentionally made the repo open,
and do intend for it to be open source. But I also intend to sell packaged installers
once it is ready, for people who don't want to compile the project themselves, or just
want to support development. Something akin to how Aseprite and other 'paid' open
source projects work." And: "Don't send the installer to github as a release."

- The source is public at `github.com/Fiztba/gputuner`. Whoever wants the app for
  nothing builds it.
- **Nothing built is published there**: no release, no file attached to a release, no
  built program, payload or setup committed, no build service that keeps what it
  builds where others can fetch it. The setup and its payload are made under `local/`,
  which git ignores. Read 2026-12-06: the repository has no release, no tag and no
  build service.
- A test build goes from the owner to a tester directly.

**The licence is the GNU GPL, version 3 or later (owner, 2026-12-24)**, chosen over a "source
available" licence that would have kept others from giving away installers of their own.

- `LICENSE` is the Free Software Foundation's text, unchanged. `README.md` has the copyright and
  no-warranty notice, the root `Cargo.toml` the licence's name for every crate.
- Version 3 and not 2: dependencies may be under Apache-2.0, which fits version 3 alone. (Read
  2026-12-24: every crate in the build offers MIT, so none of them forces it.)
- Others may build, change, give away and sell the app, with the source and under the same
  licence. Selling the packaged installer stays open to the owner and to them.
- Code that others contribute comes under the same licence. The installer can be sold with it;
  a change to a licence other than the GPL would then need each contributor's agreement.
- The GPU vendors' libraries come with their drivers, are loaded at run time and are not passed on.
- What is passed on under other licences is said in the installed files: see "The licence and the
  notices in the installer".
- What this project takes in does not change: the licences allowed for dependencies and the rule
  that nothing is copied from other tuning tools stand, whatever the licence of those.

*Open, the owner's to decide.*

- *Signing* weighs more for a file people pay for: unsigned, Windows names no
  publisher and warns about the download.
- *Where it is sold*, and how a buyer gets updates.

It is for a large audience and many machines (owner, 2026-11-26): a rule or a figure that rests
on the readings of a single machine is given a form that carries to others, and this document
holds nothing about the machines it is tried on. It supports Windows 10 and Windows 11; the
adapter budget needs the CPU's energy meter, which Windows 11 provides and Windows 10 usually
does not.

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
| `GPUTuner.exe` (installed as `gputuner-window.exe`) | C# / WPF / .NET 10 (since 2026-12-06; the runtime is inside the window, "The setup program") | The window. A pipe client only: no hardware access, runs unelevated. What needs the `override` level is disabled there with the reason and a "Restart as administrator" button, which starts a second, elevated window after Windows has asked the user. |
| `gputuner-load.exe` (since 2026-12-21) | Rust | The load a test of a tune runs on the GPU, with answers that are known ("Milestone 3: validation"). The command line starts it from its own folder and stops it; it runs in the user's session with the user's rights, changes no setting and does not know the service. Every build holds it. |
| `gputuner-overlay.exe` (since 2026-12-22) | Rust | The program in the background: the frame rate and the GPU's readings over a game, in a window of its own ("Milestone 5: the overlay"), and since 2026-12-24 the icon in the notification area with the profiles' shortcuts ("The tray icon and profile shortcuts"). Runs in the user's session with the user's rights; a pipe client that reads, and applies a kept profile or puts it back. The window starts it, and Windows does at sign-in while either part is switched on. Every build holds it. |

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
                           configure, start, stop, delete. Used by the CLI and the remove
                           program; the service program carries it for the uninstall alone.
  gt-gpu-generic/          Any-vendor GPU backend built on Windows itself (DXGI, D3DKMT, PDH).
  gt-gpu-nvidia/           NVIDIA backend (NVML and NVAPI, loaded at runtime).
  gt-gpu-intel/            Intel backend (readings, through Intel's control library; on top of the generic one).
  gt-gpu-amd/              AMD backend (readings, through AMD's ADLX library; on top of the generic one; not tried on hardware).
  gt-engine/               Ties backends together: discovery, sampling, baseline, reports.
  gt-service/              gputuner-service.exe
  gt-cli/                  gputuner.exe, and the uninstall as a library, for the service program.
  gt-load/                 gputuner-load.exe: the shaders, their known answers and the run.
  gt-overlay/              gputuner-overlay.exe: the layouts, their drawing, the window over a game.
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
| Machine state: the baselines, the machine settings, the service log, the profiles, the record of the start-up apply and the note of what was applied at a stop, the tuning journal, the override's journals, proofs and firmware images, the CPU cap's journal, the budget's numbers, the record of confirmed writes, the records of tests and of the auto-tuner's search | Data folder: `\ProgramData\GPUTuner2\` on the Windows volume | SYSTEM and Administrators only. Everyone else reaches the data through the service. |
| Installed programs: the service, the command line and, since 2026-11-28, the window (`gputuner-window.exe`, one file) | Program folder: `GPUTuner2` in the Program Files folder | SYSTEM and Administrators write; Users may list the folder and read and run `gputuner.exe` and `gputuner-window.exe`; of `gputuner-service.exe` they may read the attributes and security and nothing more (since 2026-11-27, see "What ordinary users may do in the program folder") |
| The programs of a build before it is installed | Staging folder: `GPUTuner2-staged` beside the program folder, made by `service stage` | SYSTEM and Administrators only; Users can see that it is there and judge it, and nothing more |
| The window's per-user settings (warning acknowledged, layout), and the overlay's (`overlay.json`, `overlay-state.json`) | `%LocalAppData%\GPUTuner2\` | That user |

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
  nothing inside it. Program folder: SYSTEM and Administrators full control; Users read
  and run on the folder itself, inherited by nothing in it (below).
- Every file is created new, with its owner and a protected DACL set in the creating
  call, never by opening a name that is already there. A change is written to a new
  temporary file, flushed, and moved over the old file.
- What fails the check is not read, not written, not created and not repaired in place.
  The service then runs with empty settings and a baseline held in memory, writes no log
  file, and reports why; `set_adapter_rating` fails instead of storing the rating
  somewhere else.

**What ordinary users may do in the program folder** (built 2026-11-27, the security
review's last open point on install). Until then Users had read and run on the folder,
inherited by everything in it, and the same on every file install created there. A user
who opens a file for reading without sharing and keeps the handle keeps everyone else
from running, renaming or replacing it, so an ordinary user could keep a stopped service
from starting, and turn an administrator's upgrade into a stopped service: install
stopped the old one, could not replace the program, and could not start the old one
again either.

| What | Users get | Why |
|---|---|---|
| the program folder itself | read and run (list, enter, read its attributes and security), on the folder only, **inherited by nothing** | `cd`, Explorer and a `PATH` entry keep working |
| `gputuner.exe` and its `.new` | read and run | ordinary users run `gputuner status` |
| `gputuner-service.exe` and its `.new` | **attributes and security only** (`FILE_READ_ATTRIBUTES`, `READ_CONTROL`, `SYNCHRONIZE`): enough for `status` to judge the file, not enough to open or run it | only Windows' service manager and administrators run it |
| the lock file, anything else | nothing | |

- *The fact this rests on:* Windows checks sharing only between opens that ask to read,
  run, write or delete. A handle that holds attribute and security rights alone blocks
  nothing, with or without sharing. Microsoft's pages state sharing more broadly and do
  not say this, so **it rests on tests on real files and folders** (`gt-platform`,
  `secure_dir/tests_sharing.rs`): with such a handle held, a file is still opened,
  renamed and deleted and a folder listed and removed; with read access added, each of
  those fails with a sharing violation. Seen on Windows 11; the tests run wherever the
  code is built.
- *An existing install is narrowed in place,* because every machine that has the app
  has the old lists and install may run from the program folder, where nothing is
  copied. Install opens the entry itself with rights that join no sharing, makes the
  trust judgement on that handle, and only then, on the same handle, replaces a list
  that grants an account outside the trust more than the table above. **It never
  widens** (a list that grants less is left as it is), never touches the owner, and
  never changes what fails the trust check. It does this for the folder in step 2 and
  for both installed programs before the registration is written, and says each list
  it narrowed in one line. The folder's list is set on the folder alone
  (`SetKernelObjectSecurity`; the calls Microsoft recommends for files rewrite the
  lists of everything inside): a test shows the children's lists unchanged byte for
  byte, the new list protected and the owner as it was. This is the one place where
  the app changes an access list of something it did not create in the same call.
- *What stays possible, on purpose.* The command line program must stay readable and
  runnable by everyone and the folder listable, so a user can still hold either open
  without sharing. That now costs an upgrade or an uninstall its turn and nothing
  else: **install looks before it stops the service** (step 2) whether both installed
  programs can be replaced and whether the folder can be listed, and stops there, with
  the service running and nothing changed, naming what is held and saying that it is
  free again when the program holding it closes it or its user signs out. The look can
  be passed and the file taken a moment later, so step 5 moves the command line
  program into place first: when that one is held, nothing has been replaced yet.
  Uninstall, a lock file left behind, and a start that Windows refuses with a sharing
  violation say the same in the same words.
- *Tried on 2026-11-27, in a temp folder:* a program starts by its full path from a
  folder its caller may not list, from `cmd` and from PowerShell, but `cd` into a
  folder without the right to enter it is refused. Taking the folder's list right
  away would have closed nothing (the command line program can be held all the same)
  and cost that, so it stays.
- *Left open:* a lock file left behind by an older build keeps its old list until it is
  removed; a list that is not protected but grants no more than the rule is left as it is;
  on a machine where ordinary users were deliberately denied the right to pass through
  folders they cannot enter, nothing changes, since the folder still grants it.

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
| `stage` | administrator | Copies the programs (the command line, the service, since 2026-12-06 the remove program, and, where the build has one, the window with its libraries) from the folder it runs from, or the one `--from` names, into the staging folder, prints each one's size and SHA-256 and the command that installs from there. Changes nothing else. |
| `uninstall` | administrator | Stops the service, deletes this app's power-ceiling override values from the driver's key, removes the registration (the one for Safe Mode too) and the installed programs. Keeps the data folder. Safe to repeat. Since 2026-12-06 it also puts back a CPU cap left in the power plan, removes the Start menu shortcut and the entry under "Installed apps", and with `--at-restart` leaves what is in use to Windows' next restart ("The setup's second slice"). |
| `start`, `stop` | administrator | Starts or stops the installed service. |

Without the rights an action needs it refuses before changing anything, prints the
command to run from an administrator terminal, and exits with code 3. The CLI never
raises its own rights.

| What | Value |
|---|---|
| Installed programs | `gputuner-service.exe`, `gputuner.exe`, since 2026-12-06 `gputuner-remove.exe`, since 2026-12-21 `gputuner-load.exe`, since 2026-12-22 `gputuner-overlay.exe`, and, since 2026-11-28, `gputuner-window.exe` (since 2026-12-06 with its five libraries) in the program folder |
| Registration | Service `GPUTuner2Service`, display name "GPUTuner Service" |
| Service log | `service.log` in the data folder |

**Why install copies.** Windows starts the registered program as LocalSystem, so whoever
can replace that file becomes LocalSystem. The service is never registered from where it
was built or unpacked. Install copies the programs into the program folder and registers
that copy, with the path in quotes and no arguments.

**The folder install is run from** is the root of trust, and nothing in this stage can
fully protect it; code signing comes later. **Install takes its programs only from a
folder that the machine's owners control** (owner, 2026-11-27, after the security
review): unless it is the program folder itself, that folder and both programs in it
must be real (not a junction or symbolic link), owned by SYSTEM or Administrators, and
writable by nobody else, **the caller's own account included**. Until then the caller's
own account was accepted, and the refusal advised a folder in the user's profile: a
program already running as that user without elevation could replace the service
program there, and the next install would register it as LocalSystem. A program there
may have a second name (a hard link): that does not let another account change it. The
single-name rule of the file check applies in the data and program folders.

**`service stage`** is how a build gets into such a folder. From the folder a build was
unpacked to, in an administrator terminal, it copies `gputuner.exe`,
`gputuner-service.exe` and, where the build has one, `gputuner-window.exe` into the staging folder (the program folder's name with `-staged`
added), which it creates with Administrators as owner and a protected access list:
SYSTEM and Administrators in full, Users only the right to see the folder and read its
security, and nothing inherited by the files. Each program must be a real file, is read
once and whole (256 MiB at most), written as read, read back and compared by its
SHA-256. A staging folder that is there already must hold nothing but earlier copies of
the programs, or it is named and left alone; one that fails the trust check is, since
2026-11-28, set aside under a name with `.untrusted`, the time and a random part, and a
fresh one is made ("The third review" says why).
Stage then prints each file's size and SHA-256, says that **these are the files install
will register to run as SYSTEM and that staging checks nothing about where they came
from**, so that this is the moment to compare the two values with the ones published
for the release or with a build that is trusted, and prints the command that installs
from the staging folder. **It does not run install:** a step that copied and installed
in one go would install whatever lay in the writable folder at that moment, which is
the fault it is there to close. What it does close is a file being replaced between
the moment an administrator looked at it and the moment it is installed; what it cannot
close is a build that was wrong before it was staged, which only a signature or a
pinned hash can. Uninstall removes the staging folder when it passes the trust check
and holds nothing but the programs of a build (two until 2026-12-06, when the remove
program and the window's libraries joined them); `status` has a line for it.

**A program cannot vouch for the folder it was itself started from** (found on
2026-11-27, the day after `stage` was built, by reading both programs' import tables,
which no reviewer had covered). `gputuner.exe` and `gputuner-service.exe` name libraries
that Windows does not keep on its list of known DLLs (`dxgi.dll`, `pdh.dll`,
`powrprof.dll`, `bcrypt.dll`, `bcryptprimitives.dll`, and `cfgmgr32.dll` in the
service), and Windows looks for those beside the program first, before `main` has run
and so before the service's own restriction of its search. In the program folder and in
the staging folder that is harmless: only administrators can put a file there. But
`service stage` as first built was to be run, with administrator rights, **from the
build's own folder**, which the user's account can write: a library planted there under
one of those names, or a replaced `gputuner.exe`, would have run elevated before stage
checked anything, and could have printed any hashes it liked. So:

- **`service stage --from <folder>`:** the GPUTuner that is *installed* stages a new
  build. It runs from the program folder, reads the two files in the folder given as
  data, and runs nothing from there. This is the way of every upgrade, and the refusal
  of an untrusted source names it first, with the full command, wherever a program
  folder that passes the trust check holds a `gputuner.exe` (with the older way after
  it, for an installed build that does not know `stage` yet).
- **A first install has no trusted program on the machine,** and nothing this app can
  do changes that: the refusal says to compare both files' SHA-256 with the published
  values *first*, with Windows' own `Get-FileHash`, and then to run this program's
  `service stage`. Run that way from a folder that fails the trust check, stage ends
  with a note that says it cannot vouch for the folder it was started from, and gives
  the command for next time.
- What would close it for good is listed under "Build order" already: the programs'
  own imports taken from the system directory only (a linker setting of the MSVC
  toolchain), a pinned hash, and code signing.

*Built 2026-11-27, against the tests' made-up machine in temporary folders; it has not
run elevated on a real one.* Install from the staging folder holds stage's own lock from
its checks to its end, so that a stage at the same moment cannot replace one of the two
programs between install's reading of them; a lock that is held stops install before it
has changed anything. Left open: install leaves the staging folder in place afterwards;
a symbolic link to a file as a source is tested only where the machine lets an ordinary
user make one. One test of the service that waits on real time
(`the_watch_settles_a_start_up_apply_once_its_two_minutes_are_up`) failed once in one
full run of all tests on 2026-11-27 and passed in the sixteen runs after it; its message
was not kept, and it is not explained.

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
   hold nothing but the programs of a build and install's own leftovers; anything else stops the
   install with the list. Install then holds a lock file in the folder (opened with no
   sharing, deleted on close) until it ends, so that two installs cannot interleave.
   `uninstall`, `start` and `stop` take the same lock. Since 2026-11-27, still in this
   step and so before the service is touched: when programs are to be copied, install
   looks whether each installed program can be replaced (it opens it for deletion and
   closes it; a sharing violation is tried again three times) and stops here when one
   is held; then it narrows the folder's own access list when an older build wrote a
   wider one ("What ordinary users may do in the program folder").
3. *Data folder.* Created protected when missing. An entry of any kind that fails the
   trust check, or cannot be inspected, is renamed (the entry itself: never through a
   link, never replacing anything) to `GPUTuner2.untrusted-<unix seconds>-<random>`. A
   new protected folder is made and checked again. After three failed attempts install
   stops, names the entry's owner, and says that a process of that account may be holding
   it. From a folder that was set aside, **every file the service keeps its state in**
   is carried over (since 2026-11-28; until then only `baselines.json` and
   `settings.json`), when that folder was owned by SYSTEM or Administrators and the file
   itself passes the file check within the size the engine reads it with. Install says
   what it set aside, what it carried over and what it left. **With a service
   registered, the files are carried over only after step 4 has stopped it** (since
   2026-12-02; the folder is still set aside and made anew here, before the service
   is touched): a running service writes the same files, and what it wrote into the
   new folder since, from what it held in memory, is newer than the copy set aside
   and is not replaced. See "The fourth round".
4. *Stop the old service.* An existing registration is first set to disabled, because a
   restart that Windows has already queued cannot be cancelled any other way, and its
   failure actions are cleared. If it is running, its process is opened before the stop
   is sent, and install waits for "stopped" and then for that process to exit. After
   that the pipe name must be free. If another process serves it, install stops and names
   that process and the pipe's owner.
5. *Programs.* Each is read once into memory and written to a new file `<name>.new` in the
   program folder, created new with its owner and a protected DACL and with no sharing,
   then flushed and read back. Only when all are written is each moved over the old
   file, **the service program last** (since 2026-11-27 the command line program went
   first: it is the one an ordinary user can hold open, and when it is, nothing has
   been replaced yet. Since 2026-12-06 the order is the window's libraries, the
   window, the remove program, the command line program, the service program: all
   but the last can be held open by an ordinary user). A file
   that is in use is first renamed aside to `<name>.old.<unix ms>`. Leftover
   `.new` and `.old.*` files are removed at the start of every install and uninstall that
   can remove them. When install runs from the program folder nothing is copied. In every
   case the installed service program must pass the file check before it is registered,
   and the access lists of both installed programs are narrowed when an older build
   wrote wider ones.
6. *Registration.* Created, or rewritten with every field written and none kept: own
   process; automatic start, not delayed; error control normal; LocalSystem; the quoted
   path of the installed service program; no load-order group; no dependencies; no
   triggers; display name and description; failure command and reboot message deleted.
   The service's own security descriptor stays at the Windows default.
7. *Start and verify.* The service is started (with `--replaces=<process id>` when step 4 stopped a
   running one: "What was applied before an update is applied again") and install waits for "running",
   which the service reports only once it owns the pipe. Install takes the process id from the
   service control manager, opens the pipe at the identification level and, before
   writing anything, checks on that handle that the pipe's owner is SYSTEM or
   Administrators and that its server process is that process id. Only then does it call
   `hello`, wait for hardware discovery to finish, and print the versions and the GPUs
   found.
8. *Failure actions,* set last so that a failed first start is not retried behind the
   report: restart after 5 s, then after 30 s, then every 5 minutes. The count resets
   after a day without a failure. They also apply when the service stops itself with an
   error; Windows documents that this part takes effect at its next restart.

Not in these steps, and built (corrected 2026-12-02): after the registration, install
also registers the service for Safe Mode and undoes that when a later step fails;
uninstall removes that registration, and deletes this app's override values by the
offline removal's code before the programs go ("If the machine does not come back"
under "The power-ceiling override").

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
program folder that passes the trust check, the programs and install's leftovers,
and then the folder if it is empty. `gputuner.exe` cannot delete itself when it runs
from the program folder; it lists what is left and the command that finishes the job
(or, with `--at-restart`, leaves it to Windows' next restart: "The setup's second
slice").
The data folder is never removed: the baseline in it is the record of the machine before
anything was changed.

**Status** also compares the registration with what install writes and lists every
difference (path, account, type, start mode, failure actions). It always shows the start
type, names the exit codes, and says which process serves the pipe and who owns it.

**Not in this stage:** a packaged installer (it will run the same steps), adding
anything to PATH, trimming LocalSystem's privileges, code signing, and a
pinned hash of the service program.

**A setup program is required (owner, 2026-12-06).** Asked what another person needs in
order to try the app, the lead listed the three programs, the .NET 8 Desktop Runtime and
two commands in an administrator PowerShell. The owner: "When people are eventually
downloading this, it needs to be made much simpler than telling people to run commands
in powershell. It needs to be a simple .exe they can click on to install the app." So
the packaged installer is no longer only "not in this stage": a release to other people
needs it. Nothing of it is designed or built yet. What is known:

- *Measured (2026-12-06, this build):* the three programs are 13.6 MB, 4.7 MB compressed.
  The window published with .NET 8 inside it is 256 files, 169 MB, 69 MB compressed, so
  a setup that carries the runtime is a download of about 74 MB against about 5 MB.
- *The window's one-file rule stands in the way of the easy form.* The window is one
  file from which nothing is extracted before it starts, because it can run elevated
  and the extraction folder is the user's to write. A window that carries .NET and is
  still one file extracts its native libraries there. Carried inside, the runtime
  therefore lies as files in the program folder, under that folder's access list.
- *.NET 8 is past its support* (Microsoft's support policy: it ended in November 2026).
  The move to .NET 10 is on the roadmap and wants to come before a setup that ships a
  runtime.
- *Unsigned,* a downloaded setup program is met by Windows SmartScreen's warning, and
  the way past it is not obvious to most people. Code signing is the owner's to decide
  and to pay for.
- *The runtime (owner, 2026-12-06):* "An installer should install any dependencies
  automatically." So the person who installs is never sent to fetch anything, and a
  setup that only says the runtime is needed is ruled out. Two forms meet it and the
  choice between them is open: the runtime carried inside the app, or Microsoft's own
  runtime installer carried by the setup and run when the machine lacks the runtime
  (the window then stays one file, and Microsoft keeps the runtime patched, at the
  price of a second installer whose failures are not ours).
- *.NET 10 comes with the setup (owner, 2026-12-06):* asked whether the move should
  come with it, "Yes."
- *Built now (owner, 2026-12-06):* "Lets do that now." The design follows, under
  "The setup program".

**The setup program (design, 2026-12-06).** One file, `GPUTuner-Setup.exe`, that a
person starts by clicking it. Three decisions are the lead's and the owner's to reverse:

- *The runtime is carried inside the app,* not installed beside it by Microsoft's
  installer. Both meet the owner's "install any dependencies automatically"; this one
  leaves nothing on the machine that uninstall does not take away, needs no second
  installer whose failures are not ours, and runs the window on the runtime it was
  tested with. Its price: the runtime is updated only when GPUTuner is.
- *The setup adds nothing of its own to the machine.* It unpacks the build into a
  folder only administrators can change and runs `gputuner service install` from
  there: the same steps, by the same code. What an installed GPUTuner should have
  (a Start menu entry) is a step of install, so that the command line gives it too
  and uninstall takes it away.
- *Two slices.* The first: the window carries .NET, the setup installs and updates,
  install writes a Start menu entry. The second: removal by a click (an entry under
  Windows' "Installed apps"), an "Open GPUTuner" button at the end, an icon and a
  version on the file. Until the second, removal is `gputuner service uninstall`.

*The window carries .NET.* It is published with the runtime inside, still as one file
from which nothing is extracted. .NET then leaves a few native libraries beside it,
**the window's libraries**: `D3DCompiler_47_cor3.dll`,
`PenImc_cor3.dll`, `PresentationNative_cor3.dll`, `vcruntime140_cor3.dll` and
`wpfgfx_cor3.dll`, the same five with .NET 8 and with .NET 10. The list is a
constant beside the programs' names (`WINDOW_LIBRARY_NAMES`).

*The move to .NET 10 (done 2026-12-06, SDK 10.0.404).* The four projects target
.NET 10. Two things in the tests had to follow: WPF now has a type of its own named
`ThemeMode`, so the tests name the window's by an alias, and one list of tooltips
needed its null case written out. Nothing in the window changed. All 1,106 window
tests pass, and of the 314 renderings 310 are the same file byte for byte as on
.NET 8; the other four show a time of day. Published with the runtime inside, the
window is 133 MB and the five libraries 8 MB (59 MB compressed with the three
programs' 5 MB beside them: a download of roughly 60 MB). The lead started that window
once for six seconds: it runs, and loads its libraries from beside itself.

For every action of "Service install" the libraries follow the window:

- A build holds the window with all five libraries, or the window alone (a development
  build, which needs the machine's own runtime), or no window. Libraries without a
  window, and some of the five without the others, are refused.
- `stage` and install treat a library as they treat the window: the same source check,
  one read, `<name>.new` created new with the window's access list (Users read and
  run), read back, then moved into place. The libraries are moved first, then the
  window, (since the second slice) the remove program, the command line, the service.
- When the build holds a window, an installed library that the build does not bring is
  taken away in the same step (renamed aside when in use), so that a window never runs
  beside another build's libraries. A build without a window leaves them all.
- The program folder and the staging folder may hold them and their `.new` and
  `.old.*` leftovers; uninstall removes them by name; `status` judges them as it
  judges the window.
- The 256 MiB cap on one program stays. Install reads a build whole before it writes,
  so it now holds about 153 MB, and about 286 MB while the window is read back. Left
  as it is.

*Step 9 of install, the Start menu (new).* When a window is installed, install writes
the shortcut "GPUTuner" into the Start menu's programs folder for all users, pointing to
the installed window by its full path, written anew by every install. *(As first
written this said "Windows' known folder for common programs; only administrators can
write there". Both halves were wrong: see "Where the shortcut goes" under "The setup as
built".)* A shortcut that
cannot be written is said and does not fail the install. Uninstall removes that
shortcut when it is a plain file there; it follows no link.

*The setup's own steps.* It asks Windows for administrator rights through its manifest,
so Windows' own prompt comes before it starts; it raises rights in no other way.

1. *Before anything:* the search for libraries loaded from here on is narrowed to the
   system folder. Rights are checked as install checks them; without them it says so
   and ends. Every name in the payload must be one of the programs or the window's
   libraries, with the programs every build holds among them (two; three since the
   second slice, four since 2026-12-21).
2. *The question.* Cancel ends it with nothing changed.
3. *Unpack.* A new folder beside the program folder, `GPUTuner2-setup.` and sixteen
   random hex digits, created new with the staging folder's owner and access list;
   a folder of that name already there stops the setup. Each file is created new,
   written from the payload, flushed, read back and compared by SHA-256 with the
   payload's own value. No file is held whole in memory.
4. *Install.* Since 2026-12-21 the app's open windows are closed first ("The setup
   closes the app and opens it again"). `gputuner.exe service install` is started from
   that folder, with no console window, its output kept. The setup waits up to ten minutes; past that it
   says so and ends, and ends no process.
5. *Clear up.* The files it wrote are removed by name, then the folder. Folders an
   interrupted setup left (`GPUTuner2-setup.*` beside the program folder) are removed
   at step 3 when they pass the trust check and hold nothing but payload names;
   any other is named in the details and left.
6. *The result.* The setup's exit code is 0 when install's was, 1 when it failed and 2
   when the person cancelled.

*The payload* is part of the setup's own image, compiled in: for each file its name,
length, SHA-256 and its bytes, compressed in pieces of a few MiB by Windows' own
Compression API (LZMS), so that no crate is added and no file is whole in memory. It is
never read from the setup's
file by path, which another program could have swapped since Windows loaded it. A
developer's tool, `gputuner-pack`, makes it from a folder that holds a build and
refuses a name that is not a program or a window's library; the setup is then built
with that payload. A setup built without one says so and installs nothing.

*The words.* One dialog of Windows' own (a task dialog), by the rules of "The questions
as built": the title is the question, at most three short lines, the rest under "More
details", verbs on the buttons. Install is the default button here, not Cancel: the
person has just started the setup and answered Windows' prompt.

| When | Title | Lines | Buttons |
|---|---|---|---|
| Nothing installed | Install GPUTuner *version*? | "Adds the GPUTuner app and a service that starts with Windows." "It comes without warranty. Changing power limits is at your own risk." "By continuing, you accept the license terms." (since 2026-12-24) | Install, Cancel |
| A service program is in the program folder | Update GPUTuner to *version*? | "GPUTuner is already installed. Your settings and profiles are kept." and the warranty and license lines | Update, Cancel |
| While it works | Installing GPUTuner | a moving bar | Close, greyed out: a task dialog cannot be without a button |
| Done | GPUTuner is installed | "Open it from the Start menu." | Close; since the second slice, with a window: the line is "It is also in the Start menu." and the buttons are Open GPUTuner (the default), Close |
| Failed | GPUTuner was not installed | "The details say what was changed and what was not." | Copy details, Close |

"More details" of the question: where the programs and the data go, that the service
runs as SYSTEM and also starts in Safe Mode, the command that removes it all (since
the second slice: that removal is under Windows' "Installed apps", and the command as
the second way), and since 2026-12-24 what the license terms are. Of the end: install's own output, word for word (since 2026-12-08
on a failure only; see "No log on a page that reports success").

*What it cannot close.* The setup is started, with administrator rights, from a folder the
person's own account can write (Downloads): the first install's position, as "A program
cannot vouch for the folder it was itself started from" describes it. What is done about
it: the libraries the setup names in its import table are held to a list that a test reads
from the built file; the payload is in the image. The list: `ntdll`, API sets, the names
Windows is configured to treat as known (the values of
`Session Manager\KnownDLLs`: `kernel32`, `advapi32`, `user32`, `gdi32`, `shell32`, `ole32`,
`combase`, `oleaut32` and the like), and `bcryptprimitives`, which Rust's own runtime names
and which a known library imports. Every other library is loaded at run time, after step 1,
from the system folder: the one that draws the dialog (`comctl32`, version 6 through the manifest) and the one that
decompresses (`cabinet`). SHA-256 is the setup's own few lines, written from the standard,
because Windows' (`bcrypt`) is not a known library. What stays open until the setup is
signed: a library planted beside it under a name Windows resolves before the setup's first
instruction, and a setup that was wrong before it was downloaded. Unsigned, it is also met
by SmartScreen's warning and by "Unknown publisher" in Windows' prompt.

*Tests.* Against fakes, as everything here: the dialogs, the started install and the
Start menu behind traits; folders under the temporary directory. No test shows a
dialog, runs elevated or runs the real install. A second program,
`gputuner-setup-preview`, without the manifest's request for rights, shows the dialogs
with sample text and closes each by itself after a moment: the lead runs it once to see
that the dialog's library loads, since no test can.

*Not in either slice:* a silent mode, code signing, checking a published hash, a
choice of folder, a desktop shortcut.

**The setup as built (first slice, 2026-12-06).** Built by two builders against fakes,
then read by two reviewers who had not built it, and corrected. 2,715 Rust tests (10
ignored) and 1,106 window tests pass.

The payload lies in it whole and once; the file passes the test of its import table and
its manifest. How it is made: publish the window; copy the program files into an empty
folder (the window as `gputuner-window.exe`); `gputuner-pack --from <folder> --out
<payload>`; build `gt-setup` with the feature `payload` and `GPUTUNER_SETUP_PAYLOAD` set;
run the image test on the result with `GT_SETUP_VERIFY_IMAGE` set. The pack tool prints
the last two commands.

*What the code is.* `crates/gt-setup`: a library (the payload's format, SHA-256, the
steps behind traits, the dialog's decisions as a small state machine, the words) and
three programs: `gputuner-setup`, `gputuner-setup-preview`, `gputuner-pack`. One crate
was added, for the build only: `embed-manifest` (MIT), because the GNU toolchain has
no resource compiler the build may rely on. The build script links each manifest into
its own program and keeps the toolchain's default manifest out; a test reads each
built program and fails unless it carries exactly one manifest, its own. This is for
the GNU toolchain only. *(That crate was removed the same day, with the second slice:
the build script writes the resources itself, and there is a fourth program,
`gputuner-remove`.)*

*Departures from the design, each read by the reviewer and left.*

- The names in the payload are judged in step 1; the full check (every piece
  decompressed, every hash compared, about two seconds) runs at the start of step 3,
  after the question and before anything is changed, so that nothing sits unexplained
  on the screen after Windows' prompt.
- Past the ten minutes the unpack folder stays, because install still runs from it. A
  later setup clears it.
- The working page has one button, Close, greyed out; every click on that page is
  refused.
- Pages the design's table has no row for, in the builder's words: no administrator
  rights ("GPUTuner Setup needs administrator rights"), a setup without a payload
  ("This setup has nothing to install"), a damaged payload ("This setup is damaged",
  "Nothing was changed. Download the setup again."), a second setup ("GPUTuner Setup
  is already running"; the lock is shared with the remove program since the second
  slice). Without a window in the payload the end says "The service and
  the command line are installed."
- The end's details are install's output, word for word, then the setup's own notes
  (since 2026-12-08 on a failure only).
- The test of the import table judges a release build: without optimisation Rust's
  own library names more libraries than the list allows.

*What the reviews found, and what was done.*

1. *Where the shortcut goes.* Step 9 asked Windows for its known folder. Windows keeps
   that folder as `%ProgramData%\...` and fills the variable in from the caller's
   environment, which a program without rights can set for a later elevated one: the rule
   the data folder already follows was not followed. Install would have written the
   shortcut, and uninstall deleted it, wherever such a program pointed. Now the folder is
   `\ProgramData\Microsoft\Windows\Start Menu\Programs` on the Windows volume, built
   without the environment (`dirs::common_start_menu_programs`). The three folders above
   the last pass the check of a parent. The last one has a rule of its own: a real folder,
   owned by SYSTEM, Administrators or TrustedInstaller, in which no other account may add
   an entry or change the folder's security (rights mask `0x500C0116`). Rights to delete
   are tolerated there and only there: An account that can delete and cannot add can take
   the shortcut away and put nothing in its place.
2. *The environment of the started install.* The setup passed its own, which comes
   from the person's account. It now passes nine variables built from Windows' folder
   and nothing else (`SystemRoot`, `windir`, `SystemDrive`, `PATH` as the system
   folder and Windows' folder, `ProgramData`, `ALLUSERSPROFILE`, `TEMP`, `TMP`,
   `ComSpec`). And `gputuner.exe` now narrows its own library search first thing, as
   the service does, which also covers an install from an administrator terminal.
   What that cannot cover is unchanged and recorded above: `dxgi` and `pdh` are named
   in its import table and looked for beside it before its first instruction, which is
   harmless where only administrators can write.
3. *Two setups at once.* The second one's clearing of leftovers would have deleted the
   first one's files while its install ran. A setup now holds a lock (a mutex in the
   global namespace) from before the question; a second one says so and ends. And a
   leftover folder is left whole when its `gputuner.exe` cannot be deleted, which a
   running install always prevents.
4. *The page on the screen.* Moving to a page is not finished when it is asked for.
   The dialog judged clicks by the page last asked for, so an install that failed
   within a fifth of a second could have let the result be closed unseen. It now
   judges by the page Windows has reported as shown and takes no new page while one
   is on its way. (The preview had shown the same cause: it ran through its pages in
   under a second.)
5. *Install's messages.* A failure while libraries are taken away now says that the
   installed window lacks its libraries and will not start until install is run again,
   and names what was renamed aside. Install run from the program folder says when
   what is installed there is not whole, goes on (the service must stay repairable)
   and writes no shortcut to a window that cannot start. Stage takes old libraries
   away before it moves anything. A failed earlier step names the shortcut among what
   was not reached.
6. Smaller: a payload that fails its hash check gets the "damaged" page; each
   library in status' JSON has `optional`; tests were added for the access list of the
   unpack folder and its files, links at the unpack name and in leftovers, the
   parser's limits, the read-back, and a round trip at the real piece size.

*Left open.*

- *An older shortcut of the same name.* If the old app ever put `GPUTuner.lnk` into the
  all-users Start menu, install overwrites it and uninstall removes it.
- *Whether install needs a tenth variable.* `service status` runs under the nine; the
  real install under them has not run.
- *A navigation Windows never reports* would leave the dialog on its page; nothing
  times that out.
- *The real mutex* and the fallback to message boxes have no test.
- "Service install" above still says "both programs" and "the two programs" in places
  where a build is now up to eight files, and numbers eight steps where there are
  nine.
- One test that reads the machine's live power plan
  (`a_setting_windows_does_not_define_reads_as_file_not_found`) failed once in a
  builder's run and passed in every run since; it is in code nobody changed.
- The lead's first pictures of the preview were copied from the screen and caught a
  strip of another window of the owner's; they were deleted at once, the owner was
  told, and pictures are now asked of the window itself.

**The setup's second slice (design, 2026-12-06).** The owner, asked whether to start
it: "Yes, start it". Asked what publisher name Windows should show: "Fiztba". Four
parts: removal by a click, "Open GPUTuner" at the end of the setup, a version on the
files, an icon. The decisions below are the lead's and the owner's to reverse.

*A third program in every build: `gputuner-remove.exe`* (`REMOVE_EXE_NAME`). Windows
starts a removal by running one command, and that command has to ask for rights and
show a dialog; the command line program does neither (it is a console program that
ordinary users run). So every build now holds three programs: the service, the command
line and the remove program (four since 2026-12-21, with the load of "Milestone 3"). Install, `stage`, uninstall and status treat the third
as they treat the command line program: the same source check, the same access list
(Users read and run it, since Windows starts it as the signed-in user before its
prompt), required in a build as the command line program is. It is moved into place
after the window and before the command line program. The setup's payload must hold
all three. A build is therefore up to nine files.

*Removal that finishes at the next restart: `gputuner service uninstall --at-restart`.*
Without the option uninstall does what it did. With it, a file of the program folder
that cannot be deleted because a program is running from it (this program itself, the
remove program that started it, an open window and its libraries) is renamed aside to
`<name>.old.<unix ms>` and registered with Windows for deletion at the next restart
(`MoveFileExW` with `MOVEFILE_DELAY_UNTIL_REBOOT` and no new name; Microsoft Learn,
"MoveFileExW function": the entries are carried out in the order given, and a folder
goes only if it is empty then). The folder is registered last. Each is said. Only a
name that was renamed aside is ever registered: such a name is never used again, so
an install made before the restart loses nothing at the restart, and its own clearing
of leftovers removes those files earlier. A file that cannot be renamed is left and
listed, as before.

*Uninstall puts back a CPU cap that was left behind (found 2026-12-06).* The owner,
of the removal by a click: "it should revert all values to factory as well, correct?"
The GPU's controls live in the driver and the service puts them back when it stops;
the override values uninstall deletes itself. The CPU cap is the one thing this app
writes that stays in Windows by itself (in the power plan), and uninstall never looked
at its journal: with the service not running when uninstall starts, or a stop that ran
past the engine's five seconds, the cap stayed in the plan with nothing installed to
clear it. Now, once the service has stopped and before its registration is deleted,
uninstall settles an open entry of `cpu-cap-journal.json` by the engine's own code, as
the service does at its start (one implementation, `cpu_cap::settle_left_behind`, also
in Safe Mode, where the service's start leaves the cap alone): the values are put back
where the plan still holds what this app wrote, and the entry is closed, also when
somebody else has replaced the values; an entry whose put-back fails is kept, for the
service to settle. It says what it put back. The limits the person had set stay in
the data folder with the other settings, so a service that is put back, or a later
install, applies them again. Behind the trait of the other ways out; the real one
writes the power plan.

When that does not finish, uninstall stops there and removes nothing, so that
GPUTuner is never shown as removed while a cap of its own may be left with nothing
installed to clear it; and it is never stopped for good (both reviewers, 2026-12-06:
as first built, a journal that could not be read stopped every later uninstall, since
the service cannot read it either; and without a service the programs were removed
and the removal shown as done):

- *A value Windows will not let it write.* The entry is kept. A registered service is
  put back, as when override values were not all removed. Without one (not registered,
  or marked for deletion) uninstall fails before any program is removed, so the
  command is still there to run again. The message gives the way out by hand: the
  commands that set the plan's processor frequency limit, after which the plan no
  longer holds what this app wrote and the next uninstall closes the entry and goes
  on.
- *A journal file that cannot be read* (not valid, or it fails the file check). It
  is set aside under a new name in the data folder, as the limits file is, and
  uninstall fails once, with a message that says so, that a cap may still be in the
  plan, and the same commands. The next uninstall finds no journal and goes on.
- *A data folder that fails its check* is the case the override values already have:
  an administrator puts the cause right.

The sentences never promise a service that is not there.

*Step 10 of install, the entry under "Installed apps" (new).* Install writes the key
`HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\GPUTuner2`
in the 64-bit view, every value written and none kept (the value names: Microsoft
Learn, "Windows Installer Properties for the Uninstall Registry Key"):

| Value | Type | What |
|---|---|---|
| `DisplayName` | string | GPUTuner |
| `DisplayVersion` | string | the version of the command line program that installs |
| `Publisher` | string | Fiztba |
| `UninstallString` | string | the full path of the installed remove program, in quotes |
| `InstallLocation` | string | the program folder |
| `DisplayIcon` | string | the full path of the installed window, or of the remove program when no window is installed |
| `EstimatedSize` | number | the installed files' sizes together, in KiB |
| `NoModify`, `NoRepair` | number | 1 |

`DisplayIcon`, `NoModify` and `NoRepair` are not on that page; what Windows makes of
them is seen at the owner's run. An entry that cannot be written is said and does not
fail the install, as with the shortcut. Uninstall deletes the key where it removes the
shortcut; a key that is not there is success. Status says whether the entry is there
and names every value that differs from what install writes. The registry is behind a
trait as the Start menu is; the real one is in `gt-platform` beside the Safe Mode
registration and takes the key's place as a parameter, so that the lead can run it
once against a key of the lead's own account.

*The remove program's own steps.* It asks for administrator rights through its
manifest, as the setup does, and holds the setup's rules for itself: the library
search narrowed first, the import table held to the same list (it can be copied to and
started from anywhere).

1. Rights, then the setup's lock: a setup and a removal never run together.
2. The program folder, located as the setup locates it, must pass the trust check and hold
   a `gputuner.exe` that passes the file check; without a usable one the service program
   takes its place ("A removal without gputuner.exe", below).
3. The page that the removal is being prepared, the read of whether the driver would
   reload, then the question.
4. `"<program folder>\gputuner.exe" service uninstall --at-restart` is started with no
   console window, under the nine variables, its output kept, for up to ten minutes.
5. The result. Exit code 0 when uninstall's was, 1 when it failed, 2 when the person
   cancelled.

| When | Title | Lines | Buttons |
|---|---|---|---|
| Before the question | Preparing to remove GPUTuner | a moving bar | Close, greyed out |
| The question | Remove GPUTuner? | "Removes the GPUTuner app and its service." "Your settings and profiles are kept." | Remove, Cancel |
| While it works | Removing GPUTuner | a moving bar | Close, greyed out |
| Done | GPUTuner is removed | "Restart Windows to finish." | Close |
| Failed | GPUTuner was not removed | "The details say what was changed and what was not." | Copy details, Close |
| Not installed | GPUTuner is not installed | "There is nothing to remove." | Close |
| Files missing, the service still registered | GPUTuner was not removed | "Some of its files are missing. Install GPUTuner again, then remove it." | Copy details, Close |

Remove is the default button, as Install is in the setup: the person has just asked
Windows for the removal and answered its prompt. "Restart Windows to finish" is always
true of a removal by a click: the remove program's own file is in use until it ends,
and the driver may hold override values until it loads again. "More details" of the
question: what is removed, that the data folder stays and where it is. Of the end:
uninstall's own output, word for word (since 2026-12-08 on a failure only).

*"Open GPUTuner" at the end of the setup.* When install succeeded and the build holds
a window, the last page has two buttons: Open GPUTuner (the default) and Close. The
window must not inherit the setup's rights, so the setup does not start it: it asks
the desktop's own shell, which runs as the signed-in person, to. The way, all from
Microsoft Learn's reference of the shell's interfaces: the shell windows object
(`CLSID_ShellWindows`, `IShellWindows::FindWindowSW` for the desktop), its browser
(`IServiceProvider::QueryService` for `SID_STopLevelBrowser`), the active view
(`IShellBrowser::QueryActiveShellView`), the view's background object
(`IShellView::GetItemObject`), its application object (`IShellFolderViewDual`), and on
that `IShellDispatch2::ShellExecute` with the full path of the installed window. When
any step fails (no desktop shell running, for one) the page says that GPUTuner is
installed and could not be opened from here, and to open it from the Start menu. The
setup never falls back to starting the window itself. An app that was open before is
opened the same way without the button (below).

*The setup closes the app and opens it again (owner, 2026-12-21: "running the setup with an
older version running, should auto close and reopen the app").* `open_windows.rs`, `steps.rs`.

- *When:* once the payload is checked and unpacked, right before install is started. A setup
  that fails before that closes nothing.
- *What:* the visible windows on this desktop whose program is the window program in the program
  folder, or one an earlier install set aside there and that still runs. Each gets what its own
  close button sends (`WM_CLOSE`, posted), again at every look, for up to ten seconds; its
  program is then waited for, for up to three. **No process is ended.** What was set in the
  window and not applied is lost, as with its close button.
- *A window that does not close* holds nothing up: install goes on, nothing is opened, and the
  window says by its bar that it is from before the update. The same goes for a window of another
  person signed in at the same time, and for an install from the command line.
- *After install* the app is opened once, however many windows there were, through the desktop's
  shell, so without administrator rights, also when the one that was closed had them.
- *When there is nothing to say, the setup ends without its last page:* the app coming back shows
  that it went well. When there is (a warning, no Start menu entry, `--details`), the page comes
  first, with Close and without Open GPUTuner, and the app after it. An app that was not open is
  not opened: the last page is as it was.
- *After an install that failed* nothing is opened; the details say that the app was closed.
- `gputuner-setup-preview --finish <folder>` does this part without an install.
- The remove program does not close the app; nobody asked for it.

*A version on the files.* The setup and the remove program carry a version resource:
the workspace's version, the product name GPUTuner, the company name Fiztba, and a
description that Windows shows in its prompt ("GPUTuner Setup", "Remove GPUTuner").
Since the licence was decided (2026-12-24), the copyright line too; the window has the
same one. The build script writes the resources
itself as an object file (the version, the icon, the manifest), from Microsoft Learn's
"PE Format" and resource reference, because the GNU toolchain brings no resource
compiler the build may rely on; `embed-manifest` is then no longer needed. A test
reads the built programs and compares.

*An icon.* The project has none. One file, `assets/gputuner.ico`, drawn by the lead
from a choice the owner makes among candidates, in the sizes Windows asks for (16 to
256 pixels). It goes on the setup, the remove program and the window (and so the
Start menu and the taskbar).

*Tests.* Against fakes, as before: the registry, the registration for deletion at a
restart and the launch through the shell are behind traits. No builder writes the
registry, registers a deletion or starts a program through the shell. The preview
shows the new pages.

*Not in this slice:* a version resource on the service and the command line program,
a removal without questions, deleting the data folder, a "Restart now" button.

**The second slice as built (2026-12-06).** Built by three builders against fakes (the
install side; the setup's dialogs; the resources), read by two reviewers who had built
none of it, and corrected. 2,854 Rust tests (12 ignored; 2,812 before the two changes
of 2026-12-08 below) and 1,106 window tests pass.
Only the owner can start the setup and the remove program; both runs are below.

*No log on a page that reports success (owner, 2026-12-08).* The owner opened "More
details" on that page and found install's whole output, written for a terminal:
"It's fine for testing, but definitely shouldn't have all this there in the real
installer." So:

- A page that reports success has no "More details": the setup's "GPUTuner is
  installed" (with and without a window) and the removal's "GPUTuner is removed".
- A page that reports a failure keeps them, with "Copy details": they are what a
  person sends when asking for help. "It could not be opened from here" keeps the
  reason alone.
- The question's details stay: they are a few sentences about what will be done, not
  a log.
- What a log would have said on a success, the setup now looks at itself instead of
  claiming it: "It is also in the Start menu." is shown when the shortcut is there
  after install. When it is not, the page says "No Start menu entry could be made.
  The details say why." and has the details.
- For testing, the setup and the remove program take one option, `--details`, which
  puts install's or uninstall's output back under "More details" on the success
  pages. Any other argument is ignored.

Lost by this, knowingly: other remarks install or uninstall make while succeeding (an
"Installed apps" entry that could not be written, a staging folder left in place) are
no longer on the page. `gputuner service status` reports them. (Put right the same
day: "Quiet success" below.)

As built (2026-12-08): the option is read by `app::details_option`, wherever it
stands among the arguments. "The shortcut is there" means a plain file named
`gt_platform::START_MENU_SHORTCUT_NAME` in the Start menu's folder for all users,
asked through `Machine::start_menu_shortcut_exists`; a folder or a link of that name
does not count. The lead looked at the pages in the preview, with and without the
option. The owner has not run the setup built from this.

*Quiet success (owner, 2026-12-08).* On the removal's last page with its details open:
"most apps I have seen don't expand to show this kind of verbose info when they
uninstall. I think it's fine to show anything that potentially failed or didn't go as
intended, but I don't think successes need to be broken down like this." And: "In
general, I believe success should be much quieter than failure." This is a rule for
everything the product shows a person, not only for these two pages:

- What succeeded is said in a line. What failed, or did not go as intended, is said
  with what is needed to act on it or to ask for help.
- A page that reports success shows, of install's or uninstall's output, only the
  lines that report something that did not go as intended, and nothing when there are
  none.

How the pages know which lines those are:

- `gputuner service install` and `uninstall` begin such a line with "Warning: "
  (`gt_platform::WARNING_PREFIX`). A warning is that line and the lines directly after
  it that begin with two spaces. Everything else is progress. The exit code is
  unchanged: a warning is not a failure.
- A warning is a line about something the action tried, or was meant to leave in a
  certain state, and did not: an "Installed apps" entry that could not be written or
  removed, a Start menu shortcut that could not be made or removed, a staging folder
  left in place, a file that could be neither deleted nor renamed aside, a CPU cap's
  journal that could not be rewritten. What the design intends is not a warning,
  however much it asks of the person: files in use that go at the next restart under
  `--at-restart`, "Restart Windows", the data folder that is kept.
- The setup and the remove program take the warnings out of the output they captured.
  On a success with warnings the page gains the line "Something did not go as
  intended. The details say what.", and "More details" with "Copy details" hold the
  warnings alone, without the prefix. On a success without warnings the page is as
  before: no details.
- "No Start menu entry could be made. The details say why." keeps its place; its
  details are the warnings too, and when install gave none, the setup's own sentence
  that the shortcut is not there. Details are never shown empty.
- A page that reports a failure is unchanged: the whole output, word for word, the
  prefix included.
- `--details` still puts the whole output on the success pages, for testing.

Not changed by this, and the owner's to say: what `gputuner service install` and
`uninstall` print in a terminal. There the lines are progress as it happens, and they
are what a failure page shows; they stay, and the warnings now stand out among them.

As built (2026-12-08), by two builders against fakes, one in `gt-cli` and one in
`gt-setup`; not read by a reviewer:

- `Progress::warn` puts the prefix on the first line and two spaces before each later
  line. Marked: the window's libraries left incomplete; every way the Start menu
  shortcut is not written or not removed; the "Installed apps" entry not written or not
  removed; every way the staging folder is left; the Safe Mode registration not
  removed; state not carried over from an earlier data folder (apart from a file the
  new folder already holds, which is kept on purpose); a CPU cap's settling that did
  not finish, and after one that finished, the line that its journal could not be
  rewritten; a file that could be neither deleted nor renamed aside, or renamed aside
  but not registered; the program folder not registered or not trusted; and that the
  override values were not all removed, with the two commands (without "see above",
  since on a page the report's lines are not there).
- Without `--at-restart` a file in use is left, uninstall goes on and ends with 0: the
  whole "Left in place" text with its commands is one warning.
- Left as progress, as judgements: a service Windows has only marked for deletion
  (Windows finishes that by itself); the summary's "is still there (see above)" lines,
  each of which repeats a warning; "Still in use and left in place" within step 2's
  line. Known: under `--at-restart` a file that could not be registered is warned of
  when it happens and again in the "Left in place" warning, which carries the commands.
- `stage`, `status`, `start` and `stop` print what they did before.
- In the setup: `warnings::warnings` takes them out of the captured output (either
  line ending; a warning without words is dropped), `warnings::text` joins them with an
  empty line between. On a page with warnings "Copy details" stands first. The setup's
  own sentence for a shortcut that is missing without a warning is "The Start menu
  shortcut <path> is not there after install." (`Machine::start_menu_shortcut_path`).
  "It could not be opened from here" shows the reason, then the warnings.
- The lead looked at the pages in the preview (collapsed; what the details hold is
  shown by tests only).

**The removal reloads the graphics driver (owner, 2026-12-08; design).** The owner, on
the banner above: "I think we should make the driver automatically reload if necessary
when the app gets uninstalled, so that the user doesn't need to reboot their PC to
return to factory state." Until now uninstall deleted the override's values from the
driver key once the service was stopped, and the driver kept what it had loaded until
Windows started again.

Nothing new restarts an adapter. The service's `reload_driver` request does it, as
`gputuner override remove --now` uses it, with its guards as they are (one NVIDIA GPU,
not in Safe Mode, the thirty seconds, two restarts at most). Uninstall asks the
service for it while the service still runs.

*Command line.*

- `gputuner service uninstall --reload-driver`: before the service is stopped, where
  the service says the driver holds override values of this app's, uninstall has the
  service remove them and reload the driver, and waits for the reload to end as
  `override remove --now` does (ninety seconds at most). Then it goes on as before.
  One line says what came of it. Where nothing is held, nothing is reloaded and
  nothing is said. Where the service does not answer, refuses, or the reload does not
  end with the driver holding none of the values: a warning that says why and that the
  driver holds the values until Windows restarts, and uninstall goes on; the values
  are deleted from the driver key once the service is stopped, as before. This is not
  a failure of uninstall.
- Without the option uninstall does what it did: a person in a terminal is not given a
  black screen they did not ask for. The usage text names the option.
- `gputuner service uninstall --will-reload` only reads, changes nothing and needs no
  rights. Its exit code is the answer: 0, uninstall with `--reload-driver` would reload
  the driver now; 1, the driver holds no override values of this app's, so there is
  nothing to reload; 2, it cannot be told or cannot be done (no service answers, more
  than one GPU, Safe Mode, a reload under way). It prints one line that says which and
  why.

*The remove program.*

- After its checks and before the question it starts `"<program folder>\gputuner.exe"
  service uninstall --will-reload`, as it starts uninstall (no console, the fixed
  environment), with thirty seconds. Anything but 0 or 1, a timeout included, counts
  as 2.
- On 0 the question says so, since a yes now reloads the driver (the rule of "Raising
  above factory, on the Limits page": a reload is confirmed by the person). The page
  gains the line "The graphics driver reloads: the screen goes black for a few
  seconds, and a running game may close." and the warning sign. Remove stays the
  default button. Uninstall is then started with `--at-restart --reload-driver`. On 1
  or 2 the question and the command are as before.
- The last page's line. "Its last files are deleted when Windows next restarts." where
  the driver holds nothing: after 1, and after 0 when uninstall's output has no
  warning. "Restart Windows to finish." otherwise: after 2, and after 0 with any
  warning (then with "Something did not go as intended. The details say what.", as
  "Quiet success" has it).

*Tests.* Against fakes only: the service's answers behind `WaysOut`, the started
programs behind the remove program's machine. No builder restarts an adapter, reaches
the installed service or shows a dialog. The first real run is the owner's, by a
removal from "Installed apps" while an override is loaded.

*Not in this:* a reload at install or update; closing GPUTuner's window before the
removal; a "Restart now" button.

As built (2026-12-08), by two builders against fakes, one in `gt-cli` and one in
`gt-setup`; not read by a reviewer. 2,882 Rust tests pass (12 ignored). **No removal
has reloaded a driver yet.**

- *The read* (`ceiling/reload/unload.rs`, behind `WaysOut::driver_outlook`) asks the
  service for the override of each NVIDIA GPU, at the pipe's lowest level. 0: exactly
  one NVIDIA GPU, its override `on_trial`, `kept` or `removal_pending`, no reload under
  way, not Safe Mode. 1: every NVIDIA GPU reports `none`. 2: everything else, `written`
  included (whether the driver loaded written values is known only once they are
  removed) and every closed state. A wrong combination of options is a usage error,
  which is 2 as well.
- *The step* (`service/reload_driver.rs`, behind `WaysOut::unload_driver`) runs once
  the registration is judged this app's and before the service is disabled or
  stopped. It uses what `override remove --now` uses: the removal, then the reload
  where the removal answers `removal_pending`, then the wait of ninety seconds. Its
  line: "Reloaded the graphics driver: it holds none of GPUTuner's override values
  now." Its warnings begin "The graphics driver was not reloaded: <why>." or "The
  graphics driver did not let go of GPUTuner's override values: <why>." and end with
  that it holds them until Windows restarts. A removal that is pending for another
  tool's values counts as 0 too: the state does not tell the two apart, and the reload
  returns the driver to the factory values either way.
- *The remove program* starts the read through `RemoveMachine::start_cli(cli, args)`
  after its checks, and does not end a read that runs past its thirty seconds. Since
  2026-12-24 a page is there meanwhile; before, nothing was to be seen for as long. With `--details` the read's output stands first in the details.
- *To be seen at the first real run:* that the warning sign and the wrapped third line
  look right in the real dialog, that the screen comes back, and whether uninstall's
  own last line in a terminal ("Restart Windows: the graphics driver may still
  hold...") stays away after a reload that worked.

*"May go black" (owner, 2026-12-08: "Yes, change it").* Every text of the product that
said the screen goes black at a reload now says it may: the remove program's question
("The graphics driver reloads: the screen may go black for a few seconds, and a running
game may close."), the window's two sentences (`ScreenBlackLine`, the raise's question)
and the command line's ("the screen may go black for a moment"). Where an earlier section
of this document quotes the old sentence, it quotes what was built then. 2,882 Rust tests
and 1,106 window tests pass with it.

**The Overview while a removal is pending, and the window's name (2026-12-08).** The
owner had asked of the banner "What does this mean though?" and of the pill beside it
"Says not tuned, also says not at factory state. Shouldn't one of those be true?", and
on 2026-12-08 said "Lets continue" to the list that held both and the title bar.

- *The state word.* A tenth word, "Removal pending" (attention), where the override's
  state is `removal_pending`: decided after "Ceiling raised" and before "On trial".
  "Not tuned" beside a bar that says the GPU is not at factory read as a
  contradiction; and "Ceiling raised" would be false where the removed values were a
  proof's or another tool's.
- *The bar.* "Reload needed" with "The graphics driver holds values that were removed,
  until it reloads or Windows restarts." and Open, which goes to Limits, where the
  reload is. It is an attention bar, placed after "Limits not known". While it shows,
  "Not at factory state" is left out: that is its consequence and names neither the
  cause nor the way out (`OverviewViewModel.BaselineBar`). "Baseline not read" and
  "Changes found" are other facts and stay.
- *The name.* The window's title, the safety window's title and the caption of the
  window's one message box read "GPUTuner", as everything else does.

Built by the lead in the window only; 287 + 822 window tests. Not seen rendered: the
bar is the control the other bars use, and its title and sentence are within the
length the bars' test allows. Since the removal now reloads the driver, a person meets
this state only where a reload could not be done, or after `override remove` without
`--now`.

**The review of the night's changes (2026-12-08).** One reviewer who had built none of
it read "Quiet success", the removal's reload and the wording change against this
document. Nothing serious: no way for an ordinary user to steer the elevated remove
program (the pipe's owner is checked on every connection, the reconnections after a
reload included; the started program's environment, folder and handles are fixed),
and no path that reloads the driver without the question having said so. What was
found, and what was done:

| Found | Done |
|---|---|
| The wait for the removal and the reload through the service had no limit where the service accepts a request and never answers: a read of the pipe has none, and the ninety seconds are counted only between answers. Uninstall could stand before the stop until the remove program's ten minutes passed | `WaysOut::unload_driver` asks on a thread of its own and waits 150 seconds at most; after them it is the warning "the service did not answer within 150 s", and uninstall goes on to the stop. Not run for real |
| After that, closing the remove program's page closed the pipe uninstall writes to, and its next line ended it (`println!`), possibly after the stop: a removal left half done | A line that cannot be written is dropped (`RealHooks::say`): an install or uninstall that has begun is finished, whoever is still reading |
| After the answer "nothing held" the last page said "Its last files are deleted when Windows next restarts." also beside a warning that a file or the folder could not be registered for the restart, where it is false | That line is shown only without any warning, after either answer; with a warning the line is "Restart Windows to finish." This replaces the design's "after 1" above |
| "No Start menu entry could be made. The details say why." could have details that say nothing of the shortcut, where install's warnings were all about something else | The setup's own sentence that the shortcut is not there comes first in those details, then the warnings |
| Unpacked files the setup could not remove after an install that succeeded were only in its notes, which a page that reports success does not show | The sentence is shown with the warnings (`Outcome::Installed.left`) |
| The command line's message that its library search could not be limited went to standard error without the prefix | It begins with the prefix |

Left as they are, known: an answer 0 does not look at the service's guard of two
restarts at most, so a question can announce a reload the service then refuses (said
afterwards by a warning, with "Restart Windows to finish."); uninstall's own "Restart
Windows: the graphics driver may still hold..." is progress, so where the service
reports nothing held but a journal of an adapter it does not list is still open, the
page does not say it; and the read's thirty seconds can pass right after an update,
while the service is still starting, which gives "cannot tell" and a removal without
a reload.

*The owner's choices.* The publisher is Fiztba. The icon is the dial (candidate A of
four): a dark rounded square, a gauge's track open at the bottom, the part up to the
needle in teal, a white needle. `assets/gputuner.ico` holds it at 16, 20, 24, 32, 40,
48, 64 and 256 pixels, drawn by `assets/make_icon.py` (Pillow; the strokes are heavier
at the three smallest sizes), which gives the same file byte for byte when run again.

*What was built beyond the design.*

- *The resources.* `crates/gt-setup/build/` writes one object file per program (one
  `.rsrc` section, one relocation per piece of data, every resource in language
  0x0409) and the GNU linker takes it as it is. A reader written apart from the
  writer parses the objects and the built programs back in the tests. The setup, the
  remove program and the preview each carry their manifest, the version and the icon;
  the pack tool carries none of them. `embed-manifest` is gone.
- *The window* has the icon through its project file, and the version 0.1.0: it had
  none and said "Version 1.0.0" in its sidebar beside a service of 0.1.0. The number
  is now in two places, the window's project and the workspace, kept equal by hand.
- *The dialog's title bar* shows the icon: without it Windows drew its generic one
  (seen in the lead's first run of the preview).
- *The remove program finds the program folder by itself,* never from where it lies,
  and starts uninstall from the system folder as working folder, so that its own
  process does not hold the program folder open.
- *"GPUTuner is not installed"* says under its details where it looked and that
  Windows offers to take a leftover entry off its list. Its exit code is 1.
- *Under `--at-restart`,* a leftover `<name>.new` that is in use becomes
  `<name>.old.<ms>` (not `.new.old.`, a name the folder check does not know), and a
  second uninstall before the restart registers the same names again without renaming
  them again.
- *Status* lists the remove program and the entry; in its JSON the window moves from
  the third to the fourth program, and `installed_apps_entry` is new.

*What the reviews found, and what was done.*

1. *A CPU cap that is not put back* (both reviewers). As first built, a journal that
   could not be read stopped every later uninstall, and without a service the
   programs were removed and the removal shown as done. The rule is now the one above
   under "Uninstall puts back a CPU cap that was left behind": nothing more is removed,
   the message gives the `powercfg` commands that set the plan's "Maximum processor
   frequency" to 0 by hand, an unreadable journal is set aside as
   `cpu-cap-journal.json.corrupt` and stops uninstall once. A put-back that worked
   while the journal could not be rewritten counts as done: the plan was read back
   without the cap.
2. *"Open GPUTuner" ran on COM's default security.* The setup, with administrator
   rights, calls objects served by the desktop's shell, which the signed-in account
   controls. Before the first such call it now sets the process's COM security
   (`CoInitializeSecurity`): the impersonation level "identify", no custom
   unmarshalling (`EOAC_NO_CUSTOM_MARSHAL`: only classes Windows itself implements),
   and no activation that would start a server under the setup's identity
   (`EOAC_DISABLE_AAA`); Microsoft Learn, "EOLE_AUTHENTICATION_CAPABILITIES". When
   that call fails, or something else set the security first, the window is not
   opened and the page says so. The reviewer read the shell windows object's
   registration: it runs as the interactive user, so the window can never be started
   with the setup's rights, and with a prompt answered by another account it runs as
   the person at the desktop.
3. *The entry's key kept an access list it already had.* A key that exists is now
   deleted (the key alone; one that has subkeys is refused and left) and created new,
   so that it takes its parent's access list.
4. Smaller: sentences that promised a service that was not there; the summary's
   "apart from those that go at the next restart" when only the folder was
   registered; the usage text; tests for `--at-restart` with nothing installed and
   run twice, and for the state of a dialog started after the first one closed.

*A fact added to "What it cannot close".* The programs name the C runtime's API sets
in their import tables, which resolve to `ucrtbase.dll`, not a known library. On
Windows 10 and 11 the copy in the system folder is always used, also when another
lies beside the program (Microsoft Learn, "Universal CRT deployment").

*Left open.*

- *Everything only the owner's run shows:* Windows' prompt naming "GPUTuner Setup";
  step 10 on the real key; what "Installed apps" makes of `DisplayIcon`, `NoModify`
  and `NoRepair`, and whether it asks for rights itself; "Open GPUTuner" from the
  elevated setup (something in it may set COM's security before the launch does, and
  the page would then say that the window could not be opened); the removal by a
  click, the registration for the restart and what is left until then; the real
  put-back of a CPU cap.
- *The settings stay* in the data folder, the CPU limits among them, so an install
  after a removal applies them again.
- The service's start still does not set an unreadable cap journal aside; only
  uninstall does.
- The icon's dark square is close to a dark taskbar's colour; the dial carries it.

### The licence and the notices in the installer (2026-12-24)

*Built, the owner's "Yes, add them". Two files are put in the program folder, for anybody to read: `license.txt`,
the GPL, and `third-party-notices.txt`, what the app comes with and under which terms.*

**What is passed on, and under which terms** (read from the packages and from Microsoft's own pages):

| Part | Terms |
|---|---|
| .NET and WPF | MIT, but for the next two rows |
| The .NET runtime inside the window's program, `presentationnative_cor3.dll`, `vcruntime140_cor3.dll`, `wpfgfx_cor3.dll` | Microsoft .NET Library License |
| `d3dcompiler_47_cor3.dll` | Windows SDK License; the file is on its list of what may be passed on |
| Rust crates | MIT (each offers it); one also Unicode-3.0 |
| Rust's standard library | MIT or Apache-2.0; parts under Unicode-3.0 and with LLVM's exception |
| MinGW-w64 runtime, linked into every Rust program | several short permissive ones, whose notices have to go along |
| GCC runtime, the same | GPL with the runtime library exception: any licence for what is built with it |

Microsoft's two let a program pass the files on, in built form and unchanged, when it does more than they do, shows a
copyright notice, and has its users agree to terms that protect them as much. They also forbid putting *their source*
under a licence like the GPL; nothing here does. So the setup's question has one more line, "By continuing, you accept
the license terms.", and "More details" says which they are and where they can be read. An install from the command line
does not ask: whoever runs it built the app or was handed a build.

**The notices are made, not written:** `assets/make_notices.py` puts `THIRD-PARTY-NOTICES.txt` together from the licence
files of the crates, the notices of the Rust toolchain and those of the .NET package the window is published with. Three
texts that no package brings are kept in `assets/notices`. Each different text is there once, under the names it is for.
It lists more than is linked in (what a crate is built with, what the standard library is tested with): too much does no
harm. It is run again when a dependency, the toolchain or .NET changes; a test fails when `Cargo.lock` has a crate that
the notices do not name. An update of .NET is not noticed by a test.

**The two files are part of `gputuner.exe`,** so that no build can come without them and the payload has no new file.
Install writes them after the programs, with the same care (a new file, read back, moved into place) and the programs'
access list; one that is already as it should be is left alone. Nothing needs them to run, so one that cannot be written
is a warning and not a failure. The program folder's rules, the size under "Installed apps" and the removal know them.
`stage` does not.

Tests: 3,539 Rust tests, in the ordinary and in the optimised build.

### Test builds and what the report tells (2026-12-24)

A test build goes from the owner to a tester directly, as one folder: the setup file and
one page, `assets/test-package/Read me first.html` (its `@VERSION@` is filled in when the
folder is made). The page says what to try, what to leave alone and how to send the report.
Nothing built is published. A test build gets a version of its own, in the workspace's
`Cargo.toml` and the window's project file, which must agree; the first is 0.2.0. Two builds
in other people's hands never share a version.

The compatibility report is all that comes back, so it says more than what the hardware is.
For each GPU it also has:

- `controls`: what the clients are offered, with states, ranges and present values, as
  `get_controls` gives them;
- `last_incident`: the newest one. Its sentence names a profile by its id only, because the
  name is the user's own text;
- `samples`: at most 60 of the last half hour's, spread evenly, the newest always the last.
  A report made after a game so shows the GPU under load. Samples taken while the GPU was
  left alone hold no readings and are left out, but for the newest.

And for the machine `system_sample`, the newest reading of mains, battery and processor.
`format_version` stays 1: every new field may be missing, and is in an older report. On a
closed engine no control is read; the rest comes from memory. `get_system`, asked at every
connection, and the judging of a discovery use the engine's `overview`, the report without
these parts, so they cost what they did before.

What a tester is asked in the first round: AMD and Intel, the readings only; NVIDIA, a lower
temperature limit, a lower power limit and, on a desktop card, the fans, which no real card
has been under yet (the page says so). Raised limits, clocks, the auto-tuner and automatic
profiles are left out of it. Checked: 3,542 Rust tests in both builds, 1,092 of the window
and 382 of its pipe client.

### A removal without gputuner.exe (2026-12-24)

*Built, the owner's "Fix it now", after a report that the service still ran after an uninstall. What had happened there is
not known. The code showed three ways to it, and all three are closed.*

1. **The remove program said "There is nothing to remove." when `gputuner.exe` was missing,** and left a service that
   started with every Windows start. A cleaner or a virus scanner that takes one file away is enough for that.
2. **Nothing was on the screen until the read of the driver's state was over,** up to thirty seconds. It looked finished,
   or as if it had never begun.
3. **Who deletes the program folder by hand deletes all of it but the service program,** which Windows holds while it runs.
   The remove program is gone with the rest, so nothing could take the service away any more.

**The service program can uninstall.** `gt-cli` is a library too, and `gputuner-service.exe service uninstall` runs the same
code as `gputuner.exe` does, with the same options; no other command of the command line is known there. The remove
program takes `gputuner.exe` first and the service program when that is missing or fails the file check. A program that
fails the check is never started. When neither is there, it asks Windows whether the service is registered, and says that
nothing is left to remove only when it is not. What cannot be read counts as registered.

**The service left alone removes itself.** The installed service looks every ten minutes whether the window, the command
line and the remove program are *all* gone from the program folder. After two looks in a row it starts its own program
with `--remove-left-behind`, a process of its own, since uninstall stops the service and waits for its end. That process
looks once more and then runs the uninstall, which puts the hardware's own settings back first. So it is gone ten to
twenty minutes after the files, and where Windows is restarted before that, twenty minutes after the start.

- One of the three programs that is there, or that cannot be looked at, leaves everything as it is. An install replaces the
  programs while the service is stopped.
- The service program must be the one in the program folder. Not in Safe Mode, not in a console run.
- The graphics driver is not reloaded: nobody is there to be asked. It lets go of the values at the next Windows start.
- The settings stay in the data folder, as at every removal. The lines of the uninstall are in the service log.
- An uninstall that fails puts the service back, as always, and is tried again after two more looks.

Not tried on hardware: a removal by a click with `gputuner.exe` missing, and the service's own.

Tests: 3,553 Rust tests in both builds, 1,092 of the window and 382 of its pipe client.

## The service at run time

**Start.** The service registers its control handler, reports "start pending", restricts
its DLL search to the system directory, and claims the pipe name. A name held by another
process is retried for 10 s. **If the name is still held then, or cannot be claimed for
another reason, the service runs on without it** (since the security review of
2026-11-27; it used to stop with exit code 2): it logs who holds the name, reports
"running", and does everything it does except serve clients: the hardware is found, the
override's decisions at start and the boot guard are made, the watch holds a raised
ceiling down, the safeguard looks, and in Safe Mode the override is removed. It tries
the name again every 5 s, says at most once a minute that it is still held, and serves
clients from the moment it owns it. Owning the name is needed to serve clients and for
nothing else: a program that takes the name while the service is down must not be able
to switch the service's own work off. "Running" therefore means "the service's work
goes on", is reached without touching any hardware, so Windows start-up never waits on
a driver, and no longer means "owns the pipe"; `service status` says who serves the
pipe. A run in a console (`--console`) still stops with exit code 2 when the name is
held: the holder is most likely the installed service, and two must not drive the same
hardware. No helper thread reports progress on behalf of work that might hang.

**Discovery** then runs in the background. Until the first engine exists, every method
but `hello` answers `starting`. Discovery has 60 s. Past that the service logs the phase,
reports "stopped" with exit code 4 and ends its own process, because a thread stuck in a
vendor call cannot be cancelled. A result is *degraded* when no GPU was found, when a GPU
fell back to the generic backend, or when a vendor library failed to load or start.
While degraded, discovery is repeated after 5 s, 15 s and 60 s, and then every 5 minutes.
A better result replaces the engine, and connected clients are disconnected so that they
reconnect and read the system again. Discovery is also repeated at once when a display
adapter arrives or the stop of one is cancelled (built 2026-11-20, "The first step of
part (d)"); repeating it on resume from sleep is still a follow-up.

*A graphics driver that comes up after the service (2026-12-23).* Windows can start the
service before it has set up every graphics driver, after a Windows setup for one. The
first discovery then finds the GPUs that are ready, and that result is not degraded.
Until this date nothing replaced a result that was not degraded, so what the discovery
after the adapter's arrival found was thrown away, and the GPU stayed unknown until the
service was started again (such a GPU was seen on hardware; the cause was read in the
code). Now:

- *Better* means better in one respect and worse in none, also against a result that is
  whole: how many GPUs there are, how many of them do not run on the generic backend as a
  fallback, and how many have all their vendor's libraries. A result that is not degraded
  still replaces a degraded one whatever it found, because a GPU may have been taken out.
- After every discovery that leaves a result in use that is not degraded, the service asks
  Windows whether a PCI display adapter is there, with its driver's interface, that is none
  of the GPUs in use. If so, discovery is repeated after 5 s, 15 s and 60 s, and then no
  more until an adapter arrives: an adapter this app cannot read must not be looked for
  without end. This covers an arrival before the watch over the adapters began, and an
  arrival told before the vendor's library answered. Where a GPU in use matches no single
  adapter, nothing is concluded.
- A discovery asked for while a stability test, a search or a calibration runs on an engine
  that is whole waits for its end, since a new engine disconnects the client that runs it.
  An engine that was closed for an adapter is replaced once that adapter is back, as before,
  and a discovery that was waiting is then not made up for on its own.
- The start-up apply stays what the first engine of a run does: a profile marked "apply at
  start" for a GPU that came later is not applied by itself. The journals, the hold and the
  override's decisions are made on every engine that is taken into use, this one included.

Tested against fakes, with the registration for Safe Mode that is put back ("The
registration can be lost"): 3,475 Rust tests in both builds, 381 of the window's client and
1,092 of the window. Neither has met its case on hardware since.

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
logs "sampler stalled" and stops with exit code 5, so that Windows restarts it. (Since
2026-12-02 the watchdog counts only time in which it ran itself: when its own last look
is more than 5 s old, the sampler's allowance starts again; see "The ninth round".)

**Acting as a client.** The service takes on a client's identity only for the one call
that reads the client's token. If it cannot return to its own identity it ends its own
process with exit code 6.

| Exit code | Meaning |
|---|---|
| 1 | The engine could not be started |
| 2 | The pipe name is held by another process (a run in a console only; the installed service runs on without the name) |
| 3 | Panic |
| 4 | Hardware discovery did not finish in time |
| 5 | The sampler stalled |
| 6 | Could not stop acting as a client |
| 7 | A pipe instance could not be created while running (since 2026-12-02: 25 times in a row, about five seconds; one failure is tried again) |

**Log.** `service.log` in the data folder, written through the trust check; when the
folder is not trusted, nothing is written there. One line per event, written in one
call, with a UTC date and time. At 256 KiB the file is renamed to `service.log.1` and a
new one is started (since 2026-12-02, while another program holds the older file open,
the log grows on, to twice that at most, and says so; see "The eighth round"). Logged: start (version, process id, account, the data folder's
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

### The security review of the service as built (2026-11-27)

Three reviewers who had not written the code read it, each with one area: install,
uninstall and the trust check of files and folders; the pipe, the access levels and the
clients' check of the server; the service's life and what it does with its privilege.
They read only. Each finding was then checked against the code before it was acted on.
The attackers they were told to be: a local user without administrator rights; an
administrator who is not elevated; anyone who only wants to deny service; and a file
or value planted before the app is installed.

**Nobody found a way to become SYSTEM from an unprivileged account, or to get a higher
access level's effect outright.** Found sound, among other things: every method is in
the access table and the level comes from the token alone; frames, sizes and the
firmware image are bounded before anything is allocated; the registry writes take
neither key, name nor data raw from a client or a file; only `reload_driver` restarts
the adapter, and only the journal's GPU; the vendor's libraries are loaded by absolute
system path and nothing is spawned; file checks are made on the handle that is then
used; junctions and links are refused and uninstall follows none; a panic wedges
nothing and a stop cannot be prevented.

| Finding | Was | Now |
|---|---|---|
| A program that takes the pipe's name while the service is down kept the whole service off: no engine, no hold on a raised ceiling, no safeguard, no Safe Mode removal | exit code 2 at every start | fixed: the service runs on without the name ("Start") |
| Any user could hold all 16 client slots, the administrator's included | no limit per account | fixed: "The slots are shared" under "IPC" |
| `service install` took its programs from a folder the caller's own account can write; a program running as that user without elevation could replace the service program before install | allowed, and advised | fixed as the owner decided: an administrators-only folder, and `service stage` to get there ("Service install") |
| The `override` level did not look at the token's integrity level (the attack itself a suspicion: a copy of an elevated token with its integrity lowered) | elevated and Administrators enabled were enough | fixed: high integrity or above is required |
| Both clients accepted a pipe owned by their own account, also when elevated | accepted | fixed: an elevated client accepts SYSTEM and Administrators only |
| Characters that are no control characters and still end a line in some viewers, reorder text or hide it reached the log from a client's request | only control characters were taken out | fixed: `gt_core::text`, used by the service's log, by every line appended in the data folder and by the command line's display |
| A user can open the program folder or the service program without sharing and so block an upgrade, or keep a stopped service from starting until the handle closes | Users may read and run everything in the program folder | fixed for the service program and the lock file (2026-11-27): ordinary users can no longer open either, an existing install is narrowed in place, and install looks for a held file before it stops the service. The command line program and the folder can still be held, which costs an upgrade its turn and nothing else ("What ordinary users may do in the program folder" under "Data locations"). Not yet run elevated |
| Clients that may only read can make the service read the hardware and parse the stored image as fast as they ask; whether that can starve the sampler until the watchdog stops the service is a suspicion | no pace for fresh reads | bounded (2026-11-27): the read-only clients of one account get 30 fresh reads at once and one every 100 ms after; a read that comes sooner is answered late ("Fresh reads are paced" under "IPC"). Whether the stall could happen was never settled |
| A request of 1 MiB of nested JSON costs many times its size in memory for a moment | parsed into a tree first | fixed: a request longer than 64 KiB from a client that does not hold `override` is answered `too_large` without being read as JSON (with the id 0), and the session carries on. Only the pieces of a firmware image, which need `override`, are longer |

### The second review (2026-11-27): the budget, the vendor's writes, the firmware image, the newest override code

Four readers who had not written the code, each with one of the areas the first
review had left: the adapter budget with its governor, guard, calibration and the
CPU's cap; the vendor interface's writes and the path from `apply` to them; the
firmware image, its map and the encoder of the override's values; and the override's
code of the same day. They read only, and this time were asked for safety as well as
security: a limit left raised, a value written that was not read back, a load or a
cap that stays, a panic or an endless loop in the service. The main claim of every
finding was checked against the code before it was acted on; the builders who fixed
them checked again.

**Nobody found a way for a client below `override` to delete a value in the driver's
key, restart the adapter, or become SYSTEM.** Found sound, among other things: every
buffer handed to the vendor's library matches its version word, and every decoding is
bounds-checked; the libraries are loaded by full system path; all four hardware writes
are read, modify, write with their refusals; the journal is flushed before a write and
every write is read back; applies, reverts, recovery, the hold and the safeguard take
one gate; the walk over a firmware image is bounded at every offset, count and length
and has no unchecked index; the encoder accepts only the map's exact field offsets,
and the plan passes it only the maximum it names; every deletion in the key compares
name and bytes; an owed deletion is set only by a user's Remove or an existing
decision; the budget's writes cannot interleave, its load never runs without its cap,
and nothing in the governor or the guard raises anything.

| Finding | Was | Now |
|---|---|---|
| With an override in force and no map, or a map whose field only the image vouches for, the "factory maximum" of a raised control was the raised maximum: a `tune` client (an administrator without elevation) could apply up to it, and nothing counted as raised | the map's factory value whatever `confirmed` said, then the maximum reported now | fixed: under a ceiling of this app's the factory maximum is the one the override's journal recorded when it was planned (the lower of it and the map's where both answer); an unconfirmed map field only bounds the next source; with no source the control is read-only |
| The hold trusted the same unconfirmed value: with an image whose bytes already hold the raised maximum it answered "no ceiling" and stopped | `board.max.factory` | fixed: the hold takes the journal's recorded factory maximum, and the map's only when confirmed. **A missing map no longer makes the hold fail,** so it no longer removes an override for want of one |
| A failed apply whose put-back failed too closed the journal entry: a value that might still be above the factory maximum had no record, no watch, no revert, nothing put back at a stop | closed | fixed: the entry is kept for what is not back, as a failed revert keeps it; the client is told what stays applied (as `readback_mismatch`, with the sentence) |
| Recovery at start closed an entry without looking at the platform target it recorded; a service that died between the target's write and the limit's left the target raised | only an entry found "still there" was put back | fixed: a recorded target that reads anything else is written back and read back before the entry is closed; if that fails the entry is kept |
| A partly removed override that the driver still holds was not held down, at every start for as long as one of its values stayed in the key | `removed_externally` did not count for the hold | fixed: it counts, judged against the real key; after three failed holds nothing is deleted there (the owner's rule), the log says to press Remove |
| A pending removal could be settled as "the driver reports every maximum at its factory value" without one policy read, when every name it wrote was held by somebody else's value | an empty list counted as "all at factory" | fixed: with nothing left to judge by the answer is "not known", and nothing is settled on it |
| Keep, then a shutdown of Windows inside a reload's two minutes, cleared the check and so the Keep; the next start could delete the values as not kept | the settling at shutdown took "on trial" to include kept | fixed: a kept override keeps its check; only the reload's record is taken out, as at the end of its two minutes |
| A passed proof was not bound to the image it proved: another image of the same version with its table elsewhere would be written under it | keyed by PCI ids, firmware version and driver branch | fixed: the proof records the image's SHA-256 and counts as passed for that image only. A proof recorded by an earlier build names no image; since 2026-12-02 it counts for the image held now when that image was taken before the proof passed (the app holds one image for a model, so that is the image it proved), and for none otherwise |
| `get_budget` read every GPU's controls afresh while the budget is off, for any client, unpaced | listed as answered from memory | fixed: paced with the other fresh reads |
| A curve point at an absurd cap in `budget.json` made the standing cap's rule loop for ever, inside the gate for changes with the budget on and in every `get_budget` with it off | the file was checked for rising order only | fixed: caps outside 1,000 to 20,000 MHz and draws above 2 kW are a flaw of the file, the loop is bounded whatever it is given, the interpolation cannot overflow, and nothing is ever stored that the file's check would refuse |
| A calibration was timed by the wall clock: a clock set back kept every core busy until it had caught up, the reserve's run on battery | lengths from the Unix clock | fixed: lengths come from a clock that cannot go back, and a run ends as failed one minute after its planned length whatever its steps think (242 s for the curve, 150 s for the reserve) |
| A learned limit could come out at or below the reserve (a large reserve, a proof at a draw under one band), leaving no allowance: the governor went `unavailable` and left the cap where it stood | learned whenever above zero | fixed: a limit that would leave no allowance is not learned, and the log says why |
| The list of causes already logged for a setting aside that keeps failing grew with every new error text | unbounded | fixed: five causes at most, the last line saying that further ones are not logged |

*Found by loading the machine, not by a reviewer.* Running six copies of the service's
tests at once made the test of "no connection reads a newer engine than its first
answer" fail in about one run in four. It was a real race: the supervisor tells the
sessions to leave and then puts the new engine into the slot, and a client that
connected between the two had been told nothing, read the old engine, and read the
new one at its next request. **Every session now remembers the engine it first found
and is dropped when it meets another,** with a test that connects at exactly that
moment; forty-eight loaded runs after it were clean. Three tests were load-sensitive
themselves and are fixed: one read a log line before it was written; the shared wait
of five seconds was too short on a loaded machine (thirty now; it returns as soon as
its condition holds); and an engine test of the reload did not read its event queue,
which filled with samples before the event it wanted (a listener misses events once
64 wait, by design; the service's own stream reads without pause). The service's and
the engine's tests then passed thirty loaded runs each.

*Left open from this review:* the governor, the guard and the clamp still time their
own waits by the wall clock (only the calibration was moved); the safeguard's own look
at whether a ceiling is in force still counts `on_trial` and `kept` only; a kept
override whose GPU degrades inside a reload's two minutes is still deleted; with a
journal closed as `removed_externally` and a key that cannot be read nothing is held;
an entry kept after a failed put-back names what was asked, so the watch may next
close an unraised one as dropped; a foreign removal's entry may replace an older
closed journal that had failed a reload (a suspicion, not confirmed); whether common
tools for saving a firmware image save the driver's patched copy, which is what made
the unconfirmed field matter, is not known. Not covered by any reader: the energy
meter's and the battery's reads in depth, the V/F curve's buffers, the reload's state
machine as a whole, the C# clients.

Tests after all of it: 2,470 Rust tests (5 ignored) and 259 and 536 in the window (795); the release programs and the window are built.

### The third review, an Explorer click, and a save that failed under load (2026-11-28)

Three more readers took what nobody had read: what the service reads from Windows and
the driver about power, battery and use; the reload of the graphics driver as a whole;
and the two clients. Again read-only, again for safety as well as security, and again
every finding was checked against the code before it was acted on. **Nobody found a
way to gain privilege through the service.** Found sound, among much else: every
buffer the counters, the battery and the driver fill is sized and bounded, and no
name a user can influence reaches a parse that can fail; at most two restarts of the
adapter follow one request, only a client with `override` can cause one, and an
engine is never left closed for good; both clients judge the pipe's owner before
they write a byte.

| Finding | Was | Now |
|---|---|---|
| "Restart as administrator" started the window's own program elevated from whatever folder it ran in; nothing installed the window, so a program of the same user without elevation could replace its files first and run elevated | any folder | fixed as the owner decided: **the window is installed.** It is published as one file, `service stage` and `service install` carry it into the program folder as `gputuner-window.exe` (optional in a build; treated like the command line program, moved first), and "Restart as administrator" starts nothing unless the file, its folder and the folder above pass the trust check; a window already elevated from an unprotected folder says so in a standing line |
| The elevated window read and wrote its per-user settings through a folder the same user can redirect, and a huge file ended the window at start | read whole, written always | fixed: an elevated window touches them only with the user's ordinary rights ("A window that runs as administrator loses nothing"; until 2026-12-25 it neither read nor wrote them); any window reads 64 KiB at most and refuses a folder or file that is a link |
| Keep could be pressed seconds after a reload, inside the two minutes in which a failing GPU still costs the override (and a change of 2026-11-27 would have let Keep end that guard) | accepted on trial at once | fixed as the owner decided: **Keep waits until the two minutes after a reload are over.** The refusal and the state (`keep_possible_in_s`) say how long is left, and both clients show it. "Kept" then always means that the override lasted two minutes, as after a restart of Windows |
| An adapter that came back from a reload with a problem code while the vendor's library still answered ended the wait as "well": no check, no guard, no second restart, and a state that said a reload was under way for the rest of the run | the wait did not look at the problem code | fixed: one test of "not well" for the decision at start and for the wait. A check after a reload that could not read the power policies is now owed and tried again, where it was dropped |
| A failure of the call that restarts the adapter was answered "nothing was restarted", although Windows may have stopped the device before the call failed | only an answer that could not be read counted as "may have restarted" | fixed: a failure of that call itself keeps the record and arms the wait |
| The board power the driver reports was counted by the budget without a check; a zero would read as room and keep the guard from seeing the machine near its limit | taken as read | fixed: zero and anything above 2 kW are no reading, and the budget then counts the GPU's limit in force |
| The idle GPU's rule took "no output on any adapter" to tell nothing about displays, which is what the service sees in session 0: in the installed service every GPU would have stayed awake | the device tree was asked only when the graphics interface failed | fixed: where no adapter shows an output, the monitors in the device tree decide. The engines' counters are read only where a GPU could rest, and a read that takes over a quarter of a second counts as failed |
| A profile's name could hold characters that cannot be seen or that reverse text, so two profiles could look alike | only control characters refused | fixed: refused, and names that differ only in such characters are the same name |

*Found in use, not by a reader.* A staging folder can stop passing the trust check: when an administrator
opens a folder they may not enter and chooses "Continue", File Explorer adds full control for that account
to its access list. The two folders of this app that ordinary users may not enter, the staging and the data
folder, are exactly the ones Explorer asks that for. Refusing such a folder is right: with that entry any
program of that user can add, delete and rename files in it. What followed was not: stage refused until the
folder was removed by hand, and an install over a data folder in that state left the record of what is applied
behind. **Decided by the owner:** install carries over every state file that passes its own check (the folder is
still set aside, never repaired in place; a file a program without elevation planted is owned by that user and
fails), and stage sets an untrusted staging folder aside and makes a fresh one. The refusals and `status` name
the likely cause when the entry that fails is the caller's own. The log, temporary files and saved copies of
foreign values stay behind.

*Found by loading the machine.* One test in about fifty loaded runs waited for a
record that was never written. **A save of any state file failed with "access denied"
whenever another handle had the file open at that moment** (a reader of the service's
own, a virus scanner, a backup): Windows does not replace an open file by a move,
whatever sharing the other handle asked for. In the case that was caught, a start-up
apply that had survived its two minutes was logged as "recorded as survived", its
record stayed "in progress", and the boot guard would have tripped at the next start
of Windows. A save now tries its move again for half a second while the file is open
elsewhere, and a start-up apply is said to be recorded only once the record is on
disk and stays owed when it is not. After it, the tests that had failed passed 192
loaded runs, and the service's, the engine's, the command line's and the platform
crate's tests 24 each.

*What installing the window does not close.* A program that runs elevated can also be
influenced through the same user's environment: a .NET program finds its runtime
through a variable, and the runtime loads a profiler that variables name. That is a
known way around the elevation prompt for any elevated .NET program and is not tested
here. The window's file and folder being protected closes the plainer way (replacing
its files) and no more; the one setting that would pin where the runtime is looked
for needs .NET 9. Doing the elevated work in a small native program instead of an
elevated window would close it and is not designed.

*Left open:* from the second review, a kept override whose GPU degrades inside a
reload's two minutes can no longer arise (Keep waits), and the safeguard's own narrow
look at whether a ceiling is in force is a permission check and right as it is; the
governor's and the guard's own waits still go by the wall clock. From this one: a
second restart that a late check decides is made at the end of the thirty seconds'
wait, not at once; a carried-over file can be a genuine one renamed by a program of
the user who was given the folder (only the engine's own reading of its contents
stands behind that); a state file whose reader stays for more than half a second
still fails its save, and only the start-up apply's settling is known to try again
by itself.

### The fourth round (2026-12-02): the open points, and a reader for every save

The owner asked for the open points to be taken on. Each was first checked against the
code; then two builders and a reader worked beside the lead. Where an earlier section
of this document says "left open" about one of these, this section is the newer word.

**From the list of open points.**

- *The governor, the guard and the clamp count their waits by a clock that cannot go
  back.* Every length in them (how long since a complete reading, the wait before a
  failed cap is tried again, the window in which two interferences count as a fight,
  the minute of settling, the hold and the watch on the charge after a sag, "a second
  sag within", how old the GPUs' limits are) was compared with Unix time. A wall clock
  set back kept the guard settling, the governor from trying again and the limits from
  being read until the clock had caught up; set forward, every wait ended at once.
  They now take the steady clock the calibration already used, and Unix time only for
  what is stamped (`at_unix_s`, `ended_at_unix_s`, a learned limit's time).
  `settling_until_unix_s` is worked out as now plus what is left, so it moves when the
  wall clock is set; it is for display. Nothing counted by the steady clock is kept in
  a file. Tests set the wall clock back and forward by an hour in the middle of each
  wait. The builder looked for other waits decided by Unix time in the engine and the
  service and found none: the override's and a start-up apply's two minutes are added
  up from the watch's waits, everything else is `Instant`. Two comparisons of stored
  Unix stamps remain and must be Unix time: a tuning entry's run of Windows (for the
  log only; recovery decides from the hardware) and "an earlier build's proof counts
  for an image taken before it" (a clock set forward between the two could make an
  image taken later look older; a clock set back makes the proof run again).
- *The hold also holds a raise the driver reports under another number.* It held only
  where the driver reported exactly the board power maximum the journal wrote. A
  driver that rounds or limits what it loads, or a load this app did not make, could
  leave another maximum above the factory one in force with nothing held down until
  the next reload. Now, while the key holds this app's values as written (`written`,
  `on_trial`, `kept`) or held them until this app deleted them (`removal_pending`),
  any board power maximum above the factory maximum the journal recorded is held down
  to it. **Not in `removed_externally`:** there somebody else has changed the key,
  another raise may be theirs, and theirs is left alone; only the written maximum
  counts, as before. A journal that recorded no factory maximum in watts keeps the
  old rule. (The lead's decision, on the safe side: the hold only ever lowers.)
- *A second restart that a late check decides is made at once.* A check after a reload
  that could not read at first and then decided that the driver must let go was
  carried out at the end of the thirty seconds' wait. The supervisor now looks at
  every turn of its loop; where that restart cannot be made, the wait is ended with
  it, so that its end does not log a settling that did not happen.
- *The ways out know a partly removed override.* The offline removal, the service in
  Safe Mode and uninstall (which uses the offline removal) acted on open journals
  only. A journal closed as `removed_externally` whose values are partly still in the
  key, byte for byte as written, is now treated as `remove_override` treats it: the
  deletion recorded as owed first, only those values deleted, the key read back, the
  journal still closed as `removed_externally` with what was deleted, by whom, and
  what was left alone because somebody else changed it. Offline, the driver may still
  hold them in a later run of Windows (`removal_pending`, the hold); in Safe Mode it
  does not. A deletion that fails stays owed, and the next start of the service makes
  it. With `--all` the journal is settled too. Such a journal with nothing left in the
  key is left byte for byte as it is. **Decided by the lead, for the owner to reverse
  if wanted:** Safe Mode deletes these by itself, although the owner's rule for an
  ordinary start is that the service does not; Safe Mode is the way out for a machine
  that did not come back, and it already deletes every open override's values. Left
  open: an *open* journal that is partly gone is still closed by these three as
  `removed` or `removed_in_safe_mode`, where `remove_override` would say
  `removed_externally`; at a start with the GPU missing, an owed deletion on a closed
  journal waits until the GPU is found.

**A reader for every save, read and delete of a state file.** Last round's defect (a
save that failed while another handle had the file open, and a caller that said
"recorded" all the same) was found by accident. A reader who had written none of it
went through every place the engine, the service and the command line save, read or
delete a state file. Sound, among much else: every "journal first" is first on every
path; no caller takes a read that failed for "there is no file"; no state file is ever
deleted to say something; no reader of the app's own holds a file open across a
hardware call. Found, and each checked against the code before it was acted on:

| Finding | Was | Now |
|---|---|---|
| A profile the safeguard set aside, whose file could not be written at that moment, was applied again at the next start: memory said suspect and unmarked, the file said kept and marked for start at the `override` level, and nothing wrote it again | "follows with the next change" | fixed: whatever is behind memory is written again at every look of the watch (five seconds) and at the end of a stop, logged once for each cause and once when it succeeds |
| A put-back whose journal entry could not be closed on disk was never written again and never logged; the next start took the entry for a run that did not end in an orderly way, failed the profile, and set a raised one aside | the same | fixed by the same mechanism |
| A start-up apply whose values the user took away inside its two minutes, while its record could not be written, was forgotten without a word; the boot guard tripped at the next start of Windows. And a settling that could not *read* the record dropped every apply it was settling | forgotten | fixed: it stays owed a settling as stopped, at the next look, the two minutes or the stop; a failed read puts the applies back |
| Install carried the files of a data folder it had set aside into the new folder while the old service was still running; each could replace what the other had just written | step 3 whole before step 4 | fixed: the folder is set aside and made anew before the stop as before (a folder that cannot be set aside still stops install with the service untouched), **the files are carried over after the stop**, and a file the service wrote into the new folder since is newer and is not replaced; install says so |
| The first run of Windows under an override, when its record could not be saved, was given up for the whole run: a crash under the values would not have been found at the next start | "no check is made in this run" | fixed: the decision is made again on the watch until the record is written (from the minute discovery is given, so the record can be missing for up to a minute); logged once |
| One failed read at the start of the process left the CPU cap's journal, the budget's numbers and the settings unknown for the whole run: a cap a crashed run had left in the power plan stayed there, a budget that was switched on did not clamp, and a later change of one setting erased the other in the file | read once | fixed: the cap's journal is read again at every look and the budget's file every five seconds, and what a start does about them is then done; a change of a setting after a failed load is made to what the file holds now |
| A firmware image replaced while its record could not be written leaves a pair that does not match | image first, then record | no change: the client is told, the image is not used until it is given again, and the hold has taken its factory maximum from the override's journal since 2026-11-27 |
| Two processes that save the same file at the same instant (the service and `override remove --offline` run while it is up) share one temporary name; one could move the other's file and report its own save as made (a suspicion, not confirmed; a window of milliseconds) | one fixed `<name>.tmp` | **left open**: install no longer overlaps with the service; a name of its own for every save would close the rest, and many tests use the fixed name to make a save fail |

*Found by the tests of these fixes.* The first version of "write what is behind" took
the lock on memory and, still holding it, called the function that takes it again: the
watch thread would have stopped for good at the first file that fell behind. Its test
hung and it was corrected before anything else used it. And the first version of the
install fix moved the whole of step 3 behind the stop; a test showed that a data
folder that cannot be set aside then failed only after the service had been stopped.

*Looked at and left as it is.* A failed apply whose put-back also fails keeps an entry
that names what was asked, and the watch may next close it as dropped because the
control reads something else. Every value concerned is within factory limits, a raised
one is the safeguard's, and both incidents are recorded. An entry for a foreign removal
replaces an older closed journal of the GPU: only history is lost. A cap put back at a
stop before the first discovery: the next full start does it.

*Left open after this round:* the temporary name shared between processes (above);
that an elevated .NET window can be influenced through the user's environment (a
native helper is not designed); the open journal that the ways out close under
another name than `remove_override` would; a first run under an override can be
unrecorded for up to a minute when its first save fails; in the rare case that a
client applies something in the seconds between install's new data folder and the
service's stop, on a service that had started without being able to read its journal,
the journal the service then wrote is kept and the entries of the copy set aside are
not merged into it. The owner's choices and the runs on the real machine are as
listed in "What is still open in the override and the adapter budget".

Tests after all of it: 2,545 Rust tests (5 ignored) and 261 and 588 in the window (849), on 2026-12-02. The engine's, the service's, the command line's and the platform crate's tests then passed 24 loaded runs each (six copies at a time; 42 copies at once ran this machine out of memory and proved nothing). The release programs are built; the window is unchanged since its last publishing.

### The fifth round (2026-12-02): an audit of the whole contract, and what it found

The owner asked for the work to go on. Three things were done: two points the fourth
round had left open, an audit of every open statement in this document, and what that
audit found that could be built without the owner and without the machine. Where an
earlier section says "left open" about one of these, this section is the newer word.

**Two points the fourth round left open.**

- *A first run under an override is recorded as soon as it can be.* When its record
  could not be saved at the start of the service, the save was tried again only once
  discovery had had its minute. It is now tried at every tick of the watch from the
  start (`Engine::record_first_runs`), and nothing else is decided that early: a
  journal that no longer comes to "begin the first run" is left to the decision at
  the minute.
- *The ways out say what they found of an open override.* The offline removal, Safe
  Mode and uninstall closed an open journal as `removed`, `removal_pending` or
  `removed_in_safe_mode` even when the key no longer held every value as written.
  With somebody else's bytes under one of this app's names, the journal then said the
  override was gone while a value was still in the key under its name; after a
  restart the service could report "removal pending" for good. They now do what
  `remove_override` does when it is the first to find it: what is still byte for byte
  this app's is deleted, journal first, and the journal is closed as
  `removed_externally` with what was found (in the words the service uses, and by
  whom), what was deleted and what was left alone. With every value gone already (a
  user who deleted them in the registry editor, as Help says can be done) nothing is
  deleted and the journal is closed with what was found; in a later run of Windows
  the report still says that a restart is needed, because the driver may hold what
  somebody else deleted. A deletion that fails leaves the journal open with the
  deletion and that closing owed, and the next start of the service finishes it the
  same way. Not in the removal after a failed reload, which closes as `reload_failed`
  as before. **Decided by the lead, for the owner to reverse if wanted:** in Safe
  Mode too such a journal is `removed_externally` and not `removed_in_safe_mode`;
  the latter now means that the override was whole.

**The audit.** A reader who had written none of the code went through every "left
open", "not built", "not yet", "follows" and the like in this document, about three
hundred statements, and checked each against the code and the later sections. About
110 were closed by code that exists. About thirty sentences were wrong today; those
that describe the present were corrected in place on this date, each after the lead
had checked the claim against the code (they carry "as built", "since" or the date in
brackets). The dated accounts of single slices were left as the history they are; of
those the audit found closed further down: no "restart needed" after a removal of
somebody else's values (closed by `load_needed`), "nothing seen from an elevated
window" (an elevated write, its removal and the proof are recorded since),
`reload_driver` refused after `unexpected` (accepted, and pinned by a test), and
most of the list "Not known until tried on hardware" (rounding, the version's byte
order, a maximum alone being enough, what a policy write and a target write do to
each other, the envelope at a restart, the controller at a start of the service).
One test that failed once on 2026-11-27 "and is not explained" is probably the save
that failed under another handle, found in the third review; that could not be
shown.

**Built from the audit.**

| Finding | Was | Now |
|---|---|---|
| The window never showed the CPU's cap: it had the DTOs and nothing else. A cap set from the command line, one the budget holds, and worst a cap that could not be put back (the CPU stays slowed down after the app let go) were invisible to a user who has only the window | "The window gets it with the budget's page" | built: `get_cpu_cap` and the `cpu_cap` event in the client, and a block "CPU frequency cap" at the top of the Budget page. One line when there is no cap and no incident. Otherwise: the megahertz, who holds it, the plan and what it holds, what clearing puts back, the classes Windows has no setting for; `put_back_failed` first and in the caution colour, with the plan the service names, the service's sentence and what to do. **The window sets and clears no cap**, as "What the page never does" says. An older service, no connection and a refused read are one quiet line each |
| A start-up apply's record left "in progress" by a service that ended inside its two minutes, while Windows ran on, stayed so for the rest of that run whatever the user did; the boot guard tripped at the next start of Windows although the machine never went down | read from the code, not tested | fixed: at the next start of the service in the same run of Windows the record is settled as stopped when that start's recovery found the apply's journal entry and dealt with it; taken up again, with its two minutes counted from nothing, when the journal still holds its values; left in progress, for the boot guard as before, when its values were gone before that run ended. **A record from another run of Windows is not touched** |
| A change that marked a raised profile for start and changed its values at once unmarked the other profiles of that GPU model and then lost its own mark: nothing was applied at the next start, without a word | "leaves no profile of that model marked" | fixed: the others keep their mark when the new one is lost, and the profile's `state_detail` says why and what to do, on the existing field (the command line now prints it for `untested` too) |
| A shutdown of Windows while the engine had closed its hardware for an adapter's restart left a raised limit's journal entry; the next start took it for a crash, failed the profile and set a kept one aside | "what is applied stays in the journal" | fixed for a shutdown: the entry is closed with an incident `dropped` that says that nothing was put back and that the value goes with the driver; a profile on trial is untested again, a kept one stays kept with its mark. **Not at a stop of the service alone:** the adapter that restarts may be another GPU's, and the value is then still in force when the service is gone, so the entry stays for the next start's recovery |
| One crash under a raised start-up apply was set aside twice, by recovery and by the boot guard, with two incidents | left open | fixed: the boot guard sets nothing aside again that this start's recovery set aside for the same apply, and says so in one line |
| The hold did nothing for as long as the driver's key could not be read: the status was then `unknown` (an open journal) or `none` (one closed as `removed_externally`) | raised in the second review, not carried forward | fixed: with the key unreadable the hold goes by what the driver reports alone, as in `removed_externally`: the power limit is held at factory while the driver reports exactly the board power maximum this app wrote. A hold that then keeps failing deletes nothing (nothing can be deleted from a key that cannot be read) and says so |
| The CPU cap's watch said nothing while it could not read the power plan: a cap nobody was watching looked watched | left open | fixed: the log says so once for each cause, and once when the plan can be read again |

*Decided in building these, for the owner to reverse if wanted.* Who holds a cap is
not on the wire (the journal's account stays in the service, and an account's name
is nothing for every user of the machine to read): the window says "the adapter
budget holds it" whenever the budget is on, "the measurement under way set it" while
a calibration holds a cap, and otherwise "set by hand", from the service's own rules
(while the budget is on it owns the cap, and it is not switched on over a cap set by
hand). The block stands at the top of the page, outside the budget's cards, so that
it shows when the budget cannot be read. The page's "Read again" reads the cap too.

*Found by the window's builder and not the window's:* the tuning page's "set aside"
line stays after the profile is kept again because the service never clears an
incident; it only replaces one. Left as it is; a test pins that the window follows
the state.

**Still open after this round, from the audit.** Each was read from the code by the
auditor; those marked (checked) the lead confirmed.

*Could be built against fakes, without a decision:*

- Discovery is not repeated on resume from sleep (checked: the service accepts stop
  and shutdown only). Whether a resume leaves stale vendor handles can only be seen on
  the machine, so it was not built blind.
- `budget.json` that cannot be read shows as "off, nothing stored" in both clients;
  the state has no field for it. (Since the fourth round the file is read again every
  five seconds and the log says so.)
- The memory clock offset is read by nothing.
- The generic backend builds its GPU ids from the enumeration index and reports no
  driver version, so its baselines never get a new key on a driver update; the NVIDIA
  key mixes two formats of the driver version when it falls back.
- A second cap that fails part way and whose put-back fails too can leave a class at
  the first cap (the journal's entry keeps only the newer value).
- Clients check the pipe's owner and not the service program behind it; LocalSystem's
  privileges are not trimmed; connections that have not identified themselves are not
  counted per account.
- Smaller: a calibration whose process dies leaves no outcome; an owed deletion at a
  start with the GPU missing waits for the GPU; reports and baselines count a partly
  removed closed journal's own values as somebody else's; the record of a proof does
  not say that it went the long way; `override reload --yes` sends again after a lost
  answer; the thirty seconds' removal sends no `override` event; an unreadable store
  of proofs counts as no record; the compatibility report has no baseline notes; the
  window's two copies of the settings go stale until it reconnects; a change of a
  GPU's limit while the budget is off publishes no event; the window's size limits
  for a firmware image are not tied to the service's; four wrappers around the
  performance counters do the same thing.
- Two reviews are still owed: the engine's locking under many readers, and the
  buffers of the V/F curve.
- From the fourth round, unchanged: one temporary name shared by two processes that
  save the same file (the only overlap left is the offline removal run beside a
  running service, where the larger question is two writers of one journal, which
  ends safely: the values are gone and the journal is closed, under one name or the
  other); the elevated .NET window and the user's environment variables; the journal
  not merged in a rare case of install.

*Wait for the owner:* whether a control whose write failed may be tried again
without a restart of the service, and whether the service may set an unreadable
tuning journal aside (both to be settled before clocks or voltage are applied);
whether a profile on trial at an orderly shutdown is recorded as that and not as
failed; what validation (milestone 3) is and what "passed" means; fans; whether
discovery wakes a resting GPU, keeps waiting, or retries only the GPUs that are
awake; whether the window holds back its reads for a resting GPU; history graphs on
the dashboard; whether the window may set or clear the CPU's cap; whether a tuned
GPU may sleep; whether every device problem code deletes an override that is not yet
kept; whether install removes the staged copies; and the roadmap (AMD and Intel
backends, .NET 10 and the MSVC toolchain, code signing and a pinned hash, an
installer, the overlay). And the two the lead decided in the fourth round: Safe Mode
deleting what a partly removed override left, and the wider hold.

*Only the machine can tell* (grouped): install's narrowing of the program folder and
`stage --from` for real; what a restart of Windows, Fast Startup and a resume do to
the driver, the vendor libraries and the service; the idle GPU in hybrid mode; the
CPU's cap across a plan change, a killed service and a restart, and on Windows 10
and other processors; the calibration's and the guard's cases on a real battery; the
override under combined load, in Safe Mode, across a driver update and with a reload
that fails; the boot guard tripping; the window's pages in the real window, elevated
and not.

Tests after all of it: 2,571 Rust tests (5 ignored) and 265 and 609 in the window (874), on 2026-12-02. Under load (the test programs of the engine, the service, the command line and the platform crate, 24 runs each at 64 threads, six copies at a time): 95 of 96 runs were clean. One run of the platform crate's tests failed in a test this round did not touch, which reads the machine's real power plans: with 384 threads asking at once, Windows answered one `PowerEnumerate` with the error 1702 (an RPC binding error). The code hands such an answer on as an error, and the cap's watch reads again at its next look; nothing was changed for it.

### The sixth round (2026-12-02): leftovers from the audit's list

The owner asked for the work to go on after the fifth round was committed and pushed
(the source is in a private repository on GitHub since this date; the owner has since
made it public, see "Product"). This round took
ten items from the fifth round's list "could be built against fakes, without a
decision". Each was first shown by a test that failed, by the lead or by one of two
builders; where the list above still names one of them as open, this section is the
newer word. **All of it is tested against fakes only; none of it has run in the
installed service.**

| Item | Was | Now |
|---|---|---|
| The record of proofs (`proofs.json`) that could not be read counted as "no record": with the file damaged or held, the plan of the proof had no blocker on a GPU model where the proof had **failed**, so it could have been run again there | "counts as no record" | fixed: while the record cannot be read, every plan, the proof's included, is blocked and an apply is refused, with the sentence "the record of proofs cannot be read (...), so it is not known whether a proof failed on this GPU model, firmware version and driver; GPUTuner writes no override here, the proof included, until it can be read". Every read is fresh, so a later read that succeeds puts it right. A file that is not there is still no record. A verdict was never saved over a record that could not be read (checked, and pinned by a test). The blocker goes out under the id `proof_failed`, because the wire has none of its own and `proof_needed` would make the window suggest the proof; both clients print the service's sentence for it |
| `gputuner override reload --yes` read no state before it asked, so after a lost answer it asked again: a second restart of the display adapter | "not covered" | fixed: it reads the state first on its own connection (a read that fails sends nothing). After a lost answer: under way, it waits; ended, it says what came of it from the state and asks for nothing; still as before, the request never arrived and is sent once more |
| The removal after a reload that did not bring the GPU back in time sent no `override` event | left open | fixed where it can be: an engine that is open and has the GPU (it came back, not well) sends the state afterwards, once. A closed engine, or one without the GPU, has no state to send: its clients read afresh when a new engine is taken into use |
| A deletion owed on a journal closed as `removed_externally`, with the GPU not found at a start, was passed over without a word | "waits until the GPU is found" | fixed: it is decided and logged as for an open journal. Nothing can be deleted without the GPU, so the deletion stays owed and is made when the GPU is found |
| The compatibility report and the baseline's judgement took what a partly removed override left in the key, byte for byte this app's, for another tool's values | "go by the open journal alone" | fixed: the report says "Power-ceiling override values left from an override of GPUTuner's that was partly removed are in this GPU's driver key; they are GPUTuner's own, not another tool's, and removing the override deletes them", and a baseline taken under them is judged as one taken under this app's own values |
| `budget.json` that could not be read showed as "off, nothing stored" in both clients | the state had no field for it | fixed: the state carries `file_unread` with the reason (absent when all is well and from an older service). The command line and the window say "not known", that the stored numbers are not lost, that the file is read again by itself, and not to enter or measure them again; the window's switch, measurements and edit boxes are disabled meanwhile. Every change was already refused while the file is unread, and the file's bytes stay as they are (checked, and pinned) |
| A second cap that failed part way, with its put-back failing too, left a class at the first cap after the next start | the journal's entry kept one value | fixed: the entry keeps the earlier values of this app's until the new cap reads back whole (`earlier_mhz`; an older journal reads as "only the one value"), and every put-back and the watch go by all of them |
| A GPU's limit changed while the budget is off sent no `budget` event, so the page's "what would hold" figures went stale | left open | fixed: the figures are worked out again when a GPU's sample shows another limit in force than the one read last, and the state is published when they changed, once. **Never because time has passed:** the builder's first version read every GPU's controls every ten seconds while the budget was off, which would have kept a GPU that could rest awake on every machine that has the numbers stored; the lead took that out in review, and a test pins that nothing is read without a change |
| A calibration whose process died left no outcome | left open | fixed: a run is stamped in `budget.json` before it starts (a stamp that cannot be written refuses the start), and a start of the service that finds a stamp records "ended because the service stopped without ending it", with the time, and clears it. The cap is put back by the cap's own start, as before |
| On the generic backend (every GPU without a vendor backend: AMD and Intel today) a GPU's id ended in its position in the whole list of adapters, and Windows lists the adapter that drives the primary display first: on a machine with two GPUs the id changed with the graphics mode, and the GPU's baseline and settings were lost with it | "stable ids" on the roadmap | fixed for GPUs of different models: the id's last part counts only the adapters of the same model before it (`model_indices`). Two GPUs of one model are still told apart by their order; that needs their bus addresses, which this backend does not read. **A GPU whose id ended in another number than 0 gets a new id once, and its baseline is taken again** |

*Left open by these.* While `budget.json` cannot be read, "forget what was learned"
answers "none is learned" (it writes nothing), and a new adapter rating cannot forget
the limit learned for the old adapter, which is in the unread file (it only ever
lowers the limit). **There is no way out in the app for a `budget.json` that is
damaged for good:** somebody has to delete or rename it in the data folder by hand;
what the app should offer is the owner's to say. The command line's "read again by
itself" is not exact for the in-process engine, which reads the file again at the
next command. When the outcome of a run cannot be written, memory forgets the stamp
and the file keeps it, so the next start records "stopped without ending it" for a
run that ended. A start in Safe Mode leaves a stamp for a later start. While the
budget is **on**, the clamp reads every GPU's controls every ten seconds as before;
whether that keeps a resting GPU awake belongs to the idle GPU's measurement on the
machine. The window's handling of the two new sentences (the blocker and the report's
finding) was not looked at in the app: it prints the service's text for both.

*Still open from the fifth round's list, unchanged:* discovery on resume from sleep;
the memory clock offset; the generic backend's driver version and the two formats in
the NVIDIA key; clients checking the service program; LocalSystem's privileges;
unidentified connections; the record of a proof not saying that it went the long way;
no baseline notes in the compatibility report; the window's two copies of the
settings; the firmware image's size limits in two places; the four wrappers around
the performance counters; the two reviews owed; and everything under "Wait for the
owner" and "Only the machine can tell" there.

Tests after all of it: 2,587 Rust tests (5 ignored) and 266 and 610 in the window (876), on 2026-12-02. Under load (the test programs of the engine, the service, the command line and the platform crate, 24 runs each at 64 threads, six copies at a time): 96 of 96 runs were clean.

### The seventh round (2026-12-02): the two reviews that were still owed

Three reviews had each named what no reviewer had covered. Two readers who had written
none of the code took those: the engine's and the service's locking under many readers
with the reload of the display adapter followed as a whole, and every buffer handed to
the vendor's libraries and to Windows. Neither ran anything. Each finding was then
shown by a test before code was changed. **All of it is tested against fakes, and the one test of the vendor's libraries reads only.**

**The locking and the reload.** Sound, among much else: no two paths take two locks in
opposite order (`tuning_gate`, then `settings_gate`, then the slot; `tuning_gate`, then
the tuning operation, then `journal::lock`, then the engine's `live`; the budget's
operation, then the cap's); the fourth round's pattern (a guard that lives through a
statement whose body locks again) is nowhere else; the handler for a stopping adapter
takes no gate; events are sent without waiting; every guard taken with `try_` leaves
its work owed for the next look; a lock a panic poisoned is taken all the same, and a
change writes its file first and swaps memory in one step. Found, each shown by a test
that failed:

| Finding | Was | Now |
|---|---|---|
| **A reload that did not happen was judged as "the override does not work".** The check after a reload could not tell "the driver never reloaded" from "the driver reloaded and ignored the values": where Windows answered an error that may or may not have restarted the adapter, or the record of a reload could not be taken back, the next engine found the maxima at factory, deleted the values, closed the override as `ineffective`, and **for the proof recorded "failed" for that GPU model, firmware version and driver, so that no override was ever written there again** | "the check is made at once" | fixed: the reload's record says how the restart is known to have happened (`restarted`): Windows answered that it restarted the device, or the adapter watch saw that instance stop, go or arrive after the restart was asked for. A check that finds every touched maximum at factory with a restart **not known to have happened** makes no verdict, records no proof, deletes nothing and takes the record back; the override stays `written`, and the log says that a restart of Windows or another reload loads it. A restart known to have happened that finds factory values is `ineffective` as before, and planned values pass whatever is known. A record without the field (an older build's) reads as "not known"; such a record is only ever found by another process, which deletes the values as `removed_at_start` before any check |
| A stop of the service waited for the gate before it put the CPU's cap back. A reload in the gate (the close and Windows' restart of the adapter) or a write stuck in a vendor call could hold it past the stop's five seconds: the process ended with the cap of a calibration or of the user **still in the power plan**, until the next start, and for good at an uninstall | `end_tuning` first | fixed: the stop first marks tuning as ended without waiting (nothing new starts), then ends a calibration and puts the cap back, then settles what needs no hardware (the start-up apply's record, a first run at a shutdown, what is behind memory), and only then waits for the gate. What a change that was in flight did meanwhile (a cap it set, an engine it put into the slot) is looked at again once the gate is had |
| A reload request could work on an engine that had just been replaced: it closed the old engine and restarted the adapter while the engine in the slot was open, sampling and holding | not checked | fixed: inside the gate the request is refused when the slot's engine is not the session's ("the engine in use was replaced while this request waited ..., so nothing was restarted; connect again and ask again"), and no engine of a repeated discovery is taken into use while the service is stopping |
| A fresh engine that was closed after its discovery had read it (a stopping adapter, or a reload's close) could be taken into use on its stale quality; the watch then forgot what the adapter was closed for, and without an arrival notice the service stayed on a closed engine with no hold and no ticks | quality read once | fixed: `adopt` looks again, lets a closed fresh engine go and says why, and what an adapter is closed for is forgotten only when nothing was closed since |
| `Adapters::engine_taken` made a vendor call while it held the lock a client's reload answer needs: a call that hung blocked the supervisor and that client, with the gate held | under the lock | fixed: the list is copied, judged with no lock held, and only the entries that are still as they were are taken out |
| Nothing noticed when the thread that watches what is applied died: the hold, the two minutes' checks, the safeguard's count and the calibration's ticks ended while clients were still answered, **a raised ceiling with nothing holding it** | only the supervisor was watched | fixed: the service's tick fails the service when the watch has ended with no stop asked for (the failure actions restart it, and a start settles everything), and both halves of the watch's turn are inside `catch_unwind`, a panic in one logged once |

*Left open by these.* A stuck apply or revert that holds the engine's tuning operation
still delays the start-up record's settling at a stop (the cap and the calibration are
done before it). The second restart of an unload records no evidence; its decision
does not need it. An arrival seen only after the new engine has decided does not undo
a "no verdict": the user reloads again. **How often Windows answers an error for a
restart it did make, or did not make, is not known, and neither is whether the adapter
watch's notices always come: only the machine can tell whether a reload now ends in
"no verdict" where it used to pass.** Not covered by this reader: the adapter watch's
own threads, `secure_dir`'s locks, the pipe's read and write locks, the NVIDIA
backend's own lock under many readers, the idle gate, the budget's clamp and guard
from the inside.

**The buffers.** Sound: every NVIDIA buffer's size against the version word written
into it, the highest index read against each buffer, an exact length and version
required by every decode, the three writes as true read-modify-writes; and on Windows'
side the battery's and the device's structures, every registry length in bytes or
characters as its call wants, the token's group count multiplied with a check, and
the security descriptors' lifetimes. Found:

| Finding | Outcome |
|---|---|
| Each set of the vendor's libraries unloads NVAPI and shuts NVML down when it goes, and a repeated discovery has a second set alive beside the engine's: if the libraries did not count their users, the set that goes would take the other's away, or tear it down under a call | **Tried, reading only, and it does not happen:** with two sets loaded, the one that goes leaves the other answering, in either order, for NVAPI and for NVML (`a_set_of_libraries_that_goes_leaves_another_set_of_the_process_in_use`). Nothing was changed. **This rests on the driver's behaviour**, and the test is its pin on whatever driver the tests are run on |
| A count Windows fills in for an array of performance counters was used to read the buffer without being compared with it (the GPU's counters and the CPU's energy meter) | fixed: more items than the buffer holds is an error |
| A SID inside an access-control entry was checked for its header, not for ending inside the entry | fixed: an entry whose SID claims more sub-authorities than it holds is malformed |
| A removal notice could close a handle while the worker was giving it to Windows for a registration | fixed: the worker closes it and releases the registration when it is done, as at the end of the watch |

**What rests on a layout of the vendor's that nobody here can check** (the reader's list, kept for the
record): every NVAPI function id, signature and status code; the V/F curve's field offsets, base, stride and
mask, the sensors' offsets and the platform packet's, which are pinned only by tests built from the same
constants and not by bytes captured from a driver; NVML's structure sizes. Not covered by this reader: the
crates' examples, most of `secure_dir/store.rs` beyond its unsafe calls, `safe_mode.rs` and `thread_priority.rs`.

*Looked at and needing nothing:* the window's "two copies of the settings" (above, in
the fifth and sixth rounds' lists) cannot lose a setting: each setting is written by a
call of its own, and each page shows only the one it writes. A copy is stale only
when another program changes a setting while the window is open.

*Still owed after this round:* a review of the C# clients, and of the parts the two
readers name as not covered. Everything under "Still open" in the sixth round stands.

Tests after all of it: 2,604 Rust tests (5 ignored) and 266 and 610 in the window (876), on 2026-12-02. Under load (the test programs of the engine, the service, the command line and the platform crate, 24 runs each at 64 threads, six copies at a time): 96 of 96 runs were clean.

### The eighth round (2026-12-02): the window, the remaining threads, and a driver update that really happened

**The two reviews this round.** Two readers who had written none of the code read the C#
window with its client library, which nobody had reviewed, and the threading of the parts
the seventh round's reader had named as not covered. Neither ran anything. Every finding
was shown by a test that failed before code was changed, by four builders in separate
files.

**The window.** Sound: the pipe's owner is checked on the connected handle before
anything is sent or believed, and an elevated window trusts only SYSTEM and
Administrators; frames are bounded; no request is sent twice and an unanswered write
is never sent again; every warning of a plan is asked one at a time and acknowledged
by its id; the last question names the values and what to do if Windows does not
come back; Keep stays off while the state names a wait. Found:

| Finding | Now |
|---|---|
| **A plan checked for one GPU could be shown, and written, for another:** with the answer still under way, selecting another GPU left the first one's plan under the second one's name with "Write" enabled; the request then carried the first GPU's values and acknowledged warnings to the second (the service plans again before it writes, so on a machine with one NVIDIA GPU the harm was a false display) | a plan is kept and shown only for the GPU the page shows, wherever it is set or read, and a request is built only from the plan shown |
| An event the window could not use ended the window: a system sample without its sample, a wait until Keep too large to be a time, and (found by a test that pushed 1,404 damaged events through the pipe) a battery rate whose absolute value overflows | an event that cannot be used costs that event; every handler runs inside a guard; an exception on the UI thread shows one caution line above the status bar and the window goes on |
| A number of 26 digits in a ceiling box overflowed before the "far too large" check | the size is checked first |
| A reply without `ok` or `result` left its request waiting for ever, and "Export compatibility report" had no limit | the request fails by itself; the export has fifteen seconds |
| Answering every question of a write could end without a word when the connection or the plan had changed meanwhile | the page says that nothing was written (or removed, or changed) and why |

**The threads.** Sound: the adapter watch frees a context only after its
unregistration succeeded, never unregisters inside a callback, calls Windows with no
lock held and closes no handle twice; the idle gate can keep a GPU awake by mistake
but never resting; a client that stops reading costs only its own connection, for
five seconds; every change and every pass of the budget takes its operation, file
first and memory after. Found:

| Finding | Now |
|---|---|
| **A write of the platform's power target held the libraries' lock through its wait of one to two seconds**, and a close does not queue for that lock: a stop of the adapter announced during it could find the libraries still open after the close's three seconds, which is the crash the adapter watch exists to prevent | the lock is let go after the set call and taken again for each look only; a look that finds the libraries closed ends the wait; and while a close waits, every other caller steps back, so that a close is not starved by readers. A close asked for in the middle of the wait took 1.9 s on the old code and returns at once now. **The calls made, their order and what is written are unchanged; only the machine can tell that the write behaves as before** |
| A close that was not in time was never asked again when the adapter had gone, against `close_hardware`'s own words; and reads for clients reached the libraries of a driver being torn down | the engine says whether every backend closed; `gone()` and the close of fresh engines close again while one has not; `power` and `report` ask no backend on an engine that was asked to close. **Left open:** `get_controls` and `get_override` still reach a backend that did not close, because the clients' wait during a reload reads the override's state from a closed engine |
| A second close of an engine waited for the first without a limit | it has the same deadline, and answers "not in time" |
| **A vendor call was made with the budget's operation held**, and the stop took that operation before it looked whether a calibration was under way: a read that hung kept the stop from putting the CPU's cap back (the seventh round's finding, by another way) | the GPUs' limits are read before the operation is taken and only stored under it, on every path; the stop's first step is one look at memory |
| The stop that abandons its threads called a backend through the budget's state, although it says it reads memory only: a stuck driver could keep the process from ever exiting | it reads memory only |
| "Forget what was learned" and a new adapter rating kept the guard's evidence (the sag a second one is paired with, the watch on the charge): a limit could be learned again within seconds, from before the forget | a forget forgets the evidence too; settling starts again only when a limit changed |
| The budget's own work read the controls of every GPU, a resting one included | a GPU the idle rule says is resting is not read by `get_budget`, a publish or a pass; what was read last stands, or "not known"; only a switch-on and the start of the CPU's calibration wake one |
| One failed creation of the next pipe instance stopped the service | the connected client is held, the others are served on, and the creation is tried again; 25 failures in a row end the service as before |
| A panic in a session outside its guard, or an event stream that ended by itself, left a client connected and never answered or never told | the client is dropped on every way out and connects again |
| The adapter watch could keep a handle to an interface that had gone, if the removal fell between the worker's opening and its recording (suspected by the reader; shown on the state alone) | removals are counted per adapter, and an opening made across one is refused; the next arrival opens again |
| The log's rotation dropped waiting lines while another program held the older log open; every save in the process waited for every other | the rotation waits as a save does, and failing that the log grows on, bounded; saves are serialised per file name |

*Not built, on purpose:* running the libraries' unload on a helper thread with a
limit. It changes how the real libraries are called, and bears on two sets of them
being alive at once; it needs the machine. *Left as it is:* `pace::decide` overflows
on a pace of `Duration::MAX`, which no setting can produce; the test of a session's
panic uses it.

*(Read in the ninth round, below.)* *Still owed:* the reader of the window did not reach the budget's, the CPU cap's
and the power limits' texts in depth, the profile calls beyond a first look, or the
XAML beyond the override page. The reader of the threads did not reach the budget's
`run.rs` and `curve.rs`, or real timings on hardware.

Tests after all of it: 2,625 Rust tests (5 ignored) and 271 and 638 in the window (909), on 2026-12-02. Under load (the test programs of the engine, the service, the command line and the platform crate, 24 runs each at 64 threads, six copies at a time): 96 of 96 runs were clean.

### The ninth round (2026-12-02): what a sleep does, the window's other pages, and the calibration's runs

**Three reviews.** Three readers who had written none of the code, and ran nothing:
what a suspend and a changed clock do to everything that counts time or keeps a
handle (asked by nobody before); the window's pages the eighth round's reader had
not reached; the calibration's runs and the files no reader had opened. Each finding
that was built was first shown by a test that failed, by four builders in separate
files and by the lead.

**The clocks, as Microsoft documents them** (learn.microsoft.com, "Acquiring
high-resolution time stamps"): `QueryPerformanceCounter`, which is Rust's `Instant`
on Windows, counts the time a machine spends in standby, hibernate and connected
standby. `QueryUnbiasedInterruptTime` (this app's `AwakeInstant`) leaves out "sleep
or hibernation"; its page does not speak of Modern Standby. Most of the service's
waits are added up from their own nominal waits (the two minutes of a start-up
apply and of the override's check, the wait until Keep, the discovery's minute), so
a sleep can only lengthen them; the idle gate counts passes; the watchdog already
used the awake clock. Sound as well: no stored time decides anything by being
compared with now (a clock set back or years forward changes sentences, not
outcomes), nothing unwraps a difference of wall-clock times, and the mark of a run
of Windows is the System process's creation time, which neither a changed clock nor
(by "Distinguishing Fast Startup from Wake-from-Hibernation") a Fast Startup moves,
so that a shutdown with Fast Startup rightly does not count as a load of the driver.

| Finding (a suspend) | Now |
|---|---|
| **The drain guard made a proof of readings from both sides of a sleep, and stored it.** A sag ends, the lid closes inside the two minutes' watch on the charge, the laptop is carried unplugged and woken on mains at a lower charge (or its charge drifted down on mains overnight under a charge limit): the first reading counted as "the charge fell", and a lower total draw limit was written to the numbers' file, where it held the machine down until forgotten by hand. The resting voltage from before the sleep likewise made a false sag of the first load after it; a sag under way carried on across the sleep; two sags, one on each side, paired | two readings more than 20 seconds apart are not one series: the guard forgets what it watched, ends a sag under way unjudged with its trim, learns nothing, says so once ("no readings came for ... so what the drain guard watched before is not counted ...") and settles as after coming onto mains. A reading earlier than the one before is treated the same. The watch on the charge can no longer be counted after its end, whatever the order of the steps. A stored limit is not touched. A model test with random sleeps, stalls and a clock stepping back pins that no proof spans a gap |
| A calibration of the CPU across a few seconds of sleep could complete a point from one reading taken after waking, averaged by the meter over the time asleep, and store the curve | a run that nothing looked at for more than three seconds ends with nothing stored ("no reading came for N s (the machine may have slept, or the service was held up) ... Start it again"), the cap put back; a point is never completed from fewer than three readings; the reserve's measurement has the same rule. **The price:** a change that holds the service for more than three seconds during a calibration ends the calibration |
| The thirty seconds a GPU is given after a restart of the adapter ran on the clock that counts sleep: a lid closed inside them had the override's values deleted at waking, or the adapter restarted a second time, before discovery had run | counted in time awake |
| Suspected, and only a Modern Standby machine can show it: the watchdog's first look after the process was held off for long could find the sampler's last pass older than thirty seconds and fail the service | the watchdog judges the sampler only against time in which it ran itself: when its own last look is more than five seconds old the allowance starts again, logged once. A sampler that hangs while the watchdog looks is found in the same thirty seconds |

**Not built, because each rests on what a driver does across a suspend, which nobody
has seen:**

- If the driver comes back from a suspend without the values this app applied, the
  first look afterwards judges it as values that dropped: a profile on trial becomes
  `failed`, a raised one is set aside and marked `suspect`, a start-up apply inside
  its two minutes stays "in progress" and trips the boot guard at the next real
  restart, and a kept profile is not applied again until Windows boots for real,
  which with Fast Startup may be never. Telling a suspend apart afterwards needs no
  notification (the difference of the two interrupt times grows by exactly the time
  suspended); what to do then (record "lost to a suspend", apply again) is the
  owner's, with "whether a tuned GPU may sleep".
- The hold removes an override after three looks in a row in which the power limit
  cannot be written or read back: about fifteen seconds. Whether a driver refuses
  writes that long after a resume is not known.
- Whether Windows stops and starts services at a shutdown with Fast Startup is not
  documented. If it does, the service is told "shutdown" and writes nothing ("the
  values go with the driver"), the driver keeps them, and the next start in the same
  run of Windows finds them, puts them back and marks the profile `suspect`.
- A sleep inside a two minutes' window followed by a battery that runs flat reads at
  the next cold boot as a crash under the values (a profile `suspect`, a first-run
  override deleted). It errs to the safe side; only a power notification before the
  suspend could tell it apart, and the service accepts none.
- Smaller, left: the three seconds' settle after an adapter's arrival and the limits
  of a stop are on the clock that counts sleep (a sleep inside one shortens it;
  nothing is deleted by that); the governor's window and its "no reading for 10 s"
  mix readings from both sides of a sleep into one trim or one letting go, which the
  next readings correct; a client's connection is dropped at waking when its idle
  or write limit ran out asleep.

**What would settle the first three on a real machine** is in the owner's hands and
is asked of them: a few minutes of sleep with the override on trial, and one shutdown
with Fast Startup, each followed by a read of the service's state.

**The window's other pages.** Sound: the tuning calls (what is sent is what was on
screen at the click; answers for another GPU or connection are dropped), the
sliders' grid against the service's, the questions before going above factory, the
profiles' re-checks, every number formatted and parsed with the invariant culture,
and every binding path in the XAML. Found:

| Finding | Now |
|---|---|
| **In the real window the budget page could not switch the budget on, start a measurement or forget a learned limit.** The question those four buttons ask was never given to the page by the main window, and a question nobody can ask read as the user's "no": each click said "Not switched on. Nothing was sent." Every test passed, because the tests gave the page its question themselves. In the product since the page was built | the main window gives the page its question; a test builds the real main window and fails when any question, file chooser or callback a page leaves to the window is unset (14 named members reached); and a question that cannot be asked says "the window could not ask its question, so nothing was sent" |
| "Save as profile" did nothing and said nothing when there was nothing to store (a GPU whose temperature limit cannot be changed, nothing applied, no slider moved) | the button is off and a line under the box says why |
| An answer to "read again" could be shown over a newer event (the end of a measurement), leaving the page at "Measuring..." with Measure and Switch on disabled until the next event | an answer an event overtook is not shown; after a change the budget is read once more |
| The window took a system reserve up to 1000 W and said so; the service takes 2 to 150 W. No input error said that "." is the decimal point, so "65,5" was refused without a reason on a Windows that writes a comma | the window's bounds are the service's, pinned by a test that reads the service's constants; the errors name the decimal point |
| A reply to "save the rating" without its settings threw out of the button's handler | it is an answer that could not be read: the page says the outcome is not known and reads again |
| "Switch on" sent its request although the figures its question named had changed while the question stood open | nothing is sent, and the page says the figures changed |

**The calibration's runs and the unread files.** Sound: two starts at once; every
other way out of a run (cancel, a stop, a change of power, a missing reading, a cap
by hand, over time, a waking GPU) stops the load and clears the cap; the curve's
arithmetic (medians, clamped interpolation, no NaN past the meter); the stored
falling curve is read flattened; a save writes a temporary file, flushes it and
renames it over the old one, so one of the two is always there; Safe Mode's removal
deletes only values an open journal of this app's recorded byte for byte; none of
the examples writes anything. Found:

| Finding | Now |
|---|---|
| **A raise that was refused before its write left the calibration's cap in the power plan.** With the user's own maximum processor frequency in the plan (say 3000 MHz), the step to 3500 was refused, the run ended, and its cap of 3000 MHz stayed in every class, one that had none before included; every later calibration and the switch-on were then refused for "a cap applied by hand" that the user had never set. The same by any other refusal before the write, then with a low cap left | whether the cap is the calibration's is decided by its journal entry's account alone, so every way out puts it back; where the put-back itself fails the outcome says so and what puts it back. A raise above the plan's own cap ends the curve there, well: above it the plan binds, and what was measured is stored if it has three points |
| The load ended only when the service's watch thread said so; behind a gate held by a call that hangs, every core stayed busy with nothing checked | each load thread also stops by itself ten seconds after the run's limit, and the next look ends the run saying it was not being watched |

*Read and left, with the reason.* On a machine with more than 64 logical processors
the load covers one processor group only and every curve is refused as too light a
load: no machine with a battery has that many, and the budget is for machines with
one. Safe Mode is told by one Windows call whose failure would read as "not Safe
Mode"; that call does not fail in practice, and a second sign was not added blind.
**For the owner:** nothing ties the stored curve, reserve and CPU minimum to the
machine they were measured on, so a disk image copied to another model carries them
along; whether to stamp them with the machine's and the processor's names, and
treat a mismatch as "not measured", is theirs to say.

**The lead's own change: a close that was not in time stays owed.** The eighth round
left open that `get_controls` and `get_override` reach a backend that did not close
within its limit. Refusing them would break the clients' wait during a reload. So
the NVIDIA backend now remembers that a close was asked for: whoever next has the
libraries' lock, the close itself or an ordinary call, closes them before anything
else, and answers "the graphics adapter is restarting". The one call that can still
be inside a library after a close was asked for is the one that was in flight. The
order of closing and what is called are unchanged; **an unload can now run on a
caller's thread, and only the machine can tell that this is as good as on the
closing thread.** Still without a limit: the unload itself.

**The owner's judgement of the window (2026-12-02), recorded as work of its own.**
After using it: "it definitely felt like 'AI Slop'", meant of "the aesthetic. The
way information was presented, felt very convoluted", not of bugs or features; the
app should be "easier to use, and easier on the eyes", and this "doesn't need to be
a top priority for now". Nothing of this round answers it. No reviewer so far was
asked how a page reads to a person; every round added sentences.

**What the repeated runs of this round showed about the tests themselves.** Run more
often and on a busier machine than in the rounds before, the suites were not clean
at first, and none of it was the product's:

- Three runs of the 96 under load (with the window's tests looping beside them) each
  failed one test, a different one each time, all of one kind: the test waits for a
  state and then expects a line in the log that another thread writes just after
  that state is set (the engine a discovery had just started and that was closed for
  a stopping adapter; the idle GPU's line; the evidence of a restart). In each the
  lead followed the code: the state is right and the line comes. The three tests now
  wait for their line. **The same pattern is likely elsewhere in the tests** and was
  not swept for. A fourth set, with nothing beside it, failed one helper of the
  reload's tests three times: it gave the reload 400 ms of real time and asserted
  that the wait was still going after a new engine had come, which on a busy machine
  came later than that. This round's change of that wait's clock was looked at for
  it: the arithmetic is as before. The helper has 1.5 s now and asserts only while
  the wait cannot be over.
- The window's suites, run 22 times: once a layout test of the override page sat on
  the page's real ninety seconds and failed, and once the test host ended with an
  access violation. The first could not be repeated in 100 runs; reading every await
  found no way for the real page to miss the end of a reload while it is connected,
  and found the test's fake service keeping a reload "under way" for ever when the
  connection ended before its answer was written, which the real service does not
  do. The fake is corrected, and no test of that page can wait on the page's real
  limit any more. The access violation did not come again in 15 runs with crash
  capture; nothing of this app's code is unsafe or calls Windows except
  `ProgramPlace.cs`, which was read and is right. **Its cause is not known.**
- Found on the way and left for the owner: after a lost answer, a reload that ends
  with the removal still pending looks to both clients like a request that never
  arrived (the status is as before), so it is sent once more: one more restart of the
  display adapter than was asked for. The rule is this contract's ("The rule now, in
  the window and on the command line"); telling the two apart needs the state to say
  when the last reload ended.

*Still owed:* the window's reader did not compare the budget's, the clamp's and the
guard's sentences with the command line's word for word; the suspend's reader did
not reach the command line's own waits, the NVIDIA backend's close timing or the
window; the calibration's reader did not reach the energy meter's query, the cap's
put-back at a start or the offline removal's deletion.

Tests after all of it: 2,663 Rust tests (5 ignored) and 273 and 652 in the window (925), on 2026-12-02. Under load (the test programs of the engine, the service, the command line and the platform crate, 24 runs each at 64 threads, six copies at a time): the fifth set of 96 runs was clean, after the four test races named above were corrected; the four sets before it had 95, 95, 95 and 92 clean runs, one of the failures being Windows' error 1702 for a read of the power plan with 384 threads asking at once, as in the fifth round.

### The window's design (2026-12-02): decided with the owner

**Why.** After using the window the owner judged it by its presentation, not its
function (their words are in "The ninth round"). Asked what it was, they chose all
four: too much text, hard to find things, too technical, and plain or dated to look
at. They chose a full redesign over a tidy-up; a look that is native to Windows 11
and follows the system's light or dark mode; a sidebar on the left in place of the
three tabs; and, for the questions asked before a write, "short, with details" for
now, to be judged when it can be seen (they may yet move the long text to the
documentation). **This section binds the window from now on. Where an older section
says what a page shows or in which words, this is the newer word for the
presentation; what must be known before a write, and every refusal and outcome,
stays as the older sections have it.** The service, the wire and the command line
do not change for it.

**The rules for words.** These are the rules every page and every later change is
held to; a reviewer of the window checks them as it checks behaviour.

1. *A page shows a state and a number, not a paragraph.* A fact is a label and a
   value. A sentence is allowed on a page for three things only: a state that needs
   its reason (one sentence), the outcome of what the user just did, and a warning.
   No sentence on a page's main level is longer than about 110 characters, and no
   card holds more than two of them.
2. *Nothing is said twice on a page.* One place asks for administrator rights (the
   sidebar's foot), and a control that needs them says so in a few words beside it,
   once.
3. *Internals are in Details.* Registry value names, raw bytes, hashes, policy
   indices, masks, PCI ids, the backend's name, journal times to the second and the
   service's own long sentences are shown only inside a part the user opens
   ("Details"), never on a page's main level. Nothing is removed from the window by
   this: what a page showed before is still there, one click down, and "Export
   compatibility report" is unchanged.
4. *The service's sentences are for outcomes.* A refusal or an outcome is shown in
   the service's words, as before. A state is shown in the window's own short
   vocabulary, with the service's sentence in Details.
5. *One thing is the most important on each page,* and it is at the top, larger
   than the rest: on Overview what the GPU is doing now; on Limits what is applied;
   on Power budget whether it is on and what it holds. (Until 2026-12-03 there was
   a fifth page, "Beyond factory limits", with what is in force at its top; it is
   part of Limits now.) Each page has at most one primary button.
6. *States have four looks and no more:* fine (no colour, or the accent), attention
   (amber), problem (red), and information (neutral). Each is a word, an icon and a
   colour together, never colour alone. Orange text in the middle of a paragraph is
   not a state.
7. *Numbers are rounded for people:* watts and degrees to whole numbers on the main
   level (one decimal where a step is smaller than one), times as "3 days ago" with
   the date and time in a tooltip and in Details.
8. *A question before a write* has a title, at most three short lines (what will
   happen, what it costs, how it is undone), the values that will be written where
   the older sections require them to be named, and what to do if Windows does not
   come back where they require that; then "More details", closed at first, which
   holds the full text the question had before. Cancel stays the default. No fact an
   older section requires before a write is dropped; it is in the short lines or in
   the details.

**The pages.** A sidebar of about 240 pixels (icons only when the window is
narrow), with the GPU picker at its top, the pages below it, and at its foot the
connection to the service, the one "Run as administrator" control, "Export
compatibility report" and the version. Each page has one job:

| Page | Its job | On its main level | In Details |
|---|---|---|---|
| Overview | what the GPU and the machine are doing now | the GPU's name and one state word; the live readings as large numbers with their limits (power, temperature, load, memory, clocks, fans); the power source and battery; at most three "needs attention" bars, one line each | the GPU's identity (vendor, firmware, driver, ids, backend), the baseline's findings, unverified hardware, why a resting GPU is kept awake |
| Limits | change what the GPU is allowed, above the factory maximum too, and what the processor's groups of cores are allowed | one row per limit that can be changed: name, slider, value; under them a caption "Processor" and one row for each group of cores; what is applied and whether it is on trial; Apply and Put back; above the factory maximum one line beside Apply, one question, and the raise's Keep | limits that are read-only or unavailable, each with its reason; the last incident; factory values; the raise (what was written, the checks, the proof, the driver key's values, the switch); the firmware image |
| Clocks (since 2026-12-09; without modes since 2026-12-21) | change the graphics core's V/F curve and the memory clock | the curve drawn, with the GPU's own beside it and where the GPU is now, pulled where it is drawn; the rows Core clock, Voltage limit and Memory clock; Apply and Put back | nothing |
| Fans (since 2026-12-08; only for a GPU that reports fans of its own) | set how the GPU's fans run | the speed now as the one large number, with each fan's RPM and the GPU's temperature; one choice of five modes (Automatic, Fixed, Max, Curve, Target); the chosen mode's own controls and nothing else; Apply and Put back | nothing: a guard that holds is one line by the speed, shown only while it holds |
| Profiles | save and reuse limits | the list with Apply, Keep and Delete, the start-with-Windows switch, the box to save one | a profile's values in full, why one is suspect or refused |
| Tests (since 2026-12-21; only while the service knows tests; first "Stability test") | test what is applied now | what is applied, under the title; the card Stability with its result in one word; the card Speed with how it does against the GPU's own settings; the start of either with its length; while one runs the time left, power, the two temperatures and Stop; a failure as a bar; Keep once a profile on trial has passed | the newest result of each in full |
| Power budget | see what the machine draws against its adapter, and have the battery guarded | one state word; the measured total against the limit with its three parts; one switch, "Battery guard", with what it holds and the newest drain; the three numbers (adapter, total draw limit, reserve) as rows with Edit and "Measure..." | how the total is counted; the guard's five numbers and a raised limit it set aside; the reserve's measurement |

*(Until 2026-12-03 the table had a fifth row, "Beyond factory limits": raise a ceiling
above what the firmware allows. The owner had it folded into Limits: "Raising above
factory, on the Limits page", below.)*

**The look.** Native to Windows 11, on Windows 10 as near as its fonts allow:

- The system's light or dark mode, followed while the window is open; the system's
  accent colour for the primary button, the selected page and focus, with a fixed
  blue where it cannot be read. The title bar follows the mode.
- Type: Segoe UI Variable where Windows has it, else Segoe UI. Four sizes and no
  more: 12 (captions and labels), 14 (body), 20 semibold (a page's title, a card's
  number where space is tight), 28 semibold (a reading). Icons from Segoe Fluent
  Icons, else Segoe MDL2 Assets.
- Space on a grid of four: 4, 8, 12, 16, 24, 32. Cards with a corner of 8 and a
  hairline border, controls with a corner of 4. No card inside a card.
- No new dependency for it: the theme is this app's own XAML, written fresh.
- The smallest window is 720 pixels wide; at that width the sidebar shows icons
  only. Every page is laid out and checked at the smallest and at the usual size,
  in light and in dark, by the tests that render pages.

**How it is built.** In slices, each shown to the owner as renderings of the real
pages before the next: first the theme, the sidebar and Overview; then Limits and
Profiles; Power budget; and the questions ("Beyond factory limits" was a slice of its
own until it was folded into Limits on 2026-12-03). The view models'
behaviour (what is sent, what is refused, what is re-checked after a question) is
not changed by the redesign and stays under its tests; tests that pin a page's
words are rewritten to pin the new words and the rules above.

**Decided by the owner while trying the first slice (2026-12-02, night).** The owner
ran the first slice's window and sent what read wrong, piece by piece. Each is the
newer word where an older section differs.

1. *No bar for a window started as administrator from a folder that is not
   protected.* The owner: "If someone launched it as admin, surely they're fine with
   it having elevated privileges?" The bar could also protect nobody: it shows only
   in the genuine window, after whatever was in that folder already runs as
   administrator, and Windows had asked with the file's path before that. The fact
   is one line in Overview's Details ("This window"). This replaces "says so in a
   standing line" in the review table's row on "Restart as administrator". Unchanged:
   the service's check of its program folder, and "Run as administrator" starting
   nothing from a place that fails the check, because both are made before anything
   is started.
2. *The baseline is one line.* The owner: "A line saying it's not at factory state
   seems like plenty." In Details it is one line for its state ("Not at factory
   state.", "At factory state when first seen.", "Changes were found when the
   baseline was recorded.", "The baseline could not be read.", "No baseline recorded
   yet.") and under it one muted line for each thing the service found, in the
   service's words. The kind a finding is filed under, its evidence (value names,
   paths) and what an untrusted baseline means for "reset to default" are not
   repeated there: the first two are in the compatibility report, the last is the
   Limits page's to say where a reset is offered.
3. *The list of capabilities leaves the window.* The owner: "A lot of this feels
   redundant." Fifteen of its eighteen rows said "Read-only", which in that list
   means "can be read" and says nothing of what can be changed (controls carry
   that). "About this GPU" now lists only what the GPU does not give, each with the
   service's reason, under "Not available on this GPU"; hardware that is not
   confirmed is one line. The whole list stays in the compatibility report.
   *This narrows rule 3:* what only repeats, or what only a report's reader needs,
   may leave the window where the report carries it.
   *Found on the way and not fixed:* the NVIDIA backend still lists
   `power_ceiling_override` as unavailable with the reason "not built yet", a
   placeholder from before the override was built. The window no longer shows that
   row (the page "Beyond factory limits" says what the override can do here); the
   report still carries it. To be corrected in the service. *(Corrected on
   2026-12-03: the capability is readable exactly when the GPU's driver key is, with
   the key's reason when it is not.)*

For the slices to come, from the same session:

4. *Limits: the current a power limit needs.* The owner: "it'd be nice if this was
   calculated, to show how much amperage you actually would need to reach a given GPU
   wattage." The input current row says the current that the power limit chosen on the
   page comes to, by the proportion this contract already uses for the current ceilings'
   soft limit: the factory input current maximum times the chosen power over the factory
   power maximum, shown to a tenth of an ampere and said as "about". It follows the power
   slider as it moves, and takes the attention look when the chosen input current is below
   it. (The page "Beyond factory limits", where the same figure was to be shown, is gone
   since 2026-12-03; the Limits row is its one place.)
5. *Limits: what stands under Apply and Put back.* The owner, of the outcome line,
   the "Applied by this app" paragraph and the last incident's paragraph together:
   "This feels overly convoluted as well." The outcome of the last press is one line.
   What is applied, and what Put back would return, is shown in the rows (each row
   has its applied value and its value from before), not in a paragraph. The last
   incident is one short line with its age, and its account is in Details.
6. *Limits: the power policies read themselves again.* The owner: "I am not sure
   this needs the 'Read Again' button either. I think it should auto-refresh when a
   change is made instead." The button goes. The table is read again after every
   change this window makes or hears of (an apply, a put back, a profile, an
   override written, removed or reloaded) and when it is opened; never on a timer,
   as "The idle GPU" requires of every read.

**The second slice as built (2026-12-03): Limits and Profiles.** Items 4, 5 and 6 above
are built, with the first slice's three changes (items 1 to 3).

- *Limits, main level:* the page's state word (Not read, Not known, On trial, Above
  factory, Applied, Not tuned) and one line of where the limits come from and how
  long ago; one card of rows (name, a caption such as "Applied · before 87 °C", the
  value, the slider); Apply and Put back; the outcome of the last press in one line;
  the last incident in one line with its age. Everything else is in Details: what
  is applied in full, the incident's account, limits that cannot be changed, factory
  values and notes, and the power limits with the policies' table.
- *The current a power limit needs* is under the input current row at all times
  ("... W needs about ... A"), in the attention look when the input current chosen
  is below it, compared exactly in milliamperes and milliwatts. Details names it as
  an estimate.
- *The policies read themselves again* while the Limits page is shown, after an
  apply, a put back or a profile applied by this window, after a tuning or override
  event of the selected GPU, and when the page is opened. Nothing is read while the
  page is closed, a change on another GPU reads nothing, an answer a change has
  overtaken is not shown, and there is no timer.
- *Decided in building, the owner's to reverse:* while a profile is on trial, Keep is
  the page's primary button and Apply takes the standard look; a slider's ends are
  no longer captioned (the range is in Details); a trial shows no countdown, because
  a profile's trial has no time limit; the page's own "Run as administrator" buttons
  are gone, and what came of the sidebar's is one bar above the page at every width
  ("Not restarted", with what to do in a few words and the whole account as its
  tooltip), since the narrow sidebar had shown it nowhere.
- *Profiles:* the list with a badge (Applied, On trial, Suspect), short values, the
  start-with-Windows switch and Keep, Apply and Delete; an empty state that says
  where a profile comes from; the box to save one; a profile's values in full in
  Details.
- *Left for the owner's eye:* "What is applied" in Details repeats what the rows now
  show; "Save as profile" looks enabled with an empty name. *(Both cleared on
  2026-12-04: "The leftovers", after "The questions as built".)*
- *Tested:* 273 and 789 in the window's suites (1,062), with and without renderings
  written. No Rust code changed.

**Raising above factory, on the Limits page (owner, 2026-12-03).** The owner had asked
"if Beyond Factory Limits needs to be its own tab, or if we could let people just do that
directly in Limits, so long as it warns when a selection is over the vbios set limit, and
they have to confirm they want to reload the driver to make the change", and on
2026-12-03, once the service could read the firmware image itself, said "Yes, fold it
in". Four choices were put to them and answered the same day; they are rules 1 to 4.
Nothing in the service changes: the window asks for the same proof, plan, write, reload,
check, keep and removal as before, in one sequence instead of on a page of its own.

1. *How far a slider reaches:* 1.5 times the factory maximum, the last value below the
   service's first soft limit. For the power limit that is the highest whole watt whose
   double is at most three times the factory maximum. For the core
   rail's and the input current it is the factory maximum scaled as the power's is and
   rounded up to 0.1 A, which is the most the service takes without its proportion
   warning. The other rows do not pass their
   factory maximum. Nothing higher is offered in the window; the command line still
   takes any value with its acknowledgements.
2. *What a raise writes:* the sliders' ends, once (the owner chose this over "exactly
   the value applied", to have one reload ever). The first apply of any value above
   factory raises all three maximums to rule 1's ends in one override. After that every
   value up to them applies without a reload.
3. *"Put back" returns the limits only,* at once and without a reload. The raised
   maximums stay, held at factory by the service as before, until "Remove the raise..."
   under Details takes them out, which reloads the driver.
4. *The question is the consent.* (Until slice E of milestone 3, 2026-12-22, confirming
   the first raise also switched "allow unvalidated overrides" on for the machine. That
   switch is gone.)

*The sequence,* begun by Apply when a moved slider stands above the maximum in force and
the window holds the `override` level:

- Before anything is asked: the service reads the firmware image when none is held
  (rule 8 of "The service reads the firmware image itself"), and the plan of rule 2's
  request is taken. A blocker the sequence does not itself remove (another program's
  values in the key, a field that is not confirmed, a failed proof, no map) stops here
  with the service's sentence, and nothing is asked.
- *One question,* short, with "More details". It names the limit and the value chosen,
  says that the graphics driver reloads and the screen goes black for a few seconds,
  and, on a GPU where no proof has passed, that the first time takes about a minute
  because the app first checks that the change works here. Every soft limit the plan
  passes is a line of the question, in the service's own words; saying yes acknowledges
  them. (Since 2026-12-04 the line is a few words for each kind of soft limit, and the
  service's sentence is under "More details": "The questions as built".) "More details" holds the three new maximums beside their factory values, what
  is written, and what to do if the machine does not come back.
- On yes, in order, each step only after the one before it ended well: the switch of
  rule 4; the proof where none has passed (write, reload, check, remove, reload, check);
  the raise (write, reload, check); then the limits the user moved are applied. One
  line under the buttons says which step runs. A step that fails stops the sequence;
  the line says what failed and what state the machine is in, in the words the page
  "Beyond factory limits" had for it.
- Afterwards the raise is on trial. "Keep" is on the page's main level and becomes
  possible when the service says so (two minutes after the reload); until then the
  bar says the time of day from which it is possible (first written here as "the
  time left"; a time of day needs no counting line).

*Where the rest went.* The page "Beyond factory limits" and its sidebar entry are gone.
Its parts are under the Limits page's Details, in two parts and no more: "The raise"
(its state, what was written, the check, the proof's record, "Remove the raise...";
what is in the driver's settings, with "Remove the other program's values...", only
while the key holds values or cannot be read; the switch of rule 4) and "Firmware
image" (the image's line, the picker, and the factory values from it). On the main
level the page says of the override only what bears on the sliders: the raise in force
("Maximums raised to ... W, ... A and ... A.", in the trial's bar with Keep while
on trial, as one line under the title once kept), and one bar when something stands in
the way of a raise.

*Without the `override` level* the sliders reach what they reach with it, and Apply
above the maximum in force is refused before anything is asked, with the line the page
already has ("Above the factory maximum needs administrator rights.").

**As built (2026-12-03), against fakes.** The window only; nothing in the service changed.

- *The ends* (rule 1) are worked out in the window by 128-bit integer arithmetic on
  milliwatts and milliamperes, from the factory maximums the limits carry. A slider reaches its end only while the override's
  state is known and shows no raise of this app's in force, no failed proof and no
  override closed as ineffective, and, where a map is held, only for a policy the map
  names. Otherwise it reaches what the service reports, as before. Nothing is read for
  this that the window did not read already.
- *At rest nothing is amber.* The track beyond the factory maximum and the caption
  "Factory maximum ... W" are neutral until the value stands above it. (The first build
  showed the band amber on every raisable row of an untouched page; cut in review.)
- *What the window can tell before Apply is a bar,* and Apply is off, while a slider
  stands above: another program's values ("Another program's values are in the way" /
  "GPUTuner raises nothing while they are in the driver's settings. Details, The raise,
  can remove them."); a state a raise cannot start from ("The raise cannot start now",
  with one sentence per state: values written and not yet loaded, a removal the driver
  still holds, values something else removed, an earlier check still in the key, a
  reload under way, a state not known); an image the driver does not hand over ("The
  factory values are needed first", with "Give a firmware image..." in the bar). These
  are states, in the window's words (design rule 4). A blocker only the plan knows still
  stops the sequence with the service's sentence, as "*The sequence*" says.
- *The question:* "Raise the factory maximum?" with "Raise and reload" and "Cancel".
  "The power limit goes to ... W, above its factory maximum of ... W." "The graphics
  driver reloads: the screen goes black for a few seconds, and a running game may
  close." Where a proof has to run: "The first time takes about a minute: GPUTuner first
  checks that the change works on this GPU, which reloads the driver twice more."
  (shortened on 2026-12-04 to "The first time takes about a minute: the change is
  checked on this GPU first, with two more reloads.") Then a
  line per soft limit. More details: the safety sentence, the three values written
  beside their factory values, what a reload does to a running program, how the raise is
  kept and removed, and what to do if the screen or Windows does not come back. A yes
  here is not followed by the per-slider question for this apply (which is asked at
  Apply since 2026-12-04, and never beside this one).
- *The sequence as built:* the image read where no map is held and the read is
  possible; the plan; the question; a check that the GPU shown, the connection and the
  override's state are what they were when the question opened; the switch, only when
  the plan named it; the proof where none has passed, as the page ran it (write, reload,
  check, removal, reload); **the plan once more, always, immediately before the raise is
  written** (any blocker stops, and so does a soft limit that was not in the question);
  the raise with the question's soft limits acknowledged; the reload; and only an
  override that is on trial goes on. Then the window waits up to 15 seconds for the
  limits to be read again with the raised maximums and applies them the ordinary way.
  The line under the buttons: "Checking the raise...", "Allowing the raise on this
  machine...", "Checking that the change works here (reload 1 of 3)...", "Raising the
  maximum (reload 3 of 3)..." or "Raising the maximum...", "Applying...".
- *A step that fails* leaves one line, the step's own words once ("Not raised: " and
  the service's sentence where the step had none of its own), and nothing later is
  sent. An answer that did not come: "What came of it is not known; Details, The raise,
  shows what holds." The sequence tries nothing again. Inside the proof the chain keeps
  the one resend it had: a removal whose connection was lost before its answer is sent
  again on the next connection, and a reload whose answer was lost is not sent twice.
  When the raise is in force and the limits are not read again in time: "The maximum is
  raised, on trial, but the limits could not be applied: the limits were not read again
  in time. Apply again."
- *The trial:* one bar, "Maximums raised to ... W, ... A and ... A." with "Keep them once the GPU has run
  well." and Keep, or "Keep is possible at ..." with Keep off. Once kept, the first sentence alone stands
  under the page's title. A profile's trial keeps its own Keep.
- *Where the override cannot exist* (the service answers that the GPU has none) neither
  Details part is shown. With an older service "The raise" holds one sentence: "The
  installed service is too old to raise limits above factory."
- *What the window no longer does* and the command line still does: a ceiling other
  than the sliders' ends; a raise or a proof written now and loaded at the next restart;
  the proof by itself; a plan checked without writing; the image read by itself. The
  page's own "Restart as administrator" went with it; the sidebar's stays. A removal
  keeps its choice of reloading now or at the next restart.
- *Tests:* 280 (client library) and 819 (window), with and without the renderings folder.
  Every step of the sequence refused in turn with no later call; each outcome of the
  proof's chain and of the raise's write and reload, driven through Apply; a proof whose
  check fails (no raise is sent, and the sliders no longer reach above); "Cancel", a GPU
  or a connection that changed under the question, not elevated (no call at all), a second
  Apply while it runs; and that opening, refreshing and events never read the image or
  begin a raise (calls counted).

**Draft: CPU limits set by the user, one for each group of cores (2026-12-03).** *(The
owner decided on it the same day. What binds is the section after this one; where the
two differ, that one holds. This draft stays as the reasoning.)* The owner,
after the doubt recorded above: "I think a modifiable limit might be a better idea,
similar to like how throttlestop works, where the user can set clock speed limits
themself, and adjust which cores they apply to. ie. Let 2 cores do 5.4 Ghz and the
rest 5.0, etc. That is assuming, this is possible without a signed driver." Asked
whether to draft it as limits for the two groups of cores in place of the calculated
cap: "Yes, draft it".

- *What is possible without a driver, and what is not.* A limit by the number of busy cores, or for single
  cores, is set in the processor's own registers and needs kernel code: it stays out, with "The CPU's lever".
  What Windows itself offers is the lever this app already writes: "Maximum processor frequency" in the active
  power plan, one setting for each *efficiency class* of the cores. So the finest a limit can be is one per class.
- *What the user sets.* One limit in megahertz for each class that has cores on the machine, such as
  "Performance cores" and "Efficiency cores". A processor with one class has one limit, "All cores". The names
  are this app's: the highest class with cores is "Performance", the lowest "Efficiency", one between them
  "Middle". Each limit may be set, changed and cleared by itself.
- *Range.* In steps of 100 MHz, as today. The lower end stays 1000 MHz: as a value a
  person chooses it harms nothing, and it was only wrong as what a rule chose for
  them. The upper end is "No limit". *Open, to be settled by reading:* what the
  slider shows as its top, since Windows names a nominal frequency (as `Win32_Processor` has it) and not what the cores reach.
- *What stays of "The cap as a control set by hand":* only the mains value is
  written; a limit only lowers, now judged class by class (a request above what the
  plan held for that class before this app's first change is refused); journal
  first, read back, the watch, what the watch does when somebody else changes a
  class, and the put-back at a stop of the service and at a shutdown. `tune`, not in
  Safe Mode.
- *A class without cores* (class 2 here) is written with the value of the highest
  class that has cores, so that what is in the plan stays what has been shown to
  bind, where all three were written alike.
- *On the wire.* `set_cpu_cap` takes one value for each class beside the single
  number it takes today, which keeps meaning "every class". The state gains the
  value applied for each class and the number of cores in each class, so that a
  client can name the groups. An older client goes on working. On the command line:
  one number for every group, or one for each group by its name.
- *In the window.* On Limits, under the GPU's rows: one row for each group, a
  slider and a value like the others, applied with the page's Apply and put back
  with its Put back. A limit that only lowers needs no trial, like the temperature
  limit. A profile can hold them, and a profile applied at the start of Windows
  brings them back, because a stop of the service puts them back.
- *What becomes of the calculated cap* **(the owner's choice; recommended: the
  first).** (1) *It goes.* The budget no longer holds the CPU by a rule: no share,
  no standing cap, no curve, no margin. The Power budget page shows the measured
  total (package, GPUs and the reserve) against the limit, live, as its one large
  figure; the three numbers; and the drain guard, which goes on watching the battery
  on mains and trims from the user's limits where it trimmed from the standing cap.
  (2) *It stays as a mode* that is off unless chosen, for all-core work beside a
  loaded GPU. (3) *It is replaced by a trim on the measured total,* acting only near
  the limit; this needs a live test of whether it comes in time.
- *What nobody is promised then.* Without the standing cap nothing holds the machine
  under its adapter before a burst: every core busy beside a loaded GPU can lose the
  adapter as on 2026-11-25. The user's tool against it is a lower limit on the
  efficiency cores, which are sixteen of this processor's twenty-four; the page says
  what was measured and does not promise.
- *A measurement in place of the curve* (proposed with choice 1, not required by
  it). "Measure with these limits": the calibration's load for about ten seconds
  with the user's limits in the plan, GPU idle, under the calibration's stops, and
  one line from it: what the package drew with every core busy, and what that comes
  to with the GPU's highest limit and the reserve, against the limit. It answers
  "would a burst fit?" for the limits the user chose, by measuring them.

**The adapter budget without its rule, and CPU limits for each group of cores (owner,
2026-12-03).** Four answers of the owner's, the same day. Of the rule that worked a cap
out of the adapter's rating: "Remove it". Of limits for the two groups of cores: "Groups
in this slice". Of the experiment that had to come first: "Run it now". Of what the guard
does when the battery starts to drain on mains, now that the rule's cap is gone: "Step
down by itself" (over a limit the user sets for it, and over only reporting). The
answers were given to short questions; what follows is this document's working out of
them, and the choices in it that were not put to the owner are marked *(not asked)*.

**CPU limits, one for each group of cores.**

1. *The groups* are the efficiency classes 0, 1 and 2 that have cores on the machine, as
   `GetLogicalProcessorInformationEx` gives them. The service names each by `kind`:
   `all` where there is one; otherwise the highest `performance`, the lowest
   `efficiency`, one between `middle`. Cores of a class Windows has no setting for get
   no limit, and the state says so.
2. *What is written* is the mains value of that class's "Maximum processor frequency"
   in the active plan, and the plan is made active again. A class without cores is not
   written (the experiment). Never a battery value.
3. *Range:* 1000 MHz as the floor, steps of 100 MHz, as before; "no limit" is the plan's
   own value. Each group's state carries `top_mhz` for the clients' sliders: the highest
   frequency the processor names for a core of the group (CPUID leaf 16h, read on a
   processor of that class, rounded up to 100 MHz), and 6000 MHz where it names none. A
   limit above what the cores reach does nothing and is not refused.
4. *It only lowers,* group by group: a request above what the plan held for that class
   before this app's first change is refused.
5. *On the wire:* `set_cpu_cap` takes `mhz` (every group, as before) or `limits`, a list
   of `{ "class", "mhz" }` where `mhz` null means no limit for that class; a class not
   named is left as it is. `clear_cpu_cap` takes every limit away. The state gains
   `groups`: for each, `class`, `kind`, `cores`, `logical_processors`, `limit_mhz` (the
   user's), `guard_mhz` (the guard's hold, below), `written_mhz` (what the plan holds
   from this app, the lower of the two), `before_mhz` and `top_mhz`. An older client's
   single number goes on working. Command line: `gputuner cpu-cap set <MHz>` for every
   group, or `cpu-cap set performance <MHz> efficiency <MHz>`, with `none` for no limit.
6. *Kept across restarts (not asked; the draft had a profile hold them).* The user's
   limits are stored in the data folder and applied again when the service starts, not
   in Safe Mode. A stop of the service and a shutdown still put the plan's own values
   back, so nothing of this app's is in the plan while the service is not running.
   "Clear" forgets them. A stored limit that cannot be applied at a start (the class is
   gone, the plan now holds a lower value) is left stored and said as an incident. A
   profile does not hold CPU limits.
7. *Unchanged from "The cap as a control set by hand":* journal first (now a value for
   each class; an entry of the older form is still put back), the read-back, the watch
   and what it does when the plan changes or somebody else writes a class, recovery at a
   start, `tune`, not in Safe Mode, nothing through `--direct`.
8. *The budget no longer owns the cap.* Setting and clearing are never refused because
   the budget is on.

**The budget without its rule.**

9. *Gone:* the allowance, the CPU's share, the standing cap, the clamp and its governor,
   the CPU's curve with its calibration and its margin, the CPU minimum with its
   calibration, "the sustained limit that would fit", the learned limit with "forget",
   and the "limit in use" as something other than the total draw limit. A stored curve,
   CPU minimum or learned limit is ignored when the budget's file is read and is not
   written again.
10. *What stays:* the adapter's rating, the total draw limit, the system reserve with
    its calibration on battery, and **the measured total** in every sample: the
    package's draw, the GPUs' draws (one that cannot be read counts at its limit in
    force) and the reserve. The clients show it against the limit whether the budget is
    on or off, as soon as the rating and a reserve are stored.
11. *On* means that the guard watches. It needs the rating, a reserve and a battery;
    where the machine has no energy meter the guard watches Windows' discharge flag
    alone, as before.
12. *The override's adapter warning* counts the power ceiling, the other GPUs' highest
    limits and the reserve, and no figure for the CPU. Above the limit it says so, as
    before. Within it, it says what is left for the CPU beside what the package has
    drawn at most since the service started ("...come to ... W; that leaves ... W of the total draw limit of ... W for the
    CPU, which has drawn up to ... W since the service started"), and it is a warning only when that most is above what is left,
    or is not known. Whether the budget is on no longer changes it. *(Not asked.)*

**The guard steps down by itself.**

13. *When it watches, what a sag is and what a proof is* are as "The guard's rule, in
    numbers" has them, with "the limit in use" read as the total draw limit.
14. *At the first sign* (a sag begins, or the flag's proof comes) the guard begins a
    **hold**: for each group, the lower of the user's limit and the speed the group's
    cores run at (the highest `Actual Frequency` among them over the last three
    samples, rounded down to 100 MHz; the group's top where it cannot be read), less
    200 MHz. With each further sample that still shows the sign (the voltage still
    down, the flag still set) every group's hold goes down by 200 MHz more, to the
    floor of 1000 MHz and no further. A sample that does not show it steps nothing.
15. *When the sign has ended* (the sag by its own rule; the flag clear in five samples
    running) the hold stays for 60 seconds, then rises by 100 MHz every 5 seconds until
    it reaches the user's limit, or the group's top where there is none. There it ends
    and the plan holds the user's own values again.
16. *A sign that returns* while a hold stays or rises steps it down again from where it
    is, and the wait before the next rise doubles: 60, 120, 240, 480 and at most 960
    seconds. The doubling is forgotten once ten minutes have passed without a hold.
17. *Nothing is learned.* The newest drain is kept in the budget's file and shown: when,
    by which sign, the measured total over the five samples before it, and how low the
    hold went.
18. *What it writes* goes the CPU limits' own way (journal, read-back, watch): for each
    class the plan holds the lower of the user's limit and the hold, and the state says
    both. A limit the user sets or clears during a hold is stored and counts in that
    comparison at once. A class somebody else changes meanwhile ends the hold for that
    class, said once, as for every dropped apply. A reading on battery, a gap between
    readings, a calibration and switching the budget off end the hold at once.
19. *At the floor,* a proof that comes while every group's hold is at 1000 MHz sets a
    GPU's limit above its factory maximum aside, once for the hold, as "The battery's
    part of the safeguard" built it for "the cap at its floor already".
20. *The speeds* are read from `\Processor Information(*)\Actual Frequency` with the
    system sample, only while the budget is on (they touch no GPU), and are in the
    sample as the highest per class. Where Windows has no such counter there is no
    reading.
21. *The numbers* (200 MHz down with a sample, 60 seconds, 100 MHz up in 5 seconds, the
    doubling to 960 seconds) are named constants beside the guard's others. **None has
    been tried: whether stepping comes in time on a machine that loses its adapter
    within seconds is not known,** and it cannot be produced on purpose without risking
    the adapter. The clients say what the guard did; they promise nothing.

**In the clients.**

22. *Limits page:* under the GPU's rows a caption "Processor" and one row for each
    group ("Performance cores", "Efficiency cores", "Middle cores", "All cores"), a
    slider from
    1000 MHz to the group's top whose last stop is "No limit", applied by the page's
    Apply with no trial and taken away by its Put back. While the guard holds a group
    the row says so ("Held at 3200 MHz by the battery guard"). Where no limit can be
    set the reason is one line under Details.
23. *Power budget page,* main level: the title with one state word (Off, Watching,
    Holding the CPU, Cannot watch); the measured total against the limit as the page's
    one large figure, with its three parts under it in one line; one switch, "Battery
    guard", with one sentence; three rows for the adapter's rating, the total draw
    limit and the reserve, each a value with its control and no paragraph; one line for
    the newest drain; one bar for what is missing before the guard can be switched on.
    Details: how the total is counted, what the guard does and saw, the reserve's
    measurement. The CPU's limits are no longer on this page.
24. *Command line:* `gputuner budget` says the same in the same order and no more;
    `budget calibrate curve` (and its other name `cpu-minimum`) and `budget forget` go.

**As built (2026-12-03), against fakes: the service, the command line and the window.**
Three builders in a row, each checked by the lead. Rust: 2,602 tests pass and 9 are
ignored (212 tests of the removed rule went, each listed as gone or restored). Window:
287 and 807 tests, with and without the renderings. Nothing is installed and nothing
was tried on hardware but the three reads below.

- *CPU limits (rules 1 to 8)* as written. The user's limits are in `cpu-limits.json`;
  the journal is version 2 (what was asked and what was written for each class), and an
  entry of version 1 is still recovered. `set_cpu_cap` with both `mhz` and `limits`, or
  neither, is `invalid_params`; a class the machine does not have is refused with the
  kinds it has. A hold is clipped to what the class held before this app's first
  change. Where this section and "The cap as a control set by hand" differ (one number
  for all classes, "a request above the lowest of them is refused", "Clear puts back the
  three values"), this section holds: each class has its own value throughout.
- *The budget (rules 9 to 12)* as written. On the wire the state is `enabled`,
  `adapter_rating_mw`, `total_draw_limit_mw`, `limit_in_use_mw`, `reserve`, `measured`
  (`cpu_mw`, `gpus_mw`, `gpus_at_limit`, `gpus_unknown`, `reserve_mw`, `total_mw`,
  `limit_mw`; absent until the rating and a reserve are stored), `missing` (short
  sentences), `calibration`, `last_calibration` and `guard`. `forget_learned_limit` is
  gone from the method list; the only calibration step is `reserve`. `get_budget` is
  answered from memory and is no longer paced; nothing of the budget reads a GPU's
  controls any more, on or off, so the statements elsewhere that the clamp reads them
  every ten seconds and that a switch-on wakes a resting GPU no longer hold. Switching
  on is not refused in Safe Mode or without an energy meter; in Safe Mode the CPU limits
  are unavailable, so a hold is said and not written.
- *The guard (rules 13 to 21)* as written, in two pure parts: the rule that says what
  the battery shows, and the hold. Its states on the wire: `off`, `settling`,
  `watching`, `stepping_down`, `holding`, `rising`, `cannot_watch` with the reason.
  `guard.hold` names the held classes with their megahertz (and, since 2026-12-04,
  each group's `kind`), the wait and, while it
  holds, when it begins to rise; `guard.last_drain` is kept in the budget's file.
  **Other than rule 18 says:** when somebody else changes a class, this app's whole
  apply is dropped, as for every dropped apply, so every group's hold ends, not that
  class's alone. A hold whose write fails ends. Two paths have no test: the newest drain that cannot be
  stored, and a hold that cannot be taken away.
- *Command line:* `gputuner budget` prints at most eight short lines (the guard, the
  total with its parts, the rating, the limit, the reserve, a calibration under way,
  the newest drain, what is missing; since 2026-12-04 one more, see "The leftovers"); `budget on`, `off`, `limit`, `reserve`, `calibrate
  reserve`, `cancel`. **A wart:** the hold names classes by number on the wire, so the
  command line and the log say "class 1 at 3300 MHz" where the window says "Performance
  cores"; the wire wants the group's kind beside the class. *(Corrected on 2026-12-04:
  "The leftovers".)*
- *Limits page (rule 22):* a caption "Processor" and a row for each group under the
  GPU's rows; the slider's last stop is "No limit" and is sent as null; Apply sends the
  GPU's part first, with the raise's sequence where it applies, and the processor's
  limits only after it ended well (only the classes moved); with only processor rows
  moved it sends those alone. Put back also clears the processor's limits. A held group
  says "Held at 3300 MHz by the battery guard". The GPU's "not yet confirmed" note
  stands above the caption, since it does not cover the processor. Under Details:
  "Processor limits are kept across restarts.", the last incident, and why no limit can
  be set.
- *Power budget page (rule 23):* the pill (Off, Watching, Holding the CPU, Cannot watch, Not known); the
  measured total "... W of ... W" with a bar, in the attention look above the limit, and its parts (the rest takes
  the rounding, so they add up); the switch with its one sentence, the hold in one line or "Letting the CPU back
  up.", and the last drain with its age; the three rows with Edit in place, "Use the rating" and "Measure...".
  Without the rating or the reserve the figure's place says "No total yet." and the guard's bar names what is
  missing, once. Switching needs no question. Details has three parts; "The guard" is five lines of numbers and,
  after the guard set a raised limit aside, one line saying so. A test holds every main-level text to 14 words and
  the page to 80.
- *Gone from the window:* the curve and its table, the clamp's part, the learned limit
  and "Forget what was learned", the CPU cap's block on the budget page, the list of
  what is needed, "Read again", the switch-on question. The window can no longer name
  the classes Windows has no setting for.
- *With an older service* (its budget's state carries `clamp`; its cap's state has no
  `groups`): the Power budget page is one line, "The installed service is older than
  this window.", with "Switch its budget off" while that budget is on; the Limits page
  has no processor rows and says why under Details.
- *Not tried, and not to be claimed:* the guard on a real drain (rule 21); CPU limits
  written by the installed service; the window against the new service.

**The questions (owner, 2026-12-04): the redesign's last slice.** The owner, shown the
Power budget pages: "Yes, questions next". Rule 8 of the window's design says what a
question before a write is; two were built to it already and shown (the raise's, with
the fold, and the reserve's measurement, with the Power budget page). This section
brings the rest to it. One choice was put to the owner and is rule 3; the others are
this document's working out of rule 8 *(not asked)*.

1. *One dialog.* Every question the window asks is shown in the window's own dialog,
   in the theme, never in a system message box (five still were: deleting a profile,
   going above factory, another program's values, the switch, the lone reload). It has
   a title, the short lines, "More details" where there are any, and its buttons.
2. *Its form.* The title is the question and ends with a question mark. Under it at
   most three short lines, none longer than about 110 characters: what happens, what
   it costs, how it is undone; a line that has nothing to say is left out. The raise's
   question may add a line for each limit and for each soft limit of the plan, as
   built. "More details", closed at first, holds what an older section requires to be
   known before the write and the short lines do not say, in short paragraphs, with
   registry names, sizes and hashes only there. The button that goes on is the verb of
   what happens ("Delete", "Remove and reload"), never "Yes" or "OK", and has the
   standard look; "Cancel" is the default and what Enter and Esc give. The amber
   triangle stands only on a question whose yes reloads the driver or lets a limit
   above factory: the others have the information look.
3. *Above the factory maximum, the question is at Apply* (owner, 2026-12-04: "Ask at
   Apply"; until now it came in the middle of the drag). With a raise in force a slider
   moves past its factory maximum as far as the maximum in force without a question,
   with its amber band and caption as built. Apply then asks once, naming every moved
   limit that stands above its factory maximum and has not been confirmed for this GPU
   since the window started; a yes is remembered for those limits for as long as the
   window runs, and a cancel sends nothing and leaves the sliders where they are. Where
   Apply begins the raise's sequence, its question is the only one, as built. Without
   the `override` level Apply above factory is refused before anything is asked, as
   before.
4. *What is not changed:* what each view model sends, refuses and checks again after a
   yes; that a question which cannot be shown counts as "Cancel"; that the remove
   question has three answers. The first-run notice "Before you start" is not a
   question and stays as it is. A notice with nothing to decide (the report that could
   not be exported) is shown in the same dialog with one button, "Close".

*The questions, each with its short lines.* Where a line names a figure it is the
state's own.

| Asked before | Title | Short lines | Buttons | More details |
|---|---|---|---|---|
| a profile is deleted | Delete the profile "Quiet"? | none; where it is the one applied at the start of Windows: "Windows then starts without a profile." | Delete, Cancel | none |
| a limit is applied above factory, a raise in force (rule 3) | Apply above the factory maximum? | one for each such limit: "The power limit goes to ... W, above its factory maximum of ... W."; "Put back returns it at once." | Apply, Cancel | the safety sentence |
| the raise (as built) | Raise the factory maximum? | as built | Raise and reload, Cancel | as built |
| the raise is removed | Remove the raise? (after another program changed part of it: "Remove what is left of the raise?") | "The maximums go back to factory; a limit above it is put back first."; "Reloading now blacks the screen for a few seconds, and a running game may close."; in the second case also "Values another program changed are left alone." | Remove and reload, Remove at restart, Cancel | that the driver keeps what it loaded until it loads again; what a reload does and how busy the GPU is; what to do if the screen does not come back |
| the lone reload | Reload the graphics driver? | what it is for, one of: "It loads the values that were written." / "It lets go of the values that were removed."; "The screen goes black for a few seconds, and a running game may close." | Reload, Cancel | the check that follows and what the service does if it fails; how busy the GPU is; how the values are taken back; what to do if the screen or Windows does not come back |
| another program's values are removed | Remove another program's values? | "They are saved to a file first."; "The driver keeps them until it reloads or Windows restarts." | Remove, Cancel | the values' names; what is offered afterwards, as before |
| the switch is set by hand | Allow raises that are not validated? | "No validation exists yet; without this no maximum can be raised."; "It holds for the whole machine until it is switched off." | Allow, Cancel | what validation would be |
| a held firmware image is replaced | Replace the firmware image? | "The service holds one for this GPU, taken 2025-11-10."; "A file that is not this GPU's firmware is refused, and the held one stays." | Replace, Cancel | the held image's size and hash; the new file's name and size |
| the reserve is measured (as built) | Measure the system reserve? | as built | Measure, Cancel | as built |

**The questions as built (2026-12-04), against fakes.** The window only.

- *One record, one dialog:* `Question` (title, short lines, one or two buttons that go
  on, "Cancel", details, the caution or the information look) and `QuestionWindow`, 640
  wide, in place of the two question records, the two dialogs and five message boxes.
  No asker, or one that throws, is a cancel. The message box in `App.xaml.cs` stays: it
  speaks when there may be no window.
- *The words* are the table's. Two additions: "Put back returns them at once." where
  two or more limits are named, and the notice's title, "The report could not be
  exported", which is no question and has no question mark.
- *Rule 3 as built:* after a yes the window checks again that the GPU shown and the
  connection are what they were and that Apply is still possible; if not, nothing is
  sent and the line says that it changed while the question was open. A cancel is not
  remembered. A window that is elevated where the service still refuses the level asks
  and then shows the service's refusal.
- *The raise's question was brought to the same form* by the lead: its first-time line
  shortened to fit the 110 characters, and its details cut to the short sentences the
  other questions use (what a reload does, the screen, Windows), so that they no
  longer scroll. No fact left it.
- *A test holds every question to the rules:* the title's question mark, at most three
  short lines beside those for each limit and each soft limit, none over 110
  characters, no registry name, hash or byte count outside the details, no button
  named "Yes", "No" or "OK".
- *Soft limits (not asked; found after the owner's yes, the same day).* The audit that
  followed the yes closed the two gaps first left here: the image's question now has
  its own test for an asker that is absent or throws, and a raise with a soft limit
  is rendered. Rendering it showed that the rule test had never been given one. The
  one soft limit the window's raise can meet is `adapter_rating` (the sliders end
  below the others), and where no adapter rating is stored, as on every new
  installation, the service's sentence is about 215 characters, has watts to a
  tenth and ends in a command line's command. On the question each kind of soft
  limit is now one line in the window's words, said once: "This may be more than
  the power adapter can supply.", "The power maximum goes above 1.5 times its
  factory maximum.", "A current maximum rises by more than the power maximum
  does." The service's sentences are the first paragraph under "More details".
  A yes acknowledges them as before, and a soft limit the window does not know
  still stops the sequence before the question. With the first-time line, a soft
  limit and a busy GPU together, the open details scroll.
- *Shown to the owner (2026-12-04):* "They read right", said of the renderings
  before the soft limit's; then, shown the adapter's line, "Reads right". The lines
  for the two soft limits the sliders cannot reach were not rendered.

With this slice the redesign's slices are all built: the shell and Overview, Limits and
Profiles, the fold, Power budget, the questions.

**The leftovers (owner, 2026-12-04): "Yes, clear them".** After the last slice the lead
checked this section's open points against the code and put three small ones to the owner,
who had them cleared. Against fakes: 2,603 Rust tests (9 ignored), 287 and 819 in the
window.

1. *A hold names its groups.* Each entry of `guard.hold.classes` and of
   `guard.last_drain.lowest` carries `kind` (`all`, `performance`, `efficiency`,
   `middle`) beside `class` and `mhz`; the hold takes it from the CPU limits' groups
   when it begins. The command line and the log say "performance cores at 3300 MHz,
   efficiency cores at 2600 MHz". A drain stored before this has no kind, reads as
   before and is said as "class 1 at 1000 MHz". The window uses the hold's own word,
   then the processor's rows, then "cores of class N". Because the names are longer,
   `gputuner budget` puts how low the newest drain's hold went on a line of its own,
   "Lowest hold: ...", so it can be nine lines with the heading; on a machine with
   three groups the guard's line passes 120 characters.
2. *"Save as profile" is off without a name.* A name of blanks alone is none. The
   window no longer sends an empty name, so the service's "a profile needs a name" is
   reached from the command line only. Every other rule about a name stays the
   service's, in its sentence.
3. *"What is applied" under Details.* The lead had told the owner it only repeats the
   rows. It did not: beside the sentence that repeats (what is applied, from which
   profile, since when, what Put back returns) it held what Apply and Put back do,
   that processor limits are kept across restarts, the processor's newest incident,
   and, when the service does not know what is applied, its reason. Only the
   repeating sentence left the page. The part is now "Apply and Put back"; the
   sentence about what is applied shows there only when it says that it is not
   known. The processor's incident is under "Last incident", which opens for the
   GPU's or the processor's.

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

A baseline also has `notes`: findings that are worth showing and prove nothing about the
machine's present state. A note never makes a baseline untrusted.

An untrusted baseline is not for ever, but a clean key alone does not end it: the driver
keeps what it loaded, so values that were deleted stay in effect until the driver loads
again. A new baseline is taken for the same key, and the untrusted one is kept behind it,
when a discovery reads everything, finds no modification, and one of these holds:

- an earlier run of Windows already had a discovery that found none, so the driver has
  loaded since with nothing in the key. The run is told by the boot session, as for the
  boot guard; when that cannot be read, this does not hold;
- there is a map (see "The map"), and it reconciles with nothing in the key: the driver
  reports what the firmware image holds.

It is never the other way round: a trusted baseline is not replaced by a later one with the
same key, whatever that finds.

A baseline is stored only when everything it is built from could be read. One built
while a vendor library was unavailable, or while any read failed, stays in memory and is
built again later, so a start that raced the GPU driver never becomes the permanent
record. A GPU that runs on the generic backend because its vendor backend failed gets an
untrusted baseline: the check for modifications did not run. The service stores baselines
in the data folder only; when that folder cannot be used they stay in memory.

The old app's journal is read only from a folder that passes the trust check, as a file
that passes the file check, and within 2 s. It is a note only (owner, 2026-11-14): it says
that the old app once changed power limits on this machine, and the `romOverride` values
themselves, when they are in the key, are what makes a baseline untrusted. A journal that is
there but cannot be read is a note as well. A folder of that name that fails the check is
never opened and proves nothing: it is logged, and it is neither a note nor a modification.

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
`get_telemetry` (latest sample per GPU), `get_history` (ring buffer), `get_trend` (the History page's points),
`subscribe`/`unsubscribe` (telemetry events), `get_report` (compatibility report as JSON; its
parts: "Test builds and what the report tells").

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

- `get_frames` (since 2026-12-22) returns the frame times of one program of the client's
  own Windows session since the client's last question ("Milestone 5: the overlay").
- The auto-tuner's five methods and its event are under "Milestone 6: the auto-tuner".

Access levels. The service decides from the client's token and never trusts the client:

| Level | Who | Methods |
|---|---|---|
| `read` | Any authenticated local user | Everything that only reads |
| `configure` | SYSTEM, the account the service runs as, or a member of the local Administrators group (elevated or not) | Changes to the app's own stored settings that cannot raise a hardware limit: `set_adapter_rating`, and the adapter budget's methods (its numbers, switching it on and off, its calibrations, forgetting a learned limit). Switching the budget on and a calibration write the power plan's cap on the processor's frequency, which only lowers; a calibration also keeps every core busy for its length |
| `tune` | The same accounts as `configure` (owner's decision, 2026-11-12: no elevation prompt for ordinary tuning) | Changes to hardware that stay within the machine's own limits, and profiles (milestone 2), a kept one above the factory maximum included (since 2026-12-24) |
| `override` | An elevated administrator: the Administrators group enabled in the token (not deny-only), the token elevated, **and its integrity level high or above** (since 2026-11-27: an elevated token whose integrity level was lowered does not count) | Changes beyond factory limits (milestone 6) |

The price of `tune` without elevation is that any program running as an administrator
account can change the tuning. It can do so only within the ranges the hardware reports,
through the same validation and journal as the window.

A token the client offers below the impersonation level (identification or anonymous)
is treated as unreadable and holds `read` only.

Two error codes any method can return: `starting` (hardware discovery has not finished;
try again shortly; `hello` never returns it) and `busy` (every client slot is taken, the
client's account already has its six connections, or the slots for clients that may
only read are taken; the message says which).

Pipe security. Local connections only. While it runs, the service always holds one
listening instance of the pipe, so the name never becomes free: the next instance is
created before a connected one is handed to its session, and a connection beyond the
client limit (16) is answered `busy` and closed. A client has 5 s to send its first
request. Running as LocalSystem, the service names SYSTEM as the pipe's owner.

*The slots are shared* (built 2026-11-27, after the security review). **One account may
have at most 6 sessions at a time** (4 until the icon came), by the user of its token; clients whose account the
service cannot read (a token offered below the impersonation level, as the command
line's reading calls do) count together as one account. **Clients that may only read
take at most 12 of the 16 slots,** so that 4 are always left for a client that holds
`tune` or more: the administrator who has to put a limit back or remove an override.
Both are decided once the session has identified its client, after its first request;
one beyond a limit is answered `busy` with the reason and closed, and its slot is free
again at once. **The idle limit of two minutes counts from the last complete request or
the sending of its answer,** not from the last byte, so that dribbling bytes keeps no
slot; a session that has subscribed is exempt from it, as before, and is bounded by the
limit per account. Turning a client away with every slot taken costs the accept loop
half a second at most, where it could cost eleven. Left open: connections that have not
sent their first request yet are not counted per account, so a user who keeps opening
silent connections (each lasts 5 s at most) can still make a `tune` client's connect a
race; and one user who withholds the token can use up the six connections that all
such clients share, which turns away other users' reading calls, not anyone's changes.

*Fresh reads are paced* (built 2026-11-27, the security review's last open point on the
pipe). Most of what a client reads is answered from memory: the samples, the history,
the baselines, the settings, the tuning state, the profiles, the budget. Seven methods
ask the hardware, the driver's key or the power plan afresh, on the session's own
thread: `get_system`, `get_report`, `get_controls`, `get_power_policies`,
`get_override`, `plan_override` and `get_cpu_cap`. Any local user may call them, and a
client in a loop made the service do that work as fast as it could ask, beside the
sampler, which needs the same hardware once a second. **The clients of one account that
hold only `read` now get 30 such reads at once and one every 100 ms after that,**
counted for the account and not for the connection, so an account's six connections
share one pace; clients whose account is not known share one, as they share their
slots. **A read that comes too soon is answered late, not refused:** its session waits
for its turn (at most a few tenths of a second with six connections asking at once),
so a client that is merely quick sees no error, and a looping one is slowed to ten
reads a second. Only when the wait would be longer than two seconds, which takes
connections that ask and leave without waiting, is the read answered `busy` with the
reason; nothing is counted for it, and the session stays. The wait ends at once when
the service stops or the connection is told to leave. The log has a line for a read
answered late or refused, at most one a minute.

- *The numbers are this app's choice, not a measurement.* The window asks for a
  handful of fresh reads for each GPU when it connects, one more when its user plans
  an override or an event says something changed, and none on a timer; a command of
  the command line asks for a few. Thirty at once leaves both alone, and ten a second
  is far above what either does and far below what a loop can ask. With the twelve
  slots for reading clients and six connections to an account, two accounts
  together reach twenty reads a second at the very most.
- *Clients that hold `tune` or more are not paced,* in their reads or their changes:
  they are trusted with the hardware, and each change costs the service more than any
  read. A program that runs without elevation in an administrator's account is such a
  client (owner's decision of 2026-11-12, no elevation prompt for ordinary tuning).
- *Whether a flood of reads could ever stall the sampler* until the watchdog stops the
  service was a reviewer's suspicion and stays unproven either way: nobody ran sixteen
  looping clients against a real driver. The pace bounds the work instead of settling
  the question.
- *Both clients show a `busy` answer in the service's own sentence* (same day). They
  used to say "every client slot is taken" whatever the service had said, which was
  already wrong for the limit per account. The window still takes `busy` as "come
  back later": it closes the connection and connects again after three seconds.
- Tested against fakes and private pipe names only; not seen against the installed
  service, which is older.

Both clients check who serves the pipe before they write anything to it: on the
connected handle, the pipe's owner must be SYSTEM, Administrators or the client's own
account (a service the same user started by hand, for development). **An elevated
client accepts SYSTEM and Administrators only** (since 2026-11-27): a pipe of its own
account may have been put there by a program of that account without elevation.
Otherwise the client closes the pipe and reports who owns it. The CLI connects
at the identification level, which is enough for everything that only reads, and at the
impersonation level only for a method that needs `configure` or `tune`. The window needs the
impersonation level for its Save button and relies on the owner check.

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
known to wake a sleeping discrete GPU on a hybrid laptop ("The idle GPU", below, is the
rule as built; it knows no exception for a subscribed client).
A sample that takes too long is recorded as late rather than blocking the next one.
Sample timestamps never go backwards: when the clock is set back, a sample is stamped one
millisecond after the one before it. A counter that has no instance for the adapter reads
as `null`, never as zero.

Enforced since "The idle GPU" (below) was built: the sampler asks that rule before every
poll of a GPU.

### The idle GPU

**Designed 2026-11-27; the owner answered both choices the same day, each as recommended:
an open window is no reason to keep reading an unused GPU (choice 1 a), and the first
build is the careful one (choice 2 a). Built the same day against fakes; see "As built"
at the end of this section. Its rule for a GPU with something of this app's on it was replaced on
2026-12-22: "Slice 2, the GPU's sleep" in milestone 4.**
On a laptop with hybrid graphics the
screen is driven by the processor's own graphics, and Windows switches the discrete GPU
off while nothing uses it. That is where such a laptop's battery life comes from. As
built, the sampler asks the vendor's libraries about every GPU once a second for as
long as the service runs, and the watch and the hold ask every five seconds. People
who measured other programs that poll the same libraries report that such a question
wakes a GPU that is switched off, and that asking every few seconds keeps it from ever
being switched off (looked up on 2026-11-27 from such reports; no other program's source was opened). So the
service as built very probably costs every hybrid laptop its GPU's sleep for as long
as it is installed, window open or not. For an app meant for many laptops that is the
most expensive thing it does.

*What can be known without asking the vendor's libraries.*

- *Whether the GPU's device is switched on:* the device's most recent power state as
  Windows' own device manager keeps it (the device property "power data", read through
  the configuration manager's documented interface; D0 is on, D3 is off). Reading it
  asks Windows, not the device. Where it cannot be read, the GPU counts as on, which
  is what is built today.
- *Whether anything uses the GPU:* Windows' own performance counters of the GPU's
  engines, by adapter, which the generic backend reads already. They are the
  operating system's bookkeeping and ask nothing of the device. Where they cannot be
  read for an adapter, the GPU counts as in use.

*The states of a GPU, as the service treats it.* Worked out anew at every pass of the
sampler, for each GPU by itself:

| State | When | What the service does |
|---|---|---|
| `powered_down` | Windows says its device is not on | **Nothing of the service asks the vendor's libraries about it:** not the sampler, not the watch, not the hold. Its sample says so and has no readings |
| `resting` | on, no display attached, unused for ten seconds and not watched (below) | The same: it is left alone, **so that Windows can switch it off**. Its sample says so and has no readings |
| `awake` | on, and in use, or with a display attached, or watched | Sampled, watched and held as today |

- *In use:* any of its engines at 1 % or more by Windows' counters in the last second, or 10 % or
  more by the driver's own reading in the sample before. The driver is asked too because after a
  reset of the driver Windows' counters read 0 for a GPU at full load, until Windows is restarted
  (seen on hardware); it was then left alone in the middle of its work. A GPU that already rests is
  asked nothing, so with such counters it is read again only once Windows shows something new on it.
- *Watched:* the service has work of its own on that GPU that must not be left: a
  tuning of this app's is applied to it, an override of this app's is in its driver's
  key (`written`, `on_trial`, `kept`, `removal_pending`), or a start-up apply on it is
  still being settled. And for every GPU at once: the adapter budget is switched on,
  or a calibration is under way. **The first build is careful on purpose:** whatever
  this app has changed on a GPU is looked after exactly as today, and only a GPU the
  app has left untouched is let go to sleep. Whether an applied limit survives a GPU's
  sleep, so that such a GPU could be let go as well, is one of the things to be tried.
- *A client's own request* that needs the vendor's libraries (reading the controls, a
  plan, an apply, the power policies) is answered as today and wakes the GPU if it
  has to: that is the user's act, and the answer says nothing false. Only the
  service's own periodic work is held back.
- *Coming back:* a GPU that is `resting` or `powered_down` is `awake` again in the pass
  in which it is on and in use, or watched; the watch then looks at it at once and
  does not wait for its five seconds.
- *A GPU that has a display attached* (dGPU-only mode, an external monitor on its port, a
  desktop card) **is never rested:** it cannot be switched off, so leaving it alone gains
  nothing and costs its readings. Where it cannot be told whether a display is attached,
  the GPU counts as having one. The outputs are looked at when the adapters are found and
  seldom after, never in every pass.

*Choice 1: does an open window count as watching?* (a) **No (recommended):** a GPU that
nothing uses rests whether or not the window is open, and the dashboard says "idle:
not read, so that Windows can switch it off" in place of its numbers. Opening the
window on battery then costs nothing. Its price: an idle GPU's temperature and clocks
are not shown, and its first second of work after a rest is not sampled. (b) Yes, as
the sentence at the top of this section says today ("unless a client is subscribed"):
the numbers are always there while the window is open, and the GPU never sleeps while
it is.

*Choice 2: how careful is the first build?* (a) **As above (recommended):** anything this
app has applied, any override of its own in the key, the budget switched on, each
keeps that GPU sampled and watched as today. A user who tunes the discrete GPU of a
hybrid laptop and leaves the tuning applied keeps it awake, and the clients say so in
plain words beside what is applied. (b) Let a tuned GPU sleep as well, and look at it
again when it wakes: better for the battery, and it rests on what a driver does with
an applied limit across a sleep, which is not known.

*What the clients are told.* Each GPU's sample carries its state (`awake`, `resting`,
`powered_down`; an older service's samples read as `awake`). A sample that is not
`awake` has no readings: absent, never zero. The dashboard and `gputuner status` say
which and why, and, where the GPU is kept awake by something of this app's, what it is
and how to let it go (put the tuning back, switch the budget off). The adapter budget
counts a GPU that is `powered_down` at 0 W. History keeps the states, so that a
stretch without readings is told apart from readings that failed.

*Where it goes.* The power state's read in `gt-platform` beside the device lookups
that are there; the three states and their rule pure in `gt-core`; one gate in the
engine that the sampler, the watch and the hold all ask before they call a backend
for a GPU; the sample's field on the wire; both clients.

*Not known until it is tried on a laptop with switchable graphics,* by a script that only reads:

- that Windows' power state for the discrete GPU reads off when it is idle with the
  service stopped, and on with the service of today running (the fault itself);
- that with the new build it reads off within seconds of the last use, and how long
  Windows takes;
- that a program starting on the GPU shows in Windows' counters at once, so that the
  sampling comes back with its first second;
- whether the vendor's libraries being open, without a question asked, keeps the GPU
  on (then the service has to close them for a GPU that rests, as it does for an
  adapter's restart);
- what an applied limit reads after the GPU has slept (choice 2);
- what the battery gains.

*As built (2026-11-27), against fakes.*

- *The rule* is `gt_core::idle::gpu_state`, pure, with its numbers as named constants
  (ten seconds unused, 1 % in use). Its order: watched is awake; a device that is off is
  powered down; a display attached, or not known, is awake; in use, or not known, is
  awake; unused for ten seconds rests.
- *What Windows is asked,* by the service, through one seam the engine is given: the
  device's power state from the configuration manager (`gt-platform`'s
  `device_power`), and the highest use of the adapter's engines from Windows' own
  counters (`gt-gpu-generic`'s `EngineUse`), both once a pass; and whether a display is
  attached, **only when the GPUs are matched to their adapters and at most once a
  minute after**. The service runs where Windows' graphics interface does not list an
  adapter's outputs (session 0), so there the monitors in the device tree whose parent
  is the adapter are counted instead; where neither tells anything, the display is not
  known, which counts as attached. A GPU that cannot be matched to exactly one adapter
  has all three facts unknown and stays awake. An engine that was given no seam (the
  command line's direct mode, and every test from before) knows nothing and behaves
  as before.
- *The sampler* asks the backend only for a GPU that is awake. For one that rests or is
  powered down it still stores and sends a sample in every pass, with the time and the
  state and nothing else, so that a client's check for samples that stop coming is not
  set off by a GPU that is left alone on purpose.
- *The service's other periodic work,* read function by function: the watch of what is
  applied, the hold, the settling of a start-up apply, the override's ticks and the
  safeguard ask a backend only for a GPU with something of this app's on it, which is
  awake by the careful rule. Three things asked every GPU and are now held back for one
  that is left alone: the half-minute refresh of identities and baselines, the
  override's decisions at start, and **a repeat of discovery, which waits for as long
  as any GPU is left alone** (discovery asks every GPU's libraries).
- *The budget* counts a GPU whose newest sample says powered down at 0 W; one that
  rests counts as not known.
- *The log* has one line when a GPU's state changes, with what Windows said of its
  device, its engines and its display and, where it is kept awake, by what and how to
  let it go; at most one line for a GPU in ten seconds, the next saying how many
  changes were held back.
- *The clients.* The dashboard shows one sentence in place of the readings for a GPU
  that rests or is powered down, and one quiet line above the readings for an unused
  GPU that this app keeps awake, with what does and how to let it go. The power card
  does not count an absent draw as zero, the override page takes such a GPU as idle
  before a reload, and "stale" is not said of a GPU that shows no values. `gputuner
  status` has a note for the newest sample in the same words, and `gputuner monitor`
  counts the samples that were not read and why, and never averages them in as zero.
- *Tested:* 2,352 Rust tests and 256 and 528 in the window (784). Resting and powered down
  have only been seen against fakes.
- *Left open:* everything under "Not known until it is tried" above, and with it
  whether the reads this build makes itself (the device tree, the adapters' list, the
  counters) leave a switched-off GPU alone; a repeat of discovery that waits for a
  sleeping GPU means that a service that started degraded on a hybrid laptop is not
  put right until the discrete GPU is used; the vendor's libraries stay open for a
  GPU that rests; a client's own request still wakes a GPU, so opening the window's
  pages that read the controls or the override does; `get_history` is not shown by
  the window, and `get_trend`, which its History page asks, wakes nothing.

Each sampling pass also takes one system sample: `timestamp_ms`, `on_ac`,
`battery_present`, `charging`, `discharging`, `battery_rate_mw` (signed, negative while
discharging), `battery_percent` and `battery_assist`. `battery_assist` is `true` only
when the machine is on AC and the battery is discharging, `false` when both are known
and that is not the case, and `null` when either is unknown. System samples have their
own 30-minute ring buffer.

### The history page

*Designed 2026-12-24, the owner's choice among what the planning notes still had open. Built the same day, against fakes.*

**What it is for.** The service records whether or not a window is open, and the window shows only the newest reading. After
a game nobody can see how hot the GPU got, what it drew, or why it was no faster. This page answers that. It only reads.

**What it shows,** one below the other over one time axis, for the selected GPU:

- *Temperature, power, core clock, GPU use,* and fan speed where the GPU has fans of its own. Each has its reading now and
  its highest in the time shown. Temperature and power have the limit in force as a dashed line.
- *Held back by:* one bar for each reason that occurred, filled where it applied and lighter where it did only part of the
  time, with its share of the time in which the GPU was in use: at least 10 % use, not reported idle, its reasons given. The
  words are the overlay's (`gt_core::HeldBy`): Temperature, Power supply, Power, Board limit, Voltage, Locked clocks, Other,
  always in that order, so that no bar jumps. Reasons can apply together, so the shares need not add up to 100 %. "Idle" and
  "none" are no reasons and have no bar. A GPU that was in use and held back by nothing says "Nothing"; one that was not in
  use, or gives no reasons, has no such part at all.
- Under the pointer, or moved with the arrow keys, a line through all of it: the readings are then those of that moment, and
  a dash in a gap. The highest stays that of the whole time shown.
- 5 minutes, 30 minutes or 4 hours; 30 minutes at first, afterwards what was chosen last.

What the GPU does not report is left out. While it was left alone or could not be read there is a gap, never a zero and
never a line across. No sentence explains anything.

**Where.** A page of its own, second in the list after Overview. A click on a tile on Overview whose reading it has opens it.

**The page needs a record of its own.** The thirty minutes of full samples are kept as they are. One message holds only
25 to 31 minutes of them at one a second, and fewer at a faster rate, so they cannot be the source of a longer view, nor of
thirty minutes asked for at once.

- Beside them the sampler keeps *points* (`gt_core::Trend`) in two series for each GPU: `recent`, one a second over thirty
  minutes (1,800), and `long`, one for every ten seconds over four hours (1,440). A point has the average and the highest of
  each reading above, the limits in force at its end, in how many of its samples the GPU was in use, and in how many of those
  each reason applied. A stretch without a reading makes no point. About 415 KB for each GPU, in memory only: it begins anew
  with the service, and outlives the engine, so that a repeat of discovery loses nothing (`gt_engine::Trends`).
- `get_trend { gpu, span, since_ms }`, with `span` `recent` or `long`, returns the finished points after `since_ms` in
  columns, one list for each reading. The largest answer is under a third of a message. It is at the pipe's lowest level,
  like `get_history`, is answered from memory and never wakes a GPU.
- 5 and 30 minutes are drawn from `recent`, 4 hours from `long`. The page asks for all of a series once and then for what is
  new, every second or every ten: as often as there can be a point. A window that shows another page asks for nothing. The
  readings of now are those of the `telemetry` events, as everywhere in the window.
- A step between two points of more than two and a half of the service's samples (or of the points, where those are longer)
  is a gap. A limit has no gaps: it held between two points as well.
- An older service without the method: the page says that the installed service is older than the window, as elsewhere.
- The time shown is kept with the user's other settings of the window (`history_minutes`).

**Drawn by the app,** a control beside the curve editors: no charting library, no new dependency. One colour for the
readings, the system's accent; the limits and the axis stay quiet. A temperature's scale begins at 30 °C and the others at
0; where there is a limit it is the scale's top, unless the reading went well beyond it. For the keyboard and a screen reader
the graphs are one thing, which says the moment pointed at with every value.

**Left out for now:** a file on disk or an export, marks where a profile was applied, the memory's clock and temperature,
the CPU, a comparison of two stretches, the frame rate (it is measured only while somebody asks for it).

**The command line:** `gputuner history [30m|4h] [--json]` prints the highest of each reading and the shares.
It needs the service: without one there is no record.

**Still open:** both slices are checked against fakes only. On hardware, reads only: that the graphs agree with what a game
did, that a switched-off GPU leaves a gap, and that reading it wakes none.

Tests: 3,567 Rust tests in both builds, 1,141 of the window and 384 of its pipe client.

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

*(Since 2026-12-03 the budget holds the CPU by no rule: layer 1, its split, the governor and the CPU's
curve are gone, and the drain guard steps the CPU down by itself. "The adapter budget without its rule, and
CPU limits for each group of cores" is the newer word. What was designed and measured for that rule is no
longer in this document.)*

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
- *Total draw limit* in watts, optional (owner, 2026-11-14): the most the whole system may
  draw. It is the adapter rating unless the user sets a lower value, for example to leave
  headroom on an adapter that runs hot; a value above the rating is refused. Where this
  section speaks of keeping within the adapter rating, it means this limit.

**Layer 1: the clamp.** `allowance = total draw limit - system reserve`. One function in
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

**What it needs.** Lowering the CPU share needs a lever on the CPU: see "The CPU's lever"
below. Lowering the GPU share needs a settable GPU power limit: the public
vendor interface where the driver allows it, otherwise the laptop power-budget module.
Where a lever is missing the feature degrades to what remains, down to detect-and-report
only, and says which.

**The CPU's lever** (owner, 2026-11-25: no kernel component, neither one of this app's
nor anybody else's). **Designed, not built; its first step is an experiment.**

- *Why no driver.* A kernel driver that Microsoft has not signed does not load at all,
  whoever asks; signing one takes a company, a certificate and Microsoft's programme;
  bundling someone else's ties the feature to a driver that can be blocked for every user
  at once. Windows' own means need none of that and are documented.
- *What this app does not touch.* It neither reads nor writes the package's sustained,
  boost and peak power limits. Where a manufacturer's program sets them, that program
  stays their owner (rule 5). This app can still say what sustained limit would fit the
  adapter, for the user to set there.
- *The lever* is the processor settings of the active power plan that Windows documents,
  written with Windows' power-setting calls by the service: a cap on frequency, per
  efficiency class of the cores. **Only the values for mains are ever written.** The
  budget is about the adapter; on battery the plan is as the user left it. Which of the
  settings is used (the maximum frequency, the maximum state, the boost mode), and over
  what range, is chosen from the experiment below.
- *It only ever lowers.* The cap is a reduce-only control, like the temperature limit: it
  cannot push the CPU beyond what the plan allowed before this app's first change, and
  what was there before is what a put-back restores.
- *It stays in the plan across a restart,* unlike everything this app writes to a driver.
  So the journal comes first here too, with the plan's id and the value that was there,
  and recovery at start puts back a cap that a run left behind with nobody watching it.
  A stop of the service puts it back, as for every control.
- *Others write there too:* the user, Windows' power mode, a manufacturer's program that
  changes plans with its modes. A change of the active plan is something Windows tells
  about: the cap is put back in the plan that is left and applied in the one that is
  entered. A value that somebody else has replaced is a dropped apply, said so and not
  repeated by itself, as for every control.
- *Reading.* The CPU package's draw comes from Windows' "Energy Meter" counters where the
  machine has them, into every system sample. Where it has none, the clamp has no figure
  for the CPU and says so; the drain guard still works, because the battery is its
  signal.
- *A cap on frequency is not a limit in watts.* So the clamp's CPU share is kept by a
  governor, not by one write: the cap is lowered in steps while the package's draw,
  averaged over a short window, is above its share, and raised slowly, with hysteresis,
  while it is below. The clients show the measured draw, the share and the cap, and say
  that the share is kept approximately. Steps, window and hysteresis are settings chosen
  by testing.
- *The CPU minimum* that the override's adapter warning needs is the package's draw under
  load with the cap at its floor, measured in the same calibration as the system reserve.
  Until it is measured it is named as missing.

*The first slice is built (2026-11-25): the package's draw is read.* It writes nothing anywhere.

- *The meter* (`gt-platform`, `energy_meter`) reads the counter `Power` of Windows'
  "Energy Meter" counter set by its English name, for every instance that is a package
  (its name ends in `pkg` and has a part `package<N>`, in any letter case; `_Total` is
  never counted), and sums them. Windows describes the counter as the "average power over
  each sampling interval in milliwatts". A reading that cannot be made is no reading,
  never 0 and never an old number: the first after opening, a failed counter, a value
  that is zero, negative or above a kilowatt for one package, and a sum in which any one
  package is missing.
- *The sampler* opens the meter once and fills `cpu_package_power_mw` in every system
  sample, also when the battery cannot be read. After ten failed readings in a row, and
  where the meter did not open at the start, it tries to open it again, at most once a
  minute.
- *The capability* `cpu_power` is `read_only` while a meter is open and `unavailable` with
  the meter's reason otherwise. The service's log says which, once per engine.
- *The clients.* `gputuner status` has a line "CPU package"; `gputuner monitor` gives the
  lowest, the average and the highest and how many samples had no reading. The window's
  Power card has "CPU package" and, while both are known, the sum with the selected GPU's
  draw; where the machine gives no reading it says so quietly, with the reason.
- `gputuner --direct status` takes one sample and therefore shows none; through the service it shows the latest.

Left open: the rule for which instance is a package comes from the names seen so far, and a machine that spells them otherwise reads as `unavailable`, with the names in the
reason; the counter code repeats what the generic GPU backend has for its own counters.

*The meter on other machines (looked up on 2026-11-26, from what people report of their
own machines; no other program's source was opened).*

- *AMD processors under Windows 11* are reported to list the package under the same
  name, in capitals or not (`RAPL_Package0_PKG`, `rapl_package0_pkg`; desktop and
  laptop Ryzen parts of several generations), and beside it one instance for each core
  (`RAPL_Package0_Core3_CORE`). The rule as built takes the first and leaves the cores
  out, which a test now pins: the cores are part of the package's draw.
- *Windows 10* is reported not to have the counter set on an ordinary PC; it came with
  Windows 11's own processor driver. There the capability `cpu_power` reads
  `unavailable` with its reason, and **the adapter budget cannot be switched on**: it
  needs the meter. That is a limit of the audience, not a fault, and the clients say
  it as they say every missing piece. (Decided the same day: the app supports Windows
  10 and 11, and the meter's reason names both; see "Which versions of Windows the app
  supports".)
- *Not known:* an Arm machine's names, and whether any machine lists a package under
  another word than `package`.

*The cap as a control set by hand* (slice 2; settled 2026-11-25, before it was built).
*(Since 2026-12-03 it is one limit for each group of cores, kept across restarts, and
the budget no longer owns it: "The adapter budget without its rule, and CPU limits for
each group of cores". What is not changed there stands.)*

- *What is written:* the mains value of "Maximum processor frequency" of the active power
  plan, for each of the three efficiency classes Windows has the setting for, all to the
  same number of megahertz, through Windows' power-setting calls; and then the plan is
  made active again, which is how Windows takes a changed value. Nothing else in the plan
  is touched, and never a battery value. Beside the override's values in the display
  adapter's key, it is the only thing this app writes that outlasts a restart of Windows.
- *Range.* From a floor of 1000 MHz, the lowest that was tried, in steps of 100 MHz. Both
  are this app's choice, not hardware values. There is no upper end: a cap above what the
  cores reach does nothing. On a processor whose nominal frequency, as Windows reports
  it, is at or below the floor, the cap is not offered.
- *It only lowers.* Where the plan already holds a cap on mains for any class, a request
  above the lowest of them is refused: this app does not raise what somebody set. What
  was there for each class is what a put-back writes.
- *Journal first.* A file of its own in the data folder records the plan's id, the three
  values that were there, the value about to be written, the boot session, the client's
  account and the service's process, flushed before the write. The write is read back;
  a value that does not read back as written is put back and reported.
- *One at a time.* A second request while a cap is applied replaces it: the journal keeps
  the values from before the first.
- *The watch* looks every few seconds, with the others. The active plan is another one:
  the cap is put back in the plan that was left and applied in the one that is active,
  journal first, and if that plan already holds a lower cap it is left as it is and the
  apply ends there, said as an incident. A value in the active plan that is no longer
  what this app wrote: somebody else changed it; the apply is dropped, nothing is put
  back over their value, and it is not repeated.
- *When it goes away.* "Clear" puts back the three values. So does a stop of the service
  and a shutdown of Windows, because this setting would otherwise still be there at the
  next start. A journal entry found at a start of the service's process, left by a run
  that ended without that, is put back where the plan still holds what this app wrote
  and closed either way. An engine that replaces another in the same process (after a
  restart of the display adapter, for one) takes the entry over and goes on watching.
- *Who may.* `tune`, like every control within factory limits; reading it is open to
  everyone. Not in Safe Mode. The in-process engine of `--direct` stores nothing and
  sets no cap.
- *On the wire:* `get_cpu_cap`, `set_cpu_cap` with the megahertz, `clear_cpu_cap`, and the
  event `cpu_cap` at every change. On the command line: `gputuner cpu-cap`, `cpu-cap set
  <MHz>` and `cpu-cap clear`. The window gets it with the budget's page. (It did not until
  2026-12-02: see "The fifth round". It showed the cap and never set or cleared one
  until 2026-12-03; since then the Limits page sets and clears the groups' limits.)

*The second slice is built (2026-11-25): the cap, set by hand.* Tested against fakes (1970
Rust tests, 596 C# tests). **No power setting has been written by it yet,** and no agent
ever ran the code that writes one.

- *The plan* (`gt-platform`, `power_plan`) reads the active plan, the machine's plans, a
  plan's caps and the nominal frequency, and writes the mains value of the three settings
  through `PowerWriteACValueIndex`, making the plan active again only when it is the
  active one. It refuses an id that is no GUID or no plan of the machine. The two calls
  that change something are left out of test builds.
- *The engine* reaches the plan only when it is handed one: the installed service hands
  it the writing one, the in-process engine a reading one, and every other engine has
  none and says the cap is unavailable. The journal is `cpu-cap-journal.json` in the data
  folder. Set, clear, the watch, the start and the stop are as "The cap as a control set
  by hand" says; the cap's state belongs to the data folder, not to one engine, so an
  engine that replaces another goes on with it, and a closed engine still serves it.
- *The service:* `get_cpu_cap`, `set_cpu_cap` and `clear_cpu_cap`; the `cpu_cap` event to
  every subscriber; the watch at each tick; the put-back at a stop and at a shutdown,
  before the GPU's values; the start's look on every engine taken into use. Refusals:
  `out_of_range` for the range and the "only lowers" rule, `not_available` where the cap
  cannot be set and in Safe Mode, `readback_mismatch`, `internal` when Windows refuses a
  power call.
- *As built, where the text above does not say:* when somebody else changed some of the
  three classes, the classes that still hold this app's value are put back and theirs are
  left alone. An apply that fails puts every class back to what was there before. A
  put-back at start that fails keeps its entry, so that the next start tries again.
- *Command line:* `gputuner cpu-cap` shows the state, the plan and its caps, what a clear
  would put back, the range and the newest incident; `cpu-cap set <MHz>` and `cpu-cap
  clear` change it.

*The calibration* (slice 3; designed 2026-11-25; the owner agreed to the three choices
marked below the same day). The clamp needs two numbers that only this
machine can give.

- *The CPU minimum:* what the package draws with every core busy and the cap at its floor.
  **Measured on mains,** because the cap is a mains value and does nothing on battery. The
  service keeps every core busy for about twenty seconds, sets the cap to the floor for
  that time through the control of slice 2 (journal first, as always), takes the median of
  the package's draw over the last ten seconds, and clears the cap.
- *The system reserve:* everything that is neither the CPU package nor a GPU. **Measured
  on battery,** where the battery's discharge is the whole machine's draw, since nothing
  reports what the adapter delivers. Each second gives one figure: the discharge, less
  the package's draw, less the draw of every GPU that reports one. It is measured twice,
  for about forty-five seconds each: with the machine idle, and with every core busy,
  because fans and conversion losses rise with the load. The first fifteen seconds of
  each are left out, since a battery reports its rate with a delay; the median of the
  rest is that phase's figure.
- *Choice 1: the service makes the load itself,* on threads of the lowest priority in its
  own process, for the seconds a measurement needs and no longer. The other way would be
  to have each client make it, and then a client that dies leaves the service measuring
  an idle machine and storing a number that is too low.
- *Choice 2: the reserve that is stored is the higher of the two figures.* A reserve that
  is too high costs a little performance; one that is too low drains the battery, which
  is what the budget exists to prevent. Both figures are kept and shown.
- *Choice 3: two separate steps,* each asked for by the user when the machine is in the
  right state: the CPU minimum on mains, the reserve on battery. The service never waits
  for a cable to be pulled (rule 7); it refuses a step whose state is not there and says
  what to do. The clients say before the reserve: unplug the adapter, set the screen as
  you use it, leave the machine alone for a minute and a half, plug it in again
  afterwards.
- *What is refused, with nothing stored:* a step in the wrong power state; a battery
  whose rate cannot be read or does not move; no energy meter; a cap this app has
  applied by hand (clear it first; a cap that an earlier calibration could not put
  back is named as that since 2026-12-02); a battery below 30 %; a result that does not add up
  (a reserve below 2 W or above 150 W, a CPU minimum that is not below the draw without
  the cap). A GPU whose draw cannot be read is counted into the reserve, which errs on
  the high side, and the result says so.
- *While it runs* the state says which step and phase is under way and when it ends, and
  an event goes out at each change; a client only watches. It can be cancelled, and it
  ends by itself, cap cleared and load stopped, when its time is up, when the power state
  changes under it, or when the service stops.
- *Where the numbers live:* in a file of their own in the data folder, beside the
  machine's settings, each with when and how it was measured. The reserve can also be typed in or adjusted by the user, and then says so.
  Storing either needs `configure`, like the adapter rating; reading is open to everyone.
- *On the wire:* `get_budget` (the rating, the reserve and the CPU minimum with their
  origin, a calibration under way and how the newest one ended; the total draw limit
  joins them with the clamp), `start_calibration` with the
  step, `cancel_calibration`, `set_system_reserve`, and the event `budget`. On the
  command line: `gputuner budget`, `budget calibrate cpu-minimum`, `budget calibrate
  reserve`, `budget reserve <watts>`.

*The third slice is built (2026-11-25): the calibration.* Tested against fakes (2063 Rust
tests, 605 C# tests), with a load, readings and a clock the tests supply. **No calibration
has run on a real machine yet,** and no agent ran one.

- *The engine* runs one calibration at a time, driven by the sampler's passes. The CPU
  minimum: the load for twenty seconds; the draw without a cap from the first five; the
  cap at the floor, set through the cap control with the account "the calibration of the
  CPU minimum, for" the client; the median of the draw over the last ten seconds, counted
  only from passes after the cap was really set; the cap cleared and the load stopped.
  The reserve: forty-five seconds idle and forty-five with the load, the first fifteen of
  each left out, a phase with fewer than ten figures refused, the higher figure stored
  and both kept.
- *The load* is one thread per logical processor in the service's process, at the lowest
  priority Windows has; if one of them cannot lower its priority, none runs.
- *It ends by itself* when its time is up, when the power state changes under it, when a
  reading it needs (the power state included) is missing for ten seconds, on cancel, at a
  stop of the service and at a shutdown of Windows, each with its sentence, the load
  stopped and the cap cleared. It also ends, leaving the other value alone, when somebody
  sets a cap by hand during it or replaces the one it set. Since 2026-12-02 it also
  ends when nothing looked at it for more than three seconds (a sleep, or a service
  held up), and the load stops by itself ten seconds after the run's limit; see
  "The ninth round".
- *The numbers* are in `budget.json` in the data folder. The in-process engine reads that
  file and stores nothing.
- *The service:* `get_budget`, `start_calibration`, `cancel_calibration`,
  `set_system_reserve` and the `budget` event. Refusals: `not_available`, with the
  sentence, for everything that keeps a calibration from starting; `out_of_range` for a
  reserve out of bounds; `invalid_params` for a step that is none.
- *Command line:* `gputuner budget`; `budget calibrate cpu-minimum` and `budget calibrate
  reserve`, which without `--yes` only say what the step does and what to do first, and
  with it start the run, print each phase with the seconds left and end with the
  service's sentence (Ctrl+C cancels); `budget cancel`; `budget reserve <watts>` and
  `budget reserve clear`. Only a run that stored a number is exit code 0.

*The window's budget page* (slice 6). **Designed 2026-11-26; the owner answered all
four choices the same day: as recommended** (its own page; the limit is the rating
until the user sets one, with the note; the curve drawn and in words; both calibrations
from the page). Everything the page does exists on the
wire and on the command line already (`get_budget`, `set_budget_enabled`,
`set_total_draw_limit`, `set_system_reserve`, `start_calibration`,
`cancel_calibration`, the `budget` event; all at the `configure` level, which the
window has without being restarted as administrator). The page adds no rule of its own:
every figure and every sentence of state is the service's.

- *Where.* A third page beside "Dashboard" and "Beyond factory limits", named
  "Adapter budget". The dashboard's power card keeps the battery's line, the CPU's
  line and the pair, and gains one line of the budget's state (off; on with its cap;
  what is missing) that leads to the page. The adapter's rating moves to the page,
  where the other numbers are. *(Choice 1: its own page, or everything inside the
  dashboard's card. Recommended: its own page; the card has no room for a curve.)*
- *Top of the page:* what the budget is for in two sentences, its state (off, on, what
  is missing with what to do about each), and one button, "Switch on" or "Switch off".
  Switching on asks once, in a dialog that says what will happen in this machine's own
  figures: the cap that will stand, that **no core runs above it whether one is busy or
  all of them,** what that costs work that leans on a few fast cores, and that a limit
  in watts in the manufacturer's program, where there is one, does not cost that (with
  the figure to set there). Switching off asks nothing.
- *The numbers,* each with its figure, where it came from and when, and its control: the
  adapter's rating (a box, Save, Clear); the total draw limit (a box, Save, "Use the
  rating"); the system reserve (measured or entered; "Measure", and a box to enter or
  adjust it); the CPU's curve ("Measure"). Under the limit a standing note: the rating is
  the adapter's own figure, and a laptop may let its battery help below it; how to tell
  (the battery's line on the dashboard while everything is busy) and that the limit is
  then to be lowered. *(Choice 2: what the limit is before the user has set one.
  Recommended: the rating, with the note, until the drain guard can find the figure by
  itself.)*
- *The curve,* drawn: the points, the last rise, the share as a level line, the same
  curve read with the margin, and the standing cap where the two meet; beneath it the
  same in words and a table of the points, so that nothing is said by the drawing
  alone. *(Choice 3: drawn and in words, or words and table only. Recommended: both;
  the drawing is what makes the rule plain at a glance.)*
- *The clamp,* live: the allowance and the share with their arithmetic, the standing
  cap with the curve's draw and what it is read as, the cap held and whether it is
  trimmed, the draws it steers by, the status in the service's words, the highest draw
  seen at the floor, and the advice line on the sustained limit.
- *Measuring from the page.* "Measure" opens a dialog that says what the step does,
  how long it takes and what to do first, in the words the command line has (for the
  curve: plug the adapter in, close what uses the GPU, the machine's strongest state;
  for the reserve: that the adapter is to be unplugged when asked and plugged in again
  after). While a calibration runs the page shows its phase, each point of the curve
  as it comes with the cap that follows, the time left at most, and "Cancel". The
  outcome is the service's sentence. The page starts nothing by itself and a
  calibration started elsewhere shows the same way. *(Choice 4: both calibrations from
  the page, or the curve only, with the reserve, which needs the adapter pulled, left
  to the command line. Recommended: both; the dialog says when to unplug and the
  service already ends the run if the power state is wrong.)*
- *What the page never does:* it sets no cap by hand (that stays with `tune`; since
  2026-12-03 the Limits page sets the groups' limits), makes no
  load of its own, and does not switch the budget on as a consequence of anything else
  (a finished calibration, a saved number).
- *Built as the other pages are:* a view model per card, the client's methods and the
  `budget` event in `GpuTuner.Ipc`, texts in their own files, every state reachable in
  tests against a fake client, and renderings of each state for checking the layout
  without the real window.
- *With it, one wart goes:* the first state after switching on says that no sustained
  limit can be given until the first pass has read the GPUs' limits; the engine is to
  read them before it answers.

*The page is built (2026-11-26), tested against fakes and looked at in renderings; it
has not been opened in the real window or met the real service yet.*

- *On the wire, for the page:* the budget's state says the margin the rule reads the
  curve with (`curve_margin_percent`) and where the curve in use stops rising
  (`curve_rise_end_mhz`), so that a client draws the curve as the rule reads it without
  a rule of its own. **While the budget is off the clamp says what would hold if it
  were switched on** (status `off`; the allowance, the GPUs' limits, the share, the
  standing cap, the fitting sustained limit, the over-by figure, each as far as its
  numbers are known; no cap held, no draws). Nothing is written by that; the GPUs'
  limits are read when the state is asked for and an allowance exists. The answer to
  switching on has the fitting sustained limit at once.
- *The page as built:* third in the strip, Alt+A. The state in a sentence with what is
  missing; "Switch on..." opens the dialog with this machine's figures (the cap, that
  no core runs above it, what that costs, the limit in watts to set in the
  manufacturer's program instead) and Cancel is its default; switching off asks
  nothing; a refusal is the service's sentence. The four numbers with their boxes and
  buttons, the rating moved here from the dashboard. The curve drawn from WPF's own
  shapes: the measured line, the same read with the margin up to the last rise, the
  share, the standing cap, the last rise ringed; the same in words and a table. The
  clamp live from the `budget` event. "Measure..." opens a dialog per step; a run under
  way shows its step, each point with the cap that follows, the time left at most and
  Cancel, and locks the other controls. An older service leaves a sentence and nothing
  to press. The dashboard's power card has one line of the budget's state and a button
  to the page in place of the rating's box.
- *It never switches on by itself:* tests hold that no `set_budget_enabled` is sent
  after a measurement or a saved number.
- *Two sentences made right on the way.* The note under the limit said to watch for "discharging" on mains;
  not every laptop reports it, so the note names the falling charge as the sign as well. The command line's
  sentence for `let_go` still said the cap was taken away; it stays where it stands.
- *The command line while the budget is off* says "standing cap once the budget is
  on", from the would-hold figures.

Tested: 2,176 Rust tests; 219 in the wire library and 447 in the window (666, from 609).
Renderings of the page at the smallest and at a usual width for: off with things
missing, off and ready, on and holding with the curve, a calibration under way, an older
service, and the three dialogs; nothing clipped.

Left open: the page in the real window and against the real service; a change of a
GPU's highest limit while the budget is off sends no event (fixed on 2026-12-02, see "The sixth round") (the page reads the state
when it opens and after a saved number); while off, every `get_budget` reads the GPUs'
controls (since 2026-12-02 never those of a resting GPU, and never under the budget's
lock; see "The eighth round"): as first written, the GPUs'
controls once an allowance exists, without a cache; the line asking to plug the adapter
in again after a reserve run clears only on the first sample on mains.

*The drain guard, second design* (slice 5). **Designed 2026-11-26; the owner answered
all three choices the same day: as recommended** (the read-only step and the experiment
first; a learned limit that stays; the CPU's cap only). Not built. It replaces "Layer 2: the drain
guard" above where the two differ.

- *What the first design assumed and a machine need not do.* The guard was to watch for "on mains and
  discharging". The first sign can be the battery's voltage, down within seconds; the second, later, its charge
  leaving 100 %. So the flag alone may see nothing.
- *What there is to watch,* each from Windows' documented battery interface, readable
  without rights: the discharging flag and rate (where a machine reports them); the
  battery's **voltage**; its remaining charge; and whether it stops charging under
  load. The voltage is steady to one step of the reading at rest and under loads the adapter carries; a fall of some
  hundred millivolts in the first seconds of a load it does not carry. It also moves for other
  reasons (down, over minutes, when a charge ends), so a rule needs both
  the size and the speed of the fall, and the draw rising with it.
- Every step with the owner's agreement and the stops the runs so far had. *(Choice 1:
  this read-only step and its experiment first, or a rule built now from the one trace.
  Recommended: the step first; a rule from one trace would be a guess with a number on
  it.)*
- *What the guard then does when the battery helps on mains:* it **lowers a learned
  limit and keeps it.** The learned limit is a total draw limit of the machine's own,
  stored beside the user's; the limit in use is the lower of the two. At a detection it
  becomes what the machine was drawing at that moment (the pair and the reserve) less a
  step, and the standing cap follows at once, as it does for any change of the limit.
  It is not raised again by itself: the next time the same load comes, the cap already
  stands where it has to. The clients show the learned limit, when and at what draw it
  was learned, and a way to forget it. *(Choice 2: a learned limit that stays, or the
  first design's lowering in steps and slow restoring with hysteresis. Recommended: the
  learned limit; a guard that restores by itself walks back to the edge it has just
  left, which is what the standing cap exists to avoid.)*
- *It steers the CPU's cap only.* When the cap is at its floor and the battery still
  helps, the guard says so and by how much; it does not lower a GPU's limit in this
  slice. *(Choice 3: the CPU only, or the GPU's limit as well once the CPU is at its
  floor. Recommended: the CPU only for now; lowering a GPU's limit under a running game
  is its own design, with the profile that owns that limit.)*
- *What it never does:* raise anything; act on battery; act on a sample without a power
  state; or count a battery that is only charging more slowly.
- *What the page gains:* the battery's voltage beside its line, the learned limit with
  its origin, and "Forget what was learned".

*The guard's first step is built (2026-11-26): the battery's voltage in every sample.*
Nothing is steered or judged by it.

- *Read* through Windows' documented battery interface (the battery device class, the
  battery's tag, its status), for reading only, by a reader that keeps its handles and
  lists the batteries anew, at most every two seconds, when a read fails; a read in those
  seconds is none. With several batteries the lowest; if one of them cannot be read, none.
  0 and anything above 100 V are no reading.
- *On the wire:* `battery_voltage_mv` in the system sample, in the telemetry answers,
  the history and the event. With it the widest system samples no longer fit one frame
  at 4096, so `get_system_history` has its own cap of 3600 samples (3200 since 2026-12-03, when
  the sample gained the cores' speeds; the GPUs' history
  keeps 4096); 1800 are kept at the usual pace.
- *Shown:* `status` has a line for it; `monitor`'s summary has its lowest and highest
  over the watch, since a fall within seconds is the thing to look for; the window's
  power card has it on the battery's line with one sentence on what a sudden drop
  means; the budget page's note names it. Where a machine gives none, nothing is said.
- Tested: 2,184 Rust tests; 219 and 454 in the window (673).
- Left open: the reader has not met a battery being withdrawn and announced anew on
  the real machine (only through the fake); on a machine without a battery it lists
  the devices once at start and once a minute.

**The guard's rule, in numbers. Proposed 2026-11-26; the owner answered all three
choices the same day: as recommended** (learn only from proof; learn only near the
limit; build it now).

- *When it watches:* the budget on, the sample on mains, a battery there, no
  calibration under way.
- *Proof that the battery helps,* any one of: (1) on mains and discharging by
  Windows' flag in three samples running; (2) a **sag** (below) during which, or
  within two minutes of which, the charge falls by a point with the machine on mains
  throughout; (3) a second sag within ten minutes of the first one's end.
- *A sag:* the battery's voltage 150 mV or more under its middle value of the minute
  before, in five samples running, on mains, with the pair's draw and the reserve at
  two thirds of the limit in use or more. A charge that ends lowers the voltage
  over minutes, which a comparison with the minute before does not catch. **(Changed on 2026-11-26: the
  150 mV and the 75 mV below are now shares of the resting voltage; see "The sag as a
  share of the resting voltage".)**
- *On a sag alone the guard does not learn.* It lowers the cap by the governor's
  trim (as many steps as take one band off the CPU's draw by the curve), holds that
  for as long as the sag lasts and a minute more, puts the standing cap back and says
  what it did. *(Choice 1: learn only from proof, or from the first sag. Recommended:
  from proof; the rule for the sag rests on one trace, and a learned limit stays.)*
- *On proof it learns:* the learned limit becomes the pair's draw over the five
  seconds before the first sign, with the reserve, less one band (8 W), in whole
  watts; never above the limit in use less one band. It learns only when that draw
  with the reserve was two thirds of the limit in use or more: a battery that
  discharges on mains at a low draw is a weak charger or the firmware's own doing,
  and is said, not learned. *(Choice 2: this bound, or learn at any draw.
  Recommended: the bound.)*
- *What is kept and shown:* the learned limit, when it was learned, at what draw and
  by which proof; every sag with its size and what the guard did; "Forget what was
  learned" in both clients.
- *(Choice 3: build this now, or leave the guard until a machine shows a battery
  that helps under the cap. Recommended: build it; it costs nothing while the battery
  is left alone, and the case it is for cannot be made on purpose without risking
  the adapter.)*

*What the build fixes beyond those numbers* (`gt_core::guard` holds every one as a
named constant):

- *The limit in use* is the lower of the user's total draw limit (or the rating) and
  the learned limit; the allowance, the share and the standing cap are worked from
  it. The state says it (`limit_in_use_mw`).
- *The middle value of the minute before* is the median of the voltage over the 60
  samples before the sag's first low sample, counting only samples on mains that are
  no part of a sag or of the hold after one; with fewer than 30 of them no sag is
  judged. It is kept as it was for as long as the sag lasts.
- *A sag ends* when the voltage is back within 75 mV of that value in five samples
  running, or when the machine leaves mains or the voltage cannot be read for ten
  seconds.
- *The draw a limit is learned from:* the pair's draw averaged over the five samples
  up to the first sign (the samples that made the sag, or the last five at the third
  flagged sample); for a second sag, the lower of the two sags' draws.
- *After the machine comes onto mains, and after a limit was learned,* nothing is
  judged for 60 seconds, and the minute's values are gathered anew.
- *A sample without a battery* (firmware may withdraw it for seconds) breaks every run of samples and
  proves nothing.
- *Where a machine gives no voltage* the guard watches the flag alone; where it gives
  neither, it says that it cannot watch.
- *Storing a new adapter rating forgets the learned limit:* it was learned for the
  adapter before. Setting the user's own limit does not.
- *On the wire:* the budget's state gains `limit_in_use_mw` and `guard` (its status,
  the learned limit with its origin, the newest sag, the newest proof that was not
  learned from); one new method, `forget_learned_limit`, at the `configure` level.
- *Kept across restarts:* the learned limit, in the budget's own file. The newest
  sag and the proof not learned from are the running service's memory.

*The guard's rule is built (2026-11-26), against fakes.*

- *Where it is:* the numbers and the wire types in `gt_core::guard`; the rule as a
  pure state machine fed one reading a second in the engine's `budget/guard.rs` (with
  `guard/proofs.rs` and its sentences in `guard/words.rs`); the engine's side in
  `budget/drain.rs` (the trim's ceiling, learning, forgetting). The guard is fed in
  the clamp's pass, before the governor, with the same sample, so a limit it learns is
  in that very pass's figures. The governor gained one seam: a ceiling on the cap.
- *The trim* starts from the standing cap and takes as many steps off as lower the
  CPU's draw by one band on the curve, rounded up, at least one. When it ends the cap
  comes back up **a step at a time by the governor's own rule for raising**, not at
  once: the standing cap is back within seconds where the draw leaves room, and not
  at all where it does not.
- *Off mains:* a reading known to be on battery ends a sag at once; a reading whose
  power state is not known only breaks the runs, and ends the watch on the charge.
  The minute's hold after a sag runs on by the clock.
- *A gap* (since 2026-12-02): two readings more than 20 seconds apart are not one
  series. The guard forgets what it watched (a sag under way ends unjudged and its
  trim with it, the watch on the charge, the flagged readings, the resting voltage),
  learns nothing from it, says so once and settles as after coming onto mains. A
  limit already learned and stored is not touched. See "The ninth round".
- **With the cap at its floor nothing more is learned.** A proof then says so in the
  log, once for the run, with the draw and by how much the CPU's floor draw is over
  its share: a lower limit would change nothing, since the guard steers the CPU's cap
  only. (Without this a battery that keeps discharging beside a busy GPU would have
  lowered the learned limit by a band every minute for as long as it lasted.) The
  same where nothing is left beside the reserve.
- *A proof that was acted on is used up:* its sags and its run of flagged readings do
  not prove again, also where the limit could not be stored. A run of flagged
  readings at a low draw is said once; if the draw rises near the limit while it
  lasts, it is learned from then.
- *A new rating:* any stored rating other than the one before, clearing it included,
  forgets the learned limit, with a line in the log. If the file cannot be written
  the learned limit stays in use, which only lowers.
- *`forget_learned_limit`* is journalled and logged like the user's own limit, is
  refused while a calibration is under way, restarts the guard's settling, and with
  nothing learned changes nothing. Direct mode does not offer it (it stores nothing).
- *The command line:* `gputuner budget` says the limit in use and where it comes
  from, the guard's line for each status, the newest sag and the newest proof not
  learned from; `gputuner budget forget`; `budget limit` says when a lower learned
  limit still holds. Against an older service nothing is said of the guard.
- *The window:* the page's part "Drain guard" under the clamp (the status in a
  sentence, the learned limit with its origin, "Forget what was learned" behind a
  question in the state's figures, the newest sag, the newest proof not learned
  from); the limit's line and the allowance's arithmetic name the limit in use; the
  dashboard's budget line names a learned limit. The page forgets only through that
  button. An older service: the part is not shown.
- *The log* carries every step as a sentence with its figures: mains coming back and
  the settling, a sag with its voltages and draw, what the trim lowered to, the sag's
  end and how, each proof, the limit learned with its arithmetic, a proof not learned
  from and why.
- Tested: 2,246 Rust tests (the rule reading by reading, a model test over random
  walks, the engine pass by pass, the service's method and event); 225 and 481 in the
  window (706). The releases are built. The wire example's learned time was made
  equal to its sag's, since a second sag is proof at the moment it is recognised.
- Left open: none of it has run against a real battery, a real plan or the installed
  service. A firmware that discharges its battery on mains on purpose (a battery-care
  mode) while the machine draws near its limit would be learned from; "Forget what
  was learned" is the way back, and a machine that does this is not known. What counts as a sag rests on few readings.
- **The sag as a share of the resting voltage** (owner, 2026-11-26: the app is for a
  large audience; "yes, make it relative"). A sag was a fixed number of millivolts under the resting
  value. Batteries rest at different voltages
  (three cells in series near 12 V, four near 16 V), and the same strain moves each by
  its own share, so the same millivolts would be too deaf on one machine and too jumpy
  on another. Now: **low is 0.9 % of the resting value or more under it, and back is
  within 0.45 % of it,** each to the nearest millivolt, of the resting value the guard
  already keeps (`SAG_PER_10000`, `SAG_END_PER_10000`, `sag_mv`, `sag_end_mv` in
  `gt_core::guard`). On a battery resting at 12.4 V it
  is 112 mV and 56 mV. The log's sentence for a sag's end names the figure for the
  battery at hand ("back within ... V of ... V"). Nothing on the wire or in the
  clients changed: a sag carries its resting value and its fall, as before. Everything
  else of the rule is as it was. **The fraction itself still rests on few readings;** what would correct it is traces from other batteries, which the service's
  log gives whenever a sag is recognised. 2,258 Rust tests (a three-cell battery beside
  the four-cell one, through the rule).
- *Added the same day, after the commit of the rule:* while a learned limit stands, the
  page says under the rating's box that saving another rating, or clearing it, forgets
  it; the switch-on question names a learned limit that is in use, with its proof and
  the way back; and `gputuner adapter set` and `adapter clear` say when the learned
  limit went with the old rating (`--json`: `forgot_learned_limit_mw`), for which they
  read the budget before the change and, when something was learned, after it. 2,247
  Rust tests; 706 in the window.

**Which versions of Windows the app supports: Windows 10 and Windows 11** (owner, 2026-11-26). Tuning and
the override need nothing that Windows 10 lacks as far as is known. **The adapter budget needs the CPU's
energy meter, which Windows 11 provides and Windows 10 usually does not;** on a machine without it the
budget cannot be switched on, the capability `cpu_power` reads `unavailable`, and the reason every client
shows says so. Nothing has been run on Windows 10.

*The battery's part of the safeguard. **Proposed 2026-11-26; the owner agreed the same
day ("yes, as proposed"); built against fakes.***
The override's design leaves it to the adapter budget ("The battery's part of the
safeguard comes with the adapter budget"), and the guard as built steers the CPU's cap
only. One case is left without an answer: a power limit above the factory maximum is
applied, the CPU's cap is already at its floor, and the battery still helps. The guard
then learns nothing and says so, and nothing else happens, although the one thing that
could still give way is this app's own raise.

- *Proposed rule:* with the budget on, a proof of the guard's (any of its three) that
  comes while the cap is at its floor and a limit above the factory maximum is applied
  on a GPU **sets that limit aside**, as the safeguard does after a hardware power
  brake: it is put back at once, the controller's target first; its profile, when it
  came from one, becomes `suspect` and loses its start mark; an incident `set_aside`
  says that the battery was helping on mains with the CPU already at its lowest, with
  the draw. Bringing it back is applying and keeping it again by hand, as after every
  setting aside. Nothing is learned from that proof.
- *Why the CPU gives way first and the raise only then:* the raise is what the app is
  for, and the budget already takes the CPU's share from what the GPUs' highest limits
  leave. The other order (any proof under a raised limit sets it aside before a lower
  limit is learned) would take the raise away at the first sag near the limit.
- *With the budget off* nothing watches the battery, and the proposal leaves that so:
  the plan's adapter warning is what is said then. Watching the battery whenever a
  raised limit is applied, budget or not, would need the reserve and a limit to judge
  "near the limit" by, which is the budget's numbers again.
- It only lowers: a limit goes back to what the factory allows.

*As built (2026-11-26):*

- *The sign* is the guard's own: where a proof comes and the standing cap is the floor
  already (the case in which nothing is learned), the budget leaves what it saw for the
  engine, which hands it to the safeguard in the same pass. "Nothing is left beside the
  reserve" is not that case and sets nothing aside.
- *What is set aside:* on every GPU that has a limit above its factory maximum applied,
  the whole apply is put back at once through the safeguard's one function
  (`Tuning::set_aside`), exactly as after a hardware power brake. Where no raised limit
  is applied, nothing is written and nothing is said beyond the guard's own line.
- *What is said:* the guard's line ends "...so the limit of N W is not learned; where a
  GPU's limit above its factory maximum is applied, the safeguard sets it aside." The
  safeguard's line and the incident `set_aside` say: "the power limit of ... W, above
  its factory maximum of ... W, was set aside: the drain guard had proof that the
  battery helps on mains (the battery discharging on mains) while the CPU and the GPUs
  drew ... W, with the CPU's cap at its floor already; what was applied was put back at
  once, to ...; the profile ... is suspect ...". Both clients show a `set_aside` incident
  already; nothing of theirs changed.
- *Once for a proof:* a proof that was acted on is used up, as for a learning, so a
  battery that goes on discharging sets aside once and is not said again.
- Tested: through the engine, on the safeguard's test machine (a ceiling of 200 W on
  trial, a kept and marked profile of 190 W applied) with the budget's fakes over the
  same data folder: 61 quiet seconds set nothing aside; 200 seconds of a battery
  discharging on mains near the limit set the limit aside once, leave the profile
  suspect and without its mark, record the incident, learn nothing and leave the cap at
  its floor. And the same proof with no raised limit applied writes nothing.
- Left open: a put-back that fails is tried again only at the guard's next proof, not at
  every look as the watch's is; the budget page says nothing of a setting aside (the
  dashboard and the override page show the incident); it cannot be produced on purpose without
  risking an adapter.

*Slices,* each with something to run: (1) read-only: the package's draw in the system
sample, a capability for it, the command line and the window; (2) the cap as a control
that is set by hand (journal, read-back, put-back, recovery at start, the plan's change),
with `tune`; (3) the calibration of the system reserve and of the CPU minimum, on
battery; (4) the clamp: the total draw limit, the split, the governor; (5) the drain
guard; (6) the clients' budget page, with the advice on the sustained limit.

**Read-only part (no hardware writes).** Battery readings in every sample (`on_ac`,
`charging`, `discharging`, `battery_rate_mw`, `battery_percent`), a `battery_assist`
flag (on AC and discharging), the share of a session spent in battery assist, and the
stored adapter rating. Capabilities: `battery_telemetry` and `adapter_budget`.

**Ties to other features.** The thermal soak reports battery assist as a failure. Before
a raised GPU power ceiling is applied, the app warns, and asks for the warning to be
acknowledged, if that ceiling plus the CPU minimum plus the reserve exceeds the total draw
limit. The budget applies at boot-apply and from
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

## Intel GPUs

*Designed 2026-12-23. The first step reads and sets nothing: clock, voltage, temperatures, fans and power
where Intel's driver gives them. Setting anything on Intel's cards is a step of its own and needs somebody
who has one.*

**The library.** Intel's graphics driver brings a control library (`ControlLib.dll` in the system directory).
It is loaded by its full path, as NVML is, and nothing of it is bundled. Its licence allows its use on Intel's
platforms and forbids taking it apart, so the header and the documentation Intel publishes are the only
source, and the structures are written fresh from them. Five calls are looked up, and none of them sets
anything: `ctlInit`, `ctlEnumerateDevices`, `ctlGetDeviceProperties`, `ctlPowerTelemetryGet`, `ctlClose`.

**What was found by reading** (integrated graphics, not elevated):

- The devices' handles answer "not initialised" to every call unless the library was first asked how many
  there are, and then for the list.
- One reading takes about 0.2 ms. The library gives the same reading again within 50 ms (Intel's documentation).
- Started without Level Zero the library takes 1 MB of memory, with it 28 MB, and the readings are the same.
  Intel's own samples start it with Level Zero for their cards. So it is started without, and anew with it
  only where one of the adapters is a card of its own (not tried).
- **The energy counter of integrated graphics is the processor package's**: with the processor loaded and the
  graphics idle it gave the same draw as Windows' energy meter for the whole package. The app has that already
  ("CPU package"), so for integrated graphics no GPU power is shown.
- The five "limited by" flags do not say whether the driver fills them in. On integrated graphics none was
  set while the clock was lowered for want of work, which one of them is for. So they are read for cards
  only.
- A second start in the same process gives the same handle, and a close then says that somebody else still
  has it open. Started on one thread, read on a second, closed and freed on a third, and started again, the
  library answers as before.

**Who reads what.** The Intel backend (`gt-gpu-intel`) stands on the generic one, which it keeps inside: name,
PCI ids, memory in use and total stay Windows', and so do the bus address and the driver's version, from Windows'
record of the device. So who the GPU is, and the key of its baseline, do not depend on whether the library runs.
From Intel's library come the clocks, the voltage, the temperatures, the fans, the limiter and the share of time any
engine was busy; that share and the power are worked out from two readings of a counter, at most ten seconds apart.
Where the library has no value, Windows' stands (use, core temperature). An item counts only when the library says
it is supported, gives it in the unit the documentation names, and it can be true; anything else is absent, never
zero. A card's power is the whole card's where the library has that, else the chip's.

**The id stays the one the generic backend gives.** A GPU is the same GPU whether or not the library starts
this time, and what is stored for it stays its own.

**Matching.** The library gives each adapter's LUID, which is also what Windows lists it by. The device's record is
found by its PCI ids, and with several GPUs of one model by the bus address Windows gives for that LUID.

**When the library is not there or does not start,** the GPU is read through Windows as before, and each item that is
missing says why. That is not a degraded discovery: a repeated discovery opens every vendor's libraries again, may
wake a sleeping GPU, and would go on for ever on a machine whose Intel graphics are too old for the library. The
backend tries again by itself, 5, 15 and 60 seconds after a failure, at a sampling pass, and then leaves it until
the next discovery (an adapter that arrives brings one). A library that is not installed is not tried again. A
library that answered and then fails ten passes in a row, as after a reset of the graphics driver, is closed and
opened anew in the same way.

**Closing.** When Windows is about to stop an adapter the library is closed under the lock every call takes, as
NVIDIA's libraries are ("The adapter goes away and comes back"). What keeps a call that is asked for later from
reaching a closed library is `gt_core::closing`, written for this backend and the next; the NVIDIA backend keeps its
own.

**What can be set on it: nothing yet.** The limits, the curve and the controls say so. A command that changes
something goes to the machine's other GPU without asking which one is meant, as before.

**Built 2026-12-23** and read on integrated graphics; everything about a card stands against fakes only. Tests:
3,501 Rust tests, in the ordinary and in the optimised build.

**Seen on hardware since:** the library answers a service (LocalSystem, session 0) as it answers a user's program:
clock, voltage and use of an integrated GPU, with no errors. A discrete GPU beside it is still left to sleep.

**Not known until it is tried:** a card, with its power, fans, memory and limiter; two Intel GPUs in one machine; an
update of the Intel driver while the service runs.

## AMD GPUs

*Designed 2026-12-24. The first step reads and sets nothing, as with Intel's GPUs above, and the same rules hold where
this section says nothing else. Nobody working on it has an AMD GPU, so all of it stands against fakes.*

**The library.** AMD's graphics driver brings ADLX (`amdadlx64.dll` in the system directory). It is loaded by its full
path and nothing of it is bundled. AMD publishes the header and the documentation under the MIT licence; the interfaces
are written fresh from them. The repository AMD publishes them in also has bindings for other languages, one of them for
Rust: those are wrappers and stay unopened. Three functions are looked up: `ADLXInitialize`, `ADLXQueryVersion` and
`ADLXTerminate`. Everything else is called through tables of functions, by position.

**A wrong position calls another function.** In the table that gives a GPU's LUID, the calls that switch the GPU on and
off stand ten places before it. So the positions are not counted by hand: a C compiler gave them from AMD's header. A
library made from that header, whose every other function reports that it was called, is read by the backend in a test
that needs the header (`crates/gt-gpu-amd/tests/library`); the ordinary tests do the same with tables of their own.

**A service gets answers only while somebody is signed in** (AMD's documentation). ADLX serves a service from version
1.4 on. When the user signs out, every call answers `ADLX_ORPHAN_OBJECTS`; whatever came from the library has to be
given back, the library ended, and started again once somebody is signed in. So:

- In session 0 the library is not started before Windows lists a session that is active. While there is none, that is
  looked for at each sampling pass, the GPU is read through Windows, and the missing items say why. It is no fault, and
  no try is used up.
- On that answer the library is ended in the same pass. The next pass starts it again if somebody else is signed in.

**One reading** is `GetCurrentGPUMetrics`, once a pass. AMD recommends its history for continuous reading, which has the
library read the GPU by a clock of its own; then a GPU that this app leaves alone, so that Windows can switch it off,
would go on being read. An item counts only when the library says that it is supported, answers for it, and it can be
true. When none of the supported items answers, that is a fault and not an empty reading.

| Reading | From |
|---|---|
| Core and memory clock, core voltage, use | ADLX |
| Core temperature (the edge of the chip), hotspot, memory temperature (1.3) | ADLX |
| Power | ADLX: the whole board's where the library has that, else the chip's. A card's only |
| Fan speed, and its percentage (1.5) | ADLX, as one fan |
| Memory in use and total, name, PCI ids, bus address, driver version | Windows |
| What holds the clock down | nothing: ADLX does not say |

**No power for a processor's own graphics.** Intel's figure for those turned out to be the whole processor's, and AMD's
documentation does not say what its figure covers there. It is left out, with that reason, until it has been compared on
hardware with Windows' energy meter.

**Matching** is by LUID, which ADLX gives from version 1.4 on, the version a service needs anyway. An older library, or
one that does not list the GPU (AMD leaves out some old ones), leaves it to Windows' readings.

**What the two backends share.** `gt_core::library` holds the vendor's library, or why there is none, and says when it
is started again: 5, 15 and 60 seconds after a failure and then not before the next discovery; at every pass while it
only waits for something, such as somebody to sign in; never when it is not installed. Ten failed passes in a row close
it and begin that anew. Windows' record of the device is found by the PCI ids and, with several GPUs of one model, by
the bus address that Windows gives for the LUID, so that this no longer depends on the vendor's library
(`gt_gpu_generic::device_of`).

**What can be set on it: nothing yet,** as with Intel's.

**Built 2026-12-24**, against fakes and against the library made from AMD's header. Tests: 3,534 Rust tests, in the
ordinary and in the optimised build.

**Not known until it is tried:** all of it on an AMD GPU. First: whether the readings are right, whether the library
answers the service and comes back after a sign-out, how long one reading takes, whose power a processor's own graphics
report, whether the library being open keeps a laptop's second GPU from being switched off, and whether a wrong or old
driver version answers as described.

## Milestone 2: core tuning with crash-safe apply

The first milestone that writes to hardware. Design agreed 2026-11-12; built in slices,
each of which leaves something to run.

**Controls.** A control is one hardware value, or one table, that the app can set. Each
has one owner (rule 5), a range read from the machine at the time of use (rule 1), a
current value, and the value this app applied, if any.

| Control | Unit | Range and rule |
|---|---|---|
| GPU temperature limit | m°C | From the lowest value the GPU reports up to its factory value; never above (rule 6) |
| V/F curve | kHz of offset per curve point | Per point, the range NVML reports for the graphics clock offset (the table itself reports none; see "The V/F curve: design"), for the points that have an offset field. The curve owns core frequency: there is no separate core clock slider, and a uniform shift is an edit of the curve. | 127 points |
| Memory clock offset | kHz of the clock the driver reports | As the GPU reports (see "The memory clock offset: design", the scale) |
| Power limit | mW | As the GPU reports, through the driver's power policies |
| Fans | a setting: automatic, a speed in percent, maximum, a curve or a temperature target | The speeds within what the GPU reports; unavailable where it reports no fans of its own (a laptop's firmware owns them), see "The fans: design" |

Power limit and fan control are written only when there is hardware to test them on.
Until then they stay as they are in milestone 1. (The power limit has been written
since 2026-11-19. For the fans the owner decided otherwise on 2026-12-08: they are
built for desktop cards although there is none to test on; see "The memory clock
offset and the fans" below.)

*Factory value when the baseline is not trusted.* A reported default is then not a
factory value (rule 2). The upper bound of a reduce-only control is the lowest of the
reported default, the reported maximum, and the value observed when the baseline was
taken. "Reset to default" is not offered; "put back what was there before this app's
first change" always is.

**Confirmed writes.** A control with a write path starts as `unverified` on a GPU model
and driver branch on which this app has never completed a write that read back correctly.
The first such write is announced as a test. After it the control is `available`, and
that fact is stored in the data folder. A control whose write fails or does not read
back falls to `read_only` with the reason. A write of the value that is already there
does not count: it reads back whether or not the driver takes values (since 2026-12-08).

**Apply.** One function in the engine applies a set of values, for the window, the CLI
and start-up alike:

1. *Validate* against ranges read now, the reduce-only rule, the control's state and the
   GPU's identity. Nothing is written if any value fails.
2. *Read* the present value of every control that will be touched (rule 4: buffers are
   read again immediately before each write and only the fields this app owns change).
3. *Journal first.* Before any write, a journal entry is stored and flushed in the data
   folder: what is about to be applied, what was there before, and the boot session.
4. *Write and read back,* control by control in a fixed order (temperature limit, curve,
   the limits and the platform power budget, memory clock, fans). A value that does not
   read back as written, or a call that fails,
   stops the apply; the controls already written are put back, and the result says which
   control failed and how.
5. *On trial.* The journal entry is marked applied. While something is applied, the
   service reads the applied controls back every few seconds. If the values are gone
   (the driver was reset, or another program changed them) the apply is marked dropped
   and is not repeated by itself. If only some of them are gone, see "A tune that is
   lost in part".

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
- Some of them are still there and others are not: those that are, are put back, and the
  profile is marked `suspect` ("A tune that is lost in part").
- Something else is there: nothing is written, the entry is closed and the incident is
  recorded.

**A tune that is lost in part (2026-12-22).** Until then one lost value closed the whole
apply: what was applied with it stayed in the driver, not watched, and could not be put back
from the app. A driver lets a power limit go by itself, so this is no rare case. Now nothing
this app applied is ever left in the driver with nobody watching it:

- *From a kept profile the rest stays applied,* watched, and "Put back" takes it away. It was
  tried and kept, and whatever changed one value of it, a laptop's own control program for
  instance, left the rest alone. The state still names the profile.
- *Otherwise the rest is put back.* A driver that fell over a tune still under test may have
  lost only part of it. A put-back that fails keeps the entry for what is not back, as a
  failed revert does.
- *The value that was lost is not written,* in either case: the service does not fight another
  program. The incident is `dropped` and says what became of the rest.
- *A raised limit* is set aside with everything beside it, as before.
- *At start* what is still in place beside values that are gone, or that somebody else has set,
  is put back. A value that was applied where it was already, or at its default, reads the same
  either way and is not taken for a sign.
- (The lead's choices, the owner's to reverse.) 11 new or changed tests in the engine.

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
  apply at start only once validation exists (milestone 3) and they have passed it (built
  2026-12-21: "Slice B as built" under milestone 3);
- its state is `kept`;
- the boot guard is clear. Before a start-up apply the service records that one is in
  progress; two minutes after it, with the values still in place, it records that the
  apply survived. A record still "in progress" at the next start means the last start-up
  apply may have brought the machine down: nothing is applied, the profile becomes
  `suspect`, and the user has to apply and keep it again by hand.

(Since 2026-12-22 there is a mark for mains and one for the battery, and a profile the guard tripped
on loses its marks: "Milestone 4: a profile for each power source". Since 2026-12-25 what was applied
before an update is applied again, under the same guard, beside the once per run of Windows: "What was
applied before an update is applied again".)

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
4. Power limit and fan control, when there is hardware to test them on. (The power limit
   is built; the fans' first slice is built against fakes, since 2026-12-08.)

Slice 1 is built (2026-11-12): the GPU temperature limit from the command line and from the window.

Slice 2 is built (2026-11-14): profiles with their states, apply by profile, keep, the
`profiles` event, recovery that can be repeated on a better engine, and start-up apply with
the boot guard and its settling, in the engine, the service, the command line (`gputuner
profile`) and the window.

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
- (Fixed on 2026-12-02, see "The fifth round".) A record left "in progress" by a service that ended inside the two minutes is not cleared
  when the profile is applied and kept again in the same run of Windows, so the boot guard
  may trip once more at the next start. Read from the code, not tested.

**Laptop fans.** On a laptop the fans usually belong to the embedded controller, which the
manufacturer's control center reaches through a driver of its own. That driver's interface and
the meaning of the controller's values are not documented. Driving the fans from this app
therefore needs a way to the controller and a source for that map that the provenance rules
allow. Some laptops offer a call of the firmware that needs no kernel driver of this app's;
what it takes and answers is the maker's own and differs between makers. Decided on 2026-12-08:
desktop cards only, for the time being.

**The memory clock offset and the fans (2026-12-08).** The owner, asked what was left to
build: "There are still more major features planned that haven't been added, no? We don't
need to wait on feedback from other people to continue." Slice 3 and the fans are next.
Looking at what the vendor documents for them changed how both are reached.

*What the NVML reference documents* (docs.nvidia.com, NVML API reference, "Device Queries" and
"Device Commands", read on 2026-12-08):

| Function | What the reference says |
|---|---|
| `nvmlDeviceGetClockOffsets(device, info)` | Returns the lowest, the highest and the present offset of one clock domain at one performance state. Maxwell or newer |
| `nvmlDeviceSetClockOffsets(device, info)` | Sets that offset |
| `nvmlClockOffset_v1_t` | Six 32-bit fields in this order: `version`, `type` (the clock domain), `pstate`, `clockOffsetMHz`, `minClockOffsetMHz`, `maxClockOffsetMHz` |
| `nvmlDeviceGetMemClkVfOffset`, `...GpcClkVfOffset`, their `MinMax` and `Set` forms | Marked to be deprecated in favour of the two above |
| `nvmlDeviceGetNumFans`, `nvmlDeviceGetMinMaxFanSpeed`, `nvmlDeviceGetTargetFanSpeed`, `nvmlDeviceGetFanControlPolicy_v2` | The number of fans, the lowest and highest speed a user can set, the speed asked for, and whether the driver or the caller decides |
| `nvmlDeviceSetFanSpeed_v2(device, fan, speed)` | Sets one fan, counted from 0, to 0 to 100 percent of its maximum. It puts the fan under the caller's control: the reference warns that the caller must then watch the temperature, and that a speed set too low can damage the GPU |
| `nvmlDeviceSetDefaultFanSpeed_v2(device, fan)` | Gives the fan back to the driver |

The reference says of the whole "Device Commands" chapter that its functions need
administrator rights. The service has them.

*The memory clock offset: design.* It is the control of the table above, reached through
the two documented calls and no others.

- Wire name `mem_clock_offset`, in kHz like the curve; the values are whole MHz. The range is
  what the library reports for the memory clock at performance state 0, read at the time of use
  (rule 1). The factory value is 0.
- *The scale* (2026-12-23; the owner: "Yes, change it"). The library counts the offset in the
  memory's transfer rate, which is twice its clock: 1000 of its MHz raise the reported clock by 500
  (seen on hardware). Other tuning programs count it in the clock. So does this app, everywhere: the
  NVIDIA backend halves what it reads and doubles what it writes (`backend/mem_clock.rs`), and nothing
  above it knows the library's scale. The step stays 1 MHz, now of the clock. An odd number that another
  program left is half a MHz here; it can be put back, but not asked for.
- *What earlier builds stored* is in the library's scale, as `mem_clock_offset_khz`. The field is called
  `memory_clock_offset_khz` since, so that the two cannot be taken for each other: a value under the old
  name is halved when it is read, both names together are refused, and an earlier build refuses the
  new name. `search.json` is version 2; a search for the memory clock in a file of version 1 is halved,
  with the offsets its sentence names (since 2026-12-23).
  Built against fakes: 3,463 Rust tests in both builds, 381 of the window's client, 1,092 of the window.
- It is read with the get call and written with the set call for the memory clock at
  state 0, then read back with the get call. It takes part in the one apply path: journal
  first, read-back, put back when a later control fails, on trial, dropped when the value
  is gone, put back when the service stops. It is written after the limits.
- Where the library does not offer the calls, or answers "not supported", the control is
  `unavailable` with that reason. A range whose two ends are equal is `read_only`.
- It can make the GPU unstable. So it is not of the safe kind: a profile that holds it
  is refused the "apply at start" mark, as the design of 2026-11-12 has it for clocks,
  until validation exists.
- (Corrected after the build.) The design said here that an offset other than 0 when the
  baseline is taken counts as a modification by another tool, "like any other value that
  is not at its default". The baseline has no such notion for any control: the kind of
  finding exists and nothing produces it, and the NVIDIA backend does not report clock
  offsets among the limits a baseline stores. So an offset another tool left is not
  noticed today. Open, with the same question for every other control.
- A first write on a GPU model and driver branch is announced as a test ("Confirmed
  writes").
- The window shows it on Limits as one more slider, in MHz, signed, at 0 by default.
  It says nothing about the clock that results; the live memory clock is on the Overview.

*The memory clock offset as built (2026-12-08; service and command line, against
fakes).* No write has been made on any machine. (The window's row followed the same
day; see below.)

- The get call and its structure are in `gt-gpu-nvidia/src/nvml/clock_offsets.rs`. The
  set call is in `nvml/write.rs` with the crate's other NVML writes (the fans' two set
  calls, since 2026-12-08), reachable only from the backend's `write_controls`. No test calls it; the tests of the write fake
  both calls.
- A write reads with the get call, refuses a value that is not whole MHz or lies outside
  the range just read, and hands the structure back with only the offset changed. The
  apply reads back, as for every control.
- It is written after the limits and the platform power budget; only the fans come
  after it (since 2026-12-08). The order of the controls in `get_controls` follows.
- The apply path, the journal, the trial, the put-back at a stop, the three cases after
  a crash, profiles and the refusal of "apply at start" needed no change; tests show
  each with the offset.
- Values in kHz read as signed MHz to a user and in the log: `+150 MHz`, `-200 MHz`,
  `0 MHz`. That holds for the V/F curve's unit too.
- Command line: `gputuner tune set mem-clock-offset +150` (or `-200`, `0`) and
  `gputuner profile save ... --mem-clock-offset +150`.
- The library's answers 2 (invalid argument) and 25 (the version of a structure is not
  accepted) have errors of their own, for every NVML call. "No permission" to the set
  call is reported as access denied.
- `gputuner status` shows no controls and so not the offset; `gputuner tune` does.
- Not known until a first write: what the driver does with the range fields handed back,
  whether a read-back straight after the set shows the new value, whether every whole
  MHz is taken, and what one MHz does to the memory clock that telemetry reports.
- 2,924 Rust tests (13 ignored), 287 + 822 window tests. Three window tests that pinned
  the list of controls in the wire example were brought up to it.

*Its row in the window (2026-12-08; the owner: "Yes, both", to committing the above and
building the row).* Built against the tests' fake service; not seen in a real window.

- "Memory clock offset" is the last of the GPU's rows on Limits, before "Processor": the
  service's order. Its values read `+150 MHz`, `-200 MHz`, `0 MHz` everywhere: the row,
  "Now", "Applied · before 0 MHz", the outcome lines and a profile's text.
- It is a limit's row with nothing of the raise: no factory maximum, no band, no end
  above factory, no question. With no value known it rests at 0, not at the top.
- An exact value is set with the keyboard on the slider, as on every row: the arrows
  move one MHz, Page Up and Page Down ten, Home and End go to the ends. A test carries
  out the slider's commands for those keys on the laid-out page and checks what Apply
  sends. (It first raised key events and failed once in fourteen runs of the suite; a
  raised key is matched against the real keyboard's modifier keys, which is the likely
  cause and was not shown. The failure's message was not kept.)
- 287 + 839 window tests.
- Apply, Put back, Keep and profiles needed no code of their own. What the service
  refuses is shown in the service's sentence.
- An older service sends no such control: no row, and the page is as it was.
- No sentence was added. Left as they are, though the offset is no limit: the page's
  name, "Limits that cannot be changed" under Details, "No limit can be changed on this
  GPU.", and the Overview's "Limits applied" when only the offset is applied. Open with
  the owner, together with where clocks belong once the V/F curve has an editor.
- Also open with the owner: at 0 the slider's filled part runs from the left end, a
  quarter of the way, which can read as a quarter of something. A fill outward from 0
  would be new slider work.

*The two points left open before clocks may be applied* (above, "Left open, to be settled
before slice 3") stay as they are, by the lead's judgement: a control whose write failed
stays `read_only` until the service restarts, and a journal this build cannot read blocks
applying. Both fail towards writing nothing, which is the right side for a clock.

*The fans: design (2026-12-08).* The owner, on fans for desktop cards: "I'd just make it
work on desktops as you suggested for the time being." And, asked about their first form:
"I'd like it to be as robust as possible. Preferably fixed speed, max, curve, and
temperature targets should all be possible. By temperature targets I mean, not just
TJMax, but like, telling it you target 70C, and then fans ramp up as much as needed to
try and remain at 70C." So the fans get five modes, and the earlier proposal (one fixed
speed first, a curve later) is withdrawn.

A desktop card's fans are reached through the documented calls above. So this is built
against fakes only, every card starts `unverified`, and the first change on a user's card
is announced to that user as a test. That replaces "written only when there is hardware to
test them on" for the fans, on the owner's decision.

Interface facts added for it, from NVIDIA's `nvml.h` (the vendor's published header; read
as distributed in NVIDIA's own repository for its Go bindings, of which nothing else was
read) and the NVML reference:

- `nvmlFanControlPolicy_t` is an unsigned int: `NVML_FAN_POLICY_TEMPERATURE_CONTINOUS_SW`
  is 0 (the driver controls the fan by temperature), `NVML_FAN_POLICY_MANUAL` is 1.
- `nvmlDeviceGetFanSpeedRPM(device, nvmlFanSpeedInfo_t*)`: three unsigned ints, `version`,
  `fan` (in: the index), `speed` (out: RPM). `0x0100000C`.
- `nvmlDeviceSetFanSpeed_v2` answers 0, 1 (not initialised), 2 (the speed is outside the
  accepted range, or there is no such fan), 3 (not supported), 4 (no permission), 15 (the
  GPU is lost), 999 (unknown). It puts the
  fan under manual control. `nvmlDeviceSetDefaultFanSpeed_v2` answers the same codes and
  gives the fan back to the driver. Both need administrator rights, which the service
  has. `nvmlDeviceSetFanControlPolicy` is not called.

**The setting.** One setting for all of a GPU's fans together, the control `fans`, in the
same set of values as every other control (so it is journalled first, applied on trial
and kept, held in profiles, and put back like them). On the wire, `fans` in the values:

| Mode | On the wire | What it does |
|---|---|---|
| automatic | `{"mode":"automatic"}` | The driver's own control. The default, and what every put-back restores |
| fixed | `{"mode":"fixed","percent":60}` | One speed, within the range the card reports |
| max | `{"mode":"max"}` | The highest speed the card reports, read when it is written: nothing about the card is assumed |
| curve | `{"mode":"curve","points":[{"temp_mc":40000,"percent":30},{"temp_mc":80000,"percent":100}]}` | Speed by temperature: straight lines between the points, level below the first and above the last |
| target | `{"mode":"target","temp_mc":70000,"floor_percent":30}` | Holds the GPU at a temperature: the fans run as fast as that needs and no faster. `floor_percent` may be left out (the card's minimum) |

Temperatures are in milli-degrees like every temperature on the wire, whole degrees only.
The temperature that counts is the GPU's own in the service's sample.

What an apply refuses, in words that say which rule (nothing is clamped silently):

- a percent outside the range the card reports (so a card whose lowest speed is above 0
  cannot have its fans stopped by this app; `automatic` keeps the card's own fan stop);
- a curve with fewer than 2 or more than 8 points, temperatures that do not rise from
  point to point, or a speed that falls as the temperature rises;
- a target below 40 C, or above the temperature limit less 10 C (the limit named in the
  same apply, else the one in force); a floor outside the card's range;
- `fixed`, `curve` or `target` where the GPU's temperature or its temperature limit
  cannot be read: the reference's warning is that whoever sets a speed must watch the
  temperature, and this app does not hold a speed it cannot guard. `automatic` and `max`
  need neither.

**Written, read back, watched.**

- `automatic` calls the set-default call for every fan; the other modes set every fan's
  speed. The read-back is the policy and the target speed of every fan: policy 0 for
  `automatic`, else policy 1 and the target speed that was commanded. A target speed one
  percent off what was commanded counts as in place (a driver may round; nobody could
  look), and the difference is logged once.
- A put-back of the fans, whatever was there before the apply, **hands them to the
  driver**: a speed that another program had set is not restored, because nothing would
  watch it. The journal still records what was there. (The lead's choice.)
- The fans are handed back wherever applied values are put back: a revert, a failed or
  expired trial, an orderly stop of the service, and the next start after the service
  died (the journal says a setting of this app's was in force). Windows restarts the
  service 5 s after it dies, so that is how long a held speed goes unwatched; a service
  that hangs is failed by its own watchdog after thirty seconds and restarted the same
  way. At a shutdown of Windows nothing is written, as for every value: the driver goes.
- Found changed (the driver was reset, or another program set the fans): the setting is
  dropped and nothing is written, as for every applied value. The service does not fight
  another program over the fans. When another value of the same apply is found gone while
  the fans still hold this app's speed, they follow "A tune that is lost in part": a kept
  profile's fans go on with their loop, others are handed to the driver.
- The GPU's own protections (its temperature limit, its thermal slowdown) do not depend
  on this app and stay in force in every mode. The fans are not the last line.

**The loop.** `curve` and `target` are run by the service, on the thread that already
receives every sample (one a second). It never waits on a client, and it writes only
when the speed it wants, in whole percent, changes.

- *Curve.* The speed follows a rising temperature at once and a falling one late: the
  temperature the curve is read at is kept between the measured one and the measured one
  plus 3 C. That is the hysteresis; it is fixed, not a setting.
- *Target.* A controller in whole steps of a second on the error (measured less target):
  the speed moves by 0.25 % for each degree the error changed, plus 0.075 % a second for
  each degree of error; within 1 C of the target it holds still (the sensor reads whole
  degrees); it falls by at most 2 % a second; it stays between the floor and the card's
  maximum, and starts from the speed the fans have. A load the fans cannot hold at the
  target ends with the fans at maximum, and an idle GPU below the target ends with them
  at the floor: both are the mode working, not a fault. **No real cooler has been under
  it.**
  The numbers were settled against a simulated family of 144 coolers (time constants of
  8 to 90 s, dead times of 0 to 5 s, 8 to 30 C between the lowest speed and maximum at
  full load, straight and bent, a sensor in whole degrees with and without a degree of
  flicker; load stepping idle, full, half, idle). The values first written here (3 % and
  0.1 %) failed it: on a flickering sensor the step on the change of the error went up
  in full and came down cut by the limit on falling, so the fans crept up on a cool GPU
  and the fast coolers never settled. With the numbers above every member settles within
  2 C where the target can be held, ends at maximum where it cannot and at the floor
  when cool, and none hunts: worst case 359 s to settle (the slowest cooler; 132 s for
  the fastest), 10 % of speed peak to peak and 10 writes in two minutes.
  So this controller is slow on purpose. What answers a sudden heavy load is the guard:
  in the family the GPU never came near its limit (80 C at worst under a limit of 87),
  so **how often the guard acts on a card that runs much hotter at low speeds was not
  simulated**; there the fans will go to maximum first and come down to the target from
  above.
- *The guard, in `fixed`, `curve` and `target`.* When the GPU comes within 5 C of the
  temperature limit in force, all fans go to the card's maximum. They stay there until
  the temperature has been 10 C under the limit for ten samples in a row; then the mode
  goes on (a target controller from maximum, falling slowly). The fans' part of the
  state says whether the guard holds now, how many times it has since the setting was
  applied and when last; the log has one line on the way in and one on the way out. It
  is not an incident of the tuning state, and no event is sent for it: a client asks.
  The setting stays applied. (To maximum rather than back to the driver: the lead's
  choice.) `fixed` has a loop too, for the guard alone.
- *When the loop cannot do its work.* Three samples in a row without a temperature, or
  three writes in a row that fail or do not read back: the fans are handed to the
  driver, whose control has its own sensors, and the setting is dropped with the reason.
  A hand-back that fails is tried again at every look, and the state says so.
- Before every write the loop reads the fans: they must still hold what it last
  commanded, else the setting is gone and is not written over. The watch judges a
  setting the loop runs by the same rule.
- Fan settings are of the safe kind for "apply at start", now that the guard is built
  (slice B, 2026-12-08).

**After a sleep or a restart of the driver: decided on 2026-12-08.** For every other
value the rule stands: what the driver lost is dropped and not applied again until the
service or Windows starts again ("Not built, because each rests on what a driver does
across a suspend"). For fans that would end a kept curve or target at the first sleep
that loses it. Asked "Should a kept fan setting be applied again after a sleep or a
driver restart?", the owner: "Yes, apply again". So:

- A *kept* fan setting that is found gone is applied again, once, when the service has
  seen the adapter return from a restart or the machine wake since the setting was last
  seen in place. A waking is told without a notification: the two interrupt times differ
  by the time suspended.
- It goes through the apply path like any apply (journal first, read-back), with one
  line in the log and nothing shown when it works. When it fails, the setting is dropped
  as before, with both reasons.
- Once for each waking or restart. A setting that is gone again with neither in between
  was changed by another program, and is dropped: the service still does not fight over
  the fans.
- A setting on trial is not applied again: its trial has failed, as for every value.
- Only the fans. The other values that are gone with them follow their own rule and stay
  dropped; what is still in place stays applied beside them.

**What nobody could look at,** and the first user with a desktop card will show: whether
the target speed reads back at once and exactly; whether the range the card reports is
the range it accepts; what the fans do across a sleep; whether the RPM call answers.

**Slice A as built (2026-12-08), against fakes.**

- The setting is `FanSetting` in `gt-core`, in `TuningValues.fans`; the values stay `Copy`
  (a curve is a fixed list of at most 8 points). The control `fans` appears in
  `get_controls` after the memory clock offset with its range in percent; its `current`
  and `applied` are null, and the setting in force and the one applied travel in a field
  of their own, `fans`. A GPU without fans has it `unavailable`: "this GPU reports no
  fans of its own".
- The backend has a read of its own for the fans (`read_fans`: the range, each fan's
  policy and target speed), because a control's reading holds four numbers. The present
  setting is worked out from it: every fan at policy 0 is automatic, every fan manual at
  one speed is fixed at that speed, anything else is "not one setting", over which any
  apply counts as a change and which the journal records as automatic. Fans that cannot
  be read cannot be applied. At most 16 fans.
- The temperature an apply validates against is a fresh sample taken for that apply; the
  limit is the one named in the apply, else the one read then. A profile is validated
  when it is applied, not when it is saved (a save has no temperature to judge by).
- A fan write that fails is always put back, because the first fan may already have
  changed. A revert reports the fans as restored to automatic, which is what was
  written, not what was there before.
- In slice A alone `curve` and `target` were refused when applied and no fan setting
  could be applied at start; slice B ended both.
- Found on the way: the engine's wrapper that keeps a backend's panic from taking the
  service down did not pass the new read through, so every real card would have shown
  its fans as unavailable while every test with a bare fake passed. Fixed, with a test.
  A backend method added later needs the same pass-through.
- The command line: `gputuner tune set fans <setting>` and `--fans <setting>` on
  `gputuner profile save`, where the setting is `automatic`, `max`, `60`,
  `curve:40=30,60=55,80=100` (degrees C = percent), `target:70` or `target:70,floor=30`.
- Not done: `gputuner status` prints no tuning, so no fan setting shows there.

**Slice B as built (2026-12-08), against fakes.**

- The loop is `tuning/fan_loop.rs` in the engine, with what it wants at each sample
  (curve, target, guard) as pure code beside it. It lives in memory only: a crash is
  followed by the recovery's hand-back and a stop by the put-back, so there is never a
  loop to resume. The service hands it every sample through the gate for changes; a
  step during an apply or a revert is skipped.
- An apply of a curve or a target writes a first speed and reads it back as a fixed
  speed; the journal holds the curve or the target. A curve starts at the temperature of
  the apply's sample, a target at the highest speed a fan holds under manual control,
  else the sample's speed, else maximum.
- The backend has a write of its own for the loop (one speed to every fan, checked
  against the range read then, every fan tried and the first failure reported), passed
  through the panic wrapper with a test. A hand-back tries every fan too.
- Letting go (three samples without a temperature, three failed writes, or a failed
  read before a write, which counts as a failed write) hands the fans to the driver,
  takes the fan setting out of the journal's entry and leaves the entry for what else it
  holds. A hand-back that failed is tried at every look and at the stop, and the fans'
  part of the state says why it has not worked yet.
- The temperature limit the guard goes by is the temperature limit control's value, read
  at every look.
- *Applying again* as decided: "kept" is a profile in the state `kept`, so values set
  directly (`gputuner tune set`) are never applied again, and a profile on trial fails
  as before. A waking is at least a second of suspended time since the setting was last
  seen in place (the clock the service already counts awake time with). A restart is
  counted when an engine closes for the adapter; the engine that follows shares the
  tuning state, the journal's entry and the loops, and runs no recovery. When a kept
  fan setting is then found gone, the entry is closed and the fans alone are applied
  again through the apply path as that profile: one line in the log, the profile stays
  kept, a client sees the fans applied with the profile named. Once; a failure is a
  drop with both reasons.
- The fan calls have a sentence of their own for a lost GPU (code 15).
- Not done: no event tells a client that the speed changed or the guard acted. A
  start-up apply whose fans are applied again inside its two minutes may not be counted
  as having survived; no test covers it.

**Slice C as built (2026-12-08): the Fans page, as renderings only.** 311 tests of the
client and 889 of the window. The owner has not seen it; nobody can see it live, since
no machine at hand reports fans.

- The page comes after Limits in the navigation, and only for a GPU whose `fans` control
  is there and not `unavailable`. A laptop, and an older service, show no such entry.
- At the top the speed (the one the service last set where it runs a setting, else the
  telemetry's), each fan's RPM small beside it, and the GPU's temperature. Below, the
  five modes in a row and the chosen mode's controls: nothing for Automatic and Max, one
  slider for Fixed, a temperature slider and a smaller "Lowest speed" for Target (its
  top end follows the temperature limit less 10 C; 80 C when the limit is not known),
  and for Curve an editor drawn in the window itself: points dragged or moved with the
  arrow keys, 2 to 8 of them, the speed never falling, a mark at the temperature now.
- **One Apply for both pages.** The pending fan setting belongs to the same view model
  as the Limits page's values: Apply on either page sends everything that waits on
  both, Put back puts everything back, the trial's bar and Keep show on both, and a
  profile saved from the window holds the fan setting and names it ("Fans target
  70 °C", "Fans curve, 4 points"). Neither page says that the other has changes
  waiting. The owner has not been asked whether that is right.
- While the page is shown and a fixed speed, a curve or a target is applied, it asks
  `get_controls` every two seconds (the service sends no event for the speed or the
  guard). The guard's one line: "At maximum: the GPU is near its temperature limit."
  No count and no history.
- A mode this window does not know (a newer service) is kept as it came and sent back
  unchanged; a profile with it reads "Values this window does not show".
- No words beyond the labels: Fans, the five modes, Lowest speed, Add point, Remove
  point. The navigation's icon is a thermometer; the icon font has no fan.

**Slices.** A: the library calls, the setting with all five modes on the wire and in
profiles, `automatic`, `fixed` and `max` through the apply path with the read-back, the
watch and the hand-back; the command line's words. B: the loop (curve, target), the guard,
what is decided about sleep.

**The V/F curve: design (2026-12-08).** The owner, asked whether to start on the editor
after the fans: "Yes, start it". It is the control `vf_curve` of the table above: the
offset of every point of the graphics core's voltage/frequency curve. The curve owns core
frequency (rule 5): there is no separate core clock slider, and a uniform shift is an
edit of the curve.

*Decided by the first write (2026-12-09, below):* the driver takes the table's set
call; the frequency the table reports moves by the offset; NVML's graphics offset and the
table's per-point offsets are two values. *Decided by the second write (2026-12-10,
below):* an offset that is not a multiple of 15 MHz reads back exactly, and the
frequency the table reports does not follow it: it moves in steps of 15 MHz only.

*The setting.*

- On the wire, `vf_curve` in the values: `{"points":[{"index":1,"offset_khz":15000},
  ...]}`. It is the whole curve: it names every point of the GPU that can be changed,
  once each, in order. There is no partial curve. All at 0 is the curve the GPU came
  with.
- Offsets are whole MHz (the unit on the wire is kHz, as for every clock). Since
  2026-12-10 they are multiples of the GPU's own step, and a setting may be a shape
  instead of points: see "Decided 2026-12-10" below, which holds where this list
  differs.
- What an apply refuses, in words that say which rule: points that are not exactly the
  GPU's changeable points; an offset that is not whole MHz; an offset outside the range
  NVML reports for the graphics clock (where that cannot be read, the control is
  `read_only` with the reason: this app does not write a clock without a range); **a
  curve that falls**: among the points that can be changed, a point whose frequency
  with its offset is lower than that of the point before it. A flat stretch is allowed
  (that is how an undervolt is made). The fixed first point is not part of the rule, so
  an offset below zero on every point is allowed.
- Written through the vendor library's table set call (its function id and buffer size
  are interface facts from the old-app spec): the control table is read with its get
  call immediately before, the offset fields of the graphics core's points are changed
  and nothing else, and that buffer is handed back (hard rule 4). Slots of other
  domains are never changed.
- Read back: every point's offset, exactly. The second live write confirmed it for an
  offset that is not a multiple of the 15 MHz the frequencies come in: the driver keeps
  the number as written.
- It is a clock: not reduce-only, not of the safe kind for "apply at start", applied on
  trial and kept like the memory clock offset, written in the order it already has
  (after the temperature limit). The values live in the driver and are lost when it
  restarts; "After a crash" and "Confirmed writes" hold unchanged. A put-back restores
  the offsets that were read before the apply.
- NVML's graphics offset is read with the control and shown in what `get_controls`
  answers, so that a client can tell an offset another program set through that call.
  The first write showed two values: NVML's number stayed 0 with +15 MHz at every
  point of the table. It does not block an apply. Whether the two add up in the GPU is
  not established.

*Two shapes that are worth a name,* built as pure code in `gt-core` so that the command
line, the window and the tests make them the same way:

- **Offset:** every point moved by one number of MHz.
- **Voltage limit:** at and below a chosen point the curve has its offset; above it the
  curve is flat at that point's frequency. With an offset this is the usual undervolt:
  the GPU reaches a frequency at a lower voltage and never asks for more.

Any other curve is a set of points like any other; the shapes are a way to make one.

*The command line:* `gputuner tune set vf-curve +45` (offset), `+45,limit=900` (offset and
a voltage limit in mV, taken at the nearest point at or below it), `0` (the GPU's own
curve); `--vf-curve` on `gputuner profile save` takes the same.

*The window: proposal, shown to the owner as renderings; not yet agreed.*
A page "Clocks" after Limits, with the curve on top and the memory clock offset's row
under it (moved from Limits, where a clock sat among limits). The curve is drawn:
voltage along the bottom, frequency up the side, the GPU's own curve muted behind the
edited one. Two sliders do most of the work: "Offset" and "Voltage limit". A second
mode, "Points", lets single points be moved, for a curve neither shape makes. Apply,
the trial and Keep as on every page. No sentence explains what a clock is.

**Found by the trial: the GPU's own curve is not constant.** With every offset 0, two readings
of one GPU a day apart can differ at many points, each by one step of 15 MHz, in both directions. Within
minutes it does not move. The cause is not established (the GPU's temperature is the likely one).
What followed from it (dealt with on 2026-12-10: "Decided 2026-12-10" below):

- A voltage limit is made from the frequencies read at that moment. When the GPU's own
  curve has moved, the same offsets no longer make an exactly flat top: a point there
  can sit 15 MHz under the one before it. `validate_vf` then refuses the curve as
  falling. For a curve applied at once this does not arise; **a profile saved on one
  day can be refused on another.**
- `shape_of` finds a voltage limit only where the offsets are exactly what `limit_shape`
  makes now. After such a move a kept or saved voltage limit reads "changed at N
  points" in the command line and opens in Points in the window.
- A plain offset is not touched by this: its offsets do not depend on the frequencies.

To be settled together with the rounding rule, since both decide what a voltage limit
is on the wire: either a profile holds the shape (offset and limit) and the curve is
made from it at each apply, or the rule against a falling curve and the recognition of
a shape allow for the GPU's own movement. Decided on 2026-12-10, below: the first.

**What it made untrue in the code as it was then (changed on 2026-12-10, below):**

- `decode_curve` takes a point's own frequency as the reported frequency less the
  offset. With an offset off the steps that is wrong by the part of the offset that
  took no effect: with +10 MHz the service called every point's own frequency 10 MHz
  lower than it is. With every offset on the steps it is exact.
- The control's `step` is 1 MHz and the command line's own example is `+50`. On this
  GPU +50 MHz would be kept as 50 and act as 45, and `gputuner tune` and the window
  would say 50.

**Decided 2026-12-10 (owner, to "Shall I build both fixes now: 15 MHz steps, and
voltage limits rebuilt at each apply?": "Yes, build both").**

*1. Offsets move in the GPU's own steps.*

- **The step** of a curve is found from the curve: the largest number of kHz that every
  frequency the status table reports for the graphics core's points is a multiple of, made
  a whole number of MHz (the smallest whole number of MHz that is a multiple of it). It
  does not depend on the offsets in force: the reported frequencies are on the steps
  whatever the offsets are. A curve with fewer than 16 points whose frequency was read has
  the step 1 MHz: that few numbers do not show a step (the lead's judgment; no such curve
  has been seen).
- It is the control's `step`. The control's `min` and `max` are the range NVML reports brought
  inward to the step: every value from `min` to `max` in steps can be applied.
- An apply refuses an offset that is not a multiple of the step, in a sentence that
  names the step and the nearest offsets under and over it. This takes the place of the
  rule "whole MHz".
- A point's own frequency is the reported frequency less the offset *brought down to
  the step* (toward minus infinity). With +10 MHz that is the reported frequency
  itself, as the second write showed. For an offset below zero that is off the steps
  the direction is not established; this app writes no such offset, another program
  may have left one.
- An offset another program left off the steps is shown as it is, and a put-back
  restores it as it was read: the rule is for what an apply asks, not for what is put
  back.
- The shapes make offsets on the steps: a voltage limit's flat part is brought down to
  the step where it was brought down to whole MHz.

*2. A voltage limit is a shape in the setting.*

- On the wire the setting `vf_curve` is one of two: `{"points":[...]}` as before, or
  `{"shape":{"offset_khz":45000,"limit_uv":900000}}`. `limit_uv` null or absent is an
  offset with no limit. Both in one request are refused.
- **A shape is made into offsets by the service at the apply, from the curve it reads
  then:** the offset at and below the last changeable point whose voltage is at or
  under the limit, flat at that point's frequency above it. So a profile saved on one
  day makes a flat top on another, whatever the GPU's own curve has done between. What
  it can still be refused for: no changeable point at or under the limit; an offset
  off the step; an offset the flat part needs that is outside the range.
- **What is applied is the offsets that were written, with the shape they were made
  from.** The read-back, the watch, the put-back and what a restarted service finds
  compare the offsets in force with the offsets written. The shape is never made
  afresh for a comparison: the GPU's own curve moving under an applied limit is not a
  change behind this app's back.
- The shape is the name: while the offsets in force are the ones written, the curve is
  called by its shape ("offset +45 MHz, voltage limit 900 mV"), whatever `shape_of`
  would find. The limit in the name is the voltage of the point it was taken at.
  Without a shape, and for another program's offsets, `shape_of` names the curve as
  before.
- A profile holds what was asked: the shape where a shape was asked, never the offsets
  made from it. A curve edited point by point is points, and keeps the rule against
  falling. Keeping what is applied stores the shape it was made from.
- The command line and the window's Shape mode send a shape; the window's Points mode
  sends points. The window draws a shape before it is applied with its own port of the
  shapes, from the curve it last read; the service's curve after the apply is what
  counts.

*The two decisions as built in the service and the command line (2026-12-10, against
fakes).* 3,114 Rust tests. "Slice A as built" below
describes the build before this one; where the two differ, this holds.

- Where the range brought inward holds no step but 0 the control is `read_only` with a
  sentence that says so.
- The refusal reads: "the V/F curve moves in steps of 15 MHz on this GPU: the offset of
  point 12 (570 mV), +50 MHz, is not one (the nearest are +45 MHz and +60 MHz)".
- The inward range is for what an apply asks. The put-back and the backend's own check
  of a write go by the range NVML reports and by no step, so that what was read before
  can always be put back.
- One type carries the setting, `VfSetting`: points, a shape, or (in what is applied)
  both. A request that names both is refused by the engine with the code
  `out_of_range` ("a V/F curve is asked for either as points or as a shape, and this
  one names both; send one of them"); one that names neither is `invalid_params`.
- A limit at or above the last changeable point is an offset with no limit, and is
  named so.
- A profile keeps the limit as it was typed (905 mV); what is applied holds the voltage
  of the point taken (900 mV). So that "this profile is what is applied" still holds,
  the journal keeps the shape as asked beside the applied record (`vf_shape_asked`). A
  profile whose limit is a third number that lands on the same point is not known as
  what is applied.
- Applying the same shape again makes the offsets afresh; when the GPU's own curve has
  moved, that is a write that changes offsets.
- A journal entry of the build before (points, no shape) still loads.
- The command line sends a shape and no longer reads the curve to make points;
  `gputuner profile save --vf-curve` does not read the control at all, the service
  judges the shape when the profile is stored. A read-only curve is refused by the
  command line itself, with the control's note.
- The examples in `schemas/` are curves of five points, whose step is 1 MHz by the
  rule; four more examples show the shape.
- Not done: `gputuner tune` still does not show NVML's graphics offset.

*The two decisions as built in the window (2026-12-10, as renderings only).* 344 tests
of the client and 923 of the window. (The page's two modes went on 2026-12-21: "The owner
on the Clocks page" below. The step, the shape sent and what a curve rests on stayed.)

- Everything on the Clocks page that changes an offset moves by the control's `step`:
  the "Offset" slider one step with the arrow keys and five with Page Up and Page
  Down, from the control's `min` to its `max`; in Points, Up and Down one step, Page Up
  and Page Down five; a drag lands on a step.
- Apply sends the shape from Shape and the points from Points. The limit slider at its
  right end is no limit; 0 MHz with no limit is the GPU's own curve.
- A curve applied from a shape opens in Shape on that shape's offset and limit while
  the offsets in force are the ones reported as applied, whatever the port would find
  on the curve read now. Otherwise as before.
- A profile's text comes from the shape. Saving from the page stores the shape in Shape
  and the points in Points.
- An offset another program left off the steps is drawn as it is. The first change
  from it goes to the step above when moving up and to the step below when moving
  down. In Points, the points the user did not touch keep such offsets, and the apply
  is then refused in the service's sentence; the page does not correct them.
- The port (`VfShapes.cs`) takes the step as an argument; its tests follow the Rust
  tests case by case. Nothing runs both and compares them.

**Not yet done on hardware with this build:** a refusal of an offset off the step, an
offset below zero that is off the step (this app writes none), the curve under load,
the Clocks page itself.

**Found on 2026-12-10: a window left open through an update goes on as the old build.** It shows
what the old build knew, and an error where the newer service answers something it does not.

**Decided 2026-12-10 (owner, to "Shall I make the window notice an update and offer to
restart, and reword this bar?": "Yes, both").**

*A window that was replaced says so and offers to start again.*

- When it starts, the window notes the file it runs from: its path as Windows names it,
  the time it was last written and its length. It looks at that file again each time a
  session with the service begins (an update stops and starts the service), each time
  the window becomes the active one, and each time something goes wrong in it. A file
  that is there and differs in time or length means the window was replaced. A file
  that is gone or cannot be read means nothing (a removal is not an update).
- Once found, it stays: one bar above the page, above the bar for something that went
  wrong, of the kind that asks for attention: "GPUTuner was updated", "This window is
  from before the update.", and the button "Restart". The bar cannot be closed.
- "Restart" starts the program at that path and, once it has started, ends this window.
  The new window has the rights this one had. Where it cannot be started the bar says
  "It could not be restarted. Close it and open GPUTuner again." and the window goes on.
- Nothing is restarted without the user: something may be half done in the window.
- The setup does not close a running window (not asked for, and it runs as another
  user's elevated process). *(Asked for and built on 2026-12-21: "The setup closes the app
  and opens it again". The bar stays for the windows it does not close.)*

*The words of the bar for something that went wrong in the window* (they were "Something
went wrong" and "What the window was doing was not finished. It goes on."):

- Title: "The window hit an error".
- For anything on the UI thread: "What it shows may be out of date. Close and reopen
  GPUTuner to be sure."
- For an update from the service it could not show: "It could not show an update from
  the service. The next update puts it right."
- In Details, before what the exception said: "The window hit an error and did not
  finish what it was doing. This is a fault in the window, not in the GPU or the
  service. What it shows may be incomplete until it reads again." The bar does not say
  that nothing was changed on the GPU: a change the user asked for may have gone
  through before the window failed to show it.

*As built (2026-12-10, by the lead; the window only).* 344 tests of the client and 931 of
the window. `MainViewModel.Update.cs`; the bar `ReplacedBar` in `PagesView.xaml`; the main
window notes its file when it is loaded and looks again when it is activated. `Restart`
starts the program without the shell, so the new window has this one's rights. **Not
tried with a real update:** every test puts its own file reading and
its own start in. A window of an earlier build has none of this, so the first update that
shows the bar is the one after this build is installed and its window opened.

The window's libraries lie in its one file and are read from there, by its path, when
first used. After an update that path holds another build, and what was not used before
cannot be read any more. WPF needs such a library to shut down
(`System.Diagnostics.Tracing`, from `Application.CriticalShutdown`); its
`FileNotFoundException` was caught as any other error of the window's, and the program
went on. An update with the same bytes does not show it.
*Now* the program ends in every case (`App.End`): where WPF cannot shut
down, the process ends without it. Repeated with three other builds put in its place: it
ended each time, and after "Restart" only the new window was there.

*Slice A as built (2026-12-09), against fakes.*

- The set call is in a module of its own (`vf_curve_write.rs`). A pure function makes
  the buffer to send from the one just read: it changes the offset fields of the points
  named and no other byte (tested byte for byte), and refuses a slot of another domain,
  slot 0, a slot the mask does not have and a point named twice. After the set the
  backend reads the table again and fails the write when a slot it was not asked to
  change has changed; that slot is reported, not restored (the put-back rewrites the
  points that were named).
- The setting is `VfOffsets` in `gt-core`, in `TuningValues.vf_curve`; the values stay
  `Copy` (a fixed list of at most 254 points). In `get_controls` the control comes
  second, after the temperature limit: its range is NVML's times 1000, its `current` and
  `applied` are null, and a field of its own, `vf_curve`, holds the offsets in force,
  the offsets this app applied, every point (index, voltage, frequency without offset,
  offset, whether it can be changed) and NVML's graphics offset.
- A set that is refused is still followed by a put-back check: it is not known whether
  a refused set leaves every point alone.
- The shapes are `gt-core::vf`: `offset`, `voltage limit` and the way back from offsets to
  a shape. A voltage limit is the voltage of the point it was taken at (`limit=905` reads
  back as 900 mV); in a flat stretch of the GPU's own curve it is the stretch's last
  point.
- The command line makes a form into offsets itself, from the curve `get_controls`
  shows, and a profile stores the full offsets as they were when it was saved.
  `gputuner tune` prints `the GPU's own`, `offset +50 MHz`, `offset +50 MHz, voltage
  limit 900 mV` or `changed at N points`.
- The control's name is "the V/F curve" (it was "the voltage/frequency curve").
- "Profiles that change clocks or voltage apply at start only once validation exists"
  (above) means a test of stability under load, which is not built; the checks of a
  curve's values are not that. The curve is never applied at start.
- Not done: `gputuner tune` does not show NVML's graphics offset. A profile file with
  many curves of 254 points could reach the file's size limit; such a save is refused.
  The window knows nothing of the control yet, and four of the client's schema tests
  fail until it does.

*The owner on the Clocks page (2026-12-21):* "The clocks tab feels jank. Not that the functionality is
bad, but it doesn't feel intuitive." Looked at and measured:

- *In Points a point hardly moves.* The rule that no point may lie above the next stops it: many
  do not move up at all and most stop after a few steps, a pixel or two. A page that
  is dragged on and does nothing feels broken.
- *Going back to Shape throws the moved points away,* without a word.
- *The curve is drawn from 0 MHz,* so that 90 MHz are seven pixels, and nothing on it says where the
  GPU is now.
- *The sliders are filled from their left end,* so that no change looks like half of something, and
  no limit like the most of it. An exact value cannot be typed, and the offset's slider spans the
  whole range of ±990 MHz.
- *A point's line gives the frequency without its offset.*
- The page does not stutter: 7 ms from a step of the slider to the page laid out.

*Drawn and agreed by the owner the same day,* with two words on the terms: "Actually, not a big fan of
the terms Points and Shape", "Maybe look into what terminology other apps use for this kind of thing."

*The words.* From the makers' user guides and descriptions of other tuning programs (no program was
opened and no source read): MSI Afterburner has "Core Clock", "Memory Clock" and a "Curve Editor",
and shows "Curve" in place of the core clock's number once the curve is changed by hand; ASUS GPU
Tweak III "GPU Boost Clock" and "VF Tuner"; Intel's program "Voltage Limit" and "Voltage-Frequency
Curve". **In the window: "Core clock", "Voltage limit", "Memory clock", and "Custom curve" for one
pulled by hand.** "Shape", "Points" and "offset" are not said in it, on this page or in the texts of
profiles, tests and results. No change of a clock has its sign, "+0 MHz": without the word "offset",
"0 MHz" would be a clock that stands still. The command line, the wire and the service's sentences
keep their words, and a refusal is shown in the service's own sentence as everywhere.

*As built (2026-12-21): one page without modes.* 363 tests of the client and 983 of the window.

- *What is set is one plan* (`VfPlan.cs`): the core clock (one offset for every point), the point the
  curve is flat from, and what single points were pulled by hand beside that. The core clock moves
  the curve with what was pulled, the limit cuts whatever is above it. Apply sends the two numbers
  as the shape; once a point in force was pulled by hand, the points. What a curve rests on is
  found the other way round: the shape it was applied from while its offsets are in force, else the
  two numbers its offsets make, else the offset most points have, the limit where the end is flat,
  and the rest as pulled by hand.
- *The curve is taken near any place* (28 pixels) *and pulled up or down.* The points that would be in
  the way come along: those after it upward, those before it downward. Within one pull they go back
  with it. It lands on the curve's step and stops at the control's range.
- *The voltage limit is a line on the curve,* dragged sideways; without a limit it waits,
  muted, at the right edge. A core clock lowered after that can still ask for too much;
  then the service says so.
- *The drawing* shows from the hundred mV below where the GPU's own curve is at four tenths of its
  top, to the hundred above where it reaches that top (600 to 1100 mV there), with room above; it
  grows when the curve needs it, and never while something is held. The change is shaded. A ring is
  where the GPU is now, from the telemetry, and only while that lies inside.
- *Each row* has a box to type in, a step down and up, a way back to nothing changed, and a slider
  filled from where nothing is changed. The core clock moves by the curve's step, its slider spans
  ±300 MHz; the memory clock steps by 50 MHz, its slider lands on every 25 from -1000 to +2000; each
  grows to the control's range for a value outside. What is typed is taken as it is typed, as far as
  it can be set, so that Apply can be pressed at once.
- *The state word* is "Not applied yet" while something on the page is set and not applied; the row
  whose value differs says beside its name what is applied. The memory clock moved back to where it
  rests is no change.
- *Keys:* Left and Right choose a point, Up and Down move it by a step, Page Up and Page Down by five,
  Escape lets go. On a row the arrows are one step and Page Up and Page Down five.
- 5.5 ms from a step to the page laid out, in a build that is not optimised.
- An offset another program left off the step is shown as it is. The first point pulled brings the
  other points to the step nearest to theirs too, since the service takes none off it.

*Slice B as built (2026-12-09): the Clocks page, as renderings only* (replaced on
2026-12-21 by the page above). 331 tests of the
client and 915 of the window. The owner has not answered on it. (Its steps, what Apply
sends and its examples of +50 MHz were changed on 2026-12-10: "The two decisions as
built in the window" above.)

- The page comes after Limits and before Fans, for a GPU that has the curve or the
  memory clock offset. The memory clock offset's row is on it, in a card of its own, and
  no longer on Limits ("Its row in the window" above describes it where it was).
- Two modes in a row, "Shape" and "Points". In Shape: "Offset" over the control's range
  (one MHz with the arrow keys, fifteen with Page Up and Page Down) and "Voltage limit",
  which moves over the points and reads "None" at its right end. In Points: one point
  is selected, shown on the curve and as text ("900 mV, 2250 MHz, +15 MHz": the
  frequency is the GPU's own, without the offset); Left and Right move the selection,
  Up and Down the offset; the pointer picks the point nearest by voltage and drags it.
  A change stays inside the range and never makes the curve fall. A curve from the
  service that is neither shape opens in Points.
- The shapes are ported from `gt-core::vf` into the client (`VfShapes.cs`), with tests
  that follow the Rust tests case by case. Nothing runs both and compares them.
- Apply, the trial, Keep, Put back and profiles are shared with the Limits and Fans
  pages: one Apply sends what waits on all three. A profile's text names the curve
  ("V/F curve offset +50 MHz", "V/F curve offset +50 MHz, voltage limit 900 mV", "V/F
  curve changed at 12 points").
- NVML's graphics offset is held by the client's types and shown nowhere.
- Left as they are, for the owner to see: the line "Applied · before the GPU's own"
  reads oddly for a curve; the navigation's icon is a gauge; a change of 15 MHz at one
  point cannot be seen on the drawn curve, only at the dot and in its text; an
  unavailable memory clock offset is no longer shown anywhere.

*Slices.* A: the set call, the setting on the wire and in profiles with its validation,
the apply path with read-back, watch and put-back, the two shapes, the command line;
against fakes. Then the live write, if the owner agrees. B: the window's page, as
renderings first.

## Milestone 3: validation

*Designed 2026-12-21, from the planning notes of 2026-11-10 and the audit of what is not
built. Slices A and B are built the same day: "Slice A as built" and "Slice B as built",
below.* It answers three questions about a tune: does the GPU
compute correctly with it, is it faster than the GPU's own settings, and does it hold when
everything is hot. The first decides whether a profile that changes clocks may be applied
at start ("Start-up and the boot guard"), and the auto-tuner (milestone 6) rests on it.

**What a pass says, and what it does not.** A pass says that this load, on this driver,
made no error over the voltages it reached. It does not say that every game is stable. The
app says so in these terms and never calls a tune "stable" without naming the test. The
watch on real use stands beside it and is built already: values that are lost while a
profile is on trial make it `failed`.

**The three tests.**

| Test | Question | Length | What it does |
|---|---|---|---|
| Stability | Does it compute correctly? | 10 minutes | Cycles through loads of different weight, each with an answer that is known |
| Comparison | Is it faster? | 3 to 8 minutes (see "Slice D") | Warms up, then measures the GPU's own settings and the tune in turn, four times each |
| Soak | Does it hold when hot? | 15 minutes | One steady full load, judged at the end |

**The load is a program of its own, `gputuner-load.exe`.** A load runs inside the vendor's
driver libraries, and a tune under test is expected to upset them. So it is not in the
service (a fault there would take the service down while a tune is applied) and not in the
window.

- It is Rust, in a crate of its own (`gt-load`), and runs in the session and with the
  rights of whoever started it: the command line or the window. The service never starts
  it: starting a program in a user's session from LocalSystem is a door this app does not
  open.
- It does not know the service. (Changed when slice B was built: the design had it as a
  client of its own.) `gputuner test stability` is the client: it announces the run, starts
  the load as a child process, hands on what the load says once a second, and says how it
  ended. So there is one client with the pipe's checks and not two, and the window can start
  the same command. The window shows a run from the service's events, so it can be closed and
  opened again meanwhile. The load ends when its standard input is closed, which Windows does
  when the command line ends, however it ends.
- It uses Direct3D 12 through the `windows` crate, which the workspace has already: no new
  dependency, and the same load runs on NVIDIA, AMD and Intel. Feature level 11_0 and
  shader model 5.1 are enough; every Direct3D 12 driver has them (Microsoft Learn,
  "Hardware Feature Levels").
- Its shaders are compiled when the program is built, by Windows' own compiler
  (`d3dcompiler_47.dll`), and are inside the program. Nothing is compiled on the user's
  machine but what the driver does.
- It draws nothing on the screen (the owner, 2026-12-21).
- It finds the GPU by the PCI ids that the service names, never by its position. Two GPUs
  with the same ids cannot be told apart, and the test then does not begin. (The design said
  the adapter's LUID; the service keeps none with a GPU.)

**Known answers.** Every group of threads in a submission does the same small piece of
work, and compares its result with the answer; the count of wrong ones and the first of
them are read back after each submission.

| Work | What it strains | Where the answer comes from |
|---|---|---|
| Integers | The integer units, at light power | The CPU works the same piece out; integer results are exact |
| Narrow (added when slice A ran) | The top of the V/F curve: the float work on a few units only, so that the GPU is busy and draws little | As for floats |
| Floats | Most of the chip, at full power | The answer most groups gave in a light first submission. Direct3D allows a result to be rounded either way ("Floating-point rules"), so it is compared with this GPU's own answer, bit for bit, and never with a number from elsewhere |
| Memory | The memory and its controller | A pattern made from each address, written, read back in another order and compared. The bytes per second are kept: memory that corrects its own errors slows down before it fails |
| Picture | The parts only drawing uses: textures, depth, blending | The same picture is drawn again and again; its digest has to stay the same |

- That one GPU gives the same float answer in every group and at every clock is what the test
  assumes. It has to be seen at the GPU's own settings before a wrong answer is ever called an
  error of a tune.
- *Weights.* A GPU at its power limit moves along its V/F curve with the weight of the
  load: heavy work sits at a low voltage, light work at a high one. An undervolt tends to
  fail in the middle and at the changes between loads. So the stability test goes through
  heavy, middle and light work, memory, and short bursts with rests between them, and
  begins again. **The service notes which voltages the GPU was seen at**, and the result
  names them ("tested from 700 to 1,050 mV"): a point that was not reached was not tested.
- *Memory used:* what Windows grants the program (`QueryVideoMemoryInfo`: usage within the
  budget), less a part left for the desktop. The result says how much was tested.

**Hangs.** Windows resets the driver when the GPU does not answer for 2 seconds, and by
default it stops the machine when that happens more than 5 times in 60 seconds (Microsoft
Learn, "TdrDelay", "TdrLimitCount"). Therefore:

- a submission is sized by measuring: it starts small and grows to about 15 ms, so that
  slow work is never taken for a hang, and the desktop stays usable;
- **the first lost device ends the run.** The program reports the reason
  (`GetDeviceRemovedReason`) and ends. Nothing starts it again by itself;
- a reset can also come from a fault in the load's own commands
  (`DXGI_ERROR_DEVICE_HUNG` is documented as that). It is told apart by the load being
  clean at the GPU's own settings, which is why that run comes first on every new kind of
  work.

**The service keeps the record.** A run is an operation of the engine, one at a time.

- *Start* is refused on battery, while another run, a calibration, an apply or an override
  operation is under way, while the tuning journal cannot be read, and for a GPU whose
  state is `unknown`. What is under test is what is applied at that moment, a profile or
  values set by hand; with nothing applied it is the GPU's own settings.
- *Journal first:* before the start is answered, `validation.json` in the data folder
  holds what is under test, the profile it came from, the driver and firmware versions and
  the run of Windows. A record still under way in a later run of Windows means that the
  machine went down during the test: the profile is `failed`.
- *During the run* the service watches what is applied, as always, and gathers its own
  readings: power, temperature, clocks, voltage, what limits the GPU, battery assist. The
  load's word is taken only for the answers and the speeds.
- *A failure puts back* what is applied, at once, as `revert` does, and the profile is
  `failed` whether it was on trial or kept; a mark "apply at start" goes. A failure at the
  GPU's own settings changes nothing and says that the GPU makes errors without any tune.
- *A crash of the load* inside the driver's libraries is a failure. Windows ends a program
  that crashed with the exception's number, and one that somebody closed with another: only
  the first counts against the tune.
- *A result is a profile's* only when the profile is all that is applied: another value
  applied beside it could make it pass, or fail.
- *An end without a result* (the program was closed or killed, no report for 10 seconds,
  the machine slept, the adapter was unplugged, the values were changed by the user) is
  `not_finished`: neither passed nor failed.
- Access: `tune` for start, report and cancel; `read` to look. A client with `tune` could
  report a pass that never ran. That is accepted: it can keep a profile without using it
  as well. The boot guard, not the test, is what protects a start.

**Passed.** The stability test is passed when all of this holds:

1. it ran its whole length on mains power;
2. no answer was wrong, and every kind of work was checked;
3. the device was not lost and the driver was not reset;
4. what is applied read back as applied from the start to the end;
5. the GPU was really loaded, by the service's own readings and not the program's: 90 % busy
   or more in at least half of the samples. (The cycle rests in about a quarter of its time.)

The soak is passed when the same holds and the battery gave nothing in the measured part.
It reports the power, the temperature and the clocks of the last five minutes and what
limited them. The comparison has no pass: it gives the difference in percent, and says "no
measurable difference" when the two sets of four overlap. Memory speed is compared apart,
because a memory offset that is too high shows there first.

**Results on the profile.** A profile holds its newest result of each test: when, passed or
not, the driver and firmware versions, the version of the load, the voltages reached, the
figures. Changing its values removes them; renaming does not. A result of the GPU's own
settings is kept per GPU. A test the user stopped leaves none. The state of a profile and its results stay two things: `kept` is
the user's word, a result is the test's.

**At start.** A profile that changes clocks or the curve may be marked "apply at start"
when it is `kept` and its newest stability test is passed. The boot guard and the two
minutes hold for it as for any other. After a change of the driver or the firmware the
result no longer counts (the owner, 2026-12-21): the profile is not applied at start, the
service says why, and a new test brings it back. The values can still be applied by hand.
**(Changed by the owner later that day and built: it is applied at start and the app warns. "Slice
E, the heat and the raised limits", 5.)**

**The raised ceiling.** Once the soak exists, "allow unvalidated overrides" goes and the
rule under "Bounds" takes its place: a ceiling more than 10 % of the factory maximum above
the highest one at which the soak passed asks for an acknowledgement. The owner is asked
again before that slice, since it changes what the override does today. **(Asked on 2026-12-21, and
built otherwise: there is no soak and no such rule. "Slice E, the heat and the raised limits".)**

**Frame times** of games are not part of these tests: the load measures itself. They come
with the overlay, whose fallback needs them.

**Slices.**

- A: the load program with integers, floats and memory, its sizing, its checks and the end
  at a lost device. It knows no service yet. Tested on Windows' own software adapter
  (WARP, `EnumWarpAdapter`), which needs no GPU.
- B: the run in the service, its record, the results on profiles, the start rule and the
  command line (`gputuner test`).
- C: the window's page, as renderings first.
- D: the comparison, and the picture among the kinds of work.
- E: the soak, and the raised ceiling's rule. (Designed anew on 2026-12-21: "Slice E, the heat
  and the raised limits" below.)

*Slice B as built (2026-12-21), against fakes; its first real runs are below.* 3,199
Rust tests in the ordinary and in the optimised build, 359 of the window's client and 931 of
the window.

- *Methods:* `get_test` (`read`), `start_test`, `report_test`, `end_test` and `cancel_test`
  (`tune`), and the event `test`. The types are in `gt-core::validation`, the rules in
  `gt-engine/src/validation` (`run.rs` is pure), the record in `validation.json`.
- *What ends a run without the client:* no report for 10 seconds (counted as below), a sleep, the
  adapter unplugged, what is applied changed or gone. The watch looks on every one of its waits. A
  "clean" end is judged against what is in force at that moment, so that a reset the watch has not
  seen yet is no pass.
- *A GPU that hangs is not a client that is gone* (seen on hardware). While Windows resets the
  driver, every call into it can be held for a quarter of a minute: the load says nothing, and the
  service itself may be held. So the client goes on reporting every two seconds while its load is
  silent, with what the load said last; after 30 seconds it ends the load and says that the GPU
  stopped answering. The service counts a client's silence only while it was looking itself, at most
  two seconds from one look to the next.
- *At a start of the service* a record still under way is settled after the recovery of what
  is applied and before anything is applied at start: in the same run of Windows the service
  had ended (not finished), in another one, or when that cannot be told, the machine had
  (failed). A new incident, `test_failed`, says a failure on the tuning state.
- *Profiles* hold `tests.stability`, the newest result that says something: a run that was
  not finished replaces nothing. A profile that changes a clock or the curve is marked "apply
  at start" only when it has passed and is kept. When its values change while it is marked,
  they are stored and the mark goes, with the reason in `state_detail`; until now such a
  profile could not be marked at all.
- *At start* the driver's and the firmware's versions have to be those of the test. Where one
  is not known, then or now, the test does not count. The refusal is an incident. (Until slice E:
  the profile is applied, and the log says so.)
- *Command line:* `gputuner test`, `test stability [--gpu <id>] [--yes]` (without `--yes` it
  says what it does and sends nothing) and `test cancel`. `gputuner profile` has a line for the
  result. Only a pass ends with 0.
- *A calibration* of the adapter budget and a test keep each other out.
- *Every build now holds four programs* besides the window (five since the overlay), and the setup, `service stage`,
  `install`, `status` and `uninstall` know the load. It is moved into place after the remove
  program, so that a remove program that is held still leaves the earlier install as it was.
  The tests' earlier installs have no load, as the installs before this build have none.
- *Not tried on hardware:* a failure and what it puts back, a tested profile that is applied at
  start.

*Slice C, the window's page (2026-12-21): drawn, shown to the owner, agreed ("Yes, build
it") and built the same day, against fakes.* `StabilityView`, `StabilityViewModel` (its
words in `.Text`, its calls in `.Calls`) and `StabilityProgram`. 3,200 Rust tests in both
builds, 359 and 962 of the window's.

- *One page, "Stability test"* ("Tests" since the comparison was built into it, see "Slice D"), listed after Profiles once the service has answered `get_test`;
  never for a service that knows no tests. One card: what is applied now (a profile and its
  values, other values, or the GPU's own settings), its result as one word with its age, and Start
  with "10 minutes at full power" beside it. There is no question before a start. What stands in
  the way of one is said in the same place: on battery, a test on another GPU, or that it is not
  known what is applied.
- *While it runs:* the time left, large, a bar, power and the two temperatures, and Stop.
- *A pass is one word;* its figures are in Details. A profile on trial that has passed is
  offered to be kept, and only then: before the test the page does not ask.
- *The bar* is about the newest result on the GPU: red for a failure, with the service's sentence
  as far as its colon, and that the settings were put back once the tuning state says so; amber for
  a test that something ended. It stands until the next test, until something is applied, or for a
  day. Details keep the result.
- *A pass on another driver or firmware* reads "Test again" with the reason, by the service's
  rule: a version that is not known does not count. (Until slice E: it reads "Passed", in the look
  that asks for attention.)
- *The result shown* is the profile's own when the profile is all that is applied, else the stored
  one of exactly these values.
- *Profiles:* one line in the row of a profile that changes clocks and is not started with
  Windows for want of a test, and of a marked one whose pass is another driver's or firmware's.
- *Start runs `gputuner.exe test stability --gpu <id> --yes`* from the window's own
  folder, without a window of its own and with its standard error read for the case that
  the test does not begin. The window has no load and no second client.
- *Closing the window does not end a test.* The command wrote its lines with `eprintln!`, which
  ends a program when nobody reads them any more; it no longer does. Tried with the installed
  service (2026-12-21): the command started as the window starts it, by a program that closed
  the pipe and ended at once, still ran its test after 81 seconds, past its next line.
- *Changed in the service for it:* a test the user stopped (Stop, `test cancel`, Ctrl+C)
  leaves no result, only its client is told; and one that was not finished no longer takes
  the place of the last pass or failure, but stands beside it until the next.

*Slice D, the comparison: measured, designed and built (2026-12-21), but for the window's page
and the picture among the kinds of work. Its length is the owner's choice, below.*

**The method.**

1. *Warm-up:* the full load, until its speed holds still: until two stretches of 30 seconds in a
   row differ by less than 0.5 %. At least one minute, at most five.
2. *Eight pieces* of 18 seconds, four of the GPU's own settings and four of the tune, in the order
   own, tune, tune, own, tune, own, own, tune. A drift that is even, or that levels off evenly,
   falls on both alike. Each piece is 8 seconds of the full load and 5 each of the narrow work and
   of the memory; the first two of each are not counted.
3. *The load never rests:* it goes on with the full load while the settings change, so that the
   GPU does not cool down in between.
4. *The result* is the difference of the two means in percent, for the full load, the highest clock
   and the memory, and "no measurable difference" where the pieces of the two overlap. With it, by
   the service's own readings of the counted seconds, the difference in power and in temperature:
   an undervolt that is no faster but draws 15 W less has done what it is for.
5. Every answer is checked as in the stability test, and a wrong one ends it as a failure there
   does. That it found none is not a pass of the stability test.

It says how the two compare at the same heat, in turn. What the machine settles at after an hour
with either is the soak's to say.

**Changing the settings meanwhile.** The service does it, never the client: the client says which
piece is next, and the load waits for the answer at full load. For the GPU's own settings the
journal's entry goes to `pending` first ("the values may or may not be in place") and what was there
before is written and read back; for the tune the values are written and read back and the entry is
`applied` again. Nothing new is needed for a crash: the watch leaves a pending entry alone, and a
start of the service puts it back. The state that clients see stays "applied", with the test under
way beside it; the profile's trial goes on. (That needed something after all: a pending entry is
not reported as applied. So the service notes in memory that it is only laid aside.) A change that
fails ends the comparison and puts back.

**What it needs.** Something applied: without it there is nothing to compare. For the rest it is
refused, ended and kept as the stability test is. The newest result is the profile's
(`tests.comparison`) until its values change. No rule rests on it.

**The choice (owner, 2026-12-21: "Yes, wait").** *Waiting until the heat has settled*
takes 3 to 8 minutes, depending on the cooling, and is what can tell a small tune from
none.

**As built (2026-12-21), against fakes, with one measurement on the GPU.** 3,226 Rust tests in both
builds, 363 of the window's client and 963 of the window.

- *The load:* `gputuner-load --work compare`. It says `piece` with the number and the side that is
  next, goes on at full load until it reads a line that says go, and says `measured`. It takes no
  time and ends by itself, or with its standard input.
- *The service:* a kind of test `comparison`, the method `switch_test` (`tune`; it writes to
  hardware), `measured` in `end_test`, the outcome `measured`, and `comparison` in the result.
  `tuning/aside.rs` switches; `validation/run.rs` judges.
- *The fans are left as they are on both sides*, and so is their loop: they make the GPU neither
  faster nor slower by themselves. A tune of fans alone is refused.
- *Nothing is applied on top meanwhile:* an apply is refused, since half of the time the values it
  would build on are switched off. A put-back is not: it ends the comparison.
- *However it ends, the tune is in force again,* with three exceptions: it was put back by the user;
  a change failed; or the GPU went wrong just while its own settings were in force. In the last case
  the tune is not written to a GPU in that state, and nothing is held against it: the outcome is
  `not_finished`. The record on disk says which side was in force, so that a machine that goes down
  is put down to the tune only when it was the tune's piece.
- *A wrong answer in a piece of the tune* is a failure as in the stability test, and is kept as the
  profile's `tests.stability`.
- *Command line:* `gputuner test compare [--gpu <id>] [--yes]`.
- *The window* knew the messages and did not show a comparison yet: "The comparison in the window" below.

*The comparison in the window (2026-12-21): drawn, agreed by the owner and built, against fakes.*

- *The page "Stability test" is now "Tests"*, since both tests are of what is applied now, which is said
  once, under the title. Two cards. "Stability" is as it was.
- *"Speed", against the GPU's own settings:* every value as a difference: full load, light load (what the
  command line calls the highest clock), memory, power, temperature; "No difference" is muted. The
  speeds are clear or not by the service's word; less than 1 % of the power, or a temperature that is
  the same in whole degrees, is no difference. With values applied that have no comparison there are
  no values; one of a tune that is not applied is in Details only.
- *One line* says when the temperature limit held both sides back at full load. For it the service
  counts, of its readings under the full load, those that name the temperature as the limit: more than
  half of them on both sides (`heat_limited`; false in a result from before). Another says when the
  speed had not settled.
- *The time left* is the service's to say (`left_s` in the test under way): what is left of the length;
  during the warm-up at most that, so the page says "Up to 6 min left"; and once the pieces have begun
  what is left of them.
- *One at a time:* while one runs, neither can be started. What stands in the way of both is said once,
  on the upper card. Without a tune the Speed card says "Apply a tune first."
- *One primary button:* the stability test until it has passed, then Keep while a profile is on trial,
  then the comparison until it is made.
- *A wrong answer during a comparison* is a failure as in the stability test: the bar, and "Failed" on
  the Stability card.
- The window starts `gputuner test compare` as it starts the stability test (`TestProgram`).

*Slice E, the heat and the raised limits: designed on 2026-12-21, its choices answered by the owner the
same day; agreed ("Yes, build it") and built by 2026-12-22, against fakes. As built, below the design.*

**The design, as recommended.**

1. *No third test: the stability test goes on until the heat has settled.* Ten minutes at
   least, as now. It ends when the core, the hotspot and the memory, each over the last
   two minutes, are less than 1 °C above the two minutes before; at most after 20 minutes.
   A GPU that still got warmer after 20 has passed all the same, and Details say so.
2. *It says what the end was like:* in Details the power, the temperatures and what limited the GPU
   over the last two minutes. Two things stand on the card, in one line each, since a pass alone would
   say too much: that the battery had to help, and that a raised power limit was not reached ("Held at
   140 W by the temperature limit"). Neither is a failure: every answer was right.
   (The plan had the battery's help as a failure. The drain guard and the power budget act on it now.)
3. *"Allow unvalidated overrides" goes,* in the service, the command line and the window's Details. The
   question before a raise is the consent, as it is in the window today; the command line keeps its
   acknowledgements by name.
4. *A profile above a factory maximum starts with Windows only once it has passed the stability test,*
   as one that changes clocks. Today it only has to be kept and marked by an administrator, which it
   still has to be. The boot guard and the safeguard stay as they are.
5. *A new driver or firmware does not take a pass away; the app warns.* The owner, asked about raised
   limits (2026-12-21): "I think needing to revalidate upon a driver update should be optional. It's fine
   to warn the user when this hasn't been done though." This changes what was decided earlier that day
   ("At start", above), for profiles that change clocks as well. The profile is applied at start as
   before the update, under the boot guard, and the service logs that its pass is of another driver. The
   Stability card says "Passed" in the look that asks for attention, with "On an older graphics driver"
   (or "firmware"), and the profile's row says the same. Nothing is asked and nothing is switched off;
   a new test takes the warning away. That there is no setting for it is the lead's reading of
   "optional".
6. *Results from before count on.* The load changes, not what a pass says.

**The owner's choices.** The heat: "Part of stability (Recommended)", over a test of its own. Raised
limits: none of the three offered (the passed test, the plan's question at 10 %, neither), but the word
under 5. It is read as the passed test, once, without the tie to the driver. Live, the slice needs one
stability test, and none at a raised limit unless the owner asks for one.

**As built (2026-12-22), against fakes.** 3,242 Rust tests in the ordinary and in the
optimised build, 361 of the window's client and 1,006 of the window.

- *How the test goes on.* The service averages the core, the hotspot and the memory over two minutes,
  two cycles of the load (`validation/heat.rs`), and answers `report_test` with `enough` once ten
  minutes are over and none of them lies 1 °C or more above the two minutes before; a GPU without a
  temperature is done after ten minutes. The client passes that on to its load (`enough` on its
  standard input), which ends as if its time were up. The load's own plan is 20 minutes long.
- *What the window shows of it:* the time left counts ten minutes down, then says "Up to 9 min left",
  with "Waiting for the heat to settle" under the card's name. `at_most` in the state says which.
- *The end* is `figures.ending`, for a pass only: whether the heat had settled, the power under the full
  load and what held it there for most of the time (the temperature or the power), the power limit when
  it lies above the factory maximum, the three temperatures, and whether the battery gave power, on
  mains, in more than a tenth of the test.
- *On the card,* in a line each: "Held at 140 W by the temperature limit, so 225 W was not tested." where
  the full load drew less than nine tenths of the raised limit, and "The battery had to help the power
  adapter."
- *The switch is gone:* the setting, `set_allow_unvalidated_overrides`, `gputuner override
  allow-unvalidated`, the plan's blocker `unvalidated_not_allowed` and the box under Details. A settings
  file that still holds it is read. The proof is all that a first raise still needs.
- *A raised limit's start mark* is refused without a pass, and one from before the rule waits for it. The
  profile's row says "Start with Windows needs a passed stability test", and only to somebody who has
  the rights to mark it.
- *Another driver or firmware:* "On an older graphics driver", or "On another" when the pass is of a
  newer one; the row of a profile that is started with Windows says "Tested on an older graphics
  driver". Start is no longer the page's primary button then.

*Decided by the owner (2026-12-21), each as recommended:* the test runs unseen, with its
progress in the window; it has to run 10 minutes without an error to count; and a tested
profile is not applied at start after a driver update until it has been tested again.

*Not established, and not to be assumed:* that float answers agree across groups and clocks on
every GPU; how much power this load draws beside a heavy game; whether ten minutes catch what an
hour would; how the load behaves while a game runs beside it.

*Slice A as built (2026-12-21).* The crate `gt-load`: 37 tests, ten of them through
Direct3D on Windows' software adapter, 3,151 in the workspace that day, all of them in an ordinary and
in an optimised build.

- `gputuner-load --list`; `gputuner-load [--luid <number>] [--work
  cycle|integers|floats|narrow|memory] [--seconds N] [--memory-mb N]`. It prints one JSON line
  a second and one at the end, and ends with 0 (every answer right), 2 (one was wrong), 3 (the
  GPU could not be used) or 1. `--software` runs it without a GPU.
- *The driver may compile a shader anew while it runs*, by default, and only Windows'
  developer mode can forbid it (Microsoft Learn, "D3D12_BACKGROUND_PROCESSING_MODE"). It
  may then round differently. So when **every** group of a float submission gives another
  answer, the answers are established anew: new ones mean a new shader and are counted,
  not judged; the old ones again mean that the submission was wrong.
- The first wrong answer ends the run, and so does a group that does not answer. The memory's
  patterns stay in place while other work runs, so it has to hold them as well.
- Up to three submissions are under way in the phases without rests, so that the GPU has no
  gap; one in the phases with rests. Four fifths of the memory Windows grants are tested.
- Windows lists its own basic display driver among the GPUs without the flag for software; it
  is left out by its ids, as in `gt-gpu-generic`.
- *The software adapter is used by one test at a time.* With several threads on it at once
  it can crash inside itself (`d3d10warp.dll`); one at a time it does not. The program has one device and one thread. Why
  WARP fails is not established.

**Rust before 1.100 compiles correct code wrongly (found 2026-12-21).** The load failed in
the optimised build and not in the ordinary one: a number cut to at most 1024 came out as
3072. Reduced to nine lines of safe code, `rustc 1.97.1 -C opt-level=2` gets it wrong:
where a branch guards a `min` or `max`, the optimiser removes the branch and keeps a bound
that was true only behind it.

- *Every program shipped so far was built with it.* What was done to see whether it reached
  them: the whole suite was run in the optimised build for the first time (3,147 tests, none
  failed); and the optimised intermediate code of the service, the command line, the setup and
  the remove program was searched for what the fault leaves behind, a `min` or `max` whose
  argument carries a bound that nothing in sight justifies. The search finds the fault in the
  load. In the shipped programs, Rust's own library included, every such bound is only what
  the length of a text or a list, or a number of 32 bits, can be at all. So no sign of it was
  found; that is not a proof.
- *Every pack runs the suite in the optimised build first*, from now on
  (`cargo test --release --workspace -- --skip live_status`). A test of the ordinary build says
  nothing about what the optimiser does.
- The load's own code no longer has the shape that is compiled wrongly.
- *Rust was updated the same day* (the owner: "Yes, update Rust"): see "Compilers that get it
  wrong" under "Testing".

## Milestone 4: a profile for each power source

**Designed on 2026-12-22 (the owner: "Yes, design it"); slice 1 agreed ("Yes, build it") and built the same
day, against fakes. As built, below the design.**

**What it is for.** A tune that is right at the desk is the wrong one on battery. Today a profile
starts with Windows or does not, whatever feeds the machine, and stays until somebody changes it.

**What was looked at first.** A plug that is touched for a second or two is common, and is no machine
that goes on battery. What an applied tune costs on battery is the GPU's sleep: by "The idle GPU" anything
of this app's on a GPU kept it awake, which on a laptop with switchable graphics is the largest thing this app
does to the battery.

**The design, as recommended.**

1. *Two marks in place of one.* "Start with Windows" becomes "Apply automatically", with a switch for
   "Plugged in" and one for "On battery". At most one profile of a GPU's model has each; one profile may
   have both. A machine without a battery keeps its one switch, "Start with Windows". A mark of today
   counts as both, so nothing changes until the user changes it.
2. *When.* At the start of the service, once in a run of Windows as today, for the source of that
   moment; and when the source has changed and stayed so for **ten seconds**. A source that cannot be
   told changes nothing, and counts as mains at a start.
3. *What.* The profile marked for the new source takes the place of what is applied. Where none is
   marked, a profile that was applied automatically is put back, so that the GPU runs on its own
   settings. (As built: a profile that is marked for the other source alone, however it was applied.)
   *A tune applied by hand* makes way for a marked profile like any other, and stays where
   none is marked for the new source (the owner's choice, below).
4. *Which profiles.* As for today's mark: kept, and past the stability test where it changes clocks or
   raises a limit; a raised limit is marked by an administrator and applied only while the ceiling is in
   force. The test runs on mains only and counts for both.
5. *The boot guard covers each automatic apply:* its record is written before and settled two minutes
   after. A machine that goes down inside them finds nothing applied at the next start, the profile
   `suspect` and its marks gone. A profile whose values were dropped (a driver reset) is not applied
   automatically again in that run of Windows, only by hand.
6. *It waits* while a test, a calibration, a reload of the driver or another change is under way (a
   stability test ends by itself on battery), and while the GPU is left alone: a GPU that sleeps is not
   woken for settings it does not use. When the source has changed back meanwhile, nothing is done.
7. *What is said.* Success: one line in the log, and on Overview where the profile came from, "plugged
   in" or "on battery". An apply that was refused is an incident, as at a start.
8. *On the wire* a profile holds `automatic` with `mains` and `battery` in place of `apply_at_start`;
   the command line gets `gputuner profile automatic <name> plugged-in|battery|both|off`, and `at-start
   on|off` stays as `both` and `off`.

*Not part of it:* the CPU's limits and the adapter budget. They belong to no profile, and both act on
mains only already.

**Slices.** (1) The marks, the switching and the page, against fakes; live, the plug pulled and put back
by the owner. (2) The GPU's sleep on battery, below, as the owner chooses.

**The GPU's sleep.** The careful rule of 2026-11-27 was choice 2 (a) of "The idle GPU":
whatever this app has on a GPU keeps it awake. With it, only "nothing marked for battery"
lets the GPU sleep, and not even that where a ceiling is raised. The other way: on battery
a GPU that nothing uses rests although something of this app's is on it, and the watch and
the hold look at it in the pass in which it wakes.

**The owner's choices (2026-12-22), each as recommended.** A tune applied by hand: "Power source decides",
over a switching that pauses while it is on. The GPU's sleep: "Yes, after a trial", over keeping it awake.

**Slice 1 as built (2026-12-22), against fakes.** 3,255 Rust tests in the ordinary and in
the optimised build, 361 of the window's client and 1,016 of the window.

- *The marks* are `Profile.automatic`, `{ mains, battery }`, in the file, on the wire and in a draft.
  `apply_at_start` is still read, as both. `can_apply_at_start` is now `can_apply_automatically`. In the code
  what feeds the machine is the *supply* (`gt_core::Supply`).
- *The switching* is `profiles/switching.rs`. The service's sampler reads the supply once a second; the ten
  seconds are counted on the clock that stands still while the machine sleeps, and a reading that cannot
  tell counts for neither. The watch's thread hands the samples on (`applied/supply.rs`), and the change
  passes through the gate for changes to hardware.
- *What is applied is put back first, then the profile is applied,* in one operation. An apply on top of
  another keeps the controls the new profile does not name, which is right for values and
  wrong here: the profile is to be all there is. (Since 2026-12-24 every apply of a profile does this.)
- *A marked profile that cannot be applied* (not in force: a ceiling; lost before) is an incident,
  `switch_refused`; a profile meant for the other source alone goes all the same.
- *The same guarded apply* serves the start and the switching (`apply_watched`). Each apply has two minutes
  of its own: until now the count went on when one took another's place.
- *A tripped boot guard takes the marks* of its profile, also at a start. Until now they stayed and counted
  again once it was kept again. The user marks it again.
- *Lost under way:* a profile whose values were gone while they were watched is not applied by itself again
  in that run of the service, until it is applied by hand. A sleep of the machine and a restart of the
  adapter in between do not count: they take every setting with them.
- *Where it came from:* `plugged_in` and `on_battery` beside `start_up`.
- *Command line:* `gputuner profile automatic <name> plugged-in|battery|both|off`; `at-start on|off` is the
  same as `both` and `off`. The listing says "applied automatically: plugged in".
- *The window* shows two switches where Windows reports a battery, else one, which sets both marks.
- *Not tried on hardware:* all of it. A change while the GPU sleeps waits until something uses it, which
  with a profile for the battery is what slice 2 is about.

**What the driver does when the power source changes (seen on hardware).**

- *The temperature limit, the current limits, the memory clock offset, the V/F curve and the platform
  power budget stay* through an unplug and a plug-in.
- *The power limit goes each time,* at about the moment Windows reports the change: the policy then holds none.
- *On battery it goes now and again,* with seconds to minutes between, as the driver shares out the
  battery's power. In between a limit holds.

**Found on the way: the memory clock offset takes the V/F curve away.** NVML's set call for it leaves every
point of the curve at 0, within a second, also when it writes the value that is there. The other way round
nothing happens. An apply writes the curve before the memory clock, so every tune with both lost its core
part, and five seconds later the watch dropped it. No test had seen it, because the first live write of the
memory clock was this one, and each control is read back right after its own write.

**The two rules, as built.**

- *The memory clock offset's write keeps the curve* (`backend/vf.rs`, `keeping_the_curve`). Where the curve
  holds an offset, the backend looks at it every 20 ms after the set call, for a second at most, and
  writes the same offsets again once they are gone. A curve that cannot be written again fails the write, and
  the apply is put back as for any failure.
- *A power limit the driver let go of is written again* (`tuning/sharing.rs`): when it reads higher than it
  was applied, nothing else reads otherwise, and the machine runs on battery or the source changed within the
  last 30 seconds. It is written at the watch's look, every five seconds; nothing in the journal changes, and
  the log says it once for each change of the source. Anything else is a loss, as before.
- *The source is asked for five times a second* in the watch, so that a plug that is only touched is
  seen. A loss with no such reason is looked at for one second longer, since the driver is a little ahead
  of Windows.
- *A limit above the factory maximum* is left while the machine runs on battery and written again on mains,
  the controller's target first. Until now an unplug would have set it aside, its profile `suspect` and its
  marks gone. **One case still does:** the GPU drew more than the factory maximum within the ten seconds before
  the machine went on battery. Then the raise may have made the adapter cut out, as the CPU and the GPU
  together did on 2026-11-25.
- *The two minutes of an automatic apply* do not fail on a limit that is let go of at that moment.
- *The hold* of a raised ceiling writes as before and logs it once for each change of the source.

**Slice 2, the GPU's sleep on battery: the trial build (2026-12-22; the owner: "Yes, start it").**

*The rule on battery.* Of what keeps a GPU awake ("The idle GPU"), on battery only this does: a start-up or
switched apply inside its two minutes; a change of the source that the profiles have yet to follow, unless
the GPU is off already; an override that has not passed its check, or with something owed; a fan setting of this
app's; a calibration; anything that cannot be read. What is applied and settled does not, nor a checked
override, nor the adapter budget, which does nothing on battery. On mains nothing changes.

*While it is left alone* the watch of what is applied and the hold pass over it. In the pass in which it is
in use again the watch looks at once.

*As built, against fakes:* `idle.rs` (`EngineWatch`), `Gate::take_woke`. The clients' words for a GPU kept awake
are as before.

**What a GPU's sleep does (with switchable graphics).**

- Windows switches an unused GPU off with the service running and its libraries open, seconds after it is
  left alone. A request to a GPU that is off takes a couple of seconds.
- The temperature limit, the current limits, both clock offsets and raised ceilings survive the sleep. The
  power limit alone may be gone.
- Asked every second, such a GPU is woken every second: it never rests, stays warm, and NVML answers nonsense
  for its draw. It also has the graphics driver switch the GPU on and off without end, which is a risk and
  not only a cost. So a GPU that nothing uses is not asked.

**The owner's choice (2026-12-22): "Yes, both"**, over keeping the rest to battery.

**Slice 2 as built.**

- *One rule, whatever feeds the machine* (`idle.rs`, `EngineWatch`). An unused GPU without a display rests although
  settings or raised ceilings of this app's are on it. It is kept awake by: an automatic apply inside its two
  minutes; a change of the power source the profiles have yet to follow, unless the GPU is off already; an
  override before its check, or with something owed; a fan setting of this app's; a test or a calibration; what
  cannot be read. This replaces choice 2 (a) of "The idle GPU".
- *The adapter budget was one more reason at first, and is none now.* Its guard goes by the battery alone; the
  GPU's draw is only part of the total it shows, and a GPU that is left alone counts as 0 W there.
- *When it is in use again* the watch and the hold look at once. A power limit found gone
  within 30 seconds of that is written again, like one lost to the plug.
- *With a raised ceiling and no limit applied* the driver holds no limit after a sleep until the hold has written it,
  a second or so into the use.
- *A draw above twice the limit in force* (and above 300 W) is no reading. NVML's figure near zero for a GPU that is about to sleep
  is left: it cannot be told from a true one. Both came from asking a GPU that slept, which no longer happens.
- *`gputuner tune`, `override` and `profile`* mean the only GPU of which anything can be set, where there is one. With
  two such GPUs `--gpu` is asked for as before.
- *What was there before* an apply is never the raised maximum: the factory maximum is recorded in its place.
- *The clients' words* for a GPU kept awake say what is still true, in one short line each.

*Not known until it is tried:* whether a power limit survives the sleep on mains (it is written again either way), and
the wake by a program, with the look that follows it.

*Closed the same day:* what stayed in the driver when a loss closed an apply: "A tune that is lost in part"
under milestone 2.

### What was applied before an update is applied again (2026-12-25)

**The owner: "Yes, build it".** An install over a running service stops it, and a stop puts back whatever is
applied. Until now it stayed that way: a profile applied by hand had to be applied again, and one marked to be
applied automatically had had its one apply in this run of Windows already.

**The rule.**

1. *The stopping service leaves a note.* At a stop it was asked for, before anything is put back, it writes
   `applied-at-stop.json` in the data folder: its own process id, the run of Windows, the power source the
   profiles followed, and for each GPU what is applied (the profile, or the values where they were set by hand)
   and where that came from. There is no note at a shutdown of Windows, at a stop because something failed,
   and when nothing is applied.
2. *Only an update reads it.* `service install` starts the service with the argument `--replaces=<process id>`
   when it has itself stopped a running one, and the note counts only when that process wrote it in this run of
   Windows. So `service stop` and `start`, a restart by Windows and a note left lying change nothing. A failed
   install that starts the earlier program again passes the argument too.
3. *The note is used once.* It is emptied before anything is applied. When that cannot be written, nothing is
   applied.
4. *Which come back.* A profile that is **kept**, tested or not: the user kept it, and it was in force a moment
   ago. One with a limit above the factory maximum only while a ceiling of this app's is in force, as when it is
   applied by hand. Values set by hand when each is of the kind that cannot make the GPU unstable and none is
   above the factory maximum. A profile on trial, and a clock, a voltage or a memory clock set by hand, stay
   off: nobody has said yet that they are good.
5. *The boot guard covers it* like every apply of a profile that nobody asked for: its record first, settled
   two minutes later. A profile whose record it finds unsettled at the next start of Windows is `suspect`.
6. *Before the marked profile, and in its place.* A GPU that got back what it had is done. For every other the
   start goes on as always.
7. *The power source.* The profiles go on following the one in the note, so that a plug pulled during the update
   is a change like any other, ten seconds later.
8. *What is said.* Success: one line in the log. The window says "From <profile>", as before the update; on the
   wire the source is `after_update` where a user had applied it, and what it was where the service had. What
   stays off by rule 4 is a line in the log. A kept profile that should have come back and could not is an
   incident, `start_apply_refused`, and so are values set by hand whose apply was refused.

*The update that brings this restores nothing:* the version it replaces leaves no note.

*As built, against fakes:* `profiles/after_update.rs` in the engine (the note, what comes back, the apply), called
from `start_up.rs` and by the stop in `applied.rs`; `gt_platform::REPLACES_ARGUMENT` between `service install` and
the service. A GPU the note names and the start does not find is a line in the log. *Seen on hardware* with a kept profile.

## Milestone 5: the overlay

**Designed on 2026-12-22 and built the same day as a window over the game (slices A to C). The owner chose (a)
in both choices below. "As built", at the end, says where it differs from the design. It works over a game.**

**What it is for.** To see in a game what a tune does to it: the frame rate, how even it is, and what
the GPU is held by, without installing another program. Ready-made layouts matter more than an editor
(the owner's word from the first planning), so there is no editor.

**What was looked at first.**

- *How games are shown.* Most games in full screen run as a borderless window whose picture Windows
  hands to the screen directly, or are turned into one by Windows ("fullscreen optimizations"). When
  another window comes on top, Windows either composes the two or puts them on separate hardware
  planes (Microsoft Learn, "For best performance, use DXGI flip model"). A game in true exclusive full
  screen shows no other window; Windows says so (`SHQueryUserNotificationState`,
  `QUNS_RUNNING_D3D_FULL_SCREEN`) for Direct3D.
- *What a game's protection does with foreign code.* At least one widely played game's trusted mode,
  on by default, blocks every foreign library that wants into its process, signed or not, and keeps no
  list of permitted ones. A player who switches that mode off plays apart from the protected servers
  or is trusted less. An overlay inside the game is not seen there, or costs the player something.
- *Frame times from outside.* Windows' own event tracing reports each present with the process and the
  time. A trace needs an administrator or a service. A real-time trace is delivered once a second
  at the fastest by its timer, and at any moment on demand (`EVENT_TRACE_CONTROL_FLUSH`).

**Choice 1: over the game or inside it first? Decided: (a)** ("Yes, build it"). The first planning chose inside, "and to switch to a
window over the game if that proves problematic".

- (a) **A window over the game first (recommended).** One small program draws it for every game,
  whatever graphics interface the game uses, and nothing of this app's enters the game. It is not seen
  in exclusive full screen, and it may cost the game the direct path to the screen (to be measured, below).
- (b) Inside the game first. Seen in every display mode and always in step with the frame. It needs a
  library in every game's process and a hook for each graphics interface (Direct3D 11, Direct3D 12,
  Vulkan, OpenGL), looked after as games and drivers change; games with protection block it or count it
  against the player; and security software looks twice at an unsigned program that puts code into others.

The layouts, their data and the frame times are the same for both, so (b) can follow (a) without
anything thrown away. With (a), drawing inside the game becomes the last slice, with a decision of its own.

**Choice 2: the look. Decided: (a).** Drawn as pictures for the owner. (a) **White figures on a dark, see-through panel
(recommended):** legible over any scene. (b) The same figures without a panel: covers less of the game, and
its small words are lost over a bright sky.

**The design, as recommended.**

1. *Three layouts.*

   | Layout | Shows |
   |---|---|
   | Minimal | one line: frame rate, GPU temperature, GPU power |
   | Standard | frame rate with its 1% low, the frame times as a line, GPU load and temperature, power with its limit, core clock, video memory, CPU load and power |
   | Tuning | Standard's head, load and temperature, hotspot, power with its limit, core clock with voltage, memory clock with the memory's temperature, fans, what the GPU is limited by, the profile applied |

   The "Test" layout of the first planning is dropped: the Tests page shows a run. A row whose reading the GPU
   does not give is left out, never shown empty or as zero. The words are the window's. What did not go
   as intended has one amber line at the panel's foot ("Profile no longer applied"); nothing is said of what went well.
2. *Choices for the user:* on or off, the layout, the corner, the size (small, medium, large), the shortcut.
   No colours, no order of rows.
3. *When it is shown.* Over the program in front, when its window fills its screen and it presents frames.
   A shortcut shows or hides it for the program in front, and that choice is remembered for the program, which
   settles windowed games and film players without a list to fill in. The default shortcut is taken
   only where no other program holds it; where one does, the page says so.
4. *The frame rate* is the count of presents in the last second, *the 1% low* the rate that belongs to the 99th
   percentile of the frame times of the last 30 seconds, *the line* the last five seconds with the longest
   frame of each pixel column, so that a stutter is never averaged away. Frames made by the driver between the
   game's own are presents like any other and are counted.
5. *It is open about itself.* A window with this app's name, in every list of windows and in recordings of the
   screen. It puts nothing into the game, reads nothing of its memory, and asks Windows for the name of its
   program only. There is no setting to hide it from anything.

**Who does what.**

- `gputuner-overlay.exe`, Rust, in the user's session with the user's rights. It draws with the processor into a
  bitmap (Direct2D and DirectWrite in software) and gives it to a layered window that lets the mouse through
  and never takes the focus (`UpdateLayeredWindow`; `WS_EX_LAYERED`, `WS_EX_TRANSPARENT`, `WS_EX_NOACTIVATE`,
  `WS_EX_TOPMOST`). **It opens no graphics device,** so it does not keep a discrete GPU awake by itself. It is redrawn
  four times a second. With no game in front it has no window and no subscription, and waits for Windows to say
  that another window has come to the front (`SetWinEventHook`, out of context: no code in other processes).
- *The service* gains frame times and the CPU's load, and nothing else. A client that holds `read` asks for one process
  (`watch_frames`); the service sends its frame times four times a second (`frames`) until the client
  leaves or says so. **Only processes of the client's own session,** one for each client. The trace
  runs only while somebody watches; it has one fixed name, a leftover one of that name is ended at start, and it asks
  for the present events alone (`Microsoft-Windows-DxgKrnl`, `Microsoft-Windows-DXGI`), nothing of other processes
  is kept. A trace that cannot be started, or that lost events, is said so, and the overlay shows its other rows.
  The service never starts the overlay (hard rule 7 and "The service at run time").
- *The window* has a page "Overlay" with the five choices and a small picture of the layout, writes them to
  `%LocalAppData%\GPUTuner2\overlay.json`, and starts and ends the overlay. While it is on, the overlay
  starts with the user's sign-in (the user's own `Run` key); switching it off removes that. A window that runs
  as administrator does the same with the user's ordinary rights ("A window that runs as administrator loses nothing"). The overlay
  reads the file with the same bounds (64 KiB, no links).
- *Setup* carries the program, ends it before an update and starts it again as it does the window, and takes the `Run`
  value of the user who uninstalls with it.
- *Frame times serve more than the overlay:* `gputuner frames` prints them for a program, and a comparison of two
  tunes in a real game can rest on them later. That comparison is not part of this milestone.

**Left out:** CPU temperature (it needs the privileged component that was decided against), an editor for layouts, a
frame limiter (a profile setting of its own, through the driver), recording and screenshots.

**Slices.**

- A: frame times in the service, the wire, `gputuner frames` (an average, the 1% low, the slowest frame).
  Judged beside a game's own counter.
- B: the overlay program: the layouts as a pure drawing from data to a bitmap, which the tests render to
  pictures; then its window, the shortcut, the program in front.
- C: the page, the start with the sign-in, setup.
- D: inside the game, if the owner still wants it when A to C are in use.

**Not known until it is tried.**

- which of the two providers sees Vulkan's and OpenGL's presents, and that no present is counted twice (OpenGL
  and Direct3D 11: answered below);
- what the trace costs the processor with several programs presenting at once (one program: answered below);
- whether the overlay's window takes the game off the direct path to the screen, and what that costs in frame
  time and with a variable refresh rate, with and without hardware planes;
- whether a game that runs as administrator lets the shortcut through;
- which games of today still run in exclusive full screen by default.

**As built (2026-12-22).**

*Frame times* (`gt-core/src/frames.rs`, `gt-platform/src/present_trace.rs`, `gt-service/src/frames.rs`).

- The client asks, the service does not send: `get_frames` with a process id gives the frame times since the last
  answer. The trace starts with the first question and ends five seconds after the last, so a client that
  dies leaves nothing running. No subscription, no event, nothing to leave.
- Two reporters are listened to: the program's own call of `Present` (`Microsoft-Windows-DXGI`) and the present that
  reaches the graphics kernel (`Microsoft-Windows-DxgKrnl`). The frames of one of them are given, never of both. Of
  a program with several pictures it is the busiest one.
- Only for processes of the client's own session. Each connection has one program at a time.
- `gputuner frames <seconds> [<process id>]`: five seconds to bring the game to the front, then the average, the 1% low and
  the longest frame, at the end or as one JSON object. The words say what was measured.
- The CPU's load is read by the overlay itself, which any program may do. The service did not gain it.

*The overlay* (`gt-overlay`).

- `view` turns readings into rows, `draw` turns rows into a picture, `when` decides whether and where it is shown, and
  `follow` asks the service; none of them knows the window. `window` is the only part that touches the screen.
- It looks four times a second while it follows a program and once a second otherwise. The design's
  `SetWinEventHook` is not used: one look at the window in front costs less than a hook to look after.
- It is shown once a program that fills its screen has presented at least ten frames in a second, and it
  stays while that program is in front, so that a loading screen does not make it blink.
- Of several GPUs the busiest is shown. Another takes its place when it is busier by 20 points three times
  in a row.
- A shortcut is chosen from Ctrl+Shift with F9, F10, F11 or Insert, or none.
- "Profile no longer applied" stands for a minute after a tune was dropped, "Service not answering" and "No
  frame rate" for as long as it is so.
- An overlay with more than the user's ordinary rights writes no file. The window never starts it so.
- It has a window all the time, hidden while there is nothing to show; a tool window, so it is not in
  Alt+Tab. The connection to the service is closed ten seconds after it was last needed.

*The page* is the last in the window's list and is there only where the overlay's program lies beside
the window. The window writes `overlay.json`; the overlay sees the change by the file's time within a second and ends by
itself when it was switched off, unless the icon is on. No message passes between the two but the one that pauses the shortcuts. What the overlay has to tell
the page (the shortcut is another program's, a game in exclusive full screen, no frame rate and why) it writes to
`overlay-state.json`, with the choices made by the shortcut (200 programs at most). The pictures of the layouts are drawn by the overlay's own
code: the ignored test `the_pictures_of_the_window` writes them to `app/GpuTuner.App/Assets/`.

*Install, update and uninstall.*

- Every build holds the overlay as it holds the load, moved into place after it: five programs besides the
  window.
- **Setup neither ends nor starts it.** The overlay looks at its own program file: with another build's under its
  name it starts that one and ends; with none there for five seconds it ends. That reaches an
  overlay in every session, and an install from the command line as well as one from setup. An install
  renames a file in use aside, as it always has, and the next one removes it.
- Uninstall takes the value `GPUTuner overlay` out of the `Run` key of the user who uninstalls. In another
  user's list it stays and does nothing.
- The program has a manifest, a version ("GPUTuner" in the lists of Windows, "GPUTuner Overlay" until the icon came) and the app's icon,
  written by `gt-setup`'s own resource modules.

*Tried without a game:* the real window over the program in front, for two seconds: it is above it, the mouse goes
through it, the focus stays where it was, and it is in a picture taken of the screen. And the program itself:
without the user's file it ends at once; with its file replaced the new one takes over; with its file
gone, or switched off, it ends.

*The trace on hardware,* from the installed service, against programs that present at a set rate and hold one frame
back for 100 ms. "Set" is what the program counted itself over its whole run, "measured" what `gputuner frames` gave
over a part of it:

| Program | Set | Measured | Its longest frame | Measured |
|---|---|---|---|---|
| Direct3D 11, flip model | 142.9 FPS | 142.1 FPS | 107.0 ms | 106.9 ms |
| Direct3D 11, copied to the window | 59.6 FPS | 59.2 FPS | 116.6 ms | 116.7 ms |
| OpenGL | 89.3 FPS | 88.8 FPS | 111.3 ms | 111.3 ms |
| Direct3D 11, flip model | 993.8 FPS | 990.2 FPS | 101.2 ms | 101.1 ms |

The first three ran at the same time, each with a client of its own. The held-back frame weighs more in the shorter
part, which is the difference between the rates. No present is counted twice, and no event was lost at a
thousand a second, where the service took half a percent of one core.

*Over a game* that is not in exclusive full screen the window, its frame rate and the shortcut work (seen on hardware, with the
Tuning layout). *Not tried:* the start at sign-in, and, one by one, Direct3D 12,
Vulkan and what is left under "Not known until it is tried".

## The tray icon and profile shortcuts

*Designed 2026-12-24; both choices decided as recommended (owner: "Yes, build it"), and built the same day.* Switching a
profile took the window until then: open it, go to Profiles, press Apply, close it. In a game there was no way at
all. An icon by the clock and a shortcut for each profile do it in one step.

**What was looked at first.**

- *Windows' guidance:* the user is asked before an icon stays in the notification area, and can take it away through its
  menu. A new icon starts behind the arrow; only the user can move it beside the clock (Microsoft Learn,
  "Notifications and the Notification Area").
- *Shortcuts for the whole system* (`RegisterHotKey`): F12 belongs to the debugger and combinations with the Windows key to
  Windows, and one that another program holds is refused.
- *What it costs to ask the service:* the profiles, the state of a tune and the newest sample come from its memory. None
  of the three wakes a GPU. An account had four connections at most then, and window, overlay and command line share them.

**The design.**

1. *One switch, "Tray icon and shortcuts",* on the Profiles page under the list, off until the user switches it on. With it on,
   the same card has a row for each kept profile and one for "Not tuned", each with a box for its
   shortcut. No new page.
2. *The menu* (right click): "Open GPUTuner"; the kept profiles with their shortcuts, the applied one ticked; "Not tuned",
   ticked when nothing is applied; "Overlay in games"; "Exit". With several GPUs that have profiles, each GPU's name stands over
   its own. Values applied by hand tick nothing. A left click opens the window, or brings the open one to the front.
3. *Only kept profiles.* One that is untested, on trial, failed or suspect is applied in the window, where its trial is.
4. *A switch replaces.* The profile is all there is afterwards: what was applied is put back first, in one operation, as when
   the power source changes. The window's own Apply of a profile and the command line's do the same. Until then they left the
   controls the new profile does not name as the last one set them, and the list then ticked a profile that was not all that was in force.
5. *Shortcuts.* None is set in advance. The user clicks the box and presses the keys. Taken are Ctrl+Shift or Alt+Shift with a
   letter, digit or function key, Ctrl+Alt (with or without Shift) with a function key, and F13 to F24 alone. Not taken: F12, the
   Windows key, and Ctrl+Alt with a letter or digit, which types characters on many keyboards, capitals with Shift. One that another profile or the overlay has is refused with its
   name; one that another program holds says so beside its box. While a box waits for keys the program lets go of its own.
6. *After a shortcut* the profile's name stands at the bottom of the screen in front for a second and a half, once the
   service has answered, because in a game nothing else shows that it worked. Refused: the name with "not applied", in amber, for four seconds.
   After a choice in the menu nothing is shown.
7. *What did not go as intended* is said once by a Windows notification: a choice that was refused, a tune that was dropped or set
   aside (also one from the last run of Windows). The icon has an amber dot until its menu or the window is opened,
   since Windows holds notifications back over a game. Nothing is said of what went well.
8. *The pointer on the icon* shows the profile, the temperature and the power. They are asked for at that moment.
9. *Exit* ends the program, the overlay with it, until the next sign-in or until the window is opened. What is applied stays
   applied: the service holds it.
10. *A user who is no administrator* has the icon without the profiles: they cannot be applied from that account.

**Choice 1 (decided: a): a profile above the factory maximum.** Applying one needed an administrator who has raised their rights
(`override`), and a program that starts at sign-in has none. (a) **A kept profile needs `tune` only,** in the tray, by shortcut and in the window. It can only have been kept after an administrator applied these
very values; changed values make it untested again, and then the old rule holds. The service already applies such a profile by
itself when the power source changes, once an administrator has marked it. What it gives away: any program of an
administrator's account can switch to such a profile without a question from Windows, as it can to every other profile. A ceiling in force,
the ranges and the power budget are checked as before. (b) It stays as it is, and the menu shows such a profile greyed.

**Choice 2 (decided: a): which program.** (a) **The overlay's, for both:** one background program, one entry at sign-in,
nothing new for setup and uninstall. It runs while either of the two is on. (b) A second program, so that either
can be ended without the other. The window cannot do it: it takes several times the memory, and closing it is to end it.

**Who does what.**

- *`gputuner-overlay.exe`* keeps its file name and its `Run` value; Windows' lists show it as "GPUTuner". It gains the icon, the menu,
  the shortcuts and the note. "The overlay only reads" ends: it asks for `apply` and `revert`, by a profile's id and never with values of its own.
  What draws the overlay is loaded when there is something to draw. While the icon is on it asks for the state of the tune every ten
  seconds.
- *The menu* is Windows' own, with its items drawn by the program so that it follows the taskbar's light or dark, and with
  their names given to screen readers (`MSAAMENUINFO`).
- *The window* writes `tray.json` beside `overlay.json`, under the same rules: the switch, and a shortcut for each profile's id. The
  program writes `tray-state.json`: the shortcuts it did not get and the last incident it told. A window that runs as
  administrator has the same card.
- *One window.* A second start brings the open window to the front and ends. A start as administrator does not make way
  for a window without those rights.
- *The service* gains the replacing apply and choice 1. No new method.

**As built (2026-12-24, version 0.4.0).**

*The service.*

- `apply` with a profile's id looks at what is applied first. Where that holds a control the profile does not name, the request is
  checked in full against the hardware, so that a refusal changes nothing, then what is applied is put back, and the
  profile is applied, all in one operation (`Tuning::make_way`). Values sent without a profile are still added to what is applied: that
  is what the window's sliders mean.
- *No way leads to `kept` for raised values but an administrator's apply.* `keep` needs the profile on trial with its
  values carried by the journal, and changed values make a profile untested. Storing raised values has always been possible with
  `tune`; applying them for the first time is what needs `override`. One case is left: a profile kept while the factory maximum was
  higher (before a new firmware, say) counts as kept, and still cannot go above the ceiling in force. The service's log names the values
  above the factory maximum whoever applies them. Marking such a profile to be applied by itself still needs `override`.
- An account may have six connections in place of four: the window, the one that takes its place as administrator, the icon, the
  overlay, a test, and a command by hand.

*The program* (`crates/gt-overlay`).

- *One thread has the windows:* one that is never shown, which has the timer, the shortcuts and the icon (`window.rs`), one for the overlay
  and one for the note. Another asks the service (`switch.rs`), on a connection of its own beside the overlay's, so that the icon never waits for
  an answer. The menu waits a quarter of a second for a fresh one and then shows the last. While it is open the overlay goes on.
- *A choice* is one `apply` for every GPU of the profile's model, or for the one whose name stands over it in the menu, by
  the profile's id. "Not tuned" is a `revert`. It goes over a connection of its own at the impersonation level, opened for that
  choice and closed after it, as the command line does for a change (`link.rs`): the service grants reading only to a client
  that offers less, whoever it is. The connection that looks every ten seconds stays at the identification level.
- *A refusal* is told in one short sentence that stands alone. For missing rights, a busy service and a deleted profile it is the
  program's own; anything else is the service's sentence, without the marks round names.
- *What is told* (`tray.rs`): each GPU's last incident, once, also over a restart of Windows; `tray-state.json` says which. What was there
  before the icon was switched on is not told, nor what happened while it was off, nor an `apply_failed`, whose reason goes to whoever asked.
  While the window is in front nothing is told: it says it itself.
- *In a program with more than the user's ordinary rights* nothing is written, and the menu has no line for the overlay. The window
  never starts it so.
- *The taskbar made anew* (Explorer restarted, another resolution) gets a new icon.
- *High contrast:* Windows draws the menu itself.
- *After an install* it gives way to the new build as the overlay always has, and after an uninstall it ends.

*The window.*

- The card is `TrayPart` on the Profiles page. A box takes Esc as "leave it" and Delete as "none". Keys that are not accepted leave it waiting
  and say so beside it. While it waits, the window sends the program a registered message, the one message that passes between them, and the
  program gives every shortcut back; it takes them again when the box is left, or by itself after thirty seconds.
- A shortcut whose profile has been deleted leaves `tray.json` with the next change, and holds nothing up until then.
- The Overlay page follows the switch in the menu, and says "A profile uses it." where that is why it has no shortcut.
- The entry at sign-in stays while either part is on.
- *One window* (`SingleWindow`): a named event for each Windows session, one for a window with administrator rights and one for a window
  without. A second start, or a click on the icon, sets it, and the open window comes to the front with the question
  that is open in it. All a program can do with the event is that. A window that starts itself again after an update lets go of it first.
- A row of a kept profile above the factory maximum has its Apply; Details says that switching it to apply automatically needs the
  window to run as administrator.

*A window that runs as administrator loses nothing* (owner, 2026-12-25: "Locking features behind running as admin if necessary
makes sense, but seems very strange for the reverse to occur."). More rights only add. The first build had closed the Overlay page, the
card and "Don't show this again" there.

- *Why it was closed.* The user's files and the list of programs at sign-in can be changed by every program of the user. One that puts a
  junction there would have a window with an administrator's rights write where it chose.
- *How it is open* (`UserRights`). What belongs to the user is read, written and started with the user's ordinary rights, whatever the
  window has. They are the desktop's: the window acts with the token of the process that shows the desktop for the length of
  each read or write, and starts the background program as a child of that process, whose rights it then has. A junction leads
  no further than the program that made it could go. Links are refused and 64 KiB is the most that is read, as before.
- *Where they cannot be had* the page and the card say to open GPUTuner normally: the window runs under another account than
  the desktop's, or no desktop runs.
- *With User Account Control off* the user has one kind of rights only, and nothing to keep apart: the window and the
  background program use them.
- *The safety information* stays acknowledged in such a window too. Another program of the user can write that file, and so could suppress
  the notice; it is information, and every raise has its own question.
- *Rule for what comes:* a page may ask for an administrator's rights. It may not end because of them.

**Still to be tried on a machine:** the note, a shortcut in a game and over one that runs as administrator, a sign-in and an
uninstall with the icon on.

## Milestone 6: the auto-tuner

*Designed 2026-12-22; its four slices are built (at the end).* It finds, by trying, how much
faster the core clock of this one GPU can go, or its memory, proves what it found with the stability test, and says
what was gained against the GPU's own settings. The user presses Start and comes back.

**What seen failures say about the method.** On hardware, a tune of only two curve steps passed ten
minutes of the stability test once and failed it twice, each time after more than eight. Each
failure was a reset of the driver, with no wrong answer before it, and by its time it fell in or
near the part of the load that changes between work and rest every 40 ms, with the GPU already hot.
Three things follow:

- *A search cannot wait for wrong answers and stay clear of driver resets.* It has to go until
  something fails, and a reset has to be an ordinary event of a search.
- *Short tries find the coarse limit only.* If a tune fails once in ten minutes on average, 45
  seconds pass in 93 of 100 cases, ten minutes in 37 and twenty in 14. So what a search finds by
  short tries is a guess, and what is offered has passed a long proof at exactly its own values.
  After 20 minutes without a failure, the average time between failures is at least 6.7 minutes,
  with 95 % confidence: a pass is still no promise, and the app says so as it does today.
- *The tries are made hot,* and with a load that weighs the quick changes more than the stability
  test does.

**What comes out is one number,** "Core clock +90 MHz": the shape of "The V/F curve: design", an
offset, with a voltage limit where the goal asks for one. The plan of 2026-11-10 had a limit for
each point of the curve. That can be done: a voltage limit holds a GPU that has power to spare at
one voltage, so each voltage can be searched by itself. It is not the first step, for three reasons:
it multiplies the climb by the number of voltages; what comes out is a custom curve, and since the
GPU's own curve moves with its temperature such a curve can be refused on another day, where a shape
is made anew at each apply; and the failures seen came where the load changes, not while it held
still. It can be added later, starting from the one number.

**What it leaves alone.** The power limit ("Quieter" searches that too), the temperature limit and
the fans stay as they are applied when it starts, and are part of the profile that comes out. Only
the curve is searched, or with "Memory" only the memory clock (slice D). What was applied before comes back when the
search is stopped or finds nothing.

**The search.**

1. *Warm-up,* by the comparison's rule (one to five minutes), then four minutes of the hard load at
   the GPU's own curve. A failure here ends the search: "This GPU makes errors at its own settings."
   It also shows that a reset is not the load's own fault (see "Hangs" under milestone 3).
2. *Climb:* up by 30 MHz, 60 seconds each, without letting the GPU cool. The hard load is 25 seconds
   of quick changes, 10 each of full load, short bursts and narrow work, 5 of memory, every answer
   checked. It ends at the first failure, or at the end of the range the driver reports, or when
   neither the full-load speed nor the highest clock has risen for two steps.
3. *Proof:* 60 MHz below what failed (or the highest that held, when nothing did), the stability
   test for 20 minutes, with exactly the values of the later profile. A failure lowers the value by
   30 MHz, by 60 when it came within five minutes, and the proof begins again. At 0 there is nothing
   to gain.
4. *Comparison* with the GPU's own curve, as "Slice D, the comparison" has it; the GPU is warm
   already. If no speed is measurably higher, nothing is offered.

A search with one failure takes about 40 minutes: 5 to 9, about 6, 20 and 3. Each failed proof adds
up to its own length. At most five failures: then the search ends with nothing found. So a search
takes a little over two hours at the very most.

**A driver reset during a search.** Windows stops the machine at more than five resets within 60
seconds. After each one the GPU is warmed again for at least 60 seconds before the next value is
written, so two resets are never closer than that.

- "The first lost device ends the run; nothing starts it again by itself" (milestone 3) stays true
  for every test and gets this one exception: a search goes on, at a lower value, and counts its
  failures.
- After a reset the vendor's libraries answer in part or not at all until they are closed and opened
  again. Today the service does that by itself after a while, at most once in five minutes, and not
  while an operation is under way. A search asks for it at once, and it does not count against the
  five minutes.
- Then the service reads everything the search keeps (power limit, temperature limit, fans), writes
  back what the reset took, and reads it back. If that does not succeed, the search ends and says
  so.
- The load is a new process each time. The client starts it when the service says so.
- *What the user sees of it:* the screen can go black for a moment, and other programs that use the
  GPU can close. The start says so and asks to save open work first.

**Who does what.** As for the tests: the service decides, writes and judges; `gputuner tune auto`
runs the load and starts it again; the window starts that command and shows what the service says. A
search is one operation: no apply, no test, no calibration and no change of the power source's
profile beside it. A put-back ends it.

- *Journal first, at every step:* each value is an apply like any other, pending, written, read
  back, applied. The search's own record (`search.json`) is written before it: what was applied
  before, the phase, the value being tried, every value that held or failed and how.
- *Refused* as a test is (battery, another operation, a journal that cannot be read, a state that is
  not known), and in three more cases: the curve cannot be written on this GPU; another program
  keeps the GPU more than 20 % busy, which would make every measurement wrong; and a limit above the
  factory maximum is applied. A reset sets a raised limit aside ("The safeguard"), and with two
  things raised it cannot be said which one failed. The user puts the limit back to the factory
  maximum, searches, and raises it again; the profile then holds both and is to be tested as such.
- *It ends* as a test does when the adapter is unplugged, the machine sleeps, the client goes or the
  user stops it. What was applied before is applied again.

**When the machine goes down.** The next start of the service applies nothing of the search, and
never continues it by itself. The value being tried counts as failed, and what was applied before
the search is not held to be at fault: its profile keeps its state and its marks. The window says at
which value it happened and offers to go on below it, or to discard the search. A second time
ends the search for good.

**When the user stops it.** A search checks the GPU's answers. It does not see the picture on the
screen, and a value can be bad in ways that only the user notices. What a user does then is press
Stop, so that stays the only button while a search runs, and what follows depends on what was tried:

- *A raised value was tried:* the search is kept, with that value counted as failed, and can be gone
  on with below it as after a machine that went down: from cold, by the same rules. A user may do
  that more than once; the usual number of failed values ends the search.
- *Nothing raised was tried yet,* or nothing lower is left to try: nothing is kept.
- *Nothing is held against the value* until the user goes on below it. A user stops a search for many
  reasons, and only going on lower says that it was the value. From then on it is a failure like any
  other, for later searches too.
- *A put-back,* and an end that was not the user's, keep nothing, as before.

**What the user gets.** The profile "Auto-tuned" (with a number when the name is taken), applied and
on trial, with its stability result and its comparison stored: so Keep, Put back and "start with
Windows" work as for any other. Nothing new is kept without the user's word.

- *When it fails later in use* (its values are lost to a driver reset, or the machine went down
  under it), the profile's row offers "Lower by 30 MHz", which changes the value and asks for a new
  stability test. Nothing is lowered by itself.

**Goals.** Chosen at the start, in a word each:

| Goal | What comes out |
|---|---|
| Faster | The offset that was proved, with the limits as they are |
| Quieter | The same search; then the gain is spent on less power. A voltage limit where the tuned curve reaches the GPU's own highest clock, and the power limit lowered until the full-load speed is that of the GPU's own settings. Where the power limit cannot be changed, the voltage limit alone. The proof is made with those values (see "Slice C") |
| Memory | The memory clock that was proved, with everything else as it is (see "Slice D") |

**The page.** Not a page of its own: "Auto-tune" is a button on Clocks, since a search changes what
that page shows.

- *Start:* the goals, two lines ("About 40 minutes at full power.", 50 for
  "Quieter"; "The screen may go black for a moment. Save your work and close games first."), Start and
  Cancel.
- *Running:* the curve on top as it is being tried; under it, in place of the sliders, the value
  being tried, the time left, the highest value that held, power and temperatures, Stop. Failures on
  the way are not reported as problems: they are how it works. They are listed in Details.
- *Done:* the comparison's figures, Keep and Put back.
- *Nothing found:* one line. *The machine went down:* the value, Continue and Discard.

**What a pass does not cover,** beyond what milestone 3 says: voltages the load did not reach; a
proof under a power limit that is raised later; another driver (the app warns, as for any pass).

**Slices.**

- A: the search in the service, the load's hard mix and its new start after a reset, `gputuner tune
  auto` ("Faster" only), against fakes: a GPU that fails at a set value, one that fails late, one
  that resets while a value is being written, one that does not answer again, a machine that goes
  down in each phase. From then on every failure of a test keeps the part of the load and the
  voltage it was at. Then a live search, on the owner's word.
- B: the button and the states on Clocks; "Lower by 30 MHz" in Profiles.
- C: "Quieter".
- D: the memory clock, as a search of its own after the core clock's, so that a failure has one
  cause. Memory that corrects its errors gets slower before it gets wrong, so its climb ends where
  its speed stops rising.

**The owner's choices** (2026-12-22): all four as recommended.

1. *One number* for the whole curve first; a limit for each voltage may follow.
2. *Goals:* both, "Faster" first.
3. *Going until it fails:* yes, with the question at the start.
4. *Memory clock:* in a slice of its own at the end.

*Slice A as built (2026-12-22), against fakes;* what hardware showed is at the end. 3,393 Rust tests
in the ordinary and in the optimised build, 376 of the window's client and 1,030 of the window.

- *Where it is:* the types in `gt-core::search`; in `gt-engine/src/search` the rules (`rules.rs`,
  pure: what comes next after a value held or failed), the record (`file.rs`, `search.json` in the
  data folder) and the steps (`steps.rs`); what a search writes to a GPU in
  `gt-engine/src/tuning/searching.rs`.
- *Methods:* `get_search` (`read`), `start_search`, `next_search_step`, `cancel_search` and
  `discard_search` (`tune`), and the event `search`. `start_search` writes the record and nothing
  else. `next_search_step` puts the next value in force, begins its test and says what to run, or
  says `wait` (the driver does not answer yet) or `done`, with the result. The test's load is run
  and reported as for any other test: `report_test`, `switch_test`, `end_test`.
- *Every step is a test,* of the new kind `check` for the warm-up and the climb. Its result is kept
  by the search alone. A step that fails puts nothing back and leaves no incident: the search does
  the one and lists the other. Every failed test, of a search or not, now keeps the part of the load
  and the voltage it was at.
- *Every value is an ordinary apply* over what was applied beside the curve. While a search holds a
  GPU, values found gone are told to the search. When the curve is among them it was a reset, and
  the value has failed; anything else is another program's doing, which ends the search and says
  nothing of the value.
- *After a reset* the service closes its engine and finds the hardware again at once, each time,
  whatever the pace of five minutes; that disconnects every client. While a step runs it is not done
  for any other reason. The search goes on when the curve, everything applied beside it and the
  GPU's use can be read again. After 90 seconds without, it ends. A GPU that is not there any more
  ends it after the same time.
- *The end:* the value that was proved is stored as a profile with its two results, or in the
  profile that holds just these values already. For every other end what was applied before is
  applied again, as the profile it was. A put-back or a removal ends a search and applies nothing
  again.
- *What was gained* is said for the full load. Where nothing could be measured there, as when the
  temperature holds both sides back, it is the highest clock, and the power where that fell by 3 %
  or more.
- *What had failed before* is named with what is found. Every value that fails a test, in a search
  or not, is noted with its GPU and driver (`failed` in `validation.json`, 64 at most; those of the
  GPU's earlier drivers go). One counts against what is found when it raised the curve by as much
  or less, unless a change of the memory clock that is not in what was found could be to blame
  (until slice C: only with the same values beside it); so does a profile whose test failed. The
  lowest is named, with when and after how long, as a caution: one pass after such a failure says
  little. The value is offered all the same, on trial like any other.
- *The comparison cannot veto* a value where something else is applied beside the curve, such as a
  lower power limit: the GPU's own settings then differ in that too, and say nothing of the curve
  alone.
- *Without the client:* no word for 15 seconds between two steps ends it, as does a test without a
  report for 10; both count as "A GPU that hangs is not a client that is gone" says (milestone 3).
- *At a start of the service* the recovery of what is applied comes first, as always. A search whose
  record is still there was under way in another run of Windows, or that cannot be told: the value
  has failed and the search can be gone on with, once. In the same run of Windows the service had
  ended, and no value is blamed.
- *Command line:* `gputuner tune auto` says what it does and how it stands. With `--yes` it runs a
  search, and `continue --yes` goes on with one. `stop` and `discard` do what they say. It connects
  again for up to 90 seconds when the service has let go of it. Only a search that found something
  ends with 0. Beside the last result it says whether the profile that holds it is applied now, on
  trial or kept, and nothing about that when the service cannot say (since 2026-12-23; before, it
  always said "applied, on trial").

*Seen on hardware.* The warm-up and the climb run as designed. The first driver reset ended the
search instead of failing its value, for the reason given under milestone 3; corrected, and a test
against fakes replays it. With that a search goes on by itself after a reset: the value has failed,
the GPU is read and warmed again, its power limit is back, and the proof and the comparison follow.

*Two things a finished search showed,* both built since: its end named the full-load speed only,
which reads as if nothing was gained where the temperature limits both sides; and a value passed the
proof although a lower one had failed an earlier test with the same driver.

*The power limit after a reset (seen on hardware).* The `total_board_power` policy's own limit comes
back at the driver's default, whatever it was before, so a GPU that had more would be held lower for
the rest of the search. A search therefore notes the limit the GPU has of its own when it begins,
never above the factory maximum, and gives it back after each reset before the next value is
written, through the one write that reads back. It is no value of this app's: it is in no journal
and not in the profile that comes out. Where it cannot be given back, the search ends and says so. A
limit that is applied is applied again as before. What the platform controller lends beyond the
default changes by itself and is left alone: it can be nothing under full load with no reset at all,
so the enforced limit says nothing about a reset.

*Slice B as built (2026-12-23), against fakes:* the page and "Lower by 30 MHz". 3,400 Rust tests in
both builds, 376 of the window's client and 1,075 of the window.

- *Where it is:* `AutoTuneViewModel` and `AutoTunePart` in the window. The window starts
  `gputuner tune auto --gpu ID --yes`, or `tune auto continue`, as it starts a test, and shows what
  `get_search` and the event say. So it shows a search the command line started as well, and one goes
  on when the window is closed.
- *The button* is in the line of the page's title. It is there when the service has an auto-tuner
  and the curve of this GPU can be changed (since slice D: or its memory clock).
- *While the page asks, a search runs or its result waits,* the curve alone stays, as it is in force,
  under the auto-tuner's card: no sliders, no Apply, and the curve cannot be pulled. So nothing
  half set is lost under a search.
- *Before the start* what stands in the way (the battery, a test, another GPU's search) is said in
  place of the search's length. (The choice of a goal came with slice C.)
- *Running:* what it does, the time left, the bar, the highest value that held while it climbs, power
  and temperatures, Stop. Values that failed on the way are not on the page; `gputuner tune auto`
  lists them.
- *Found:* the value, the comparison's figures without the memory's (slice D has its own), Keep and Put back. When a lower
  value had failed before, a caution says which and when, and Keep is not the primary button.
- *Nothing found, or ended:* a bar for a day, or until something is applied. A user's own Stop leaves
  none (since then: "When the user stops it").
- *The machine went down:* a bar with the value, "Try lower" and "Discard". It waits while
  something is on trial: the page asks one thing at a time.
- *"Lower by 30 MHz"* is in the row of a profile that failed, or that the machine went down under,
  when it raises the whole curve by more than that. It changes the core clock and nothing else. The
  profile is then untested and starts with nothing by itself.

*Seen on hardware since.*

- A value two steps below the first failure passed its minute of the climb and reset the driver after
  more than 12 minutes of the proof. The search lowered it by 30 MHz and began the proof again by
  itself, as designed.
- The first failure can be a wrong answer without a reset, and the value it comes at differs between
  two searches of the same card.
- A program that was using the GPU ended at the reset, and one was reported frozen soon after that
  could not be ended until the user signed out. The start therefore asks to close games.
- Signing out ends the search's program as it ends every other. The search then ends, no value is
  blamed, and what was applied before is back. The result says "its program was closed".

*Slice C as built (2026-12-23), against fakes: "Quieter".* 3,434 Rust tests in both builds, 378 of the
window's client and 1,081 of the window. The same speed as with the GPU's own settings, for as
little power as it takes.

- *The way up is the same,* but it does not end when the clocks no longer rise: a higher curve then
  still means the same clock at a lower voltage.
- *Fitting,* a stage of its own between the climb and the proof. Each try is a comparison with the
  GPU's own settings (about three and a half minutes; the GPU is warm), so that speed and power are
  measured side by side.
  1. The voltage limit is set first: at the lowest point of the curve that, raised, reaches the
     highest clock the GPU had at its own settings in the warm-up. Where that clock is not known, or
     only the last point reaches it, there is none. A clock at a lower voltage can come out a step
     short of what its point says (seen on hardware), which on a GPU held by its clock is all the
     speed the search allows to be lost. So a comparison that shows the clock short moves the limit
     up by as much, 2 % at the most.
  2. The first try has no power limit. If it is within half a percent of the GPU's own speed at full
     load, that is it: this GPU is held by its voltage or its clock, and the voltage limit did it.
  3. Else the power limit follows from the speed that is left over: at first 0.7 % of speed is taken
     for a percent of power, then what the last two tries showed. At most a quarter less at a time.
     A try that was too slow is followed by one with more power, never by one at or below it.
     It ends with the fifth try, or when the next would save less than 1 % more.
  4. Of the tries that were no more than half a percent slower, the one that drew least is proved.
     Where the power limit cannot be changed, there is one try, the first.
- *It has to save something:* 3 % of the power at the least. Otherwise the search ends there with
  nothing found, before the 20 minutes of the proof. A GPU whose power cannot be read is refused at
  the start; one that is left alone or switched off has no readings either, and that is no reason.
- *Held back by heat,* the GPU's own speed depends on how warm the piece before left it. Beside a
  tune that draws less it is cooler and faster than it ever is in a long run (seen on hardware:
  1550 MHz instead of 1400), and no power limit would come out as fast. While heat holds back both
  sides they draw the same, and one is measured as warm as the other. So the GPU's own full load,
  its speed, power and temperature, is taken from the last comparison in which heat held back both:
  that is the first one, without a power limit. The comparison that is kept with the profile has
  these figures too. A comparison started from the Tests page has only the pieces beside it: there a
  tune with a power limit comes out slower than it is.
- What is found holds for the cooling it was found with. With better cooling the GPU's own settings
  can draw more and be faster, and it has to be searched again.
- *The log* has a line for each comparison with its numbers, and with those it was taken for where
  they differ. A search that found nothing names the try that came nearest.
- *The proof* runs with exactly those values. There is no comparison after it: the one of the
  fitting had the same values.
- *A failure* is one of the value, wherever it comes. While fitting it lowers the value by 60 MHz.
  The lower value is fitted anew, beginning a little above the last power limit.
- *What it leaves alone:* everything but the curve and the power limit. A power limit that is applied
  is set aside for the search and comes back when nothing is found. A temperature limit, the memory
  clock and the fans stay and are part of the profile. The comparison is with the GPU's own settings
  of all of it but the fans, as always, so nothing beside the curve excuses a slower tune here.
- *What had failed before* counts whatever the limits beside it were: a limit chooses which part of
  the curve is used and makes no part of it safer. Only the memory clock can be to blame in the
  curve's place, so a failure with one that the new values do not have does not count.
- *What comes out:* the profile "Auto-tuned quiet", with the core clock, the voltage limit and the
  power limit, and the comparison of the fitting as its own.
- *Where it is:* the limits in `gt-engine/src/search/quiet.rs`, pure. `start_search` names the goal;
  the run, the result and each failure carry the voltage limit and the power limit where the search
  set one. A search that was cut short is gone on with for the goal it had. A record from before
  there was a second goal still reads.
- *Command line:* `gputuner tune auto quieter --yes`; `faster` is the other word, and what `--yes`
  alone means.
- *The page:* two buttons, "Faster" and "Quieter", before the start. While it fits and proves, the
  power limit is said with the value ("Comparing +150 MHz at 131 W"). The result has the watts as its
  large number and under it the full load; anything else only where it differs.
- *A simulated GPU that warms up* (`gt-engine/src/search/quiet_heat.rs`, tests only) has a heat sink
  that follows in seconds and air that follows in minutes. Against the pieces beside it, a curve
  raised by 150 or 210 MHz finds nothing there, as on hardware. As it is now, each limit that is found
  is as fast in an hour's run as the GPU's own settings, within a percent, for less power.
- *The simulated GPU* of the other tests has a power that follows its clock and the square of its voltage.
  There a curve raised by 5 % of the clock gives the same speed for about 7 % less power, and one by
  half of that saves too little to be offered.

*What hardware changed.* A GPU that is switched off has no readings, and a search is not refused for
that any more. On one held back by heat its own settings were measured cooler than they are in a long
run, so its own full load is taken from the comparison without a power limit. There are five tries
instead of three, the first step is smaller, and what it says no longer claims that there is nothing
to save. A search takes about 50 minutes.

*Not known until it is tried:* whether the drivers of other cards reset or give wrong answers first,
and on hardware a try with a power limit by the rule as it is now, and a search for less power
through its proof.

*Slice D as built (2026-12-23), against fakes: "Memory".* 3,453 Rust tests in both builds, 380 of the
window's client and 1,089 of the window. The highest memory clock at which the memory of this GPU
still gets faster. A search of its own: it tries the memory clock and nothing else.

- *Everything that is applied stays,* the core clock with it, and is part of the profile that comes
  out. So the usual order is a search for the core clock, Keep, and then this one. What is applied has
  to hold by itself first: when the warm-up fails while a clock is changed already, the search ends
  and says that this failed, not that the GPU makes errors at its own settings.
- *A load of its own,* a minute that repeats: 10 seconds of full load, 22 of memory without a gap, 10 of
  memory in bursts, 8 of quick changes, 4 of integers and 6 of narrow work. It has every kind of work,
  so the proof with it is a stability test, with three times the usual share of memory.
- *The speed of the memory* is measured in each step: bytes written and read a second, by the GPU's own
  clock, over the last whole 22 seconds of memory but for the first two of them. The last, because
  memory that got hot can be slower at the same clock.
- *The climb* goes up by 100 MHz, a minute each, about 1 % of the memory's speed. (Until the scale was
  changed the same step was written as 200 MHz of the library's.) It ends:
  1. at the first failure, as for the core clock;
  2. where the speed stops rising: twice in a row less than 0.25 % above the best so far, or once 1 %
     below it. Memory that corrects its errors sends again what arrived wrong, so it gets slower
     before it gives a wrong answer. The first value that was no faster counts as the one that failed;
  3. at the end of the driver's range.
- *The proof* begins two steps below what failed, 20 minutes, and goes down as for the core clock.
- *The comparison* is the usual one. The memory has to be measurably faster, or nothing is offered. What
  the full load lost or gained by it is said too: faster memory draws more, and at a power limit the
  core gives way for it.
- *A driver reset* takes the memory clock with it as it does the curve, so a memory clock that is found
  gone is one.
- *Refused* where the memory clock cannot be set, and where another program has changed it: every step
  would then be counted from a clock that is not the GPU's own.
- *What had failed before* counts here when it raised the memory clock by as much or less and the core
  clock by no more than what is found.
- *On the wire* the goal is `memory`, and `offset_khz`, `held_khz` and the values of failures are those of
  the clock the search looks for. `end_test` carries the measured speed.
- *Command line:* `gputuner tune auto memory --yes`. After each value that held it says how much
  faster the memory is with it, and the log has the speed itself.
- *The page:* a third button, "Memory". Each goal has its button only where the clock it is about can
  be changed. While it runs, how much faster the memory is stands beside the value that held, and the
  memory's temperature takes the place of the hotspot's where the GPU reports one. The result has the
  value as its large number and under it the memory; anything else only where it differs.
- *The profile* is "Auto-tuned memory".
- *Where it is:* the rules in `gt-engine/src/search/rules.rs` (`Course::memory`), the load's minute in
  `gt-load/src/plan.rs`, and the measured speed in the last line that `gputuner-load` writes.
- *Two simulated memories* (tests only): one whose speed follows its clock until the driver resets, and
  one that from some clock on sends ever more of its data twice. With the second the search ends without
  a failure, one step below the fastest value.

*Seen on hardware since.* The memory's speed follows its clock evenly, by about 1.1 % for each 100 MHz.
A user can see a disturbed picture while every answer is right and no driver was
reset; whether the clock was the cause is not known. *Not known until it is tried:* whether a memory
that corrects its errors shows it as clearly as the simulated one, and whether a reset comes first.

*Going on below a value after a stop, as built (2026-12-23), against fakes* ("When the user stops it"
above). 3,462 Rust tests in both builds, 381 of the window's client and 1,092 of the window.

- *In the record* the search that was stopped is `left`, like one the machine went down under, with the
  failure `stopped` against its value. The answer of `get_search` says which of the two it is. A stop
  between two steps counts against the last raised value that was tried, and one while the driver is
  waited for against the value that had just failed. Stopped again in the warm-up, it stays as it was.
- *The page:* after a stop a bar says "Stopped at memory +600 MHz", with "Try lower" and "Discard". The bar
  after a machine that went down has the same two buttons. Starting another search replaces either.
- *Command line:* `gputuner tune auto continue --yes`, for both.

## Milestones 4 and 6: power limits, the laptop power budget and the power-ceiling override

Design proposed 2026-11-14 and gone through with the owner the same day. Of its six slices
the first two are built, and neither writes to the GPU or the registry; see "Slices". The
owner's decisions are listed at its end.

The third is the reason for the app. It is designed here from requirements; how the old
app did it was read for behaviour and interface facts only (spec pages 9 to 18).

**Two layers.** A *ceiling* is the highest limit the GPU's firmware allows. A *limit* is the
value in force, at or below the ceiling. The old app raised both at once: its override also
replaced the firmware's default, so the raised power was in force from the moment the driver
loaded, with nothing watching it. This design keeps the two apart:

- The override raises ceilings only. It lives in the registry, takes effect when the
  graphics driver loads, and by itself changes nothing the GPU does.
- Limits are ordinary controls. They live in the driver, are gone when it restarts, and go
  through the milestone 2 apply path: validated, journaled, read back, watched, put back.

A machine that goes down under a raised limit therefore comes back at its factory limit, as
it does for every other control, and the safeguard keeps the limit from coming back by
itself.

**What the user must find true** (owner, 2026-11-14). How the two layers are applied is
free; these two things are not:

1. The raised limit is in force after every start of Windows without anyone opening the app
   or applying anything by hand.
2. If the raise, or anything else the app does, may be causing trouble, the app notices and
   switches it off. In particular no start of Windows may fail in a way that keeps the user
   from getting back to the app to undo it.

"Start-up" answers the first and "The safeguard" the second.

**Sources.**

- *Function ids:* the verified table (spec pages 5 to 8).
- *Driver buffer layouts* (sizes, version words and field offsets of the power-policy,
  power-monitor and platform-controller buffers; spec pages 10 to 13): claims, until a
  read-only probe on hardware has confirmed each one. A version word the driver refuses
  makes the capability `unavailable`.
- *The override mechanism* (the name and the 14-byte form of the registry values; spec pages 16
  and 17): confirmed by what the driver reports under such values.
- *The firmware image:* NVIDIA's published "BIOS Information Table" document
  (`nvidia.github.io/open-gpu-doc`): the header and its tokens, the version fields of the
  BIOS-data token, the Power Policy Table pointer at offset 0x2C of the version 2
  performance token, and the rule for pointers that lie beyond the PC-compatible image.
  NVIDIA does not publish the layout of the Power Policy Table itself; see "The map".
- *The vendor's library itself,* examined on 2026-11-14 as the provenance rules allow: how
  the platform controller is opened.
- *Not used:* the old app's procedure for finding that table (scanning, with match
  thresholds), its safety bounds, and its byte signatures for code inside the vendor's
  library. Those signatures came from the other project (owner, 2026-11-14); see
  "Unexported entry points".

**Power policies.** The driver keeps a table of power policies. Each caps one measured
quantity, a power in mW or a current in mA, and has a minimum, a default, a maximum and the
limit in force. Three calls read it: policy info (2 727 984 bytes), monitor info
(3 240 bytes: what each policy's channel measures) and policy control (2 393 824 bytes: the
limits in force, for the policies named in a 256-bit mask). They are read at discovery,
on request, after an apply and by the watch. The one-second sample does not read them: it
has cheaper sources for the limit in force (below).

A policy gets a *role* (`total_board_power`, `board_input_current`, `core_rail`,
`memory_rail`) from its unit and from what its channel measures, and only when exactly one
real policy fits. Two candidates mean no role, and a policy without a role is never a
control. A *placeholder* is a policy whose default equals its maximum at 2 000 000 or more
(5 001 000 in the firmware read): it means "no limit" and is never a control either.
The table has 255 places, so index 255 is never a policy. A limit in force of 0xFFFFFFFF
means that the driver holds no limit of its own for that policy: it is reported as none,
never as a number.

*The power limit in force* is the lowest of these that answer, and the answer names its
source: NVML's power management limit; the platform controller's GPU target, on a machine
that has that controller; the `total_board_power` policy's own limit, when it holds one;
and the limit NVML reports as enforced, which counts every limiter. Of two that are
equally low, the one named first is the source. A telemetry sample takes the lowest of the
three it can afford every second: NVML's two values and the controller's target. The range
is NVML's, and the `total_board_power` policy's where NVML reports none. So the
`power_limit` capability no longer depends on NVML's management limit, which laptops do
not have. The enforced limit is also reported by itself: it is what shows whether a raised
limit has taken effect.

The driver accepts all three buffers as the spec describes them. A table holds placeholders, real
limits without a role, and at most one policy for each role; the board power policy may hold no limit
of its own, and NVML may report no management limit either. The driver's "client power policies" (a
limit in percent, which desktop cards offer) may answer with no entry, so they are no lever here.

**Controls.** They join the milestone 2 control model. Their values live in the driver or
in the platform controller and are gone when Windows or the driver restarts.

| Control | Unit | Written through |
|---|---|---|
| `power_limit` | mW | NVML, or the `total_board_power` policy |
| `core_rail_current_limit` | mA | Its policy |
| `input_current_limit` | mA | Its policy |
| `memory_rail_current_limit` | mA | Its policy, where the driver reports one |
| `platform_envelope` | mW | The platform controller |

- *Range.* From the reported minimum up to the **factory maximum** with `tune`, and up to
  the ceiling in force with `override`. The factory maximum comes from the map when there
  is one. Without a map it is the reported maximum when the baseline is trusted, and
  otherwise the control cannot be raised above the value in force. `platform_envelope` has
  no reported range: with `tune` it lies between the controller's GPU target and the value
  that was there before this app's first change, which is also what a put-back restores.
  `memory_rail_current_limit` stays within its factory range; no override raises it.
- *One lever (rule 5).* `power_limit` is written through exactly one lever, chosen at
  discovery: NVML where NVML reports a power management limit; otherwise the
  `total_board_power` policy's own limit. The NVML lever is not built until there is a
  card to test it on (as milestone 2 says); on a machine whose lever it is, the control is
  `read_only` and says so. The platform controller is not a lever for this control: its
  GPU target takes a write only together with the upper value beside it (see "The platform
  power budget"), and this app leaves the controller's bounds alone. A policy limit that
  something else replaces within the watch period drops the apply, as for every control.
- *A policy without a limit of its own.* The `total_board_power` policy may hold none after a driver load, and
  the platform controller's target is then the limit in force. The driver takes a limit for such a policy and does
  not take "none" back (it answers -1). So the control's value is then the policy's maximum, which is what no limit
  below the ceiling comes to, and a put-back writes that maximum. This is offered only where a platform
  controller's target is read. A policy with no limit of its own on a machine without that target leaves the control
  `read_only`.
- *The current limits.* Each goes through its own policy: the one with the role
  `core_rail`, `board_input_current` or `memory_rail`, when it is in milliamperes, is no
  placeholder and reports a minimum and a maximum. The control's value is the policy's own
  limit. A role that no policy holds makes the control `unavailable`, with that as the
  reason. So does a policy that holds no limit of its own: that has not been seen, and
  nothing stands in for the lever's value. On the command line they are
  `core-current`, `input-current` and `memory-current`, in amperes.
- *Envelope and target.* The platform controller keeps its envelope at or above its GPU
  target: an envelope written below the target reads back as the target (2026-11-18). So
  the target is the lowest value `platform_envelope` takes, and a request below it is
  refused before anything is written. Otherwise the envelope and the power limit do not
  depend on each other, and they are written in the fixed order.
- *Steps.* Power is applied in whole watts and current in tenths of an ampere. A value
  the hardware itself reports for the control (its minimum, default or maximum) is
  accepted as it is, whatever the grid. The grid is this app's choice: the driver keeps a
  limit to the milliwatt and the milliampere.
- *Who may set.* The driver's set calls answer "invalid user privilege" (-137) to a process that is
  not elevated, while the reads need no rights. So only the service sets, which is the rule for
  every control anyway.
- *Policy writes* are read-modify-write of one policy (rule 4): the control buffer is read
  with only that policy's mask bit set, the policy type in it must be the one policy info
  reported, only the limit field is changed, the buffer goes back with the same single
  bit, and it is read again the same way. A buffer with more than one mask bit set is
  never sent. Neither is a limit of 0, of 0xFFFFFFFF, or outside the minimum and maximum
  the policy reports at that moment.
- *Read-back.* The driver does not round these values: every limit written on 2026-11-18
  read back exactly, to the milliampere. A value must read back exactly; one that does not
  is put back and reported with both numbers.
- *At start.* A limit at or below the machine's default is of the kind that cannot make
  the GPU unstable. A higher one, beyond the factory maximum included, applies at start when
  its profile is `kept`, the boot guard is clear and the safeguard has not set it aside; see
  "Start-up".

**The platform power budget.** On laptops that share one power budget between CPU and GPU,
NVIDIA's platform controller decides the GPU's power limit from moment to moment. Four of
its values are known, all in mW, in a controller packet of 3 464 bytes: the *envelope*, the
budget for CPU and GPU together; the *GPU target*; and a lower and an upper value beside the
target. The two calls that read and write the packet take no GPU handle, so they are used
only on a machine with exactly one NVIDIA GPU.

- *Reaching it.* The two calls answer only once the library's platform-controller client is
  open. It is opened with a function id (see "Opening the platform controller"); the old
  app's way of getting there is not used. Where it cannot be opened, `platform_power_budget`
  is `unavailable` and says why.
- *Read.* Envelope and target are in every telemetry sample as `platform_power_budget`.
- *No factory value.* What is read at the baseline is recorded as observed, never as
  factory: another program may have set it since Windows started. The platform's own
  values are whatever is read in a run of Windows in which nothing has written them, and
  this app can vouch only for itself. A restart of Windows is the true reset. Whether they
  follow a raised ceiling is seen when one is first raised, by reading them before and
  after.
- *What the controller takes.*
  The envelope takes a write; one below the target reads back as the target. The lower and
  the upper value take a write, even an upper value below the lower one. The target written
  alone is answered with success and ignored. Written together with the upper value it holds, and the enforced
  limit follows within a second. An upper value lowered alone leaves the target where it
  was. This fits a target that the controller itself holds at the upper value while the
  machine is idle. That, and what brings the target down under load, is not confirmed.
- *Write.* Read-modify-write of the whole packet. This app changes the envelope and nothing
  else in it: the controller's target and the two values beside it are left alone. An
  envelope below the target read in the same packet is refused. Journal, read-back, watch,
  put-back at a stop and recovery at start are those of milestone 2.
- *Adapter budget.* On such a laptop the envelope may be the natural lever for layer 1 of
  the adapter budget: one value that caps CPU and GPU together. Whether lowering it lowers
  the CPU's package power is not known: with the GPU idle there was no sign of it.

**Opening the platform controller.** Established on 2026-11-14 by examining the vendor's library, as
the provenance rules allow, and then confirmed by a read:

- The library has a function id that initialises it *with a mode*, `0xAD298D3F`, and the
  inverse of it, `0xD7C61344`. Each takes the mode as its one 32-bit argument. Mode 0 is the
  ordinary initialise and mode 1 is the platform controller's client; mode 2 is not used by
  this app, and anything above it is refused. The loader counts the uses of each mode, so
  every initialise is paired with its inverse.
- Initialising mode 1 opens the platform controller's device and registers a client with it.
  From then on the two packet calls answer; before, they return "not initialised" (-4). The
  ordinary initialise does not do this, and that is all the gate ever was.
- With no platform controller to open, initialising mode 1 fails (-6). That is how a machine
  without one is told apart: `platform_power_budget` is then `unavailable` with that reason.
- It needed no administrator rights: the read below was made from an ordinary process.
- The packet starts with a mask of the controllers asked for (bit 0), then the version word
  (`0x10C88`; the library also accepts `0x21640`). The envelope is at 0x2C and the GPU target
  at 0x38, as the spec says. For the two values between them see "No factory value".

So the platform controller is reached by function ids alone, like everything else this app
calls. Nothing is searched for and nothing unexported is called. A driver without these ids
answers "no such function", and the capability is `unavailable`. That is as proof against
driver updates as anything in this app (the owner's wish of 2026-11-14).

**Unexported entry points:** none are used. The old app called code inside the vendor's
library that the library does not export, found by matching byte patterns of its machine
code: to open the platform controller, and to read the firmware image out of the driver.
Those patterns came from the other project and are not used. This design needs neither: the
controller opens by function id, and the firmware image comes through a function id as
well (since 2026-12-03, below), or from a file.

**Reading the firmware image through the vendor's library.** Established on 2026-12-03 by examining
the vendor's library, as the provenance rules allow, and then confirmed by a read from an ordinary
process, not elevated. Asked for by the owner, who did not want a new user to have to find a file
("I don't expect most people would know where to find this file").

- *Published material has no such call.* NVIDIA's NVAPI SDK (`nvapi_interface.h`) has the
  three version calls and nothing that returns the image. NVIDIA's published driver
  headers (`ctrl2080bios.h` in `NVIDIA/open-gpu-kernel-modules`; the vendor's own, though
  not one of the sources the provenance rules name) list the BIOS controls 0x20800802,
  03, 06, 08, 09, 0B, 0E and 10: versions, NBSI values, the SKU, the POST time, UEFI
  support. None returns the image, and 0x20800801 is not in the header.
- *The library has one.* Function id `0xFC13EE11` takes a physical GPU handle and a
  pointer to 16 bytes: a version word `0x20010`, a 32-bit size, and a pointer to a
  buffer. With no buffer it writes the size it wants, `0xFA000` (1,024,000 bytes), and
  answers -174 (`NVAPI_INSUFFICIENT_BUFFER`). With a buffer the size must be exactly
  `0xFA000`; it then asks the driver for the image (the library's internal command
  0x700003E, which issues the driver control 0x20800801 with a size and a pointer),
  writes the image's real size into the size field and copies that many bytes. It sets
  nothing. Its other answers: -4 not initialised, -5 no parameters, -9 another version
  word, -101 no handle, -130 no memory. A second version word, `0x10008`, wants a size of
  exactly 0x10000 and is not used.
- *What comes back* is the driver's own copy of the image, **with the key's `romOverride` values
  applied**, which settles the point the second review left open for the driver's own read (other
  tools' saved images are still not known).
- The handler first tests a flag of the library's and, when it is set, hands the request
  to a second handler that was not examined.

**The service reads the firmware image itself** (owner, 2026-12-03: "Yes, build it").
The file stays as the other way in, for a driver without the id or a GPU that does not
answer. Tightened from the draft in one point, towards caution: an image is
never read while the key holds override values, where the draft kept such a read as a
patched copy.

1. *On request only.* The method `read_firmware_image` (`override` level, refused once a
   stop has begun, like every change) reads the image from the driver and keeps it. The
   service never reads it on its own, on a timer or to refresh, so a sleeping GPU is not
   woken for it ("The idle GPU"); a client asks when its user sets out to raise a limit.
   A plan needs no rights and therefore reads nothing.
2. *Only what can be the factory image.* The driver's copy carries whatever override
   values it loaded with. So nothing is read, and the answer says why in a sentence,
   while: the key holds any `romOverride` value, the app's own or another program's; the
   key cannot be read; or the override's status is `written`, `on_trial`, `kept`,
   `removal_pending`, `removed_externally` or `unknown`, in each of which the driver may
   hold values or nobody can say. (`none` and the other closed statuses allow it: there
   the app deleted its own values, and says `removal_pending` for as long as the driver
   has not loaded since.) The key is read again after the image has come, and an image
   that arrived beside values is dropped.
3. *Not in place of a usable image.* When an image is held that is this GPU's, the answer
   is the state as it is and nothing is read, also when that image does not reconcile
   today. An image is read when none is held, when the stored one is not used, or when
   the one held is refused as another GPU's or another firmware version's.
4. *The same checks as for a file:* the size, this GPU's PCI ids and firmware version,
   the bounded walk. An image the backend refuses is not kept. Nothing about what may be
   raised changes, and the proof is tied to the image's hash as before.
5. *Where it came from is recorded:* the image's record and the state's `image` carry
   `source`, `file` or `driver`. A record without it (written before this) is a file's.
6. *What the state says before a read:* `image_read` holds `possible` and, when it is
   not, `reason`. It is worked out without calling the driver for it: whether the
   library has the id (a lookup in the library, no call), and rule 2 from what the state
   has read anyway. A backend without such a read answers "not possible" with its
   sentence.
7. *Command line:* `gputuner override image` with no file asks for the read; with a file
   it hands the file over as before.
8. *The window* asks for the read itself when its user, with `override` rights, sets out
   to raise a limit and no usable image is held. "Give a firmware image..." is under
   Details, and at the main level only when the read is not possible or has failed.

*Known limit, the same as for a file a user saved with another tool:* when another
program's override values were deleted from the key and the driver has not loaded since,
the key looks empty and the driver's copy is still the patched one. Such an image
reconciles until the driver loads again. No ceiling can come of it: the proof reloads the
driver, which then reports the real values, and the proof fails. What can come of it is a
proof recorded as failed on a machine where it would have passed, and a baseline taken
again from the patched values. A restart of Windows before the first raise avoids both.
Open: whether the service should read the image again after a reload it made with the key
empty, and void rather than fail a proof when the two differ.

**As built (2026-12-03), against fakes.**

- *The wire:* `read_firmware_image`, params `{ "gpu" }`, result `{ "read", "state" }`;
  `read` is false when a usable image was already held. The state carries `image_read`
  (`possible`, `reason`) and its `image` carries `source` (`file` or `driver`). A record
  or an answer without them reads as "not said" and as a file's. Refusals because of the
  machine's state, a failed read and a dropped image answer `not_available`; a backend
  that cannot read, and an image the checks refuse, `invalid_params`.
- *The sentences* are the reason alone, since every client shows them after words that
  say the image was not read: "the GPU's driver key holds override values (romOverride00,
  romOverride01), and the driver's copy of the image carries what it loaded from them.
  Remove the values and restart Windows, then ask again; or the image can be given as a
  file". Each of rule 2's cases has its own, and each ends in the file.
- *The state's `image_read`* adds no call into the driver: the lookup of the id and what
  the state reads anyway. Pinned by a test that counts a fake backend's calls.
- *The engine* holds the override journal's lock from the first look to the keeping, as
  an apply does. A GPU whose PCI ids are not known gets no read (an image is kept for a
  model).
- *Command line:* "Read from the driver: N bytes." / "A firmware image is already held;
  nothing was read." / "Not read: ..." (exit code 1; 3 from a terminal that is not
  elevated). The read has no direct mode: only the service makes it.
- *The window* ("Beyond factory limits", not redesigned; folded into Limits later the
  same day, where the raise's sequence begins the read in place of "Run the proof..."
  and the sentence about the proof became "The factory values are read when you first
  raise a limit."): the image's line is one of
  "read from the driver, N bytes", "from a file, N bytes", "read from the driver when
  you raise a limit" and "needed as a file" with the service's reason. "Run the proof..."
  has the image read first when none is held and the read is possible; opening, a
  refresh and events never do (a test counts). While the read still awaits the user the
  two sentences about a missing map are not shown; in their place: "The factory values
  are read when the proof runs." Hash, time and storage place are under Details with
  the picker.
- *The capability* `power_ceiling_override` no longer says "not built yet": it follows
  the driver key's readability.
- *Tested:* 2,701 in the Rust workspace (the live test apart, which is ignored), and 280
  and 805 in the window's two suites. The release build passed.

**The power-ceiling override.** NVIDIA GPUs only; elsewhere the capability
`power_ceiling_override` is `unavailable`.

*The mechanism.* When it loads, the graphics driver reads binary values named
`romOverride00`, `romOverride01` and so on (two hexadecimal digits, numbered without gaps)
from the GPU's driver key in the registry, and applies each one to its own copy of the
firmware image. A value is 14 bytes: five bytes of firmware version to match, or zeros for
any version; a 32-bit offset from the start of the image; a length byte of 4; and the four
bytes to put there. The firmware in the machine is never touched: delete the values, and the
next driver load is factory again.

*What this app writes.* One value for each ceiling it raises: the **maximum** field of the
`total_board_power` policy, and optionally the maximum fields of `core_rail` and
`board_input_current`. Never the default field of the power policy, and not the rated value
at the end of its entry (the old app wrote both), so that with nothing applied the GPU runs
at its factory limit and the service is what raises it. If testing shows that a machine
needs another field (the rated value, where a platform controller goes by it; a rail's
default, where the driver will not raise that rail at run time), it is added here by name,
with the evidence. Every value names the exact firmware version it was computed for, never
zeros: an offset is right for one image only, and the driver must ignore the value on any
other.

This app names at most ten values, `romOverride00` to `romOverride09`. Whether the two
digits count in tens or in sixteens has not been seen (the old app left seven values, 00
to 06), and up to 09 the two agree.

The five version bytes are the firmware version as it is written, pair by pair, in that order. The driver
takes a value that names the version so.

These are new kinds of write, and the only ones this section adds:

- `romOverride` values in the driver key of the display adapter, created and deleted by the
  service, and deleted by the offline removal and by uninstall. Nothing else in that key is
  created, changed or deleted.
- The service's name under the two `SafeBoot` keys, written by install and removed by
  uninstall, so that the service also starts in Safe Mode (see "The safeguard"). Since
  2026-12-23 the installed service writes it again at a start that finds it missing.

The app writes no firmware, installs no driver and needs no kernel component for this. In
the first build it does not restart the display adapter either: a ceiling takes effect at
the next restart of Windows.

*The map* says where in the image each policy's fields are. It is built from an image and
from what the driver reports, and it is the proof of the factory values:

1. *The image* is read from the driver by the service on request (since 2026-12-03: "The
   service reads the firmware image itself"), or is a file the user provides. A file the
   client sends, and the service keeps it in
   the data folder (at most 2 MiB). It must hold a PC-compatible image for NVIDIA and this
   GPU's device id, and its BIOS-data token must give the firmware version the driver
   reports. The images in the file are found as NVIDIA documents: the `55 AA` signature on
   a 512-byte boundary, with the PCI data structure behind its pointer, each image followed
   by the next until one is marked as the last. Every offset in a map counts from the start
   of the PC-compatible image, whatever precedes it in the file.
2. *The table* is found by structure, with no searching for values: the information
   table's header by its documented id and signature, with its checksum; then the Power
   Policy Table pointer of the performance token, moved by the length of the image that
   follows the PC-compatible one when it points past it, as NVIDIA documents. The table's
   own header gives the size of that header, the size of an entry and the number of
   entries.
3. *The fields.* The position of minimum, default and maximum inside an entry is not built
   in. It is the one position at which, for every policy the driver reports, the entry of
   the same index holds that policy's minimum, default and maximum as three consecutive
   32-bit values. No such position, or more than one, means no map.
4. *Values already in the key* are applied to a copy of the image before step 3: image plus
   registry must equal driver. The driver reads them only when it loads, and it may pass
   over a value that names a version, so what is in the key need not be in effect. The
   comparison is therefore made three ways: with every value applied, with only the values
   that have zeros for the version, and with none. There is a map when at least one way
   fits and all that fit give the same position, and the map says which ways fitted: that
   is how the app tells whether the values in the key are in effect. A value in a form this
   build does not know, or one that points outside the image, means no map. A field that
   any value in the key covers has a factory value that only the image vouches for. It is
   marked unconfirmed, and is shown that way.

A map names the GPU's PCI ids, the firmware version and the image's hash. It is not stored:
it is built again from the stored image and a fresh read of the driver and of the key on
every use (rule 1). The image is kept whenever it is this GPU's and of the right version,
also when it does not reconcile today, because the driver may still hold values from before
its last load. An image that is not this GPU's is refused and not kept. No firmware image is
committed to the repository; tests build their own.

The documented walk reaches the table directly in the images read so far.

The same image, walked again on 2026-11-14 against the driver's report after the old values
were gone: a PC-compatible image of 0xFE00 bytes at the start of the file, followed by a
UEFI image of 0x15000 bytes; the information table's header at 0x1B0 with a good checksum;
a Power Policy Table pointer of 0x82227, which lies past the first image and is moved to
0x97227. Exactly one position fits all 13 policies the driver reports: the minimum 2 bytes
into the entry, then the default and the maximum. The table also holds an entry (index 10)
that the driver does not report; entries the driver does not report are not compared. The
offsets the old app's values carried are these same offsets, and the driver honoured them:
so the offset in a value counts from the start of the PC-compatible image, across the image
that follows it.

*Clean start.* A ceiling is raised only when the key holds no `romOverride` value that this
app did not write, and when every field it will touch is confirmed: the driver itself has
reported the factory value. A machine that arrives with another tool's override therefore
has to go back to factory first, through the other tool's own restore or through this app's
"remove foreign values" (which stores them in the data folder first and needs `override`),
followed by a driver load. The old app's journal is never the source of a factory value. Any
tool that writes such values is another owner (rule 5): this app writes none of its own
while values it did not write are in the key.

*Bounds.* Factory values come from the map. There is no hard cap (owner, 2026-11-14): a
ceiling must lie above the factory maximum and be in whole watts, and beyond that the user
decides. *Soft limits* take the cap's place. Each is a warning that the request has to
acknowledge by name; without the acknowledgement the service refuses and returns the
warning. That is not waiting on the window (rule 7): the window asks the user and sends the
request again, and the command line takes the acknowledgement as an option.

- The power ceiling is above 1.5 times the factory maximum. The warning states the number
  and how many times the factory maximum it is, which also catches a slip of the keyboard.
- The ceiling plus the CPU minimum plus the system reserve is above the total draw limit
  (see "Adapter budget" below), or no adapter rating is stored.
- A current ceiling is raised by more than the power ceiling's proportion, rounded up to
  0.1 A.
- Once validation exists (milestone 3): the ceiling is more than 10 % of the factory maximum
  above the highest one at which the thermal soak has passed.

*Before validation exists* (owner, 2026-11-14) a ceiling is raised only on a machine where
"allow unvalidated overrides" is switched on in the machine settings. Switching it on needs
the `override` level, it is off by default, and it goes when milestone 3 lands. The proof
needs no switch: it raises nothing. **(Gone since slice E of milestone 3, 2026-12-22.)**

*The proof.* On a GPU model, firmware version and driver branch on which this app has never
written an override, the first one raises nothing. It moves the **maximum** of the
`total_board_power` policy down by 1 W, a change that cannot raise power or make the GPU
unstable, and after the restart the driver must report exactly that change and no other.
That one run proves the whole path on the machine: the registry write, the version match,
the offset arithmetic, the effect and the removal. It proves them for the very field a
ceiling is written to, and it shows what the platform controller does with a changed
maximum: its values are read before and after and kept with the proof (owner, 2026-11-18;
the design first moved the minimum up). Only then may a ceiling be written, in place of the
proof value. A proof that fails makes the override `unavailable` on that machine, with the
evidence, and nothing was ever raised there.

*Apply* (`override` level) is one function in the engine:

1. *Validate:* the map against a fresh read of the driver, the clean start, the bounds, the
   proof, and the validation rule in force.
2. *Read* every `romOverride` value in the key.
3. *Journal first.* The override journal in the data folder gets the GPU's identity, the
   firmware version, the exact names and bytes about to be written, what was in the key, the
   factory value of every field touched, a snapshot of every policy's minimum, default and
   maximum, and the boot session. It is flushed before the registry is touched.
4. *Write and read back* the values, byte for byte. The state is now `written`: nothing has
   changed for the GPU yet, and the clients say that a restart of Windows is needed.

*In force.* After a driver load with the values in the key, the driver must report each
touched maximum at its new value and every other number of the snapshot unchanged. The
override is then `on_trial`, and `keep` makes it `kept`, as for a profile. If a maximum did
not move, the override does not work on this machine: the values are deleted and it is
closed as `ineffective`. If anything else moved, the values are deleted and it is closed as
`unexpected`.

*A ceiling that is not inert* (owner, 2026-11-18). The design first assumed that a raised
maximum changes nothing until a limit is applied, and removed an override where that was
not so. Where the proof shows that the controller follows the maximum, a raised ceiling is
in force as soon as the driver has loaded. The service then holds the limit at the factory
maximum through the `total_board_power` policy from its start, unless a kept profile asks
for more. The time before the service starts is not covered by that: the boot guard, the
record of an unclean shutdown, the removal in Safe Mode and the offline removal are what
cover it. Where the controller does not follow, the first rule stays.

*The hold.* While a ceiling of this app's is in the key and Windows has started since it
was written, the service keeps the `total_board_power` policy's own limit at the factory
maximum, whenever this app has no power limit applied and that policy holds no limit of
its own or one above the factory maximum. It does so as soon as the GPU answers after the
service's start, before the check, and it looks again at every tick of the watch, because
a driver reset drops the policy's limit. The hold is not an apply: it is not journalled
and nothing reverts it. It makes the factory maximum the value that an apply finds there
and that a revert puts back. Every write of it is logged. A hold that cannot be written
three ticks in a row has the override removed, closed as `unexpected`, with that as the
reason: a ceiling this app cannot hold down is not left in force. The proof needs no hold:
it lowers. The current limits need none either: their policies hold limits of their own,
which a raised maximum does not move.

*A ceiling in place of the proof.* A ceiling is written only from the state `none`: a
proof that is in force is removed first and Windows restarted, so that the driver itself
reports the factory value of every field the ceiling touches. `keep_override` makes an
override that is on trial `kept`; the proof cannot be kept.

*The limit.* Raising a limit above the factory maximum is then an ordinary `apply` of
`power_limit` or of a current limit, one that needs the `override` level until the
profile that holds it is kept (since 2026-12-24). Everything
milestone 2 says about apply, watch, revert, crashes and start-up holds for it.

*Start-up* (the owner's first requirement). A profile that is `kept` and marked "apply at
start" brings its raised limit back at every start of the service. The service starts with
Windows, whether or not anyone logs in or opens the window. The order is fixed: the
override's own checks (the table under "At start"), then the boot guard, then the apply.
Marking a profile that holds a limit beyond the factory maximum needs the `override` level.

*Removal* (`override` level) first puts back any applied limit that is above the factory
maximum. It then deletes this app's values, those that still equal byte for byte what the
journal says it wrote (a value somebody else changed is left alone and reported), and reads
the key back. The driver keeps the raised ceiling in memory until it next loads. Until then
the state is `removal_pending`, and limits are checked against the factory maximum from the
map, not against what the driver reports. (Since the second review the hold takes the
factory maximum the override's journal recorded, and the map's only when its field is
confirmed, the lower where both answer.) `service uninstall` performs the same removal.

*At start* the service decides from what the key and the driver hold, not from clocks:

| Found | Done |
|---|---|
| `written`, in the same run of Windows | Nothing: it is still waiting for a restart |
| `written`, in a later run, GPU answering | This is the first run under the override. The boot guard records it as in progress; two minutes later, with the GPU still answering, the "in force" check is made |
| The guard's record of that first run is still "in progress" at a later start | The first run did not end in an orderly way. The values are deleted, the override is closed as `removed_at_start`, and a restart is asked for |
| Not yet `kept`, and once discovery has had a minute the GPU is missing, its device reports a problem, or its backend is degraded | The same |
| The values are gone, or somebody else changed them | Closed as `removed_externally`. Never written again by itself |
| The firmware version or the GPU is not the one in the journal | The app's own values are deleted; closed as `identity_changed` |
| Windows is running in Safe Mode | The app's values are deleted and nothing is applied; closed as `removed_in_safe_mode` |
| The journal cannot be read | The state is `unknown`, and nothing is written until it is sorted out |

*The safeguard* (the owner's second requirement) is what switches a raised limit off when
it may be causing trouble. While a limit above the factory maximum is applied, each of these
sets it aside: where the machine is still running the limit is put back at once, its profile
becomes `suspect` and is not applied at start again, and the clients say what happened and
offer to apply and keep it again.

- Windows did not shut down in an orderly way while the limit was applied: a crash, a freeze
  that was ended with the power button, a loss of power. The service leaves a record for as
  long as a raised limit is applied and settles it at an orderly stop or shutdown; a record
  found unsettled at start is the sign.
- The graphics driver was reset while the limit was applied (the applied values dropped).
- The boot guard found that the last start-up apply did not survive its two minutes.
- The GPU reports a hardware power brake or a hardware thermal slowdown for longer than a
  few samples (a setting, chosen by testing).
- The battery discharges on AC and the drain guard cannot stop it by lowering the CPU's
  limit. It then lowers the GPU's limit as well, as far as the factory maximum.

*What it does not see (asked by a reader on 2026-12-21).* No temperature and no draw is judged
by itself. A GPU that sits at its temperature limit for hours, or whose hotspot stays high, sets
nothing aside: the driver slows it to hold the limit, and that is not one of the signs above. Nor
does anything speak for parts without a sensor this app can read (the power stages). *Decided by
the owner the same day: no check is added.* "I don't think a card running at its max temperature
is a real problem. Monitoring VRM's would be nice, but I don't believe that is typically doable."

One such event is enough. That it may have had another cause is accepted, because applying
the limit again is one step for the user and a lost machine is not. Being set aside leaves
the ceiling in the registry, where it changes nothing by itself. The ceiling goes as well in
the cases of the table above.

*If the machine does not come back.* The aim is that the user never has to reach the app to
undo an override:

- A raised limit is never the cause twice: the boot guard and the safeguard keep it from
  being applied at the next start.
- A value that keeps the driver from loading leaves Windows on its basic display driver. The
  service still starts there, and the table above removes the override.
- If Windows does not start normally at all, it offers Safe Mode by itself after failed
  starts. The NVIDIA driver is not loaded there, and the service, which install registers
  for Safe Mode, removes the override without being asked. The next normal start is factory.
- Should the service not run either, `gputuner override remove --offline` from an
  administrator terminal does the same without the service or the vendor's libraries. It
  deletes the values the journal names, or with `--all` every `romOverride` value of every
  NVIDIA adapter, after saving them to a file. It is the one case in which the command line
  changes something without the service. By hand, the same is done by deleting those values
  under the display adapter's class key in the registry editor.

The clients show these steps before every override is written, and Help always has them.

*Without a restart of Windows* (owner, 2026-11-20: the finished program reloads only the
GPU's driver; it must not need a restart of the computer to put an override in force or to
take it away). **Designed here; built since, and first made by the service on
2026-11-25 ("The first reload the service made").** Everything above
that says "restart" describes what is built; this paragraph is what replaces it.

- *What a reload is.* The driver reads its key when it loads. Windows can stop the display
  adapter's device and start it again, which loads the driver afresh; a restart of Windows
  is only the longest way to the same thing. The one observation so far: on 2026-11-14
  another tool reloaded the driver after the old values were deleted, and the driver
  reported the factory numbers at once. The service restarts the device of the GPU the
  journal names, through Windows' own device-installation interface (a property change of
  that one device instance), as LocalSystem. Nothing of the vendor is involved in it.
- *What the user sees.* The screen may go black for a moment, where the GPU drives it, and a program that is
  using the GPU at that moment may lose its picture or end. The clients say so in the confirmation, name the GPU's
  utilisation when it is not idle, and offer "at the next restart of Windows" as the other way, which stays as
  built. The service waits on no answer (rule 7): a reload is a request of its own.
- *The request.* A new method `reload_driver` (`override` level) for a GPU whose override
  is `written` or `removal_pending`. The clients send it after the write or the removal
  when the user chose "now"; on the command line it is `override apply --now`,
  `override remove --now` and `override reload`.
- *The sequence,* one function in the engine:
  1. Checks: the state is one of the two; Windows is not in Safe Mode; the device instance
     is found and is the GPU of the journal; exactly one NVIDIA GPU answers (the platform
     controller's calls take no handle).
  2. What this app has applied is put back, as at a stop of the service.
  3. *Journal first:* the override journal records that a reload has begun, with the boot
     session, and is flushed. It is the same record the boot guard keeps for the first run
     under an override.
  4. The sampler, the watch and the hold stop, and the backend closes the vendor's
     libraries and the platform controller's client.
  5. The device is restarted. Windows answers: done, a restart of Windows is needed (the
     device could not be stopped now), or failed.
  6. The service waits until the device has started without a problem, at most thirty
     seconds, opens the libraries again and repeats discovery. The GPU's identity must be
     the journal's.
  7. *The hold comes first,* as at a start: a raised maximum is in force as soon as the
     driver has loaded where the platform controller follows it.
  8. *The check* of "In force" is made at once: every touched maximum at its new value and
     every other number of the snapshot unchanged makes the override `on_trial`. After a
     removal, every touched maximum back at its factory value makes the state `none`.
  9. The record of step 3 stays "in progress" for two minutes with the GPU answering, and
     is then settled. Found unsettled at a later start, it is the third row of the table
     under "At start": the values are deleted.
- *When it goes wrong.* A maximum that did not move: the values are deleted and the driver
  is reloaded once more, closed as `ineffective`. Anything else moved: the same, closed as
  `unexpected`. The device does not come back within the wait, comes back with a problem,
  or the GPU's backend is degraded: the values are deleted, the device is restarted once
  more, and the override is closed with a new status `reload_failed`; if the device is
  still not back, the clients ask for a restart of Windows, where "At start" and "If the
  machine does not come back" hold as before. Windows answers that a restart is needed:
  nothing else is done, the state stays `written` or `removal_pending`, and the clients
  say that this machine needs the restart.
- *The service decides from what the driver reports, not from the run of Windows.* A
  driver can load without this app: an update, the device manager, a reset. So the first
  row of the table under "At start" changes. `written`, and the driver reports every
  touched maximum at its factory value: nothing, it is still waiting for a driver load.
  `written`, and the driver reports the planned values: this is the first run under the
  override, whatever the run of Windows. `removal_pending`, and the driver reports the
  factory values: `none`. The service looks at this at its start and whenever the adapter
  comes back.
- *The hold* is tied to the same evidence: whenever the driver reports a
  `total_board_power` maximum above the map's factory maximum (as built: above the one
  the journal recorded, since the second review), this app has nothing
  applied there, and the journal says the raise is this app's, the limit is held at the
  factory maximum. That also covers the time between a removal and the next driver load,
  which the built hold does not.
- *The adapter goes away and comes back* without this app's doing as well. The service
  asks Windows to be told about its display adapters: when one is about to be stopped it
  closes the vendor's libraries, and when it is back it opens them and repeats discovery.
  This is the "Discovery on events" item of the build order, owed since the service ended
  inside `nvml.dll` on 2026-11-14, and it is built first because the reload depends on it.
  It has to be done: the service holds a handle to each
  display adapter's interface, opened with no access rights, and registers for that
  handle's events. On *query remove* it closes every backend before it answers: once
  `close` has returned, no call reaches a vendor library, and a call made later gets an
  error that says the adapter is restarting. It waits for a call in flight at most three
  seconds, then answers all the same, and it never refuses the removal: Windows and the
  user decide about the device. It then closes its handle. On the interface's arrival, or
  when Windows says the removal did not happen, it runs discovery at once; the engine that
  discovery brings replaces the closed one, and the journals are settled on it as on
  every engine taken into use. Applied values are gone with the driver: an entry of the
  tuning journal is closed as dropped, and one with a limit above the factory maximum is
  set aside, as "The safeguard" says for a driver reset. While the engine is closed, the
  watch, the hold and the override's ticks do nothing, so that a hold which cannot be
  written for a few seconds removes no override. Where the interface cannot be opened,
  the service is told only after the adapter has gone, closes then, and says in its log
  that it may not survive a reload.
- *After a reload the platform controller needs a moment.* The enforced limit reads the
  default for about 2.4 s after the interface arrives. The check of the policies' numbers
  does not depend on it; what is read of the controller for the record is read after it
  has settled, at the earliest three seconds after the arrival.
- *The proof* becomes a matter of a minute: write, reload, check, remove, reload, check
  that the factory value is back. A proof that passes this way also proves the reload on
  that machine; where Windows asks for a restart, the proof goes the long way and the
  record says so. (Not built: the record of a proof has no field that says which way
  it went.)
- *What stays.* A restart of Windows does everything a reload does. The boot guard, the
  removal in Safe Mode and the offline removal are unchanged: they are what covers a
  machine that does not come back.
- *How the sequence is carried out* (settled with the build of 2026-11-20, after the
  first step showed what a restart of the adapter does to the service). The request does
  steps 1 to 5 and is answered as soon as Windows has answered the restart, with
  `restarting` or `windows_restart_needed`: a client is not kept waiting through the
  reload, and could not be, because every client is disconnected when the engine is
  replaced. Steps 6 to 9 are not a second mechanism. The adapter's arrival brings a new
  engine as after any restart of the adapter, and that engine decides from the journal
  and from what the driver reports, as "The service decides from what the driver reports"
  says. The journal's record that this app began a reload changes two things: the check
  is made at once, where a driver load this app did not make waits its two minutes as a
  start of Windows does; and a check that fails has the values deleted and the adapter
  restarted once more, where otherwise the values are deleted and the driver keeps what
  it loaded until it next loads. (Since 2026-12-02 a third: the record says whether the
  restart is known to have happened, and a check that finds factory values after a
  restart not known to have happened makes no verdict; see "The seventh round".)
  While a reload is under way the override's state says
  when it began (`reload_begun_at_unix_s`), and the clients wait on the state. The
  thirty seconds of step 6 are counted by the supervisor from Windows' answer (since
  2026-12-02 on a clock that does not run while the machine sleeps); when they
  pass without the adapter's interface, the values are deleted through the registry
  alone, as the offline removal does it, and the adapter is restarted once more.

*Adapter budget.* Before a ceiling is written, the service works out whether that ceiling
plus the CPU minimum plus the system reserve exceeds the total draw limit: the adapter
rating, or the lower limit the user has set (see "Adapter power budget"). That is one of the
soft limits above. An input that is missing (no rating stored, no reserve measured, no CPU
minimum before the CPU module exists) is named in the warning, not assumed. The drain guard
is the backstop.

*The warning with the adapter budget's numbers. Built 2026-11-26, against fakes.* Until then the
warning came with every power ceiling, because the CPU's part did not exist. Now:

- *What is added up:* the ceiling; the highest power limits of the machine's other GPUs,
  where it has any (the top of each one's range, as the clamp counts them); the CPU's
  floor draw (the higher of the measured CPU minimum and the highest package draw seen
  with the cap at its floor); and the system reserve.
- *What it is held against:* the total draw limit in use, as the budget works it out: the
  user's own limit or the rating, never above the rating, and the limit the drain guard
  learned where that is lower. The sentence names it as what it is: "the power adapter's
  stored rating of ... W", "the total draw limit of ... W set for this machine",
  "the total draw limit of ... W that the drain guard learned".
- *Everything known and the sum at most the limit:* **no warning**, and nothing to
  acknowledge. A request that acknowledges it all the same is not refused for that.
- *Everything known and the sum above the limit:* "a power ceiling of ... W, the CPU's
  lowest draw of ... W and the system reserve of ... W come to ... W, ... W above the
  power adapter's stored rating of ... W".
- *A figure missing:* what is known is added up and what is not is named. Already above
  the limit: "..., before the CPU's lowest draw, which is not known, is counted". Within
  it: "..., but the system reserve is not known, so it is not shown to fit; the adapter
  budget's calibration measures the system reserve". Another GPU whose highest limit
  cannot be read is named the same way, without the pointer to the calibration.
- *No rating stored:* as before, whatever else is known: a learned limit alone is no
  limit to go by.
- *Where it is:* `adapter_rating_text` and `AdapterFigures` in the engine's
  `ceiling/plan.rs`, pure; the engine fills the figures from the machine settings and
  from the budget's numbers in memory (`Budget::fit_figures`), and reads the other GPUs'
  controls only on a machine that has more than one. The wire, the warning's id
  (`adapter_rating`) and both clients are unchanged: they show whatever warnings a plan
  carries.
- Tested: 2,252 Rust tests (each case of the sentence, each name of the limit, the
  other GPUs, and the engine's plan with numbers stored and changed under it). The
  window was not built again: nothing of it changed.
- *With the budget switched off* (owner, 2026-11-26: "warn while it is off"; built the
  same day): a ceiling that fits is warned of all the same, because nothing holds the CPU
  at its lowest then: "a power ceiling of ... W, the CPU's lowest draw of ... W and the
  system reserve of ... W come to ... W, within the total draw limit of ... W set for this machine, but only with the CPU held at its lowest draw, and the adapter budget,
  which holds it there, is switched off". It needs acknowledging like every soft limit.
  With the budget on and the sum within the limit there is no warning. The other cases
  read the same either way.

*Baseline.* This app's own override is not an external modification: values that equal the
journal are reported as the app's own. While they are in the key, a baseline records the
map's factory values for the fields they touch, not what the driver reports. A clean key
is not enough for that, because the driver keeps what it loaded; the rule is in "Baseline"
above. The old app's leftover journal is a note only (owner, 2026-11-14): it is listed,
and it no longer makes a baseline untrusted. Both changes to the baseline are built with
slice 2 of this section.

**Service, command line and window.**

- *Capabilities:* `power_policies` (the table can be read) and `power_ceiling_override` are
  new; `power_limit` and `platform_power_budget` exist. Each carries its state and reason.
- *IPC.* With `read`: `get_power_policies` (the table with roles, the platform controller's
  values, the power limit in force with its source, and the enforced limit), `get_override` (the
  state, the map's factory values and whether each is confirmed, what is in the key and
  whose it is, the soft limits, and the steps for a machine that does not come back) and
  `plan_override` (checks a request and returns what would be written and every warning;
  writes nothing). With `override`: `put_firmware_image` (in pieces; builds the map),
  `read_firmware_image` (since 2026-12-03; the service reads the image from the driver),
  `apply_override`, `keep_override`, `remove_override`, `remove_foreign_override`,
  `set_allow_unvalidated_overrides` (gone since 2026-12-22), and an `apply` that names a value
  above the factory
  maximum. A request that passes a soft limit names it in `acknowledged`. With `configure`:
  `set_total_draw_limit`. New event: `override`, on every change of state. New error codes:
  `no_map`, `foreign_values`, `proof_needed`, `restart_needed`, `unacknowledged_warning`.
  The service refused `override` for everybody until `put_firmware_image`, the first of
  these methods, was built.
- *Sending an image.* `put_firmware_image` carries one piece of the file per request: the
  GPU, the size of the whole file, where the piece starts, the piece as hexadecimal text
  (at most 256 KiB of the file), and the SHA-256 of the whole file. Pieces come in order on
  one connection; a piece that starts at 0 starts over. With the last piece the service
  checks the size and the hash, hands the image to the engine, and answers with the
  override's state, as `get_override` gives it. An image that is not this GPU's is
  `invalid_params` with the reason. Nothing but the app's own file is written.
- *Without the service.* The in-process engine of `gputuner --direct` stores nothing. Given
  an image it builds the map and shows it, which is how an image can be tried from a
  terminal that is not elevated.
- *Command line:* `gputuner policies`; `gputuner override` (the state), `override image
  <file>` (and, since 2026-12-03, `override image` alone, which asks for the read from
  the driver), `override plan` and `override apply` with `--power <W>`, `--core-amps <A>`,
  `--input-amps <A>` and `--acknowledge <warning>`, `override keep`, and `override remove`
  with `--offline` and `--all`. From a terminal that is not elevated, a command that needs
  `override` says so and exits with code 3.
- *Window:* a "Beyond factory limits" page with the factory values and where they come
  from, what is in the key and whose it is, the state, the plan with its warnings, and the
  restart that is still needed. A soft limit is a confirmation that names the number. On the
  limit sliders the part above the factory maximum is coloured, and the first move into it
  asks for confirmation (since 2026-12-04 Apply asks, not the move: "The questions").
  When the safeguard has set a limit aside, the window says what
  happened and when, and offers to apply and keep it again. The release that brings this
  page shows the safety warning again. The service waits on none of it (rule 7).
- *Log:* every image taken and map built, every value written or deleted (name and bytes),
  every check after a driver load and every removal at start, with the client's account.

**Slices.** Each leaves something to run. The first two write nothing at all.

1. *Power policies and the platform budget, read-only.* The three policy reads, roles,
   `get_power_policies`, the command line and a table in the window; opening the platform
   controller and reading its packet. A probe records the buffers.
2. *The map, read-only.* Taking an image, the walk, the reconciliation, and `get_override`
   with its explanation of whatever values are in the key. The two changes to the baseline.
3. *Limits within the factory range.* `power_limit` and the current limits through their
   lever, with `tune`. The first live writes: a lower limit, put back.
4. *The platform controller's write:* the envelope. Lowering only.
5. *The override,* in three parts. (a) The plan, which only reads: what would be written,
   every warning and everything that stands in the way. (b) The journal, apply with the
   proof, the checks after a restart, keep, removal, and what the service decides at
   start. (c) The ways out: the offline removal, the registration for Safe Mode, and the
   removal of another tool's values. Part (b) is built in two steps: first the journal,
   apply and removal within one run of Windows, where only the proof can be written and
   a removal in the same run leaves nothing pending, because the driver never loaded the
   value; then everything that happens after a restart. On the command line `override
   apply` writes only with `--yes`; without it it shows the plan and the steps for a
   machine that does not come back.
6. *Limits beyond the factory maximum,* in three parts. (a) Applying one: while a
   ceiling of this app's is in force (`on_trial` or `kept`), a control whose maximum it
   raised may be applied above the factory maximum, up to the ceiling's value and never
   above the maximum the driver reports at that moment, by a client with the `override`
   level. `get_controls` shows that value as the control's `ceiling`; `max` stays the
   factory maximum, and at or below it `tune` is enough, as before. A profile that holds
   such a value is applied only with the `override` level, and is not applied at the
   service's start until part (b) exists. `remove_override` first puts back what is
   applied when any applied value is above the factory maximum. (b) Start-up and the
   safeguard, built together, never one without the other. *Start-up:* a profile that
   holds a value above a control's factory maximum may be marked to be applied at start
   only once it is `kept`, and only by a client with the `override` level. The start-up
   apply brings it back, after the override's decisions at start and the boot guard,
   while the override on that GPU is `on_trial` or `kept`; otherwise it passes over the
   profile and says why. *The safeguard* sets a limit above the factory maximum aside
   when: an entry of the tuning journal that holds one is found at the service's start
   (the run it was applied in did not end with it put back: a crash, a freeze, a loss of
   power, a service that died); the watch drops it (a driver reset); the boot guard finds
   that the start-up apply which brought it did not survive its two minutes; or the GPU
   reports a hardware power brake or a hardware thermal slowdown in five samples in a
   row, a count that becomes a setting when testing has chosen it. Set aside means: the
   limit is put back at once where it is still applied, the controller's target first;
   its profile, when it came from one, becomes `suspect` and loses its start mark; and an
   incident `set_aside` says what was seen. Applying and keeping the profile again, by
   hand and with the `override` level, is what brings it back. The battery's part of the
   safeguard comes with the adapter budget. (c) The window's page, the safety warning,
   the soft limit that needs the adapter rating, and the `override` event. (d) The
   reload of the driver in place of a restart of Windows (see "Without a restart of
   Windows"): first the experiment; then the service that survives its adapter going
   away and coming back; then `reload_driver`, the decisions from what the driver
   reports and the wider hold; then the command line and the window.

The total draw limit belongs to the adapter budget and is built with it in milestone 4. Its
setting, and the soft limit that uses it, come with slice 6.

Slice 4 and `power_limit` are built first, together; the current limits follow. That build began with the
platform controller's GPU target as the lever for `power_limit`, which it is not: see "What the driver takes".

Slice 1 is built (2026-11-14), and it only reads: the three policy reads with roles and
placeholders, the platform controller's client and its packet, NVML's enforced limit, the
power limit in force with its source, `get_power_policies`, `gputuner policies`, a "Power
limits" card in the window, the capabilities `power_policies` and `power_ceiling_override`
(the second is `unavailable`: not built yet), and the power reading in the compatibility
report. No call that sets anything was added.
`power_limit`, `platform_power_budget` and `power_policies` are `read_only`. Not yet
seen: the controller being opened when the service starts with Windows, before anyone has
logged in; a machine without a platform controller; another machine's policies.

As built, where the text above does not say:

- A version word the driver refuses is "not supported", not a failure. A driver with other
  buffer versions therefore has no power policies, and nothing else is held back.
- The platform controller is asked only when the backend serves exactly one NVIDIA GPU and
  the vendor's library lists exactly one.
- Its client is opened once per discovery and closed when that discovery's backend goes.
  One call to it runs at a time in the process. A failed open is not tried again until the
  next discovery, and it does not make the backend degraded.
- The one-second sample reads the platform controller's packet. It asks for the enforced
  limit only when neither the management limit nor the platform target answered.
- The limits read (`get_system`, the baseline, the report) now reads the policy table too.
- The service logs one line about each GPU's power when discovery finishes.
- A policy's values are shown exactly, to the thousandth: a minimum of 1 mW is not zero.
- The window does not poll this reading. It reads when a GPU is selected, when the
  connection comes up, and on request.

Left open by slice 1:

- The window refuses a capability id it does not know, and with it the whole answer. A
  window older than the service therefore stops working when the service gains a
  capability. It has to show an unknown id by its name. Owed before any public release.
  (Done with the window of slice 6: an unknown id is kept and shown by its wire name.)
- The window shows the kind of an error item where the command line shows its sentence.
  (Since then the window shows the sentence too.)

Slice 2 is built (2026-11-18), and it writes nothing to the driver, the hardware or the
registry: the walk through a firmware image and the reconciliation in the NVIDIA backend;
the keeping of an image and the override's state in the engine; `get_override` and
`put_firmware_image`, with which the service serves the `override` level for the first
time; `gputuner override` and `gputuner override image`; and the two changes to the
baseline.

As built, where the text above does not say:

- The image is kept in the data folder as `firmware-` followed by the GPU's PCI ids
  (vendor, device, subsystem vendor, subsystem device, revision) and `.rom`, with a record
  of the same name ending in `.json`: its SHA-256, its size and when it was taken. One
  image per GPU model. It is read, checked against its record and reconciled anew for
  every answer; one that no longer matches its record is not used.
- A folder that cannot be written is an error, never a quiet fall back to memory. Only an
  engine that has no data folder at all (`--direct`) holds an image in memory.
- The walk is strict: an image whose length is zero or runs past the file, an image not
  marked as the last with nothing after it, or more than 16 images, and the file is
  refused. So is a file with no information table, or with more than one place that
  passes for its header.
- A pointer is moved when it is not less than the length of the PC-compatible image
  (NVIDIA's text says "exceeds"; the two differ only for a pointer equal to the length,
  which lies outside that image either way).
- Values in the key are applied in the order of their names; where two overlap, the later
  name wins.
- A baseline is looked at again every 30 s while it is untrusted, and at once when an
  image is given. GPUs that share a baseline key are judged together: each must read
  everything and find nothing. A look that could not read everything changes nothing and
  forgets nothing. Only the service's engine takes a baseline again; `--direct` shows
  what is stored.
- `put_firmware_image` is refused once a stop has begun, like every change. A refusal
  drops the image in the making, and is logged with the client's account.
- From a terminal that is not elevated, `gputuner override image` stops with exit code 3
  before it connects to anything.
- The window has types for the two methods and shows a trusted baseline's notes in its
  baseline line. Its page for the override comes with slice 6.

Left open by slice 2:

- *The first baseline of a machine.* The caution about a driver that still holds deleted
  values applies when a baseline is taken again. A machine whose override values were
  deleted without a driver load, and that has no baseline yet, gets a first baseline
  that is trusted and holds the raised numbers. A firmware image would show it (the map
  does not reconcile), and nothing else does. To be decided: whether such a map failure
  marks the baseline, and whether a first baseline should wait for a second run of
  Windows too.
- The image and its record are two files and are not replaced in one step. When the
  record cannot be written after the image was replaced, the pair reads as changed and
  the image has to be given again.
- `service install` sets an untrusted data folder aside and carries the baselines and the
  settings over. It does not know the firmware image, and it should.
- The compatibility report does not carry a baseline's notes, so `gputuner status` asks
  for each GPU's baseline to show them.

**What the driver takes (seen on hardware).**

- *The `total_board_power` policy takes a limit of its own.* It reads back exactly, and the enforced
  limit follows within 0.3 s. It does not take "none" back: a put-back writes the maximum, which is
  the same ceiling.
- *The current limits* take a write to the milliampere.
- *The envelope takes a write;* the controller's GPU target written alone, below its upper value, is
  answered with success and ignored. A raise of it is taken, and the enforced limit follows about a
  second late. Writing it clears the policy's own limit a moment later.
- *A raised maximum is in force once the driver has loaded.* A restart of the display adapter's device is
  enough; it needs no restart of Windows. On a machine whose controller follows the maximum the limit rises with
  it, so the service holds it at the factory maximum until something is applied.
- *A limit above the factory maximum* needs both the controller's target and the policy's limit.

So `power_limit` goes through the policy, and the platform controller is written for its envelope and, above the
factory maximum, for its target.

The limit writes are built (2026-11-18): `power_limit` through the `total_board_power`
policy and `platform_envelope` through the platform controller's packet, both with `tune`,
through the engine's one apply. `gputuner tune set` takes `temp-limit`, `power-limit` and
`platform-budget` in one command, and `gputuner profile save` the matching options. Three
calls now change driver state: the temperature limit's, the policy limit's and the
controller packet's.

As built, where the text above does not say:

- The enforced limit follows a policy limit about 0.3 s late. A reading taken in that time
  still shows the old enforced limit, and so the old limit in force.
- The backend refuses everything it can before its first write: no lever for the power
  limit, a value outside the range its policy reports at that moment, no client that can
  write the envelope, an envelope the packet read at that moment refuses. The lever is
  judged by the same rule for a write as for a reading.
- A management limit that NVML could not read, for another reason than not having one,
  leaves the lever unknown: the control is then not writable.
- The one-second sample asks NVML for the enforced limit every time.
- A budget whose lowest value the backend does not report is `read_only`.

Left open by this build:

- The lever is not named in the control's note.
- Listing the controls reads the whole policy table, and the engine builds the map, on
  every call.
- A put-back is checked against the reported range only when both ends are reported. The
  budget reports only its lowest value.
- The window has no controls for the two values.
- Not yet seen: the GPU under load at a lowered limit (what was read is the driver's
  enforced limit); a power limit applied at start; a machine without a platform
  controller, or with NVML's lever.

The current limits are built (2026-11-18): `core_rail_current_limit`,
`input_current_limit` and `memory_rail_current_limit`, each through its own policy with
the call that sets the power limit's, with `tune`, through the engine's one apply. On the
command line they are `core-current`, `input-current` and `memory-current`, and `profile
save` has the matching options. With that, slices 3 and 4 are complete.

As built: the policy table is read once for all the policy writes of one call, and every
refusal for every named control comes before the first write. The window knows the three
controls and the unit, and has no controls for them yet.

Not yet seen: what a lowered current limit does to a GPU under load; a machine whose
driver reports a memory rail limit.

Part (a) of slice 5, the plan, is built (2026-11-18), and it writes nothing: no code that
writes the registry exists yet. `plan_override` (with `read`) and `gputuner override
plan`, with `--proof`, or `--power`, `--core-amps`, `--input-amps` and `--acknowledge`;
the encoder of a value in the NVIDIA backend, the exact inverse of its decoder; the two
soft limits that need no adapter rating.

As built: every ceiling plan carries the blockers `proof_needed` and
`unvalidated_not_allowed`, because the record of passed proofs and the machine switch come
with part (b); until then every value in the key counts as somebody else's. An unknown GPU
is answered as `invalid_params`: the wire has no code of its own for it. Left open: a GPU
whose backend has no override at all is told that its key could not be read, which is true
and reads oddly; when both current ceilings pass the proportion, the same sentence stands
in the way twice.

The first step of part (b) is built (2026-11-18): writing and removing within one run of
Windows. The two registry writes in `gt-platform` (set and delete one value, for a name
from `romOverride00` to `romOverride09` only, checked before the key is opened); the
override journal, `override-<gpu>.json` in the data folder; `apply_override` and
`remove_override` with the `override` level; `gputuner override apply` and `override
remove`. Only the proof can be written: every ceiling stays `proof_needed`.

As built, where the text above does not say:

- The states so far are `none`, `written`, `removal_pending`, `removed_externally` and
  `unknown`. A key that cannot be read beside a journal that says `written` is `unknown`.
- A run of Windows that cannot be told is never taken for the run of the write.
- A write that fails or does not read back is undone by deleting the names again. The
  journal is closed, unless a value it names is still in the key: then it stays `written`,
  so that the value stays the app's own and can be removed.
- An apply is refused when the power policies cannot be read for the journal's snapshot.
- While the app's own value covers a field, the map shows that field as not confirmed:
  only the image vouches for it. Replacing a passed proof by a ceiling therefore needs the
  proof itself to count as the confirmation; that comes with the next step.
- A baseline taken while the app's own values may have been loaded is untrusted and says
  why. Recording the map's factory values in it instead is not built.
- The `override` event, `keep_override`, `set_allow_unvalidated_overrides` and everything
  the service decides at start come with the next step.

Open: removing in the state `removed_externally` closes the journal and deletes nothing,
so a value of the app's that somebody else left in place becomes a foreign one.

The second step of part (b) is built in two halves. The first is built (2026-11-18): what
the service does in the runs of Windows after a write, as "At start" and "In force" say,
without the Safe Mode row. At start and on the watch's tick a `written` journal is judged;
the first run under the values is recorded as in progress; two minutes into it the
driver's policies are compared with the journal's snapshot; the proof's verdict is kept
for the GPU model, firmware version and driver branch, and a failed proof blocks every
plan there (`proof_failed`). Ceilings stay blocked: the machine switch, `keep_override`,
the hold at the factory maximum, the replacement of a passed proof by a ceiling and the
`override` event are the second half.

*Where the controller's target goes.* It goes by the limit in force, the lower of the policy's own limit
and its maximum, not by the maximum alone.

As built, where the text above does not say:

- The hold looks every five seconds, with the watch's look, not on its faster poll, and
  at the service's start before the start-up apply. Three failures in a row are therefore
  about fifteen seconds.
- It writes nothing while this app has a power limit applied, and nothing while the GPU
  does not answer; neither counts as a failure. No map, no board power policy in watts,
  and an applied state that is not known do count.
- A ceiling of currents only is looked at as well; it never needs a write.
- The count of failures is kept in memory, not in the journal.

Left open: the hold stops when the values are removed, although the driver keeps the
raised maximum until Windows restarts, so a driver reset in that time is not held down;
the `override` event is still not built.

Part (c), the ways out, is built (2026-11-18).

- *Offline removal:* `gputuner override remove --offline [--all] [--yes]`, from an
  elevated terminal, without the service and without the vendor's libraries. It finds the
  adapters by walking the display class key in the registry itself, so it works when the
  NVIDIA driver is not loaded. Without `--yes` it only reads and shows what it found.
  Without `--all` it deletes the values an open journal names, where they are byte for
  byte as written, in the NVIDIA adapters with the journal's vendor and device id. With
  `--all` it first saves every `romOverride` value of every NVIDIA adapter to
  `saved-overrides-<time>.json` in the data folder, and deletes nothing unless that file
  was written.
- *Safe Mode:* `service install` registers the service under `SafeBoot\Minimal` and
  `SafeBoot\Network`, and `service status` says whether it is registered. Started in Safe
  Mode, the service deletes the app's values by the offline removal's code before it does
  anything else, closes each journal as `removed_in_safe_mode`, and applies nothing:
  no tuning recovery that writes, no decision about the override, no hold, no start-up
  apply, and a client's apply, revert or change to the override is refused.
- *The registration can be lost (2026-12-23).* A Windows setup over an installed Windows
  keeps the services and the values in the adapter's driver key, and does not keep the
  names under `SafeBoot` (seen on hardware): the raised ceiling was still there and its way
  out was gone. So the installed service looks at every start outside Safe Mode and
  registers itself again when either name is missing, whether or not a ceiling is raised
  at that moment, since one may be raised later in the run. The log gets a line when it
  did, or could not; nothing when all was in place. A run in a console never writes it.
- *Uninstall:* `service uninstall` stops the service, removes the app's own override
  values by the offline removal, then deletes the registration and the Safe Mode
  registration, and asks for a restart when the driver may still hold the values. When
  the removal does not finish it stops there and puts the service back.

As built, where the text above does not say:

- Every journal records that its values are to be deleted before the first one is
  deleted. In the run of the write the journal is closed; in a later run it is
  `removal_pending`; in Safe Mode it is closed as `removed_in_safe_mode`.
- The offline removal refuses a data folder that does not pass its check, `--all`
  included: without journals and a place for the backup it does nothing.
- In Safe Mode, changes that only write the app's own files (profiles, settings, a
  firmware image) are not refused.
- `remove_foreign_override` came later, with the first half of slice 6 (c).

Left open: after a removal that failed part-way the next start of the service judges the
journal `removed_externally` before it looks at what is owed, so the values that are left
become somebody else's; with `--all`, a journal whose adapter cannot be matched is left
unmarked although its values may be deleted; whether the Safe Mode detection and the
class key walk behave as expected in a real Safe Mode has not been seen.

Part (a) of slice 6 is built (2026-11-19), tested against fakes: a limit above the
factory maximum can be applied by a client with the `override` level while a ceiling of
this app's is in force.

**The rule for a raised power limit on a machine with a platform controller** (to be
built; it replaces "this app leaves the controller's target alone" for this one case).
An apply of `power_limit` above the factory maximum, which needs the `override` level and
a ceiling in force, writes two values in this order: the controller's GPU target, then the
policy's own limit, each read back. The journal records the target that was there before,
beside the limit that was there before, before either is written. Every put-back (revert,
stop, a failed apply, recovery at start, the removal of the override) writes the target
back first and the policy's limit after it. At or below the factory maximum nothing
changes: the policy alone is written and the target is left alone. The watch goes on
watching the policy's limit; what the controller does to its target under load is not
known, and is not made a reason to drop an apply before it has been seen. The hold gains
one case: with nothing applied, a target above the factory maximum is written back to it,
and the policy's limit after it. The target is never raised above the envelope, above
the maximum the policy reports, or above the value applied; put back, it is written to
what it was before, whatever lower limit is applied by then.

That rule is built (2026-11-19), tested against fakes: `write_platform_target` in the
NVIDIA backend, which refuses a target of zero, one above the envelope, and one above the
maximum the board power policy reports; and in the engine the target written before the
controls of an apply, the journal's `platform_target_before_mw`, the put-backs with the
target first, and the hold's new case. As built: a raise that would lie above the
envelope or the reported maximum, or for which either cannot be read, is refused before
anything is written; when a target's put-back fails, the put-back stops there and the
entry keeps both values; the engine's wrapper around a backend passes the new call on,
which it did not at first. Left open: a target left raised when no ceiling is in force
any more is corrected by nothing but a restart of Windows.

The controller clears the policy's limit a fraction of a second after it has taken a target. The NVIDIA
backend's write of the target therefore waits for the controller before it returns: it looks at the
policy's limit every 50 ms until it is gone, for two seconds at most, and where the policy held no limit
before, so that nothing can be seen to go, it waits one second.

Part (b) of slice 6 is built (2026-11-19), tested against fakes: start-up of a raised
limit, and the safeguard, as item 6 (b) of "Slices" says.

Not yet seen on hardware: a driver reset under a raised limit, the boot guard tripping,
the brake count, and a start of Windows after a set-aside (the profile had no mark left,
so there was nothing for it to apply).

The first half of part (c) of slice 6 is built (2026-11-19), tested against fakes: the
`override` event, sent to subscribed clients after every change of the override's state
that a method or the service itself makes; `remove_foreign_override` and `gputuner
override remove-foreign [--yes]`, which save another tool's values to a file in the data
folder and only then delete them, in the one adapter that holds them; and the soft limit
`adapter_rating`. Until the CPU's part of the adapter budget existed that warning came
with every power ceiling, because two of its inputs were missing, and it said which case
it is: no rating stored, a ceiling above the rating by itself, or one within it that is
not shown to fit. (Since 2026-11-26 it counts them: see "The warning with the adapter
budget's numbers".) As built: the decisions at the service's start are made before any
client can be subscribed, so their events reach nobody, like recovery's `tuning` events;
after a foreign removal the answer does not say that a restart is needed, only the log
and the command line do. The second half is the window.

The window of slice 6 is built (2026-11-19), tested against fakes (524 C# tests) and
looked at against the installed service, which is one build older than it.

- *Two pages.* A strip under the menu chooses between the dashboard and "Beyond factory
  limits". The page is about the GPU selected on the dashboard. It shows, from the top:
  that changing anything needs administrator rights, when the window has none; the state
  in sentences, with what this app wrote, the check after the driver's load and the
  proof's record; the factory values and the image they come from; what is in the key and
  whose each value is, with the removal of another program's values; the request (power
  ceiling in watts, the two current ceilings in amperes), its plan from `plan_override`
  and the write; keep and remove; and the "allow ceilings that have not been validated"
  switch. It reads `get_override` when a GPU is selected, when the connection comes up,
  on an `override` event and after each call of its own, and never polls.
- *Confirmations.* The write asks once per warning of the plan, in the service's sentence,
  which names the number, and then once more with what will be written, that nothing
  changes before a restart, how it is taken back and what to do if Windows does not come
  back. Declining any of them sends nothing. The acknowledged warnings are named in the
  request. A plan with a warning this version does not know cannot be written from it.
  The proof, the removal, the removal of another program's values and switching "allow"
  on each ask once. "No" is the default button everywhere.
- *Limit sliders.* The Tuning card has a row for each limit the service lists: power
  limit, the current limits, the platform power budget. A slider offers the minimum, the
  maximum, the ceiling and the grid between them. Apply sends the sliders that were moved,
  in one apply; what was applied before to the others stays applied. With a ceiling in
  force the slider runs to it, the stretch above the factory maximum is coloured, and the
  first move into it asks, with the safety warning's words; an answer of "Yes" is
  remembered per control and GPU for as long as the window runs, a "No" is asked again.
  (Since 2026-12-04 the slider moves without a question and Apply asks: "The
  questions", rule 3.)
  A profile stores the temperature limit, what this app has applied and what was moved,
  and its row says what it holds and which value is above the factory maximum.
- *Administrator rights.* The window does not send what it knows will be refused. Without
  elevation, everything on the page that writes, Apply with a value above the factory
  maximum, and applying or marking a raised profile are disabled, with one line that says
  why and the "Restart as administrator" button. Clearing a start mark stays possible.
- *The safeguard.* A `set_aside` incident is said in its own words on the Tuning card,
  with the service's detail and how to bring the limit back.
- *The safety warning* is shown again (warning version 2). Its text did not change: every
  sentence of it was still true.
- *Unknown capability ids* are kept and shown by their wire name.

Not seen yet: anything from an elevated window (the write, the proof, keep, remove, the
"allow" switch, a slider above the factory maximum and its question, a raised profile);
the `override` event; the coloured stretch.

*The window takes a firmware image (built 2026-11-26, against fakes; not seen in the real
window).* Until then only `gputuner override image` could hand one over, so a user of the
window alone never got a map.

- *The button* (since 2026-12-03 under the page's Details, and at the main level only
  when the read from the driver is not possible or has failed) sat in the page's
  "Factory values" part, under the image's line: "Give a
  firmware image...", or "Replace the firmware image..." when the service holds one. It
  needs the `override` level like the page's other writes: in a window that is not
  elevated it is off, with the same hint and the same "Restart as administrator".
- *The file* is chosen in Windows' own open-file dialog (filters: "Firmware image files
  (*.rom;*.bin)" and "All files"), read once and whole off the UI thread, never more
  than one byte beyond 2 MiB. A file that cannot be read, is empty or is too long is
  refused on the page before anything is sent. The window does not look inside it.
- *Replacing* asks first, in the state's figures: the image kept now (bytes, the first
  twelve characters of its hash, when it was taken), the file that replaces it, and that
  the service refuses a file that is not this GPU's and then keeps what it has.
  "Replace" and "Cancel", Cancel the default. With none held there is no question.
- *Sending* is the wire as designed: pieces of at most 256 KiB in order on the one
  connection, each with the whole file's size and SHA-256; the page says how many bytes
  have gone and is busy meanwhile; the whole send runs under the page's 20 seconds for a
  write. The last answer's state is shown as every state is, with "The service took the
  firmware image: N bytes." A refusal is the service's own sentence after "Not taken:",
  followed by what stays (the image kept before, or none).
- *One quiet sentence* under the button says what such a file is, that it is needed only
  when the driver does not hand the image over (until 2026-12-03 it said that GPUTuner
  does not read it out of the GPU), and that it must be this GPU's and of the firmware
  version the driver reports. It names no other program and no way of getting one. The sentence that
  sent the user to the command line is gone.
- *Where it is:* `ServiceClient.Image.cs` (`PutFirmwareImageAsync`,
  `SendFirmwareImageAsync`); `OverrideViewModel.Image.cs` and `.ImageText.cs`; the
  chooser behind `IImageFileChooser` (`FirmwareFileChooser` is the real one), so that no
  test opens a dialog. The question uses the budget page's two-answer dialog.
- Tested: 233 and 497 in the window (730). No test image is a file of the repository:
  they are bytes made in memory, or files under the system's temporary folder that the
  test deletes. Looked at in renderings at 704 and 1084 wide: no image, one held, while
  sending, taken, refused, and the question.
- Left open: the dialog and the question were never opened for real; the two size limits
  are written again in C# and only pinned by a test, not checked against the Rust
  constants.

*A reload whose answer is lost and that has ended since (found and closed 2026-11-26).*
`OverrideReloadTests.RemoveAndReloadNowEndsWithTheFactoryValuesAgain` failed once in a
full run: it ran a minute and a half and sent a second `reload_driver`. The cause was in
both clients, not in the test. After a `reload_driver` that was written and whose answer
was lost, each read the state on the next connection and sent the request again unless a
reload was under way. When the reload had already ended by then (the fake's drop of the
connection had discarded the unread answer, and its outcome showed at once), nothing was
under way, so the request went out a second time. The real service would have refused it
(the state is no longer `written` or `removal_pending`), and the user would have read
"Not reloaded" after a reload that worked.

- *The rule now, in the window and on the command line:* after a request that was sent
  and lost, a state with no reload under way and a status other than the one the reload
  was asked in means the reload arrived and has ended. It is not asked for again, there
  is nothing to wait for, and what came of it is said from that state. A status that is
  still `written` or `removal_pending` means the request never arrived, and it is sent
  again, as before. A request that was never written is sent again, as before.
- *Not covered:* `gputuner override reload --yes` by itself reads no state before it
  asks, so it has no status to compare with and sends again as before; the service's
  refusal is then what the user reads. (It reads the state first since 2026-12-02,
  see "The sixth round".)
- Tested: one case each in the window and on the command line with the answer lost and
  the outcome there at the first read, and the rule by itself. 2,253 Rust tests; 233 and
  504 in the window (737).

Left open: the
"allow" switch and the adapter rating each keep their own copy of the machine settings
until the next connection; the `set_aside` line stays for as long as that incident is the
service's last one, also after the profile is kept again; a limit row puts "Now:" on a
line of its own where the temperature row has it beside the slider.

**What a process sees across a reload.** Times are seconds after the restart of the
adapter was asked for.

| At | Seen |
|---|---|
| 0.04 | A process that holds the adapter's display interface open is asked: *query remove*. Windows waits for its answer. It closed NVML, the platform controller's client and NVAPI, freed both libraries and closed its handle in under 0.1 s; *remove pending* followed |
| 0.2 to 0.3 | NVML's enforced limit reads the default. A process that only polls NVML ends at its next call, inside `nvml.dll` |
| 2.0 | *Interface removal* and *instance enumerated*, the first thing a process without a handle is told. The process that only polls NVAPI gets "device not found" and "not initialized" here and nothing worse |
| 2.2 | *Instance started* |
| 3.4 | *Interface arrival*. NVML and NVAPI load and initialise again in the same process and read; the NVAPI-only process reads again with its old handle |
| 5.8 | The enforced limit is back: the platform controller needs a few seconds after the arrival |

- *Closing and opening again in one process works,* for NVML, NVAPI and the platform
  controller's client, in all three processes that did it.
- *Windows asks first,* but only a process that holds a handle to the adapter's display
  interface, which an administrator can open and an ordinary user cannot (access denied).
  A process that closes only when it is told the adapter has gone came through by luck:
  an NVAPI call of its own happened to block through the dangerous time.
- *NVML is what ends a process,* at a call made while the driver is being taken down, not
  after it is back. NVAPI answers with errors there and recovers.
- *The platform controller's packet read as before throughout,* also while the adapter was
  gone: its envelope and target are not the display adapter's to lose.
- The interface arrival, not the instance's start, is when the libraries can be opened.

**The first step of part (d) is built (2026-11-20): the service is meant to survive a restart of its
adapter.** It writes nothing anywhere.

- *The watch* (`gt-platform`, `adapter_watch`) registers with Windows for the display
  adapter interface class and, for each adapter it is given, for a handle to that
  adapter's interface, opened with no access rights. It tells its handler `Stopping`
  inside Windows' own callback, before it closes its handle; `StopCancelled`, `Gone` (once
  per removal) and `Arrived`. It never refuses a removal. Whatever must not be done inside
  a callback (releasing a registration, opening the interface again) is done on a thread
  of the watch's own.
- *Closing* (`GpuBackend::close_within`). The NVIDIA backend waits for the lock every call
  takes, then closes NVML, the platform controller's client and NVAPI in the probe's
  order, and leaves "the graphics adapter is restarting" in their place for every later
  call of every backend that shared them. NVAPI is unloaded and freed now; it never was
  before. `nvml.dll` is still loaded in the process after its shutdown and the free, as it
  was in the probe's processes, which came through.
- *The engine* is marked closed first and then closes its backends. Closed, it takes no
  samples and its watch, hold, override ticks and brake count return at once; every
  request that would write is refused as `unavailable` with "the graphics adapter is
  restarting, so nothing was changed; try again in a moment"; its shutdown writes nothing
  and leaves the journal for the next engine.
- *The service* starts a watch for the adapters behind the engine's GPUs each time an
  engine is taken into use, and says in its log which adapters Windows will ask about
  first. On `Stopping` it closes the engine in use, and any engine a discovery has built
  but not yet handed over, within three seconds, and returns. `Arrived` and
  `StopCancelled` wake the supervisor, which runs discovery at once; the new engine
  replaces the closed one. Before anything is decided from the new engine it waits until
  three seconds have passed since the arrival.
- *As built, where the design does not say:* applied values that went with the driver are
  settled by the new engine's first look at them, within five seconds of its being taken
  into use (dropped; a raised limit set aside and its profile suspect), not by recovery,
  which only looks at what an earlier run left. While the adapter is gone no discovery
  runs on a timer, because opening NVML while the driver goes is what ends the process.
  If no notice of the arrival comes within ten seconds of a close, the supervisor asks
  Windows every five seconds whether the adapter's interface is present, and runs
  discovery when it is. The three-second wait does not cover the engine's own start
  (opening the libraries, a first baseline).

**The second step of part (d) is built (2026-11-20): the reload itself.** Tested against
fakes (1857 Rust tests, 527 C# tests). **The service has not restarted a real adapter
yet,** and no agent ever ran the code that does.

- *The restart* (`gt-platform`, `adapter_restart`) is Windows' device installation call
  with a property change for one device instance in the current hardware profile. Before
  it asks Windows anything it refuses an id that is not a present device of the display
  class. The calls that change something are left out of test builds altogether.
- *The request* `reload_driver` does the sequence's steps 1 to 5 and answers `restarting`
  or `windows_restart_needed`. Its refusals: `not_available` when the override is neither
  `written` nor `removal_pending`, when not exactly one NVIDIA GPU answers, when the
  adapter is not found, when the put-back or the journal fails, and in Safe Mode;
  `unavailable` when a reload is under way, a backend did not close in time, the engine
  is closed or the service is stopping; `gpu_mismatch` when the GPU is not the journal's;
  `internal` when the restart failed before anything was restarted. A restart call that
  reports failure after Windows may already have carried it out is answered `restarting`,
  and the arrival or the thirty seconds decide.
- *The journal* holds the reload's record: when it began, the boot session, the attempt,
  whether it loads or unloads, the client's account, and the service's process. A record
  left by another process means the reload did not end in an orderly way.
- *The decisions* are the table of brief P18-S, as "The service decides from what the
  driver reports" has them. After a reload of this app's every report of the driver goes
  through the check at once, so that the proof's outcome is always recorded: the planned
  change is `on_trial`; nothing moved is `ineffective` with no second restart; anything
  else, a change in part included, is deleted and the adapter restarted once more.
  Without a reload record a driver that loaded the planned values is the first run under
  the override, with its check after two minutes, as at a start of Windows.
- *The thirty seconds* (of time awake, since 2026-12-02) run from Windows' answer until an engine is in use that has the
  journal's GPU and is well: not on the generic backend, not degraded, its firmware
  version and power policies readable. If they pass, the values are deleted through the
  registry alone, the override is closed as `reload_failed`, and the adapter is restarted
  once more; after thirty more seconds nothing further is done. A request causes two
  restarts at most.
- *The hold* is written wherever the driver reports exactly the board power maximum the
  journal wrote and the state is `written`, `on_trial`, `kept` or `removal_pending`, and
  it is written before the decisions as well as after them. (Since 2026-12-02, in
  those four states, also wherever the driver reports any other board power maximum
  above the factory maximum the journal recorded: see "The fourth round".)
- *Whether the driver still holds deleted values* is read from the driver, also at a
  removal: it decides between `removal_pending` and closed. Where it cannot be read, the
  run of Windows decides as before.
- *Command line:* `override reload [--yes]`; `--now` on `override apply` and `override
  remove`; `override apply --proof --now --yes` runs write, reload, check, remove, reload,
  check, and stops with the state and the way back where a step does not end as it
  should. After a reload the command connects again and reads the state once a second
  until the reload is over, for ninety seconds at most. Where the state said "restart of
  Windows" it says that the driver has to load again and gives both ways. A reload that
  does not end where it was meant to is exit code 1.

**The third step of part (d) is built (2026-11-25): the window reloads the driver.**
Tested against fakes (574 C# tests). **Not yet seen in the real window,** elevated or not:
the builder's one look was interrupted at the safety warning, and the page's layouts were
looked at as the layout tests render them.

- *Now, or at the next restart.* The last question of a write, of a removal and of the
  proof has three answers, in a dialog of the window's own: now, at the next restart of
  Windows, or cancel, which is the default and what Enter, Esc and the close box give.
  The text says what a reload does and names the GPU's utilisation when it is not idle;
  that a reload is not taken back but the values are; and what to do if the screen does
  not come back. The questions for a plan's warnings come before it, unchanged.
- *The reload button.* While values are written and not loaded, or deleted and still
  held by the driver, the page has "Reload the graphics driver now...", with one question.
- *The wait* lives in the view model and outlasts the connection. After `restarting` the
  page says that the driver is being reloaded and that the window reconnects by itself;
  it reads the state once a second while connected, looks at every state that arrives, and
  says what came of the reload when the state no longer carries the reload's beginning.
  After ninety seconds it stops waiting and says so. `windows_restart_needed` is said at
  once.
- *The window during its own reload* shows one calm line in place of "the service is not
  running", and connects again every second.
- *The proof as one button:* write, reload, wait, remove, reload, wait, with a line per
  step; where a step does not end as it should it stops and says the state and that
  "Remove..." takes the value away.
- *A step after a reload* goes out on the connection the window has then, and is tried
  again on the next one for ten seconds when it was lost before an answer; a reload is
  sent again only if the state read first does not say that one is under way.
- The sentences for `written` and `removal_pending` give both ways of loading the driver.

**Not known until it is tried on hardware.**

- Whether the driver rounds limits. (That it accepts the three policy buffers as the spec
  describes them, and what a read costs, is known since 2026-11-14; see "Power policies".)
- Whether other machines number and describe their policies in a way the roles fit. The
  compatibility report carries the table so that this can be seen.
- Whether every policy the driver reports appears unchanged in the firmware image. The
  reconciliation is strict. If real hardware has honest exceptions, the rule is changed
  here, with the evidence.
- Whether a value that names the firmware version is honoured, and in which byte order. The
  proof finds out. A value with zeros for the version is never the fallback.
- Whether the driver reads values past a gap in the numbering.
- Whether raising the maximum alone is enough. On a laptop with a platform controller the
  GPU may stay at the controller's own target, or the controller may go by the rated value.
  The old app wrote the maximum alone first and added the default and the rated value almost
  four hours later; why is not recorded. The fields are tried in this order, each with the
  owner's agreement: the maximum alone; then the rated value with it; the power default
  last, and only by a change to this contract, because a raised default is in force before
  the service can watch it.
- Whether a policy write to `total_board_power` holds on a laptop whose platform controller
  owns the GPU's limit, and what makes that controller replace its values (a change of power
  source, the Windows power mode, sleep, the manufacturer's control centre).
- Whether the current limits can be raised at run time once their ceilings are up.
- What a driver update does to the values in the key, and what Fast Startup does (the
  driver does not load again, so a ceiling written before it stays `written`).
- What the rest of the platform controller's packet means, the values at 0x30 and 0x34
  included; whether the envelope goes back to the platform's own value at a restart; and
  whether opening the controller works when the service starts with Windows. (It works for
  LocalSystem when the service is started in a running Windows: seen on 2026-11-14.)

**The owner's decisions** (2026-11-14).

2. *Before validation exists:* a ceiling may be raised only behind the machine's "allow
   unvalidated overrides" switch. (Validation exists; the switch is gone since 2026-12-22.)
3. *The platform controller:* to be reached; it is a key feature. In a way that survives
   driver updates as far as possible. The old-app spec's byte patterns for it came from the
   other project and are not used. The vendor's own library may be examined to find the way.
   The examination found function ids that open it, so nothing unexported is called.
4. *Bounds:* no hard cap. Soft limits that warn and need acknowledging, at 1.5 times the
   factory maximum and at the power adapter, and a total draw limit that the user can set
   below the adapter's rating.
5. *Fields and start-up:* how the values are applied is free; the two requirements under
   "What the user must find true" are not. The design answers them with the maximum only,
   the limit brought back by the service at every start, and the safeguard.
6. *The new kinds of write:* approved. `romOverride` values in the display adapter's driver
   key with their offline removal by the command line, and the service's registration for
   Safe Mode.
7. *Sources:* NVIDIA's open-gpu-doc is named among the allowed sources.
8. *Milestone 2 slice 2* is finished and committed first. This section's slices follow it.
9. *The old app's leftover journal:* a note only. With no override values in the key it no
   longer makes a baseline untrusted; values that are present still do.

### What is still open in the override and the adapter budget (audit of 2026-11-27)

On 2026-11-27 the owner was told that these two features had nothing left that could
be built without the machine under load or a decision. **That was wrong.** A reader
who had not written the code then went through every "left open", "not seen" and
"not built" in this document about the two features and checked each against the
later sections and the code. What follows is that reader's list. Two of its points
have been confirmed in the code since (marked); **the others are a report, not yet
checked**, and each is to be checked before it is built.

*Can be built against fakes, and worth it, in the audit's order of value:*

1. **A partly removed override** (confirmed). When one of the values this app wrote
   is gone from the driver's key, the state is `removed_externally`, and removing then
   only closes the journal: the values that are still this app's own, byte for byte,
   stay in the key, count as somebody else's from then on (so nothing can be written
   until `remove_foreign_override`), and a raised maximum the driver still holds is
   not held down. **Decided by the owner (2026-11-27): `remove_override` in that
   state deletes the values that are still, byte for byte, what this app wrote;**
   what somebody else changed is left alone and named; the journal records the
   deletion before it is made, as every removal does, and a raised maximum the
   driver may still hold is held down until the driver next loads. Nothing more is
   deleted at start than today: the service does not delete by itself there.
2. *The device's problem code* is not read at start, so the override's rule "its
   device reports a problem" is half built.
3. **The CPU's cap where Windows lacks one class's setting** (confirmed). The cap reads
   as unavailable when the setting "maximum processor frequency" is missing for any one
   of the three efficiency classes. Listings of Windows 10's power settings from 2017
   show the first two and not the third, so on Windows 10 the cap, by hand or by the
   budget, probably does not work at all. A class Windows has no setting for should
   count as absent.
4. *After `remove_foreign_override`* the answer does not say that the driver has to
   load again, `reload_driver` is refused, and the window says to restart Windows,
   against the rule that nothing needs a restart. (Confirmed in the code.) **Decided
   by the owner (2026-11-27): a reload of the driver is offered there.** After a
   foreign removal in the same run of Windows `reload_driver` is accepted, still
   only from a client that holds `override`; the answer and the state say that a
   reload or a restart is needed, and both clients offer the reload beside the
   restart.
5. *A stop of the service before its first discovery* puts no cap back. (Checked: it
   matters only when an earlier run was killed with a cap set and this run stops
   before it has found the hardware; the next full start puts it back. Minor.)
6. *The safeguard's battery part* tries a failed put-back again only at the guard's
   next proof, and the budget page says nothing of a setting aside.
7. *An independent review* of the governor and the guard as code a client can drive,
   of the vendor interface's writes and of the firmware map's encoder: owed since the
   security review.
8. *A shutdown of Windows within the two minutes* after a write for the next restart
   is not settled as an orderly stop; `Profile::can_apply_at_start` says yes for a
   raised profile although the service refuses the mark.
9. *On the wire:* the guard has no status for the minute in which it settles, and
   "no sustained limit fits" cannot be told from "a GPU's limit is not known".
10. *A test* that a reload is accepted after an override was closed as `unexpected`
    following a driver load this app did not make (the code appears to allow it).

Also: two tests that fail now and then under load (`supervisor::reload_tests`,
`applied::start_up_tests`), and about twenty small leftovers the audit judged
negligible.

*Choices that are the owner's:* whether a first baseline is marked when the firmware
map does not reconcile, or waits for a second run of Windows; whether the power limit
through NVIDIA's management library (desktop cards) is built against fakes now or
waits for such a card; when validation (milestone 3) replaces the "allow unvalidated
overrides" switch (it did on 2026-12-22); whether the budget ever lowers a GPU's limit (`cpu_first`, a fixed
split, an idle GPU's limit) or stays with the CPU's cap; whether the platform's
envelope is dropped as a lever of the budget.

*Needs a real machine, and shows whether the software does what it is designed to do* (in the
audit's order of value):

1. The CPU's cap across a change of power plan, a change of mode in the maker's
   control centre, a service that is killed and a restart of Windows. No load; it
   lowers a limit and puts it back; killing the service needs an administrator.
2. "Shut down" with fast start-up and a kept raised profile marked for start: does it
   reach the service as a shutdown, and count as a new run of Windows?
3. A reset of the driver while a raised limit is applied: it should be set aside.
4. A real Safe Mode with a written value in the key: it should be deleted.
5. A calibration that is cancelled, ended by the cable, or refused; a reserve typed
   by hand.
6. The budget page and the firmware image's dialog in the real, elevated window.
7. Raised current ceilings applied; a reload under GPU load; "at the next restart"
   in the dialog; a driver update with a kept ceiling.

Several of these write the driver's key, raise a limit or restart the adapter, and
the rule for such tests stands: the owner is told exactly what is written and how it
is put back, and agrees, before each.

### Built from that list (2026-11-27)

Everything below is built and tested against fakes. **None of it has run in the
installed service, on a real driver's key, or on a Windows 10.** Each point of the
audit was first checked against the code by the builder who took it; where the audit
was wrong, that is said. Where an earlier section of this document says "left open"
about one of these, this section is the newer word.

**The override.**

- *Remove when the override is partly gone* (item 1, as the owner decided). In the state
  `removed_externally`, `remove_override` now takes the ordinary path: what is applied
  and raised is put back first, the journal records the deletion as owed, the values in
  the key that are still byte for byte what the journal wrote are deleted and the key
  is read back. The journal is closed as `removed_externally` with what was found, what
  the user then had deleted and what was left alone because somebody else changed it;
  when the driver may have loaded the deleted values in this run of Windows the state
  is `removal_pending`, the hold applies, and a reload or a restart ends it. The same
  holds after a start that already closed the journal: while a value it names is still
  in the key as written, the state stays `removed_externally`, those values are marked
  as this app's own, and Remove deletes them. **At start nothing more is deleted than
  before.** `apply_override` in that state now answers "remove it first" where it used
  to close the journal and leave the values to become somebody else's.
- *Found on the way, and fixed.* The ordinary removal did not record the deletion as
  owed before deleting, although this document says every removal does; it does now,
  and a start looks at what is owed before it judges a journal `removed_externally`,
  so a removal that failed part-way is finished and not taken for somebody else's. And
  a journal closed as `removed` with a deletion made after the driver may have loaded
  the values read `none`; it reads `removal_pending` now, as every such closing does
  except `reload_failed`.
- *A reload after `remove_foreign_override`* (item 4, as the owner decided). After the
  deletion the service checks whether anything is still held: the key holds no
  override value and the driver reports every policy's minimum, default and maximum
  as the firmware image's map holds them. If not, the answer says `load_needed`, and,
  where no override of this app's own is open, pending or owed, the removal gets a
  journal entry of its own (closing `foreign_removed`: nothing written by this app,
  the deleted values named, deleted after the driver may have loaded them). The state
  is then `removal_pending`, and the existing "let go" reload is accepted, from a
  client that holds `override` as before. After the adapter is back: at the map's
  factory values, settled; still held, the record closes and the state says that a
  restart of Windows is needed after all; **where it cannot be checked (no image, no
  map, a key that cannot be read) the record closes and nothing is claimed**, never
  "back at factory". The state carries `foreign_removed` and the answer `load_needed`
  (both absent from an older service, which both clients read as "restart Windows").
  Both clients offer the reload with its usual warning. Beside an own override that is
  open, partly removed or pending, nothing changes: the words stay "restart Windows".
- *The device's problem code* (item 2). The service reads each matched adapter's
  status from Windows' configuration manager (`CM_Get_DevNode_Status`; a read of the
  device tree's record that asks nothing of the device). A known problem counts at
  start exactly as "missing" and "degraded" do in the table under "At start": not yet
  kept, once discovery has had its minute, the values are deleted and the override
  closed as `removed_at_start`, with the code in the record ("code 43
  (CM_PROB_FAILED_POST_START)"). A status that cannot be read, and a GPU that cannot
  be matched to one adapter, are not a problem. Only the flag `DN_HAS_PROBLEM` counts;
  a device's power state is not part of it, so a GPU that Windows has merely switched
  off is not taken for one with a problem (Microsoft's pages do not say this in so
  many words; no switched-off device could be looked at here). Left open: every
  problem code counts, also those that only say Windows wants a restart after a
  driver was installed.
- *A shutdown of Windows inside the two minutes* (item 8). **At a shutdown of Windows,
  and at no other stop,** the record of a first run under an override that is still
  before its check is settled, and so is a reload whose check has passed and that is
  still inside its two minutes: the next start begins the first run again, with its
  check, instead of deleting the values as `removed_at_start`. Not at a stop of the
  service alone, although the builder first made it so: an override's values stay in
  force with the driver when the service stops, the run of Windows they are tried in
  is not over, and a crash later in it must still be found; a service that starts
  again in the same run finds its record and carries on. So a service that is stopped
  inside the two minutes and not started again before Windows shuts down still loses
  the override at the next start, on the safe side.
- *A raised profile marked for start* (item 8): no fault in the rule. The profile's
  own flag is worked out from the kinds of controls, the service enforces the stricter
  rule (kept, and the `override` level), and the command line tells the two refusals
  apart by reading the controls. Two comments said otherwise and were corrected.
- *A reload after an override closed as `unexpected`* (item 10): accepted, as the audit
  read it, and pinned by a test. **Found by that test and left open:** the hold keeps
  a raised maximum down only when the driver reports exactly the board power maximum
  this app wrote; a driver load this app did not make that leaves another raised
  maximum is not held until the reload.
- Left open by these: Safe Mode, the offline removal and uninstall act on open journals
  only, so they do not delete what a closed, partly removed journal still names;
  reports and baselines still count such values as an outside modification; an entry
  for a foreign removal replaces an older closed journal of the GPU (its proof is kept
  elsewhere); an older build cannot read a journal with the new closing and would say
  `unknown`.

**The CPU's cap and the adapter budget.**

- *A class Windows has no setting for is absent* (item 3). Windows answers "file not
  found" (2) for a power setting it does not define; Microsoft's pages name no code, so
  this was found by reading a setting id that no Windows defines and is pinned by a test
  that only reads. A plan that does not exist answers the same, so a class counts as
  absent only when both its mains and its battery read answer so and the plan is among the
  machine's plans; every other failure stays a failure. The cap then works on the classes
  that are there: the write, the read-back, the watch's "somebody else changed it", every
  put-back, a plan change and the budget's and the calibration's cap never write an absent
  class and never expect a value from it. Without class 0 the cap is `unavailable` and
  says why. The journal's form is unchanged; an earlier build's three numbers are read and
  an absent class is never written from them. The state carries `absent_classes` (empty
  from an older service), and the command line says "class 2: not on this Windows", never
  "no cap".
- *The battery's part of the safeguard tries again* (item 6). A setting aside that is
  owed stays owed until a try leaves nothing raised applied, and is tried after every
  system sample, also with the budget switched off since, bounded as the watch's look
  is and skipped while another change runs. A failure is logged once for each cause.
- *The budget says a setting aside* (item 6): the guard's state carries
  `battery_aside` (when, which GPUs, whether it is put back), `gputuner budget show`
  has a line for it and the window's drain guard card a sentence, shown as a caution
  while the put-back has not succeeded. The window names the GPU by its id there.
- *Two things the wire could not say* (item 9). While the guard settles its resting
  voltage the state carries `settling_until_unix_s`; the status stays `watching`,
  because an older command line reads the status strictly and would fail on a fifth.
  And `fitting_none` says why no sustained limit is given: nothing is left for the
  CPU, a GPU's limit is not known, or the allowance is not known. Both clients say
  which; with an older service they keep their old words.

**Not built:** a cap put back at a stop before the first discovery (item 5; minor, see
there) and the small leftovers the audit called negligible. The independent review
(item 7) and the tests that failed now and then were done the same day: see "The
second review" after "The security review of the service as built".

Tests: 2,437 Rust tests (5 ignored) and 259 and 536 in the window (795), run together after all three builders had finished.

## Build order

Each milestone leaves something that can be run and judged.

1. **Read-only foundation.** Built (2026-11-11). Follow-ups that still write nothing to hardware: battery and
   adapter telemetry (built), service install and the service's life as a LocalSystem service (built), AMD and
   Intel vendor backends, the move to the .NET 10 and MSVC toolchains, and:
   - *Idle GPU.* (Built: "The idle GPU".) The
     sampler must not keep a powered-down discrete GPU awake when no client is subscribed.
   - *Discovery on events.* Repeat discovery on device-change and resume notifications,
     not only on a timer while degraded. The service has to stop calling the vendor's libraries when the display
     adapter goes away and open them again when it is back. Owed before any public
     release, and before this app ever restarts the adapter itself. (Built 2026-11-20, for display adapters: see "The first step of part (d) is built".
     Resume from sleep is not covered by it.)
   - *Pipe fairness.* A limit per account and slots kept for administrators. (Built
     2026-11-27: see "The slots are shared" under "IPC".)
   - *Baseline key.* One source for the driver version in the key on every backend.
   - *Stable ids* for GPUs on the generic backend. (Since 2026-12-02 the id no longer
     depends on which GPU drives the primary display; two GPUs of one model are still
     told apart by their order. See "The sixth round".)
   - *Client verification of the service program* beyond the pipe's owner, a pinned hash
     of the service program, code signing, and loading the programs' own imports from the
     system directory only (needs the MSVC toolchain).
   - *An independent security review* of the trust check and of the service's start,
     stop and pipe code as built. The design was reviewed before it was written; the
     code has only been read by its authors. Owed before any public release. (Made on
     2026-11-27: see "The security review of the service as built" at the end of "The
     service at run time".)
2. **Core tuning with crash-safe apply.** Power limit, GPU temperature limit
   (reduce-only), V/F curve editor, memory clock offset, fan control, profiles and the
   boot guard.
3. **Validation.** Scored run, stability run, thermal soak (which flags battery assist),
   frame-time measurement, and results stored on the profile.
4. **Laptop features.** Platform power budget, CPU power limits and CPU temperature
   limit (reduce-only; both need the privileged component), adapter budget enforcement
   (clamp and drain guard), and switching profiles on AC versus battery. (As built by
   2026-12-02: the CPU is limited through the power plan's maximum frequency, which
   needs no privileged component, and the cap, the clamp and the drain guard are
   built. The CPU temperature limit stays out of reach. Switching profiles on AC
   versus battery is built since 2026-12-22, against fakes: "Milestone 4: a profile for each power
   source".)
5. **Overlay.** Layouts, frame times, then a window over the game or drawing inside it, by the owner's choice.
   (Built as a window over the game on 2026-12-22, against fakes: "Milestone 5: the overlay".
   Drawing inside the game is open.)
6. **Beyond factory limits.** The power-ceiling override and raised amperage limits
   (with the adapter-budget warning), the auto-tuner, and XBAR if testing shows a gain.
   (The auto-tuner's search, its command and its page are built since 2026-12-23, the memory clock
   with them: "Milestone 6: the auto-tuner".)

What the planning notes of 2026-11-10 have and nothing here built or decided against (checked against the code on 2026-12-24):

- *The history page:* built since, see "The history page" under "Sampling".
- *A profile for each game,* applied when it starts and put back when it ends.
- *A frame rate limit* in a profile, through the driver's own limiter. That setting outlasts a restart of Windows, so it needs
  a way back that does too.
- *An icon in the notification area,* and keyboard shortcuts for profiles: built since, see "The tray icon and profile shortcuts".
- *Readings written to a file.*
- *The crossbar clock (XBAR):* a test of whether it gains anything, before any control for it.

Open questions that block later milestones:

- Which privileged kernel component reads and sets CPU limits (milestone 4). Bundling
  someone else's signed driver is the owner's decision. **Decided on 2026-11-25: none.**
  The CPU is capped through Windows' own processor settings and read through Windows'
  energy meter; see "The CPU's lever" under "Adapter power budget". The CPU temperature
  limit stays out of reach without such a component and is not built.
- How laptop fans can be driven (milestone 4). It needs the privileged component above and
  a source for that map which the provenance rules allow: manufacturer documentation, or a
  description of the interface written by the owner. **Decided on 2026-12-08: desktop
  cards only, for the time being.** The owner: "I'd just make it work on desktops as you
  suggested for the time being." Fans are driven where the GPU itself reports them,
  through the vendor's driver interface, as the controls table of milestone 2 has it; a
  laptop's fans stay out. The source of the map is no longer the obstacle (see the owner's
  decision under "Provenance rules"). See "Laptop fans" under milestone 2.
- The laptop power-budget module and the power-ceiling override. Their design is in
  "Milestones 4 and 6" above (2026-11-14, from requirements; spec pages 9 to 18 were read
  for behaviour and interface facts only). Its first two slices, which only read, are
  built (2026-11-14 and 2026-11-18); the slices that write follow, each with its own live
  test. (They are built: the override, the CPU's cap, the clamp and the guard all write.)

- Install ran all eight steps on its first real run. The registration, the failure
  actions and both folders' owners and DACLs are as this document says.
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
  the NVAPI SDK, NVIDIA's open-gpu-doc, Intel IGCL, AMD ADLX, Microsoft Learn), and the
  old-app spec as a
  description of behaviour and of vendor interface facts (function ids, buffer sizes).
- The power-ceiling override is the part that held the derived code. Its design must
  come from requirements; milestone 1 only *detects* an existing override.
- The vendor's own libraries on the machine may be examined, disassembly included, to
  establish interface facts: where an entry point is, what a call expects, what makes it
  answer (owner, 2026-11-14, for reaching the platform controller). What is learned is
  written into this document as facts. No code is copied from them, and this does not extend
  to other vendors' or manufacturers' software without a decision of its own.
- That decision (owner, 2026-12-08, asked about a laptop's fan controller): "Examining
  software to help implement features is fine when necessary." So a manufacturer's or
  another vendor's own software on the machine (a laptop maker's control program and its
  driver, for instance) may be examined in the same way, where a feature cannot be built
  otherwise. The same holds as for the vendor's libraries: only interface facts are
  taken, they are written into this document, and no code is copied. The first rule
  stands as it is: the source of other tuning, overclocking or monitoring tools, and of
  wrappers around vendor APIs, is not opened. (That last sentence is the lead's reading:
  the owner spoke of a manufacturer's software and was not asked about those tools.)
- The byte patterns in the old-app spec that locate code inside the vendor's library came
  from the other project (owner, 2026-11-14). They are not used.
- Dependencies: MIT, Apache-2.0, BSD or Zlib licences only, from crates.io or NuGet,
  kept to a short list recorded in `docs/DEPENDENCIES.md` with the reason for each.

## Testing

### Compilers that get it wrong

The service writes to hardware, so what the optimiser makes of correct code is part of what has to be
checked. (Since 2026-12-21; how it was found is under "Milestone 3: validation".) Known faults that a build of
this project could meet, each tried with its reporter's own program, a close copy of it or that of a duplicate
report:

| Fault | In | What it does | Here |
|---|---|---|---|
| rust-lang/rust#163728 | Before Rust 1.100.0 | A clamp behind a branch loses a bound | `rust-version = "1.100"`: Cargo refuses an older compiler |
| rust-lang/rust#165528 | Since Rust 1.99.0 (LLVM 23), open | A comparison in a loop, or a `flatten` of two options, takes a wrong branch ("DFA jump threading") | That step is switched off in `.cargo/config.toml`, as it was by default before LLVM 23 |
| rust-lang/rust#166733 | Since LLVM 22, open | A pair of floats loses one half | Reported for level 3 only: the release profile uses level 2. Its program did not fail here at either |
| rust-lang/rust#166505 | Since Rust 1.95; fixed upstream, still in 1.100.1 | The lesser of a `NonZero` that may be missing and another comes out as there | No such code here: `NonZero` is used for one capacity and one count, never with `min` |
| rust-lang/rust#167560 | In 1.100.1, open | A number whose low byte is replaced by a byte read from the address the number gives loses its upper part | No such code here: the optimised intermediate code of every crate was searched, and the search finds the reporter's program |

- `crates/gt-core/tests/compiler.rs` holds one small case for each of the first two. In an
  optimised build the second fails when the option in `.cargo/config.toml` is missing, which is
  the case for whoever sets a `RUSTFLAGS` of their own.
- *Before every pack* the whole suite runs in the optimised build as well:
  `cargo test --release --workspace -- --skip live_status`. On 2026-12-21, Rust 1.100.1: 3,153
  tests, in the ordinary and in the optimised build.
- A new Rust is taken on purpose, not by the way: its open reports labelled `I-miscompile` are
  read first, and the table above is brought up to date.
- Rust's own library comes compiled, by the same LLVM and without the option above. Nothing here
  can change that.

### What is tested

- `gt-core`: unit tests for every decoder and every rule above, using recorded byte
  buffers and JSON fixtures. No hardware needed.
- Backends: a `probe` example per backend that dumps what it reads.
- Protocol: schema round-trip tests in both languages.
- End to end: service in `--console` mode, CLI `status` and `monitor`, then the window.
- Service install: the install, uninstall, start and stop steps are tested against a fake
  service control manager and temporary folders. Tests only ever query the real service
  control manager; they never create, change, start, stop or delete a service, and never
  write under `\ProgramData` or the Program Files folder. The run as LocalSystem is done
  by the owner from an administrator terminal and then checked through `status`.
