# GPUTuner architecture

This is the build contract. Code and this file must agree; change both together.

## Product

A Windows GPU tuning app, laptop-first, for public release. NVIDIA is first-class.
AMD and Intel GPUs get every feature that is viable on them; the rest is shown as
unavailable, never hidden failures. Open source, with a no-warranty notice; the
packaged installer is sold.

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

*Open, the owner's to decide.*

- *The licence.* The repository has none (read 2026-12-06), which gives a reader no
  right to build, change or pass on the code. Which licence decides whether others may
  give away installers of their own: a permissive or copyleft licence allows it; a
  licence that allows building for one's own use and forbids passing on built programs
  does not, and is then "source available" rather than open source as the term is
  usually defined.
- *Notices.* The installer carries .NET, WPF and the Rust crates in built form. Their
  licences (MIT, Apache-2.0, BSD, Zlib) allow selling and ask that their notices go
  with what is passed on. No notices file is made or installed yet.
- *Signing* weighs more for a file people pay for: unsigned, Windows names no
  publisher and warns about the download.
- *Where it is sold*, and how a buyer gets updates.

It is for a large audience and many machines, not for the one it is developed on (owner,
2026-11-26): a rule or a figure that rests on the development laptop's readings is said
to be so, and is given a form that carries to other machines. It supports Windows 10 and
Windows 11; the adapter budget needs the CPU's energy meter, which Windows 11 provides
and Windows 10 usually does not.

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
  gt-load/                 gputuner-load.exe: the shaders, their known answers and the run.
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
| Machine state: the baselines, the machine settings, the service log, the profiles and the record of the start-up apply, the tuning journal, the override's journals, proofs and firmware images, the CPU cap's journal, the budget's numbers, the record of confirmed writes | Data folder: `\ProgramData\GPUTuner2\` on the Windows volume | SYSTEM and Administrators only. Everyone else reaches the data through the service. |
| Installed programs: the service, the command line and, since 2026-11-28, the window (`gputuner-window.exe`, one file) | Program folder: `GPUTuner2` in the Program Files folder | SYSTEM and Administrators write; Users may list the folder and read and run `gputuner.exe` and `gputuner-window.exe`; of `gputuner-service.exe` they may read the attributes and security and nothing more (since 2026-11-27, see "What ordinary users may do in the program folder") |
| The programs of a build before it is installed | Staging folder: `GPUTuner2-staged` beside the program folder, made by `service stage` | SYSTEM and Administrators only; Users can see that it is there and judge it, and nothing more |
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
- *Left open:* a lock file left behind by an older build keeps its old list until it
  is removed; a list that is not protected but grants no more than the rule is left
  as it is; on a machine where ordinary users were deliberately denied the right to
  pass through folders they cannot enter, nothing changes, since the folder still
  grants it. **Nothing of this has run elevated or against a real install:** the next
  `service install` on the development laptop is the first, and should say that it
  narrowed the program folder's list.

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
| Installed programs | `gputuner-service.exe`, `gputuner.exe`, since 2026-12-06 `gputuner-remove.exe`, and, since 2026-11-28, `gputuner-window.exe` (since 2026-12-06 with its five libraries) in the program folder |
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

*The first other machine (owner, 2026-12-06):* a laptop with an Intel Core Ultra 9
275HX and an RTX 5080, "a good way to ensure it works on 50 series, and potentially a
different driver, in addition to feedback about the UI". What the lead asks of it: the
compatibility report exported from the window (it holds the machine's maker, model,
BIOS and Windows versions, the processor, and each GPU with what it can do; no serial
number, user name or computer name), and nothing raised above a factory maximum, which
has been done on the development laptop only.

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
| Nothing installed | Install GPUTuner *version*? | "Adds the GPUTuner app and a service that starts with Windows." "It comes without warranty. Changing power limits is at your own risk." | Install, Cancel |
| A service program is in the program folder | Update GPUTuner to *version*? | "GPUTuner is already installed. Your settings and profiles are kept." and the warranty line | Update, Cancel |
| While it works | Installing GPUTuner | a moving bar | Close, greyed out: a task dialog cannot be without a button |
| Done | GPUTuner is installed | "Open it from the Start menu." | Close; since the second slice, with a window: the line is "It is also in the Start menu." and the buttons are Open GPUTuner (the default), Close |
| Failed | GPUTuner was not installed | "The details say what was changed and what was not." | Copy details, Close |

"More details" of the question: where the programs and the data go, that the service
runs as SYSTEM and also starts in Safe Mode, the command that removes it all (since
the second slice: that removal is under Windows' "Installed apps", and the command as
the second way). Of the end: install's own output, word for word (since 2026-12-08
on a failure only; see "No log on a page that reports success").

*What it cannot close.* The setup is started, with administrator rights, from a folder
the person's own account can write (Downloads): the first install's position, as
"A program cannot vouch for the folder it was itself started from" describes it. What
is done about it: the libraries the setup names in its import table are held to a list
that a test reads from the built file; the payload is in the image. The list: `ntdll`,
API sets, the names Windows is configured to treat as known (the values of
`Session Manager\KnownDLLs`: `kernel32`, `advapi32`, `user32`, `gdi32`, `shell32`,
`ole32`, `combase`, `oleaut32` and the like), and `bcryptprimitives`, which Rust's own
runtime names and which is not on that list (on the development machine, Windows 11
26H2, a known library imports it, so Windows holds it as known too; read on
2026-12-06 from the registry and the import tables, not from Windows' own directory of
known libraries). Every other library is loaded at run time, after step 1, from the
system folder: the one that draws the dialog (`comctl32`, version 6 through the
manifest) and the one that decompresses (`cabinet`). SHA-256 is the setup's own few
lines, written from the standard, because Windows' (`bcrypt`) is not a known library.
What stays open until the setup is signed: a library planted beside it
under a name Windows resolves before the setup's first instruction, and a setup that
was wrong before it was downloaded. Unsigned, it is also met by SmartScreen's warning
and by "Unknown publisher" in Windows' prompt.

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
ignored) and 1,106 window tests pass. The lead ran three things for real, none
elevated: the preview of the dialog; the new command line's `service status` and
`status --direct`; the same `service status` under the environment the setup gives
install. The setup itself only the owner can start; that run is below, and was
the first time install was started from the unpack folder, the first Start menu
shortcut, and the first install of a window that carries .NET.

*The file.* `local\setup\GPUTuner-Setup.exe`, 57,002,845 bytes, from the build of
2026-12-06 13:55 (eight files, 153 MB; the payload is 56 MB). The payload lies in it
whole and once; the file passes the test of its import table and its manifest.
How it is made: publish the window; copy the eight files into an empty folder (the
window as `gputuner-window.exe`); `gputuner-pack --from <folder> --out <payload>`;
build `gt-setup` with the feature `payload` and `GPUTUNER_SETUP_PAYLOAD` set; run the
image test on the result with `GT_SETUP_VERIFY_IMAGE` set. The pack tool prints the
last two commands.

*The owner's run (2026-12-06, 17:15): "It worked".* The owner started that file on the
development machine, over the build installed that morning. Read afterwards through
the installed command line and the folders: the service runs and is the one answering
the pipe; the program folder holds the eight files, which are the build's (compared by
SHA-256, the service program apart, which ordinary users cannot read); the five
libraries pass the file check; the shortcut is in the Start menu; no unpack folder is
left beside the program folder. So install does take the unpack folder as its source
and runs under the nine variables. Not seen by this run: a first install on a machine
without GPUTuner, a machine without .NET, a failure and its page, and Windows'
warning for a downloaded file.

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
   environment, which a program without rights can set for a later elevated one: the
   rule the data folder already follows was not followed. Install would have written
   the shortcut, and uninstall deleted it, wherever such a program pointed. Now the
   folder is `\ProgramData\Microsoft\Windows\Start Menu\Programs` on the Windows
   volume, built without the environment (`dirs::common_start_menu_programs`). The
   three folders above the last pass the check of a parent. The last one has a rule of
   its own: a real folder, owned by SYSTEM, Administrators or TrustedInstaller, in
   which no other account may add an entry or change the folder's security (rights
   mask `0x500C0116`). Rights to delete are tolerated there and only there: **on the
   development machine Windows' own folder lets the signed-in user delete entries in
   it** (read 2026-12-06), so "only administrators can write there" was not true
   either. An account that can delete and cannot add can take the shortcut away and
   put nothing in its place.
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

- *An older shortcut of the same name.* If the old app ever put `GPUTuner.lnk` into
  the all-users Start menu, install overwrites it and uninstall removes it. There is
  none on the development machine; the owner has been asked.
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
2. The program folder, located as the setup locates it, must pass the trust check and
   hold a `gputuner.exe` that passes the file check. Otherwise it says that GPUTuner
   is not installed there, or what is wrong, and ends.
3. The question.
4. `"<program folder>\gputuner.exe" service uninstall --at-restart` is started with no
   console window, under the nine variables, its output kept, for up to ten minutes.
5. The result. Exit code 0 when uninstall's was, 1 when it failed, 2 when the person
   cancelled.

| When | Title | Lines | Buttons |
|---|---|---|---|
| The question | Remove GPUTuner? | "Removes the GPUTuner app and its service." "Your settings and profiles are kept." | Remove, Cancel |
| While it works | Removing GPUTuner | a moving bar | Close, greyed out |
| Done | GPUTuner is removed | "Restart Windows to finish." | Close |
| Failed | GPUTuner was not removed | "The details say what was changed and what was not." | Copy details, Close |
| Not installed | GPUTuner is not installed | "There is nothing to remove." | Close |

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
- `gputuner-setup-preview --finish <folder>` does this part without an install. Tried with it on
  a desktop that is never shown (`local/analysis/setup/`): one, two and three real windows
  closed and the dialog ended itself within half a second.
- The remove program does not close the app; nobody asked for it.

*A version on the files.* The setup and the remove program carry a version resource:
the workspace's version, the product name GPUTuner, the company name Fiztba, and a
description that Windows shows in its prompt ("GPUTuner Setup", "Remove GPUTuner").
No copyright line until the licence is decided. The build script writes the resources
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

*The owner's run of the setup (2026-12-08, 00:18): "It worked".* Over the first
slice's install on the development machine. Read afterwards, without rights: the
service runs and its registration is as install writes it; the program folder holds
the nine files, the four ordinary users can read being the build's by SHA-256 (the
remove program among them); the entry under "Installed apps" is there with the nine
values of the table (`EstimatedSize` 150,718, which is the nine files' 154,334,784
bytes in KiB, rounded up) and status calls it "as install writes it"; no unpack
folder is left; the power-ceiling override is in force as before the update. So step
10 writes the real key. The owner's picture of the last page shows the dial in the
title bar, "It is also in the Start menu." and both buttons. "Open GPUTuner" opened
the window (owner, 2026-12-08: "It did."), so the launch through the desktop's shell
works from the real, elevated setup. Not said, and still to be asked: what Windows'
prompt named the program, and how the entry looks in "Installed apps".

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

*The owner's removal by a click (2026-12-08, 00:40): "Worked".* From "Installed apps"
on the development machine, with the remove program the setup of 00:18 had installed
(the build before "no log on a page that reports success", so its last page still had
the details, which the owner opened). The first real run of the remove program, of
`service uninstall --at-restart` and of the registration with Windows. Uninstall's
exit code was 0. Read afterwards, without rights: no service is registered and
neither Safe Mode key is there; the entry under "Installed apps", the Start menu
shortcut and the staging folder are gone; the display adapter's driver key holds no
`romOverride` value (uninstall deleted the two of the power-ceiling override, which
ends its trial of 2026-11-28); the program folder holds exactly the two files that
were in use, renamed aside (`gputuner.exe.old.1796708451072`,
`gputuner-remove.exe.old.1796708451073`), and Windows' list of pending deletions names
them and then the folder, in that order; the data folder is kept. Uninstall's output
names no CPU cap, so the put-back of a cap that was left behind has still not run for
real. Not seen yet: the restart, after which the two files and the folder must be
gone and the driver holds no override. The older folder
`C:\Program Files\GPUTuner2-staged.untrusted-...` is still there; uninstall does not
know it.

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

*The owner's reinstall (2026-12-08, 01:03), without a restart in between.* With the
setup of 00:57, forty minutes after the removal; Windows had last started on
2026-12-06. Read afterwards, without rights: the service runs and its registration is
as install writes it; the nine files are there, the three an ordinary user can read
being the build's by SHA-256; the entry under "Installed apps" and the shortcut are
there; the two files renamed aside by the removal are gone from the folder. Two things
follow from the missing restart:

- Windows' list of pending deletions still names the two files (no longer there) and
  then the program folder. By Microsoft's documentation of `MoveFileExW` Windows
  removes a registered directory at restart only if it is empty, so the new install
  should stay. Not seen yet: to be read after the next restart.
- The driver still holds the override's values. `gputuner override` says "removal
  pending", the driver key holds none, status says "baseline: MODIFIED - defaults are
  not factory values", and the window's Overview shows "Not at factory state — The
  defaults this GPU reports are not treated as factory values." The owner asked what
  that means: the banner names neither the cause (a removal that waits for the driver
  to load again) nor the way out (restart Windows). Open: say both there.

Seen in the same picture: the window's title bar reads "GPU Tuner", with a space;
everywhere else the name is GPUTuner.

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
  after its checks, shows no page for it, and does not end a read that runs past its
  thirty seconds. With `--details` the read's output stands first in the details.
- *What the lead ran for real:* `gputuner service uninstall --will-reload` from the
  build, without rights, against the installed service, while the owner's removal of
  00:40 was still pending: "Uninstall would reload the graphics driver now: it holds
  GPUTuner's override values on nvidia:2757:0 (NVIDIA GeForce RTX 4090 Laptop GPU)
  (removal_pending)." and exit code 0. And the preview: the question with the warning
  sign and the third line, and both last lines.
- *To be seen at the first real run:* that the warning sign and the wrapped third line
  look right in the real dialog, that the screen comes back, and whether uninstall's
  own last line in a terminal ("Restart Windows: the graphics driver may still
  hold...") stays away after a reload that worked.
- *The file.* `local\setup-p58\GPUTuner-Setup.exe`, 57,561,294 bytes, built 2026-12-08
  01:25 (SHA-256 `b0e8688a...5ec2`); it replaces the file of 00:57 named further up.

*The first removal that reloaded the driver (owner, 2026-12-08, 01:44).* The owner
updated with the setup of 01:25 (the service started at 01:43:52) and removed GPUTuner
from "Installed apps" at once, the driver still holding the override's values from
the removal of 00:40. Their report: "I updated, and uninstalled, but saw no reload
warning, nor noticed a reload occur." Read afterwards, without rights:

- Windows gives 01:44:22 as the last arrival of the NVIDIA adapter (the other display
  adapter's is the start of Windows, 2026-12-06 22:39:43), and the service's start
  type was set to disabled at 01:44:28, which is uninstall's stop: the adapter was
  restarted during the removal, before the stop, as the step has it.
- Read in-process from the build, the driver now reports the maximum of total board
  power as 175.0 W and of board input current as 12.434 A, the firmware's values, with
  Windows not restarted since 2026-12-06. Before, the override's state was
  `removal_pending`.
- No service is registered, the entry under "Installed apps" is gone, the driver key
  holds no `romOverride` value, and the program folder holds the two files of the new
  build that were in use, renamed aside.

So the reload ran and the driver is at the factory values without a restart. Two
things the owner's report leaves open:

- *The warning.* In the remove program one answer decides both the question's line
  with its sign and the option `--reload-driver` (`removal::run`), so a reload is asked
  only after a question that carried the line; what was on the screen cannot be read
  afterwards. The owner went from the update to the removal in 36 seconds. Either the
  line was there and not noticed, which would mean it does not stand out enough on a
  page whose default button is Remove, or it was not drawn. To be watched at the next
  run.
- *The black screen.* The owner noticed none. The line says "the screen goes black
  for a few seconds"; on this machine, at least this once, it did not visibly do so.
  The same sentence is in the window's "Raise the factory maximum?". Open: whether it
  should say "may go black".

Not read: what the last page said, and uninstall's output.

*After it (owner, 2026-12-08, 01:56).* The owner installed again with the same setup,
Windows still not restarted since 2026-12-06: "It looks to be gone, I just never saw
the black screen I usually see when a reload occurs, but maybe I missed it." Read,
without rights: the window's Overview has no banner; status says "baseline: trusted";
the override's state is "it has written no power-ceiling override"; `service uninstall
--will-reload` answers "Uninstall has nothing to reload: the graphics driver holds
none of GPUTuner's override values." with exit code 1; the installed programs are the
build's. So the removal brought the driver back to the factory values without a
restart of Windows, which is what the owner asked for. The owner usually does see the
black screen at a reload, so the sentence stays as it is for now; that it was not seen
this once, and the warning's line neither, stays open for the next removal with an
override loaded.

*The restart after it (owner, 2026-12-08, 02:11).* The first start of Windows since
2026-12-06, with the deletions of both removals still registered: the files renamed
aside (no longer there) and, twice, the program folder, which by then held the install
of 01:55. Read afterwards, without rights: the program folder holds its nine files,
the three an ordinary user can read being the build's by SHA-256; Windows' list of
pending deletions names nothing of GPUTuner's any more; the service was started by
Windows and its registration is as install writes it; the baseline is trusted and no
override is written. So a folder registered for deletion and filled again before the
restart is left alone, as Microsoft's documentation of `MoveFileExW` says, and an
install made between a removal and the restart survives it. The owner started the
window after the restart.

*Why no black screen was seen (owner, 2026-12-08, 03:00).* The owner raised the power
ceiling again from the window and again saw no reload, though Windows gives 03:00:39
as the NVIDIA adapter's last arrival and the override is on trial. Their explanation:
"Earlier when my screen would go blank, my laptop was in dgpu-only mode, it is now in
hybrid, so it's likely just using the igpu while the dgpu driver reloads." Read,
without rights: the built-in panel's parent device is the Intel adapter
(`PCI\VEN_8086&DEV_A788`), not the NVIDIA one. So whether a reload blanks the screen
depends on which adapter drives it: in a hybrid mode, with no display on the NVIDIA
GPU, nothing visible happens. This settles the black screen of the removal of 01:44.
It does not settle the warning's line there, which the owner did not see either.
The sentence "the screen goes black for a few seconds" (the remove program's
question, the window's "Raise the factory maximum?", the command line's texts) was
true only where the NVIDIA GPU drives a screen.

*"May go black" (owner, 2026-12-08: "Yes, change it").* Every text of the product
that said the screen goes black at a reload now says it may: the remove program's
question ("The graphics driver reloads: the screen may go black for a few seconds, and
a running game may close."), the window's two sentences (`ScreenBlackLine`, the
raise's question) and the command line's ("the screen may go black for a moment").
Where an earlier section of this document quotes the old sentence, it quotes what was
built then. 2,882 Rust tests and 1,106 window tests pass with it. The setup is
`local\setup-p58\GPUTuner-Setup.exe`, 57,562,317 bytes, built 2026-12-08 03:07 with a
window published the same night (SHA-256 `f9525ef1...59dc`).

*The warning's line is there (owner, 2026-12-08, 03:05).* With the raise on trial the
owner started the removal from "Installed apps" and sent the picture of the question:
the warning sign, the two lines and the reload's line, Remove and Cancel. "This does
come up when I uninstall, I guess that I just glazed over without fully reading
before, but what was much more noticeable was the lack of the screen going black for
a few seconds." So both points the removal of 01:44 left open are closed. What stays
as a thought, not a fault: a person who glazes over the line is told nothing more
when the screen does not go black.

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

2,883 Rust tests (12 ignored) and 287 + 822 window tests pass. The setup is
`local\setup-p58\GPUTuner-Setup.exe`, 57,519,222 bytes, built 2026-12-08 12:05
(SHA-256 `cf853a89...874c`), with the window of the section above. The owner has not
run it.

*The file.* `local\setup-p58\GPUTuner-Setup.exe`, 57,532,515 bytes, built 2026-12-08
00:57 with both changes above (nine files; SHA-256 `061ab9b8...9763`). The owner's run
of 00:18 and the removal of 00:40 were of the build before them (57,522,060 bytes).
The pack tool does not write over a payload that is
already there; the lead's first repack kept the old one unnoticed, behind a filter on
the tool's output, and was done again.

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

*What the lead ran for real,* none of it elevated: the registry code against a key of
the lead's own account (written, written again over an extra value, deleted; nothing
left); the launch through the desktop's shell with a hidden `cmd.exe /d /c exit`,
before and after the COM security was added; the preview of the dialog, twice (22
page states; the title bar's icon in the second run); the new command line's `service
status` against the installed older build (it names the remove program and the entry
as not there); the version details Windows reads from the setup and the remove
program ("GPUTuner Setup", "Remove GPUTuner", Fiztba, 0.1.0).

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
- *A removal by a click on the development machine* deletes this app's override
  values there, so a raised ceiling has to be set up again afterwards. The owner is
  told before trying it.
- *The settings stay* in the data folder, the CPU limits among them, so an install
  after a removal applies them again.
- The staging folder on the development machine holds an older build of two
  programs, which the new rules call not whole.
- The service's start still does not set an unreadable cap journal aside; only
  uninstall does.
- The icon's dark square is close to a dark taskbar's colour; the dial carries it.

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

*Seen on the development laptop (2026-11-27).* The owner ran `service stage` from the
build's folder and then `service install` from the staging folder, from an
administrator terminal, at 05:20 local time: the first real run of both. Read
afterwards, at 10:05, without rights: the service runs from the program folder as
LocalSystem, serves the pipe and owns it as SYSTEM; the program folder, both programs,
the staging folder and the data folder pass the trust check; the registration is as
install writes it. From five connections opened by one account, the first four were
answered and the fifth was answered `busy` with "this account already has 4
connections open to the service", and the service answered as usual after all five
were closed. The plan's adapter warning reads in tenths of a watt (24.6 W, 27.8 W,
237.4 W). Not seen: the service running on without the pipe's name, the slots kept for
clients that may act, the refusal of a long request (built after that install), and
`service stage --from` by the installed program, which the next upgrade will be.

Not covered by any reviewer, and so still owed: the engine's locking
under many readers; the budget's governor and guard as code that a client can drive;
the vendor interface's writes and the firmware map's encoder; the window's "Restart as
administrator". A review is not a proof: these are the things three careful readers
found in the time they had. (The programs' own import tables, which no reviewer had
covered, were read the same day: see "A program cannot vouch for the folder it was
itself started from" under "Service install".)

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

Tests after all of it: 2,470 Rust tests (5 ignored) and 259 and 536 in the window (795); the release programs and the window are built. Nothing of this has run in the installed service or on real hardware.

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
| The elevated window read and wrote its per-user settings through a folder the same user can redirect, and a huge file ended the window at start | read whole, written always | fixed: an elevated window neither reads nor writes them; any window reads 64 KiB at most and refuses a folder or file that is a link |
| Keep could be pressed seconds after a reload, inside the two minutes in which a failing GPU still costs the override (and a change of 2026-11-27 would have let Keep end that guard) | accepted on trial at once | fixed as the owner decided: **Keep waits until the two minutes after a reload are over.** The refusal and the state (`keep_possible_in_s`) say how long is left, and both clients show it. "Kept" then always means that the override lasted two minutes, as after a restart of Windows |
| An adapter that came back from a reload with a problem code while the vendor's library still answered ended the wait as "well": no check, no guard, no second restart, and a state that said a reload was under way for the rest of the run | the wait did not look at the problem code | fixed: one test of "not well" for the decision at start and for the wait. A check after a reload that could not read the power policies is now owed and tried again, where it was dropped |
| A failure of the call that restarts the adapter was answered "nothing was restarted", although Windows may have stopped the device before the call failed | only an answer that could not be read counted as "may have restarted" | fixed: a failure of that call itself keeps the record and arms the wait |
| The board power the driver reports was counted by the budget without a check; a zero would read as room and keep the guard from seeing the machine near its limit | taken as read | fixed: zero and anything above 2 kW are no reading, and the budget then counts the GPU's limit in force |
| The idle GPU's rule took "no output on any adapter" to tell nothing about displays, which is what the service sees in session 0: in the installed service every GPU would have stayed awake | the device tree was asked only when the graphics interface failed | fixed: where no adapter shows an output, the monitors in the device tree decide. The engines' counters are read only where a GPU could rest, and a read that takes over a quarter of a second counts as failed |
| A profile's name could hold characters that cannot be seen or that reverse text, so two profiles could look alike | only control characters refused | fixed: refused, and names that differ only in such characters are the same name |

*Found on the development laptop, not by a reader.* The staging folder had stopped
passing the trust check: its access list had gained full control for the owner's own
account, which is what File Explorer adds when an administrator opens a folder they
may not enter and chooses "Continue". The two folders of this app that ordinary users
may not enter, the staging and the data folder, are exactly the ones Explorer asks
that for. Refusing such a folder is right: with that entry any program of that user
can add, delete and rename files in it. What followed was not: stage refused until
the folder was removed by hand, and an install over a data folder in that state kept
the baselines and the settings and left everything else behind, the record of what
is applied included. **Decided by the owner:** install carries over every state file
that passes its own check (the folder is still set aside, never repaired in place; a
file a program without elevation planted is owned by that user and fails), and stage
sets an untrusted staging folder aside and makes a fresh one. The refusals and
`status` name the likely cause when the entry that fails is the caller's own. Twelve
kinds of file are carried (the journals of tuning, the CPU's cap and the override,
the profiles and the record of a start-up apply, the budget's numbers, the proofs, the
firmware image and its record, the confirmed writes, the baselines, the settings);
the log, temporary files and saved copies of foreign values stay behind.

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
by itself. **Nothing of this, and nothing since the build of 2026-11-27 05:20, has
run in the installed service.** (Written before the service was read: the next
paragraph found a build of about 2026-11-28 installed, so what was built up to then
has run there.)

*Read from the installed service on 2026-12-02, without rights.* It is a build of
2026-11-28 or just before (it knows `stage --from`, the proof and the reload), and it
holds a real override: the proof passed on the development laptop on 2026-11-28 at
08:07 UTC, and ceilings of 250 W and 17 A were written and loaded by a reload at 08:16,
their check passed, **on trial since**, with nothing applied above the factory
maximum and the limit enforced at 175 W. The firmware image held was taken on
2026-11-18, so that proof counts under the rule above and need not be run again. The
map there reads both raised fields as "not confirmed by the driver", which is the
case the second review's first finding was about: the factory maximum now comes
from the override's journal. The staging folder is still the one that fails the
trust check.

Tests after all of it: 2,516 Rust tests (5 ignored) and 261 and 588 in the window (849), on 2026-12-02; the release programs are built and the window is published as one file beside them.

### The fourth round (2026-12-02): the open points, and a reader for every save

The owner asked for the open points to be taken on. Each was first checked against the
code; then two builders and a reader worked beside the lead. Where an earlier section
of this document says "left open" about one of these, this section is the newer word.
**All of it is tested against fakes only; none of it has run in the installed service.**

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
**All of it is tested against fakes only; none of it has run in the installed service.**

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
shown by a test before code was changed. **All of it is tested against fakes, and the
one test of the vendor's libraries reads only; none of it has run in the installed
service.**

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
| Each set of the vendor's libraries unloads NVAPI and shuts NVML down when it goes, and a repeated discovery has a second set alive beside the engine's: if the libraries did not count their users, the set that goes would take the other's away, or tear it down under a call | **Tried on the development laptop, reading only, and it does not happen there:** with two sets loaded, the one that goes leaves the other answering, in either order, for NVAPI and for NVML (`a_set_of_libraries_that_goes_leaves_another_set_of_the_process_in_use`). Nothing was changed: a count of this app's own would, with libraries that count, leave them initialised when the module is freed. **This rests on the driver's behaviour**, and the test is its pin on whatever driver the tests are run on |
| A count Windows fills in for an array of performance counters was used to read the buffer without being compared with it (the GPU's counters and the CPU's energy meter) | fixed: more items than the buffer holds is an error |
| A SID inside an access-control entry was checked for its header, not for ending inside the entry | fixed: an entry whose SID claims more sub-authorities than it holds is malformed |
| A removal notice could close a handle while the worker was giving it to Windows for a registration | fixed: the worker closes it and releases the registration when it is done, as at the end of the watch |

**What rests on a layout of the vendor's that nobody here can check** (the reader's
list, kept for the record): every NVAPI function id, signature and status code; the
V/F curve's field offsets, base, stride and mask, the sensors' offsets and the
platform packet's, which are pinned only by tests built from the same constants and
not by bytes captured from a driver (only the thermal limit's buffer has recorded
bytes; the power policies have the laptop's table re-entered as literals); NVML's
structure sizes. Not covered by this reader: the crates' examples, most of
`secure_dir/store.rs` beyond its unsafe calls, `safe_mode.rs` and
`thread_priority.rs`.

*Looked at and needing nothing:* the window's "two copies of the settings" (above, in
the fifth and sixth rounds' lists) cannot lose a setting: each setting is written by a
call of its own, and each page shows only the one it writes. A copy is stale only
when another program changes a setting while the window is open.

*Still owed after this round:* a review of the C# clients, and of the parts the two
readers name as not covered. Everything under "Still open" in the sixth round stands.

Tests after all of it: 2,604 Rust tests (5 ignored) and 266 and 610 in the window (876), on 2026-12-02. Under load (the test programs of the engine, the service, the command line and the platform crate, 24 runs each at 64 threads, six copies at a time): 96 of 96 runs were clean.

### The eighth round (2026-12-02): the window, the remaining threads, and a driver update that really happened

**What had really run.** Every round's section of this date says "none of it has run in
the installed service". **That was wrong from the fourth round on.** Windows' System log
shows the service installed again on 2026-12-02 at 04:13, 11:42, 12:53, 13:23 and
14:19: the owner installed each round's build soon after it was built, and at 14:19
the programs in the program folder were byte for byte the seventh round's. The lead
had not read the installed state before writing those sentences. What follows is
what the installed service could be seen to do, read without rights on 2026-12-02
at about 15:35 (`sc query`, `gputuner service status`, `status`, `override`, `tune`,
`baseline`, `monitor 5`, and Windows' event logs); the service's log needs
administrator rights and was not read.

**The first driver update under the app (2026-12-02 14:47:41).** Windows installed
NVIDIA's driver 621.47 while the seventh round's service was running with the
override of 250 W and 17 A on trial. Seen afterwards: the service was still the
process started at 14:19:08 (no crash, no restart by the failure actions); Windows'
logs hold no error of the service's and none of the driver's; the baseline for the
new driver was recorded at about 14:48:00, some twenty seconds after the install; the
backend was `nvidia` with no errors and sampling every second; the override was still
`on_trial`, both values in the key byte for byte and in effect (the driver reported a
board power maximum of 250.0 W); the power limit read 175.0 W with nothing applied,
which is the hold; every control was `unverified` again, as for any new driver; the
baseline was not trusted, with this app's own values in the key as the reason. So
the adapter watch's close, the adapter's return, the new engine and the hold have
now happened once for real, across a driver update. **Not seen:** what the log says
of the close (whether it was in time), and a driver update with something applied
or with the budget on. Seen wrong: `gputuner baseline` headed that baseline "another
tool changed this machine" although its only finding was this app's own override;
the heading now says that the values are not factory values and that the findings
say what was found.

**The two reviews this round.** Two readers who had written none of the code read the
C# window with its client library, which nobody had reviewed, and the threading of
the parts the seventh round's reader had named as not covered. Neither ran anything.
Every finding was shown by a test that failed before code was changed, by four
builders in separate files. **These fixes are tested against fakes; whether they
have run in the installed service is to be read from the installed state, not from
this sentence.**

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

**What had really run.** Read without rights before this round began: the owner
installed the eighth round's build on 2026-12-02 at 19:12 (the command line and the
window in the program folder are byte for byte that build; the service's program has
its size and cannot be read while it runs). The service was running, the override
still on trial with both values in effect.

**What this laptop has been through, from Windows' own log** (read, nothing changed).
It is a Modern Standby machine: S0 low-power idle, hibernate and Fast Startup; no S3.
Since 2026-11-18 every start of Windows was a cold boot except one resume from
hibernate (2026-11-25), and the machine slept once, for fifteen seconds, on the same
day: before the override was written (2026-11-28). **So nothing of this app has yet
been through a suspend with an override on trial, a profile applied or the budget
on,** and every sentence below about a suspend is from reading and from tests on
clocks a test moves.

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
   calculated, to show how much amperage you actually would need to reach a given
   GPU wattage." The input current row says the current that the power limit chosen
   on the page comes to, by the proportion this contract already uses for the
   current ceilings' soft limit: the factory input current maximum times the chosen
   power over the factory power maximum, shown to a tenth of an ampere and said as
   "about". It follows the power slider as it moves, and takes the attention look
   when the chosen input current is below it. It is an estimate and is named as one
   in Details: the proportion is the firmware's own pair of maxima (on the
   development laptop 175 W and 12.434 A), and the real draw depends on the input
   voltage, which nothing reads. (The page "Beyond factory limits", where the same
   figure was to be shown, is gone since 2026-12-03; the Limits row is its one place.)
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

**The second slice as built (2026-12-03): Limits and Profiles.** Items 4, 5 and 6
above are built, with the first slice's three changes (items 1 to 3). Not committed;
shown to the owner as renderings (`local/shots/p50/`) and as a window to try.

- *Limits, main level:* the page's state word (Not read, Not known, On trial, Above
  factory, Applied, Not tuned) and one line of where the limits come from and how
  long ago; one card of rows (name, a caption such as "Applied · before 87 °C", the
  value, the slider); Apply and Put back; the outcome of the last press in one line;
  the last incident in one line with its age. Everything else is in Details: what
  is applied in full, the incident's account, limits that cannot be changed, factory
  values and notes, and the power limits with the policies' table.
- *The current a power limit needs* is under the input current row at all times
  ("250 W needs about 17.8 A"), in the attention look when the input current chosen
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
   double is at most three times the factory maximum (262 W for 175 W). For the core
   rail's and the input current it is the factory maximum scaled as the power's is and
   rounded up to 0.1 A, which is the most the service takes without its proportion
   warning (283.0 A for 189 A, 18.7 A for 12.434 A). The other rows do not pass their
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
("Maximums raised to 262 W, 283.0 A and 18.7 A.", in the trial's bar with Keep while
on trial, as one line under the title once kept), and one bar when something stands in
the way of a raise.

*A raise already in force that is lower than rule 1's ends* (the development laptop:
250 W and 17 A, on trial since 2026-11-28) is left as it is: the service takes no new
override while one is in force. The sliders reach the maximums in force, and Details
says that the raise has to be removed before a higher one can be made.

*Without the `override` level* the sliders reach what they reach with it, and Apply
above the maximum in force is refused before anything is asked, with the line the page
already has ("Above the factory maximum needs administrator rights.").

**As built (2026-12-03), against fakes.** The window only; nothing in the service
changed. Not installed, not committed, not tried on a machine.

- *The ends* (rule 1) are worked out in the window by 128-bit integer arithmetic on
  milliwatts and milliamperes, from the factory maximums the limits carry; 262 W,
  283.0 A and 18.7 A are pinned. A slider reaches its end only while the override's
  state is known and shows no raise of this app's in force, no failed proof and no
  override closed as ineffective, and, where a map is held, only for a policy the map
  names. Otherwise it reaches what the service reports, as before. Nothing is read for
  this that the window did not read already.
- *At rest nothing is amber.* The track beyond the factory maximum and the caption
  "Factory maximum 175 W" are neutral until the value stands above it. (The first build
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
  "The power limit goes to 250 W, above its factory maximum of 175 W." "The graphics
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
- *The trial:* one bar, "Maximums raised to 262 W, 283.0 A and 18.7 A." with "Keep them
  once the GPU has run well." and Keep, or "Keep is possible at 16:03:01." with Keep
  off. Once kept, the first sentence alone stands under the page's title. A profile's
  trial keeps its own Keep.
- *Where the override cannot exist* (the service answers that the GPU has none) neither
  Details part is shown. With an older service "The raise" holds one sentence: "The
  installed service is too old to raise limits above factory."
- *What the window no longer does* and the command line still does: a ceiling other
  than the sliders' ends; a raise or a proof written now and loaded at the next restart;
  the proof by itself; a plan checked without writing; the image read by itself. The
  page's own "Restart as administrator" went with it; the sidebar's stays. A removal
  keeps its choice of reloading now or at the next restart.
- *Tests:* 280 (client library) and 819 (window), with and without the renderings
  folder. Every step of the sequence refused in turn with no later call; each outcome
  of the proof's chain and of the raise's write and reload, driven through Apply; a
  proof whose check fails (no raise is sent, and the sliders no longer reach above);
  "Cancel", a GPU or a connection that changed under the question, not elevated (no
  call at all), a second Apply while it runs; and that opening, refreshing and events
  never read the image or begin a raise (calls counted). Renderings of every state in
  `local/shots/p53/`.
- *Not tried:* any of it on a machine, and the window against the installed service.
  On the development laptop the raise in force (250 W, 17 A) means the first thing seen
  there is the second special case above, not the sequence.

**The owner's doubt about the adapter budget's rule (2026-12-02, night).** *(Decided on
2026-12-03: the rule goes. See "The adapter budget without its rule" below; this record
stays as the reason.)* Reading the Power budget page, the owner said of the cap's floor: "I
suspect capping a cpu at 1000 Mhz is also way too aggressive to get reasonable
performance", and of a table of "GPU limit that fits" worked out from the stored
curve: "I feel there are some very poor assumptions being drawn to get to this."
They are right, and this is recorded so that the rule is not defended from its own
arithmetic again.

- *What the installed service said that night* (budget off, nothing capped): limit
  300 W by hand, reserve 27.8 W, allowance 272.2 W; the GPU's highest limit 250 W
  since the ceiling was raised, so a share of 22.2 W and a standing cap of 1000 MHz,
  the floor, missing the share by 6.1 W. When 300 W was stored (2026-11-26) the
  GPU's maximum was 175 W and the same rule gave 3000 MHz.
- *What the rule assumes, all at once:* every core busy (the curve's load); 15 % on
  top; every GPU at the top of its range whether or not it draws that; both at the
  same time, for as long as the budget is on; and a total that is arithmetic (package
  plus GPU plus a fixed reserve), not a measurement of the adapter.
- *Two games on this laptop, from the owner's overlay* (same GPU and CPU):

  | | GPU | CPU | clock shown | pair | with the reserve |
  |---|---|---|---|---|---|
  | GPU at its factory 175 W | 172 W, 99 % | 73 W, 34 % | 4133 MHz | 245 W | 273 W |
  | ceiling raised to 250 W (earlier, with the old tools) | 195 W, 99 % | 67 W, 30 % | 4637 MHz | 262 W | 290 W |

  At those clocks the curve has about 147 to 149 W, read as about 170 W with the
  margin: the rule overstates the CPU by about 100 W for such work. With the budget
  on it would have held the first game to 3000 MHz and the second to 1000 MHz, with
  27 W and 10 W to spare under the limit as measured.
- *The GPU did not take its ceiling.* In the second game it drew 195 W of 250 W; the
  owner: "It didn't reach 250W here, due to cpu draw". That fits what they told on
  2026-11-26 (250 W in FurMark, 200 to 220 W in most games). Which mechanism holds
  it back is still not established (see "Three readings, none established"). For the
  rule it means the 250 W it sets aside is not drawn in the very case it is set
  aside for.
- *What is not shown by this:* where the adapter's edge is. 262 W for the pair is
  near the 267 W at which the owner's own earlier runs had the battery falling on
  mains; the runs of 2026-11-26 carried up to 275 W without it.
- *The direction proposed to the owner, not agreed:* act on the measured total
  (package plus GPUs plus reserve, read every sample) and trim only near the limit;
  keep the standing cap as a choice for all-core work beside a loaded GPU. This would
  reverse "The clamp, second design" and needs a live test of whether a trim comes in
  time on a machine that loses its adapter within seconds. Until the owner decides,
  the rule stands as built and the budget stays off on this laptop.

**Draft: CPU limits set by the user, one for each group of cores (2026-12-03).** *(The
owner decided on it the same day. What binds is the section after this one; where the
two differ, that one holds. This draft stays as the reasoning.)* The owner,
after the doubt recorded above: "I think a modifiable limit might be a better idea,
similar to like how throttlestop works, where the user can set clock speed limits
themself, and adjust which cores they apply to. ie. Let 2 cores do 5.4 Ghz and the
rest 5.0, etc. That is assuming, this is possible without a signed driver." Asked
whether to draft it as limits for the two groups of cores in place of the calculated
cap: "Yes, draft it".

- *What is possible without a driver, and what is not.* A limit by the number of
  busy cores, or for single cores ("two cores at 5.4 GHz"), is set in the
  processor's own registers and needs kernel code: it stays out, with "The CPU's
  lever". What Windows itself offers is the lever this app already writes:
  "Maximum processor frequency" in the active power plan, one setting for each
  *efficiency class* of the cores. So the finest a limit can be is one per class.
  Read on the development laptop on 2026-12-03 with
  `GetLogicalProcessorInformationEx` (each core's `EfficiencyClass`): eight cores of
  class 1, each with two threads, and sixteen of class 0; none of class 2, though
  Windows has the setting for it.
- *What the user sets.* One limit in megahertz for each class that has cores on the
  machine: on this laptop "Performance cores" (8) and "Efficiency cores" (16). A
  processor with one class has one limit, "All cores". The names are this app's: the
  highest class with cores is "Performance", the lowest "Efficiency", one between
  them "Middle". Each limit may be set, changed and cleared by itself.
- *Range.* In steps of 100 MHz, as today. The lower end stays 1000 MHz: as a value a
  person chooses it harms nothing, and it was only wrong as what a rule chose for
  them. The upper end is "No limit". *Open, to be settled by reading:* what the
  slider shows as its top, since Windows names a nominal frequency (2200 MHz here,
  as `Win32_Processor` has it)
  and not what the cores reach.
- *What stays of "The cap as a control set by hand":* only the mains value is
  written; a limit only lowers, now judged class by class (a request above what the
  plan held for that class before this app's first change is refused); journal
  first, read back, the watch, what the watch does when somebody else changes a
  class, and the put-back at a stop of the service and at a shutdown. `tune`, not in
  Safe Mode.
- *A class without cores* (class 2 here) is written with the value of the highest
  class that has cores, so that what is in the plan stays what has been shown to
  bind on this machine, where all three were written alike. *To be checked in the
  experiment below.*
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
- *To be found out before it is built,* on the development laptop, with the owner's
  go-ahead for a time when the machine is not in use, GPU idle, on mains, each value
  put back and read back afterwards: (a) that a limit on class 0 alone holds the
  efficiency cores and leaves the performance cores, and the reverse, read from each
  core's speed under the calibration's load; (b) what the class 2 setting does on a
  processor without such cores; (c) whether Windows' power mode ("Best performance")
  sets a limit aside, as one report on Microsoft's Q&A pages says of another
  machine; (d) what all cores draw with the efficiency cores at 3000 MHz and the
  performance cores free, against 149 W with no limit.

**The adapter budget without its rule, and CPU limits for each group of cores (owner,
2026-12-03).** Four answers of the owner's, the same day. Of the rule that worked a cap
out of the adapter's rating: "Remove it". Of limits for the two groups of cores: "Groups
in this slice". Of the experiment that had to come first: "Run it now". Of what the guard
does when the battery starts to drain on mains, now that the rule's cap is gone: "Step
down by itself" (over a limit the user sets for it, and over only reporting). The
answers were given to short questions; what follows is this document's working out of
them, and the choices in it that were not put to the owner are marked *(not asked)*.

*The experiment (2026-12-03, 18:16, the development laptop on mains, GPU idle, Windows'
power mode "Best performance", plan "Balanced"; `local/analysis/core-groups/`).* Five
bursts of ten seconds with every logical processor busy, each with other mains values of
"Maximum processor frequency"; the three values were 0 before and read back as 0 after.

| class 0 / 1 / 2 (MHz) | processors 0 to 15 | processors 16 to 31 | package |
|---|---|---|---|
| 0 / 0 / 0 | 4373 MHz | 3506 MHz | 74.9 W |
| 3000 / 0 / 0 | 4498 MHz | 3000 MHz | 74.9 W |
| 0 / 3000 / 0 | 2953 MHz | 3780 MHz | 74.9 W |
| 0 / 0 / 2000 | 4379 MHz | 3545 MHz | 74.9 W |
| 2000 / 2000 / 0 | 1935 MHz | 2000 MHz | 26.2 W |

- A limit on class 0 holds the sixteen efficiency cores and leaves the performance cores;
  a limit on class 1 does the reverse. The setting of a class without cores does
  nothing, and both groups bind without it. "Best performance" sets no limit aside.
- An ordinary process, not elevated, could write the plan. So the power plan is no
  barrier of Windows' own: the levels this service asks for are this app's rule.
- The counter `\Processor Information(*)\Actual Frequency` read the limits exactly (3000
  and 2000). `% Processor Performance` times `Processor Frequency` read the efficiency
  cores about a quarter too low (2158 for 3000), so it is not used for them.
- The package drew 74.9 W in each of the four rows that left a group free, with and
  without a limit, against 149 W in the calibration of 2026-11-25. That is what a
  sustained power limit of the laptop's own near 75 W would do, and it fits the 67 to
  73 W of the owner's games; the limit itself was not read (this app reads no such
  register). With one group limited, the other ran faster. *So a frequency limit on one
  group does not lower what the package draws while that limit of the laptop's binds.*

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
   processor of that class, rounded up to 100 MHz), and 6000 MHz where it names none.
   A limit above what the cores reach does nothing and is not refused. *To be read on
   the development laptop by an ignored test before it is relied on.*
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
    drawn at most since the service started ("...come to 289.8 W; that leaves 10.2 W of
    the total draw limit of 300.0 W for the CPU, which has drawn up to 74.9 W since the
    service started"), and it is a warning only when that most is above what is left,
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

- *Read on the development laptop (ignored tests, run by the lead):* class 1 has the 8
  performance cores (logical processors 0,0 to 0,15), class 0 the 16 efficiency cores
  (0,16 to 0,31), no class 2. CPUID leaf 16h names no maximum for either class there, so
  both tops are the fallback of 6000 MHz (rule 3). `Actual Frequency` reads every
  logical processor.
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
- *Power budget page (rule 23):* the pill (Off, Watching, Holding the CPU, Cannot watch,
  Not known); "264 W of 330 W" with a bar, in the attention look above the limit, and
  "CPU 58 W · GPU 175 W · rest of the machine 31 W" (the rest takes the rounding, so
  the parts add up); the switch with its one sentence, the hold in one line or "Letting
  the CPU back up.", and "Last drain: 2 days ago, at 281 W."; the three rows with Edit
  in place, "Use the rating" and "Measure...". Without the rating or the reserve the
  figure's place says "No total yet." and the guard's bar names what is missing, once.
  Switching needs no question. Details has three parts; "The guard" is five lines of
  numbers and, after the guard set a raised limit aside, one line saying so. A test
  holds every main-level text to 14 words and the page to 80.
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
| a limit is applied above factory, a raise in force (rule 3) | Apply above the factory maximum? | one for each such limit: "The power limit goes to 250 W, above its factory maximum of 175 W."; "Put back returns it at once." | Apply, Cancel | the safety sentence |
| the raise (as built) | Raise the factory maximum? | as built | Raise and reload, Cancel | as built |
| the raise is removed | Remove the raise? (after another program changed part of it: "Remove what is left of the raise?") | "The maximums go back to factory; a limit above it is put back first."; "Reloading now blacks the screen for a few seconds, and a running game may close."; in the second case also "Values another program changed are left alone." | Remove and reload, Remove at restart, Cancel | that the driver keeps what it loaded until it loads again; what a reload does and how busy the GPU is; what to do if the screen does not come back |
| the lone reload | Reload the graphics driver? | what it is for, one of: "It loads the values that were written." / "It lets go of the values that were removed."; "The screen goes black for a few seconds, and a running game may close." | Reload, Cancel | the check that follows and what the service does if it fails; how busy the GPU is; how the values are taken back; what to do if the screen or Windows does not come back |
| another program's values are removed | Remove another program's values? | "They are saved to a file first."; "The driver keeps them until it reloads or Windows restarts." | Remove, Cancel | the values' names; what is offered afterwards, as before |
| the switch is set by hand | Allow raises that are not validated? | "No validation exists yet; without this no maximum can be raised."; "It holds for the whole machine until it is switched off." | Allow, Cancel | what validation would be |
| a held firmware image is replaced | Replace the firmware image? | "The service holds one for this GPU, taken 2025-11-10."; "A file that is not this GPU's firmware is refused, and the held one stays." | Replace, Cancel | the held image's size and hash; the new file's name and size |
| the reserve is measured (as built) | Measure the system reserve? | as built | Measure, Cancel | as built |

**The questions as built (2026-12-04), against fakes.** The window only: 287 and 818
tests, with and without the renderings; renderings in `local/shots/p55/`. Not installed,
not tried on a machine.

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
checked this section's open points against the code and put three small ones to the
owner, who had them cleared. Against fakes: 2,603 Rust tests (9 ignored), 287 and 819
in the window. Not installed, not tried on a machine.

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
| `configure` | SYSTEM, the account the service runs as, or a member of the local Administrators group (elevated or not) | Changes to the app's own stored settings that cannot raise a hardware limit: `set_adapter_rating`, and the adapter budget's methods (its numbers, switching it on and off, its calibrations, forgetting a learned limit). Switching the budget on and a calibration write the power plan's cap on the processor's frequency, which only lowers; a calibration also keeps every core busy for its length |
| `tune` | The same accounts as `configure` (owner's decision, 2026-11-12: no elevation prompt for ordinary tuning) | Changes to hardware that stay within the machine's own limits, and profiles (milestone 2) |
| `override` | An elevated administrator: the Administrators group enabled in the token (not deny-only), the token elevated, **and its integrity level high or above** (since 2026-11-27: an elevated token whose integrity level was lowered does not count) | Changes beyond factory limits (milestone 6) |

The price of `tune` without elevation is that any program running as an administrator
account can change the tuning. It can do so only within the ranges the hardware reports,
through the same validation and journal as the window.

A token the client offers below the impersonation level (identification or anonymous)
is treated as unreadable and holds `read` only.

Two error codes any method can return: `starting` (hardware discovery has not finished;
try again shortly; `hello` never returns it) and `busy` (every client slot is taken, the
client's account already has its four connections, or the slots for clients that may
only read are taken; the message says which).

Pipe security. Local connections only. While it runs, the service always holds one
listening instance of the pipe, so the name never becomes free: the next instance is
created before a connected one is handed to its session, and a connection beyond the
client limit (16) is answered `busy` and closed. A client has 5 s to send its first
request. Running as LocalSystem, the service names SYSTEM as the pipe's owner.

*The slots are shared* (built 2026-11-27, after the security review). **One account may
have at most 4 sessions at a time,** by the user of its token; clients whose account the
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
race; and one user who withholds the token can use up the four connections that all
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
counted for the account and not for the connection, so an account's four connections
share one pace; clients whose account is not known share one, as they share their
slots. **A read that comes too soon is answered late, not refused:** its session waits
for its turn (at most a few tenths of a second with four connections asking at once),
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
  slots for reading clients and four connections to an account, three accounts
  together reach thirty reads a second at the very most.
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
poll of a GPU. The measurement on a laptop ("Slice 2" in milestone 4) came on 2026-12-22; until then it was owed in hybrid graphics
mode. (Until 2026-12-02 this paragraph still said "not yet enforced".)

### The idle GPU

**Designed 2026-11-27; the owner answered both choices the same day, each as recommended:
an open window is no reason to keep reading an unused GPU (choice 1 a), and the first
build is the careful one (choice 2 a). Built the same day against fakes; see "As built"
at the end of this section. Seen on a laptop in hybrid mode on 2026-12-22, and its rule for a GPU with something of
this app's on it replaced the same day: "Slice 2, the GPU's sleep" in milestone 4.**
On a laptop with hybrid graphics the
screen is driven by the processor's own graphics, and Windows switches the discrete GPU
off while nothing uses it. That is where such a laptop's battery life comes from. As
built, the sampler asks the vendor's libraries about every GPU once a second for as
long as the service runs, and the watch and the hold ask every five seconds. People
who measured other programs that poll the same libraries report that such a question
wakes a GPU that is switched off, and that asking every few seconds keeps it from ever
being switched off (looked up on 2026-11-27 from such reports; nothing of it has been
seen on hardware of this project's, and no other program's source was opened). So the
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

- *In use:* any of its engines at 1 % or more by Windows' counters in the last second.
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
- *A GPU that has a display attached* (dGPU-only mode, an external monitor on its
  port, a desktop card) **is never rested:** it cannot be switched off, so leaving it
  alone gains nothing and costs its readings. This is a fact of its own, read from
  Windows (the adapter's outputs), and not left to the counters: on the development
  laptop, whose discrete GPU drives the screen, an idle desktop read 0.0 % on every
  engine for a second (2026-11-27), which by the counters alone would have rested it.
  Where it cannot be told whether a display is attached, the GPU counts as having
  one. The outputs are looked at when the adapters are found and seldom after, never
  in every pass.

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

*Not known until it is tried on a laptop in hybrid mode,* by a script that only reads,
run by the owner, before and after the build:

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
- what the battery gains: the laptop's draw at rest with the old service and the new.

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
- *Tested:* 2,352 Rust tests and 256 and 528 in the window (784). The development
  laptop's own discrete GPU, which drives its screen, reads on, with a display, and so
  awake: a read-only test says so. Resting and powered down have only been seen against
  fakes.
- *Left open:* everything under "Not known until it is tried" above, and with it
  whether the reads this build makes itself (the device tree, the adapters' list, the
  counters) leave a switched-off GPU alone; a repeat of discovery that waits for a
  sleeping GPU means that a service that started degraded on a hybrid laptop is not
  put right until the discrete GPU is used; the vendor's libraries stay open for a
  GPU that rests; a client's own request still wakes a GPU, so opening the window's
  pages that read the controls or the override does; `get_history` is not shown by
  the window. The probe for the trial is `local/analysis/idle-gpu/probe_idle_gpu.ps1`,
  which reads Windows' bookkeeping only.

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

*(Since 2026-12-03 the budget holds the CPU by no rule: layer 1, its split, the governor,
the CPU's curve and the CPU minimum described in this chapter are gone, and the drain
guard steps the CPU down by itself. "The adapter budget without its rule, and CPU limits
for each group of cores" is the newer word; this chapter stays as the record of what
was built and measured before.)*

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

*The experiment* (owner-run from an administrator terminal; it lowers the CPU's speed for
about a minute and changes nothing else). With every core busy, the mains value of the
maximum processor frequency is stepped down through a few values and put back, and the
script reads each second: the package's draw, the frequency Windows reports, the
battery, and whether the setting still reads as written. It answers: how far the draw
follows the cap, how fast, whether anything on this laptop rewrites the setting, and what
the draw is at the floor. The script records the values it found before it changes any,
and puts them back when it ends, also when it is interrupted; a second mode puts them
back from that record if it was killed.

*What the experiment showed (2026-11-25, on mains, the power plan Balanced, 32 threads
busy; `probe_cpu_cap.py`, run by the owner).* The package's draw, from Windows' energy
meter, once it had settled under each cap:

| Mains cap on every class | Package | |
|---|---|---|
| none | 152 W | what the laptop's present mode lets the CPU draw with every core busy |
| 4000 MHz | 153 W | no effect: with every core busy the cores run below it already |
| 3000 MHz | 87 W | |
| 2000 MHz | 47 W | |
| 1500 MHz | 34 W | |
| 1000 MHz | 26 W | the floor that was tried |
| none again | 148 W | |

- *The draw follows the cap,* over a range of about 125 W on this laptop, and within two
  to three seconds each way: at 3000 MHz it read 153, 121 and 86 W in the three seconds
  after the write, and with the cap taken away 26, 78 and 146 W.
- *The setting held.* It read back as written at every second, on all three classes;
  nothing on the laptop rewrote it in that minute. At the end it read "no cap" again, as
  before.
- *The steps have to be finer than the experiment's* between 4000 and 3000 MHz, where
  65 W lie, and the useful top of the range depends on the load: a cap above what the
  cores reach does nothing.
- The battery neither charged nor discharged throughout, with the GPU idle.
- The idle package drew about 16 W. Windows' counter "% of maximum frequency" did not
  follow the cap and is of no use here.

Not seen: a cap with fewer cores busy; the three classes capped differently; the other
two settings (the maximum state, the boost mode); a change of the laptop's mode or of the
power plan while a cap is set; the cap across a restart of Windows.

*The first slice is built (2026-11-25): the package's draw is read.* Tested against fakes
(1896 Rust tests, 589 C# tests) and read on the development laptop without the service.
It writes nothing anywhere.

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
- *Seen on the laptop, without the service:* `gputuner --direct monitor 4` gave 15.8 to
  16.3 W with the machine idle, and no reading in the first of the four samples, as
  designed. `gputuner --direct status` takes one sample and therefore shows none; through
  the service it shows the latest.

Left open: the rule for which instance is a package comes from this one laptop's names,
and a machine that spells them otherwise reads as `unavailable`, with the names in the
reason; the counter code repeats what the generic GPU backend has for its own counters.

*The meter on other machines (looked up on 2026-11-26, from what people report of their
own machines; nothing of it was seen on hardware of this project's, and no other
program's source was opened).*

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
  clear` change it. Read on the laptop without the service: the plan Balanced, no cap on
  any class, and the in-process engine saying that it sets none.

*The first cap the service set (2026-11-25).* With the build installed and the owner's
agreement, from a terminal that was not elevated:

- `gputuner cpu-cap` read: nothing applied, the plan Balanced, no cap on any class.
- `gputuner cpu-cap set 3000`: applied, with "no cap" recorded as what was there. Read
  straight from Windows, beside the service: the mains value 3000 MHz on all three
  classes, the battery values still 0. Twenty seconds later, across the watch's looks, it
  was still applied.
- `gputuner cpu-cap set 900` was refused, "a cap of 900 MHz is below 1000 MHz, the lowest
  this app sets", and wrote nothing.
- `gputuner cpu-cap clear`: put back; from Windows, 0 on all three classes again.
- *A stop puts it back.* The cap was set again and the owner upgraded the service, which
  stops it. Afterwards the plan held no cap, read from Windows, and the new service said
  that nothing was applied and that there was no incident.
- The first slice was seen through the service on the same occasion: `gputuner status`
  gave "CPU package: 23.8 W".

Not seen: a cap left by a service that was killed, and its put-back at the next start; a
change of the power plan while a cap is set; a value somebody else replaced; a shutdown
of Windows with a cap set; the cap under load through the service (the experiment
measured that with the same setting).

Left open: a machine on which Windows lacks the setting for one of the classes reads as
unavailable; a second cap that fails part way and whose put-back fails too can leave a
class at the first cap (fixed on 2026-12-02, see "The sixth round"); a stop of the service before its first discovery has finished
puts nothing back until the next start; the watch says nothing while the active plan
cannot be read.

*The calibration* (slice 3; designed 2026-11-25; the owner agreed to the three choices
marked below the same day). The clamp needs two numbers that only this
machine can give.

- *The CPU minimum:* what the package draws with every core busy and the cap at its
  floor. **Measured on mains,** because the cap is a mains value and does nothing on
  battery. The service keeps every core busy for about twenty seconds, sets the cap to
  the floor for that time through the control of slice 2 (journal first, as always),
  takes the median of the package's draw over the last ten seconds, and clears the cap.
  The experiment put it at about 26 W on the development laptop.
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

*The first calibration on the development laptop (2026-11-25), and what it showed to be
wrong.* With the build installed and the owner's agreement the CPU minimum was run twice
from a terminal that was not elevated. Both runs went through their twenty seconds, set
the cap, cleared it (read from Windows afterwards: no cap) and stored a number: 18.6 W,
then 20.0 W, with 73.1 W and 69.3 W "without the cap". **Both numbers are too low.** The
owner's experiment had measured 152 W with every core busy.

- *The load reached half the processors.* Watched from outside during the second run,
  with Windows' own counters once a second: 16 of the 32 logical processors were busy,
  never more, and the package drew 65 to 72 W. The same load made by ordinary processes
  in the user's session draws about 145 W on this laptop, at every priority class tried
  (normal, below normal, idle; `probe_load_priority.py`): the priority is not what keeps
  it off the other half. The processor has sixteen efficiency cores and eight performance
  cores with two threads each. A service's threads are background work to Windows, to be
  run efficiently unless they say otherwise.
- *A run's end could be read without its outcome.* The command line watching the second
  run read a state with no calibration under way and no new outcome, and said so; the
  outcome was there a moment later.

Both were put right the same day (2074 Rust tests); **the fix has not met the real load
yet.**

- *The load's threads say that they are not to be throttled:* each sets, beside the lowest
  priority, Windows' power-throttling state for itself to "never", which Microsoft
  documents as always running at high quality of service, and the state reads back. A
  thread that cannot set it keeps the whole load from running.
- *The calibration checks its own load.* During every loaded phase it reads Windows'
  counter of the processors' busy time (`% Processor Time` of all processors together,
  which counts time and not speed, so that a cap does not lower it) and averages it over
  the seconds it counts. Below 90 %, this app's choice, nothing is stored and the outcome
  says how much of the processors' time the load reached. Where the counter cannot be
  read the run is judged as before and its sentence says that the load could not be
  checked. The check counts every program's busy time, not only the load's.
- *A run's end is one change:* the run stays in the state until the load is stopped, the
  cap cleared and the file written, and then goes together with its outcome, under one
  lock, with one event. The command line, for its part, reads again for up to five
  seconds before it says that a run left no outcome.

The stored 20.0 W stands until the next good run replaces it; nothing uses it yet.

*The CPU minimum with the fixed load (2026-11-25).* The owner upgraded the service and the
step was run again, watched from outside as before. All 32 logical processors were busy,
at 100 % of their time together, from the load's start to its end; the check passed; the
cap was set and cleared (read from Windows afterwards: no cap); and the run's end came
with its outcome. Stored: **a CPU minimum of 20.3 W** with the cap at 1000 MHz, and
103.4 W without it.

- *The figure depends on the kind of work.* The owner's experiment, with a different
  load on the same 32 processors, measured 26 W under the same cap and 152 W without one.
  This app's load is plain arithmetic and draws less at every frequency. At the floor the
  difference is about 6 W; even the faulty runs, with half the processors busy, read 19 to
  20 W there, because at that frequency most of the draw is not the cores' work.
- So the stored CPU minimum is the low end of what a busy processor draws at the floor,
  not the most. For the clamp that is a matter of a few watts, and the clamp steers by the
  measured draw, not by this figure; the drain guard watches the battery whatever the
  arithmetic says. Where the figure is used to say that a budget cannot be met, or in the
  override's adapter warning, it should be taken with a margin, or replaced by the
  highest draw seen while the cap sat at its floor. That is for the clamp's slice to
  settle.

*The system reserve on the development laptop (2026-11-25).* The owner unplugged the
adapter and ran `gputuner budget calibrate reserve --yes`; the run went through both
phases and stored **27.8 W**: 21.8 W with the machine idle and 27.8 W with every core
busy, the higher of the two. The battery went from 100 % to 95 %. Afterwards, on mains
again: no cap, nothing applied.

So both of the budget's measured numbers exist on this laptop: a CPU minimum of 20.3 W and
a system reserve of 27.8 W. The adapter's rating is not stored yet. Not seen: a
calibration cancelled, one ended by the cable, one refused for a weak load on the fixed
build, a reserve entered by hand.

Left open: a process that dies in the middle of a run leaves no outcome for it (the cap it
set is put back at the next start, as for every cap); a change of the machine's clock
during a run shifts its seconds; the in-process engine shows "not stored" where the
numbers' file is there and cannot be read. (The first and the last were fixed on
2026-12-02, see "The sixth round"; the clock since the second review.)

*The clamp* (slice 4; designed 2026-11-25; the owner agreed to the four choices marked
below the same day). "Layer 1" above was written before the CPU's lever was
known. With a cap on frequency steered by the measured draw, it becomes this.

- *What it keeps:* while the machine runs on mains, the CPU package's draw plus the GPUs'
  draw, both as measured, at or below the *allowance*: the total draw limit less the
  system reserve. On the development laptop, with an adapter of 330 W for the sake of the
  example: 330 less 27.8 is 302.2 W for the two together.
- *Choice 1: it goes by what the GPU draws, not by what the GPU is allowed.* "Layer 1"
  gave the CPU what the GPU's limit left over, whether or not the GPU was using it: with a
  175 W limit, 127 W for the CPU even while the GPU idles at 40 W. Going by the measured
  draw, the CPU has 262 W then, which is more than it can take, and is held down only
  when the two together really reach the allowance. The cost: a GPU that jumps from idle
  to full takes the pair over the allowance until the cap has followed, which the
  experiment put at two to three seconds a step. The battery covers that, as "Bursts"
  already accepts.
- *Choice 2: the CPU gives way and the GPU is not touched* (`gpu_first`, the default
  above). The clamp writes nothing but the cap on the processor's frequency, which only
  ever lowers. `cpu_first` and a fixed split need the clamp to lower the GPU's limit too;
  they are not in this slice.
- *The governor,* at every sampling pass on mains, over an average of the last three
  readings. Over the allowance for three seconds: the cap is lowered. The first move
  comes down from no cap in large steps until the draw answers; each later move is sized
  from how many watts the move before bought per megahertz, between one step and ten;
  never below the floor. Under the allowance by more than a band for ten seconds: the cap
  is raised by a smaller move, and when two raises in a row change nothing, the cap no
  longer binds and is taken away. The times, the band and the step sizes are settings
  with these starting values, to be chosen by testing on the laptop under a real load.
  (As built they are constants in the code, not settings anybody can change:
  `ANSWER_MS`, `MOST_STEPS`, `FIGHT_WINDOW_MS`, `RETRY_AFTER_MS`,
  `CLAMP_BAND_PER_10000`; and a trim makes five steps at most, not ten.)
- *At the floor and still over:* nothing more is lowered. The state says that the budget
  cannot be met by the CPU alone and by how many watts; the drain guard, when it exists,
  is what goes further. (As built it does not: the guard steers the same CPU cap and
  learns nothing once the cap is at its floor. Only the safeguard's battery rule lowers
  a GPU's limit, and only as far as the factory maximum.)
- *Choice 3: while the budget is on, it owns the cap.* A cap set by hand is refused then
  (switch the budget off first), and the budget is not switched on over a cap set by
  hand. Every move goes through the cap control, journal first, with the account "the
  adapter budget"; a stop, a shutdown and the next start put it back as for any cap.
- *Choice 4: it is off until the user switches it on,* and it needs the adapter's rating,
  a reserve and an energy meter to be switched on. Once on, it stays on across restarts
  and starts with the service, with no cap until the draw calls for one. Switching it on
  or off, and the total draw limit, need `configure`.
- *What it does not do on battery:* anything. The cap is a mains value.
- *A reading that is missing.* No package draw for ten seconds: the clamp lets go (the
  cap is taken away) and says why; it does not steer blind. A GPU whose draw cannot be
  read counts at its limit in force.
- *The CPU's floor draw,* wherever the budget says what fits: the higher of the measured
  CPU minimum and the highest package draw seen while the cap sat at the floor, which the
  governor keeps and stores. So a figure that calibration measured too low, as on the
  development laptop, is corrected by the first real load that reaches the floor. The
  override's adapter warning uses the same figure.
- *What the clients are told:* whether the budget is on; the allowance; the measured
  draws and their sum; the cap, and whether the budget is holding the CPU down, has let
  go, or cannot meet the allowance and by how much; and the sustained limit that would
  fit beside the GPU's limit in force (the allowance less that limit), for the user to
  set in the manufacturer's program if they wish.
- *On the wire:* the budget's state gains these; `set_budget_enabled` and
  `set_total_draw_limit`. On the command line: `gputuner budget on`, `budget off`,
  `budget limit <watts>`.

*The fourth slice is built (2026-11-25): the clamp.* Tested against fakes and against
models of a processor (2130 Rust tests, 609 C# tests). **The budget has not been switched
on on a real machine yet,** and the governor's numbers have met no real load.

- *The governor* is a state machine of its own, fed one reading a second, with the
  starting values of "The clamp". After each move it lets the draw answer for three
  seconds before it judges again.
- *The first moves, from no cap:* to twice the nominal frequency Windows reports, rounded
  down to a step (and never above a cap the plan already holds), then down by ten steps
  at a time until a move lowers the package's draw by at least the band. Nothing of the
  development laptop is a constant; there this gives 4400 MHz, which does nothing, and
  then 3400 MHz, which answers.
- *Sized moves aim at the middle of the band,* the allowance less half the band, and round
  to the nearest step: aiming at the allowance itself overshot by a step on a model
  shaped like the laptop.
- *A raise that "changed nothing"* is one that bought less than half of what it was
  expected to buy, from what the move before showed a megahertz to be worth, between 2 W
  and the band. Counting every raise under the band as nothing, as first written, would
  take away a cap that still binds on the laptop, where one step is about 6.5 W.
- *Not fighting:* when somebody else replaces the value, the cap control drops it as
  built and the governor starts again from no cap. A second loss within ten minutes, or a
  move that fails, stops the clamp (`let_go`, with the reason) until the budget is
  switched off and on. (As built: a first move that fails only stops moves for a
  minute; a failed move counts like a loss, and the second of either within ten
  minutes lets go.)
- *Switching on* is refused without a rating, a reserve or a meter, while the cap cannot
  be set, over a cap set by hand, while a calibration runs, and when the limit leaves
  nothing beside the reserve. While it is on, a cap set by hand and a calibration of the
  CPU minimum are refused; the reserve's runs on battery and is allowed.
- *The floor's draw seen* is the highest three-reading average with the cap at the floor,
  stored when it rises by a watt or more.
- *The `budget` event* goes out when the status, its reason, the cap, the allowance or
  what fits changes, not for each second's draws; `get_budget` gives those.
- *The settings* (on or off, the user's own limit, the floor's draw seen) are in
  `budget.json` with the numbers; a file from before reads as off. A limit above a rating
  that was lowered later counts as the rating.
- *Command line:* `gputuner budget` says whether the budget is on, the limit in use, the
  allowance with its arithmetic, what the clamp is doing in one sentence per status, the
  draws and their sum, the cap, and the sustained limit that would fit, with the sentence
  that this app does not set it; `budget on`, `budget off`, `budget limit <watts>` and
  `budget limit clear`. A service older than the program is said to be that.

**The first time the budget was on, and what the laptop did by itself (2026-11-25).** The
owner stored an adapter rating of 330 W; the allowance was 302.2 W. With the owner's
agreement the budget was switched on: idle, no cap, a fitting sustained limit of 127.2 W
beside the GPU's 175 W. The owner then ran a GPU load (174 W) and, with their agreement,
a load on every logical processor was added from an ordinary process.

- *With the budget on.* Four seconds into the added load the two drew 315 W together.
  The clamp went to `holding` two seconds later with its first move, 4400 MHz, which does
  not bind on this processor. About four seconds after that the GPU's draw fell from
  174 W to 56 W and the CPU's to 31 W, with no cap that could explain either, and the
  CPU's then crept up by a few watts a second. The governor, seeing the draw far under
  the allowance and changing, raised its cap in steps of 500 MHz up to 7900 MHz, and took
  it away when the added load ended; twelve seconds later the GPU drew 174 W again.
- *With the budget off,* to tell the two apart, the same load was added once more; no
  cap was written. Two to four seconds after the pair reached 304 W, **Windows reported
  the machine on battery:** the battery discharging at 75 to 92 W, the GPU's limit in
  force at 44, then 39, then 30 W, the CPU at 34 W. The adapter had stopped supplying
  the machine. It had not come back forty seconds after the added load ended.
- *So on this laptop the CPU and the GPU together can take more than the adapter gives,
  and when they do the adapter is lost within a few seconds,* not merely helped by the
  battery. 141 W and 174 W and the reserve are about 343 W on an adapter of 330 W. The
  manufacturer's program allows this in its custom mode (a sustained limit of 205 W);
  the 127.2 W this app works out is what would fit.
- *The clamp as built is too slow for that.* It waits three seconds, then searches down
  from a cap that does not bind, three seconds a move. The adapter was gone before the
  second move. A jump of this size needs a limit that is already standing when the jump
  comes, not one that is found afterwards.
- *The governor's raises above its starting cap* were moves without meaning. They were
  first taken for moves made on battery. **Windows' own log, read afterwards, says
  otherwise:** it has one loss of the adapter that morning, at 06:02:44, which is the
  run with the budget off. In the run with the budget on (which ended at about 06:01) it
  logged no change of the power source at all; what it logged, at 05:59:39 and 05:59:43,
  is the battery being withdrawn and announced again. So in the first run the machine
  stayed on mains as Windows sees it, and the fall of the GPU to 56 W and of the CPU to
  31 W was the laptop's firmware holding both down by itself. The governor's fault was
  therefore not a missed power state: it took a draw that the firmware was holding down
  for room, and raised its cap into it. (Faults in how a sample *without* a power state
  was treated were found in the code all the same, and are put right in the second
  design.)

The adapter did not come back by itself. The machine stayed on battery until the owner
plugged the adapter in again at 07:29. Windows' battery report for that time: 99 % at
06:02:51, 5 % at 06:29:34 (75.3 Wh in 26 minutes 43 seconds, about 170 W on average,
though the discharge read in the first hundred seconds was 52 to 92 W; what drew the
rest, or whether the battery's own gauge fell faster than its charge, is not known),
the critical-battery action at 06:29:18, and 2 % when the adapter was plugged in. (The
"91 % to 7 %" first written here was wrong.) It then charged, and the GPU's limit in
force was 175 W again. The budget was left off.

**The battery, afterwards.** At 09:16:51 the same morning, 1 hour 47 minutes into the
charge from 2 %, Windows logged the count of valid batteries as 0, and it stayed 0:
the tray shows the battery as unknown, Windows' battery report says no battery is
installed, while the battery's and the adapter's devices are both present and working
and a low-level reading still answers (16.2 V, charging). Nothing of this app was
running at that moment (both builders were stopped, the budget off, no cap), and the
app has no code that touches the battery. This laptop withdraws and announces its
battery again as a matter of routine (about twenty pairs of 0 and 1, up to four
seconds apart, in the three weeks before); this is the first time the second half did
not come. Whether the morning's discharge has a part in it is not known. **A restart
of Windows brought it back** (the owner, 14:53 the same day): at 14:54:05 the count
went to 0 and to 1 within the second, and the battery reads 100 %, 80,080 mWh of
80,080, on mains. So it was the announcement that had gone missing, not the battery.
The rule it leaves: **before any test that loads the machine, the battery is read
first, and if Windows does not see one the test is not run:** without a battery a
lost adapter is a machine switched off.

Left open: the wire cannot say whether no sustained limit fits or a GPU's limit is simply
not known; `cpu_first` and a fixed split are not built. (Closed on 2026-11-26: when
discovery builds two engines in one start, the second one's log line said the clamp
"goes on as it was". It says so now only once the budget has had a sample; before that
every engine says that the standing cap is set with the first sample on mains.)

*The clamp, second design: a standing cap* (owner, 2026-11-25, after the adapter was lost
twice). **Built and tested against fakes (2026-11-25); not seen live.** It replaces
choice 1 of "The clamp" and what the governor was for; choices 2, 3 and 4 stand.

- *Why.* On a machine that loses its adapter within seconds of drawing too much, a limit
  that is found after the draw has risen comes too late, whichever of the two rises: a
  load on the CPU beside a busy GPU, or a GPU that jumps to its limit beside a busy CPU.
  The limit has to stand before the jump.
- *The rule.* While the budget is on and the machine is on mains, the CPU is held at all
  times to its *share*: the allowance less the highest limit each GPU can be given now
  (the top of its power limit's range: the factory maximum, or the ceiling of an override
  that is in force). On the development laptop: 302.2 less 175 is 127.2 W, whether or not
  the GPU is busy. A lower limit applied to the GPU does not widen the share in this
  design: raising it again would need the cap to come down first.
- *The cap for a share* comes from a *curve* measured on the machine: what the package
  draws with every core busy at each of a row of caps. The standing cap is the highest
  cap whose draw on the curve, read between its points, is at or below the share less
  half the band. Where the machine has shown more at a cap than the curve says (the
  highest draw seen at each cap is kept), that higher figure is the curve's.
- *The curve's calibration* takes the place of the CPU minimum's: on mains, **the cap is
  set to the floor before the load starts,** then raised in steps of 500 MHz, a few
  seconds each, and the draw read at each, until two steps in a row no longer raise it
  (the cap has stopped binding) or the package and the GPUs together come within 15 W of
  the allowance, where it stops. So the calibration itself can never take the pair over.
  (Since 2026-12-02 it also stops, and is stored if it has three points, at the power
  plan's own maximum processor frequency, above which the plan binds and not the
  calibration.)
  It is refused while a GPU draws more than a third of its highest limit: close what uses
  the GPU first. Its first point is the CPU minimum.
- *The load is made heavier,* since the plain loop drew 103 W where another load drew
  152 W. The curve is only worth what its load is. (The first attempt, the processor's
  widest arithmetic on every core, turned out lighter still; the load is now integer
  work found by measuring, see "Kinds of work compared".)
- *The governor only trims.* The standing cap is set when the budget is switched on, at
  the service's start with the budget on, and whenever the share changes. Above it the
  governor never goes. If the pair is over the allowance on two readings in a row all the
  same, it lowers the cap by a sized move and notes what it saw at that cap; when the
  pair has been under by more than the band for ten seconds it comes back up towards the
  standing cap, never past it.
- *Switching on needs the curve as well,* and a highest limit for every GPU; without
  either it is refused with what to do. At the floor with the curve's draw there still
  above the share, it is switched on all the same, held at the floor, and says by how
  much the share cannot be met.
- *On battery* nothing is steered, as before, **and that has to hold.** (When this was
  written the first run was thought to have moved its cap on battery; Windows' log later
  showed the machine was on mains then, see the record above. The rule stands on its own
  merits.) The clamp takes the power state from the same sample as the draws, and a
  sample without a power state counts as not on mains.
- *What it costs:* work on the CPU alone is held to the share even while the GPU idles.
  Lowering the GPU's limit while it idles and giving the CPU the difference, one side
  always lowered before the other is raised, is a later step.

*As built, the second design also holds to these* (settled while building; each is the
rule now):

- *The cap is never taken away to be safe.* Where the first design let go by removing
  the cap (readings missing for ten seconds, no samples at all, no allowance, no curve
  or highest limit any more), the clamp now says `let_go` or `unavailable` and **leaves
  the cap where it stands,** at or below the standing cap. Only switching the budget
  off and the service's stop remove it (a standing cap is always needed now, see "What
  stands beyond the curve's end").
- *Not on mains is decided first.* The power state is taken from the sample that carries
  the draws, before anything else that could move the cap. Anything but "on mains" is
  `on_battery`: no move, no count kept, no letting go, no write of the plan.
- *Switching on sets the standing cap at once,* whatever the power state: it is the
  plan's value for mains and binds nothing on battery. At the service's start with the
  budget on it is set with the first sample on mains.
- *The curve in use never falls* from one cap to the next: a draw seen at one cap that
  is higher than the curve also holds for every cap above it. A draw seen while no cap
  is held counts at the curve's last cap. The draws seen are kept when a new curve is
  stored.
- *When the standing cap rises above a cap the governor has trimmed,* the trim stays and
  the governor comes back up a step at a time. Untrimmed, the cap follows the new
  standing cap at once.
- *The state's share follows the numbers at once; its standing cap is the one really
  set,* which follows at the next pass.
- *In the curve's calibration:* an end by the headroom puts the cap back to the floor
  before the load stops, as an end by a waking GPU does; a point with no reading in its
  counted seconds (since 2026-12-02: with fewer than three) is passed over and the
  ten-second rule ends the run; a GPU whose draw
  cannot be read counts as a missing reading; a cap set by hand during the run ends it;
  the end shown to the clients is the latest possible, 182 seconds (8 and 29 times 6).
  **The load never runs without a cap this run has set:** if a write of the cap fails,
  the load is stopped before the cap is put back, and if the first write fails the load
  is not started.
- *The load's kernel* was at first a multiply-add over 64 independent streams per
  thread, in three forms chosen at run time (AVX-512 with FMA, AVX2 with FMA, a plain
  one). **Measured, it was a light kind of work and was replaced the same day;** see
  "Kinds of work compared" and what follows it.
- *The GPUs' highest limits* are read again every ten seconds while the budget is on.

Tested (2026-11-25): the whole Rust suite, 2,167 tests, and the window's 609, pass.
A failed write of the cap during the curve is tested at the first write, at a raise and
at the move back to the floor, each on the recorded order of the plan's writes and the
load. The command line shows the curve, the share with its arithmetic and the standing
cap; `budget calibrate curve` is another name for the step.

Left open: **nothing of the second design has run on the machine:** not the new load
(what it draws is unmeasured, and with 64 streams it may be bound by memory rather than
arithmetic), not the curve's calibration, not the standing cap. On mains with the
battery discharging the clamp counts the machine as on mains (the drain guard, slice 5,
is where that belongs; the first run shows this laptop's firmware cuts the GPU and the
CPU by itself in that state). If another program changes the plan's cap while the curve
is measured, the load runs without the run's cap until the next pass ends the run, up
to about a second. One test outside the budget is sensitive to a loaded machine
(`supervisor::reload_tests`, an adapter that does not come back). The curve has no time of its own on the wire (the
command line takes the CPU minimum's, stored by the same step).

*The run names its points* (added the same day, after the build above): a calibration
under way says the cap its point is being measured at (`cap_mhz`) and the newest point
it has measured (`last_point`), both empty for the reserve and from an older service.
The command line's watch says each point once as it comes, with the cap that follows,
and "at most" before the seconds left, since the curve's end time is the latest
possible. The wire examples' "without the cap" is now the curve's highest point,
153 W, as the rule has it. The Rust suite is 2,169 tests with these.

**The curve's calibration, first live run (2026-11-25, 15:08; the owner had installed
the build and agreed; GPU idle at 40 W, battery read first: 100 %, on mains).** It ran
as designed: the cap at 1000 MHz before the load, eight points six seconds apart, the
end by itself after 52 seconds because two points in a row no longer rose, the load
stopped and the cap cleared (read afterwards: no cap). Watched from outside every two
seconds: on mains throughout, the battery neither charging nor discharging, the pair
at most 135 W. Stored:

| cap (MHz) | 1000 | 1500 | 2000 | 2500 | 3000 | 3500 | 4000 | 4500 |
|---|---|---|---|---|---|---|---|---|
| this app's load (W) | 22.9 | 28.1 | 37.8 | 50.4 | 69.9 | 93.3 | 95.8 | 93.2 |
| the owner's experiment (W) | 26 | 34 | 47 | | 87 | | 153 | |

**The curve is too light, and as it stands it must not be used.** Up to 3000 MHz the
app's load draws about a fifth less than the load of the owner's experiment. From
3500 MHz it stops rising at about 95 W, where the other load went on to 152 W.

*Why, found the same afternoon* (the owner agreed to a load on the CPU alone from an
ordinary program; nothing was written; on mains and at 100 % throughout). It was first
put down to where the load runs, the service against the user's session. **That was
wrong.** The service's own load, run from an ordinary program in the user's session,
drew 102 W; the same kernel at normal priority 98 W; the plain kernel 90 W; a single
chain of multiply and add 90 W; integer work with branches and a table 95 W; and the
Python load that had drawn about 145 W at every priority in the morning now drew
116 W in its first case and 103 to 107 W after. Every kind of work, from either place,
ends near 100 W, at an average of 2.7 to 3.4 GHz over the cores where full speed would
be about 4.5. **The machine itself is holding the package to about 100 W sustained
this afternoon,** which it did not in the morning (152 W in the owner's experiment,
141 W in the first run of the clamp). **The owner had the answer: in the morning the
laptop's external liquid cooler was attached, and in the afternoon it was not,** in the
same mode of the manufacturer's program. Without the cooler the machine holds the
package to about 100 W; with it, to much more. This app cannot read either limit. (Under
such a limit every kind of work reads about the same, because the limit is in watts;
without it the kinds differ, as the morning showed: 103 W for the old plain loop, about
150 W for the Python load. What the new kernel draws with the cooler attached has not
been measured.)

- **A curve is a picture of the machine in one state.** The manufacturer's program can
  change the package's limits at any time, and then the same cap draws more. Measured
  under a limit of 100 W, the curve says nothing about what the CPU draws at 4000 MHz
  under a limit of 205 W.
- **Where a curve stops rising, something other than the cap was holding the CPU.**
  That may be the end of what the cores can do, or a limit that can be lifted
  tomorrow; the app cannot tell the two apart.
- *What the rule would make of it:* a share of 127.2 W, a curve that never passes
  96 W, so **no cap needed** — on the machine where 141 W beside the GPU's 174 W lost
  the adapter. The budget was therefore **not** switched on.
- *What follows for the design, whatever the cause:* a curve can only say what its own
  load drew. Where it stops rising is not proof that nothing draws more there, and "no
  cap needed" must not be concluded from it alone.
- *Where the load is made is not open any more:* the service's load is as heavy as an
  ordinary program's.

**What stands beyond the curve's end** (built the same day; it replaces "no cap needed"
in the second design):

- *The curve's last rise* is the first point after which no later point is the band or
  more above it; the last point, for a curve that rises to its end. The first live
  curve's is 3500 MHz.
- *The standing cap is never above it.* A share that is above everything the curve
  reaches is held at the last rise all the same. In the state the curve was measured in
  that costs nothing, since above that cap the CPU drew no more; in a stronger state
  (the cooler attached, a higher mode) it is the only thing standing between the CPU
  and the adapter. There is no "no cap needed" any more: with the budget on and a
  curve stored, a cap always stands.
- *The draws seen at each cap still lift the curve,* and a lifted curve moves its last
  rise with it; so a curve measured in the weaker state learns from the stronger one,
  but only after the draw has been seen once. That is the second line, not the first.
- *The first line is where the curve is measured:* in the state in which the machine
  draws the most (the highest mode of the manufacturer's program, any external cooler
  attached). The command line says so before a calibration starts, and the window's
  page must. A curve from the stronger state is safe in the weaker one: there the
  machine itself holds the CPU lower than the cap does.
- *What this does not cover:* a state stronger than any the curve has seen, met for the
  first time under a load heavier than any seen. On the development laptop, with the
  first live curve (measured without the cooler), the cap would stand at 3500 MHz;
  from the owner's experiment the CPU with the cooler draws about 120 W there, which
  with the GPU's 175 W and the reserve is about 323 W of 330 W. So that curve is to be
  measured again with the cooler attached before the budget is switched on.

With it the engine lost what only "no cap needed" had needed: the governor no longer
takes a cap away on a change of the share, and no longer climbs past the curve's end to
no cap; `idle` is only the moment before the first cap is set. Tested: 2,171 Rust tests
and the window's 609, among them the first live curve itself (a standing cap of
3500 MHz for the share of 127.2 W, and 3300 MHz once a draw of 150 W has been seen at
3500). One test outside the budget that is known to be sensitive to a loaded machine
(`applied::start_up_tests`, the watch settling after two minutes) failed once in the
full run and passed twice alone.

**The curve measured again, with the cooler attached (2026-11-25, 16:07; the owner had
reconnected the cooler, installed the build and agreed; GPU idle at 34 W; battery
100 %, on mains).** It ran as designed again: 62 seconds, nine points, ended by itself,
load stopped, cap cleared (read afterwards: no cap), on mains and not discharging
throughout, the pair at most 147 W.

| cap (MHz) | 1000 | 1500 | 2000 | 2500 | 3000 | 3500 | 4000 | 4500 | 5000 |
|---|---|---|---|---|---|---|---|---|---|
| this app's load, cooler attached (W) | 22.3 | 27.9 | 36.3 | 48.8 | 66.5 | 102.8 | 111.7 | 108.0 | 108.4 |
| this app's load, without (W) | 22.9 | 28.1 | 37.8 | 50.4 | 69.9 | 93.3 | 95.8 | 93.2 | |
| the owner's experiment, cooler attached (W) | 26 | 34 | 47 | | 87 | | 153 | | |

- *The curve's last rise is 4000 MHz,* and the rule gives a standing cap of 4000 MHz
  for the share of 127.2 W (111.7 W on the curve).
- **The app's load is lighter than the load of the owner's experiment at every cap,**
  by 17 % at the floor, 22 %, 29 %, 31 % at 3000 MHz and 37 % at 4000 MHz, in the same
  state of the machine. So it is the kind of work after all, where no limit of the
  machine's flattens the difference: the wide arithmetic of the new kernel draws less
  than an interpreter's mixed work of branches, memory and integer units.
- *What that means for the cap:* at 4000 MHz a load like the owner's draws 153 W, which
  beside the GPU's 175 W and the reserve is about 356 W. **This curve's cap would not
  have kept the adapter.** The budget was not switched on.
- *Open:* a load that is at least as heavy as real work (to be found by measuring kinds
  of work against each other from an ordinary program), and a margin on the curve for
  what no load of the app's can stand for.

**Kinds of work compared (2026-11-25, 16:30; the owner agreed; cooler attached, no cap,
GPU idle at 35 W, from an ordinary program on all 32 processors, ten seconds each; on
mains and at 100 % throughout; nothing written).** The package's draw over the last five
seconds, and how fast Windows says the processors ran, in percent of their nominal
frequency:

| kind of work | W | speed % |
|---|---|---|
| square roots and divisions over an array | 75 | 172 |
| one chain of multiply and add | 85 | 181 |
| the app's kernel, as the service runs it | 103 | 172 |
| the app's kernel at normal priority | 104 | 172 |
| the app's plain kernel, built for this processor | 120 | 169 |
| the kernel, integer work and copies in turns | 122 | 172 |
| integer work with branches and a table | 129 | 182 |
| a little interpreter (opcodes, a stack, values behind pointers) | 133 | 181 |
| the owner's Python load (32 processes) | 142 to 147 | 160 to 165 |

- *At full speed the kinds of work differ by a factor of two,* and wide arithmetic kept
  in registers is among the light ones. What draws is everything at once: branches,
  loads and stores, integer units.
- *The Python load is the heaviest and runs slower than the others,* which says that
  at about 147 W something of the machine's holds it (in this state: this mode, the
  cooler attached). The morning's 152 W fits. If that is the package's limit here, no
  work draws more in this state, and a load that reaches it has measured the top.
- *None of this app's kinds reaches it yet.* The best is 133 W.

*Five more rounds the same afternoon* (the owner gave a standing go-ahead for rounds of
this kind: the CPU alone, nothing written, the GPU idle, each round refusing to start
without a battery, off mains or with the GPU busy; eight seconds a kind; on mains and at
100 % after every round):

| kind of work | W |
|---|---|
| fused multiply-adds over three arrays in the first-level cache | 107 |
| the same in the second-level cache | 126 |
| that, the interpreter and integer work in turns | 126 |
| the interpreter over a flat heap with integer chains, nothing allocated | 130 |
| integer chains with a second table read through the first | 138 |
| chains of integer multiplies, bit counts and stores | 139 to 140 |
| the interpreter with its numbers boxed anew as it goes | 142 to 143, at every heap size from 128 KB to 16 MB |
| integer chains with a chain of multiply-adds beside each | 144 |
| the boxing interpreter and the integer chains in turns | 144 to 145 |
| integer chains with a table inside the first-level cache | 145 |
| **integer chains with a branch nobody can predict and a table of 128 KB** | **146** |
| all of the last four together | 147 |

- *Several kinds end between 143 and 147 W and run a little slower than the lighter
  ones:* that is the machine's own limit in this state, the same the Python load meets.
- **The app's load is now the kind in bold** (`budget/kernel.rs`): eight chains per
  thread, each step a multiply, a rotation and a count of bits, a branch on a bit of the
  result that reads the table one way and not the other, and a store into the table.
  Plain integer code: no instruction set to choose, nothing allocated while it runs.
  Built into the app as the service's own build has it and run from an ordinary
  program: **140 to 141 W as the service runs it** (lowest priority, never throttled),
  145 W at normal priority, where the old kernel drew 103 W. The lowest priority costs
  about 3 %.
- *Not measured yet:* what it draws under each cap, against the owner's 26, 34, 47 and
  87 W at 1000, 1500, 2000 and 3000 MHz. The next curve shows that.

Tested: 2,172 Rust tests.

**The curve with the new load (2026-11-25, 17:47; the owner had installed the build and
agreed; cooler attached, GPU idle at 38 W, battery 100 %, on mains).** As designed
again: 62 seconds, nine points, ended by itself, load stopped, cap cleared (read
afterwards: no cap), on mains and not discharging throughout, the pair at most 188 W.

| cap (MHz) | 1000 | 1500 | 2000 | 2500 | 3000 | 3500 | 4000 | 4500 | 5000 |
|---|---|---|---|---|---|---|---|---|---|
| the new load (W) | 24.6 | 31.4 | 41.3 | 57.4 | 79.4 | 118.9 | 149.3 | 147.6 | 140.4 |
| the old kernel, same state (W) | 22.3 | 27.9 | 36.3 | 48.8 | 66.5 | 102.8 | 111.7 | 108.0 | 108.4 |
| the owner's experiment (W) | 26 | 34 | 47 | | 87 | | 153 | | |
| the owner's over the new load | 6 % | 8 % | 14 % | | 10 % | | 2 % | | |

- *The new load is within 2 to 14 % of the owner's at every cap* (the old kernel was 17
  to 37 % under). It reaches the machine's limit of this state at 4000 MHz.
- *The curve's last rise is 4000 MHz.* For the share of 127.2 W the rule gives a
  standing cap of 3500 MHz, where the curve has 118.9 W.
- *What is still between the curve and the heaviest work known* is that 6 to 14 %. At
  3500 MHz a load like the owner's draws about 120 to 130 W, which beside the GPU's
  175 W is 295 to 305 W against an allowance of 302.2 W. **So the curve needs a margin
  before the budget is switched on;** its size is the owner's choice.
- *What the cap costs on this machine,* now that it can be said in numbers: with the
  budget on, no core runs above about 3300 to 3500 MHz, whether one core is busy or all
  of them. Work that leans on one or two fast cores (most games) loses the top third of
  those cores' speed, although it would not have drawn much. A limit in watts, which
  only the manufacturer's program can set here, would not cost that; the app's advice
  line (a sustained limit of 127.2 W) says what to set there.

**The margin on the curve** (the owner, 2026-11-25: 15 %). The rule reads every draw on
the curve in use 15 % higher than it stands, the floor's included, before it compares
it with the share less half the band. The curve is stored as measured and the draws
seen are stored as seen; the margin is the rule's, applied once, when it reads. The
governor's trimming works on real readings and does not use it. On the development
laptop with the third live curve: 3300 MHz, where the curve has 103.1 W, read as
118.6 W (3400 MHz would read 127.7 W against a target of 123.2 W). The clients say
both figures. Fifteen is what covers the 14 % measured here; it is a constant
(`CURVE_MARGIN_PERCENT`), not a setting.

**The standing cap beside a loaded GPU, first live run (the night of 2026-11-25 to 26;
the owner installed the build with the margin, chose a total draw limit of 300 W for
it, and agreed to each step).**

- *Why 300 W and not the rating.* With the margin the rule holds the pair to at most
  278 to 294 W at a limit of 330 W. The adapter was lost that morning at 304 to 315 W,
  and the owner's own runs a month earlier had the battery falling on mains at about
  267 W for the pair and holding at about 263 W. The reserve was measured with the GPU
  idle and is likely too small beside a GPU at full power. At 300 W the allowance is
  272.2 W, the share 97.2 W, the standing cap 3000 MHz (79.4 W on the curve, read as
  91.4 W).
- *Switched on with the GPU idle (23:29).* The cap was written through the cap control,
  3000 MHz on every class. A load on every processor from an ordinary program drew
  79.4 W for ten seconds, the curve's own figure.
- *Something the laptop did, not explained.* The owner then started FurMark and saw it
  held at 24 frames a second with the GPU at about 50 W for a while, then normal. The
  driver's counters, read minutes later, had 9.9 seconds of hardware power braking and
  17.9 seconds of software slowdown since that afternoon's start of Windows; Windows
  logged no change of the power source and the battery never discharged. It was the
  same thing the first run of the clamp met that morning. Tried afterwards: FurMark
  closed and started again with the budget on (02:59) reached 174 W within half a
  minute with the counters unmoved, so the cap by itself does not bring it on; and the
  pair held at 256.5 W for ten seconds (below) without it, so that level does not
  either. What remains is the moment itself: the service installed a minute before,
  the budget just switched on, and possibly FurMark starting while the ten-second CPU
  round was still running. **Not reproduced, not understood.**
- *The staged run (03:00).* Beside FurMark at 174 to 175 W, this app's work at normal
  priority on 4, 8, 16 and 32 threads, ten seconds each, from an ordinary program that
  looked at the power state four times a second and would have stopped at once off
  mains, with the battery giving power, with the pair over 280 W or the GPU under
  120 W. Every stage ran:

  | threads | 4 | 8 | 16 | 32 |
  |---|---|---|---|---|
  | CPU (W) | 33 to 36 | 35 to 46 | 49 to 61 | 82 |
  | the pair (W) | 207 to 210 | 210 to 220 | 224 to 236 | 256.5 |

  On mains and not discharging throughout, the battery at 100 %, the GPU never under
  173 W, no brake and no slowdown flag in 113 readings, the driver's counters unmoved.
  **With every processor busy beside a GPU at its limit, the pair stood at 256.5 W,
  15.7 W under the allowance,** where that morning, without a cap, it went to 315 W
  and the adapter was lost.
- *The governor had nothing to do,* which is the design: the pair never passed the
  allowance, so no trim was made and none is recorded.
- The budget was switched off afterwards, as announced; the cap was read back as gone.

Not seen yet: the same for minutes rather than seconds (whether the battery gives power
at 256 W); a heavier CPU load than the app's beside the GPU; the limit at 330 W; the
governor trimming; the cap across a change of the plan, a shutdown, a killed service;
and what brought on the brake at 23:30. One wart: the first state after switching on
says that no sustained limit can be given, until the first pass has read the GPUs'
limits in force.

**A longer run, stopped by its own safeguard, and a control (2026-11-26, 03:12 to
03:16; the owner chose the longer run and closed FurMark for the control).**

- *The run.* FurMark had run for thirteen minutes (GPU 174 W, 72 C). The budget was
  switched on beside it (cap 3000 MHz; no brake, the GPU stayed at 174 W) and the app's
  work started on all 32 processors at normal priority, meant for five minutes. After
  18 seconds Windows counted no battery (Kernel-Power 521: 0 at 03:12:47, 1 again at
  03:12:52) and the tool stopped every thread within a quarter of a second, as it is
  meant to. The battery came back at 99 %, charging at about 6 W: the firmware had
  announced it anew as it left 100 %, which is this laptop's routine.
- *What the logs have.* The CPU at 82 W. **The battery's voltage fell from 16.19 V to
  15.97 V within the first seconds and stayed there, while Windows said "not
  discharging" at a rate of 0 throughout.** The GPU's draw fell to 127 to 150 W with
  its use at 26 to 70 % and no limiter flag: FurMark was short of processor time,
  because the load ran at normal priority (in the ten-second run before it had not
  been). So the pair was 256 W for the first second or two and 210 to 233 W after. No
  brake; the driver's counters unmoved.
- *The control.* With FurMark closed and the budget off, the same work uncapped on all
  32 processors for thirty seconds: 144 W falling to 132 W on the CPU, the GPU idle at
  38 W, about 205 W for the whole machine. **The battery went on charging at 4.5 to
  5 W and its voltage did not move** (16.37 V throughout). A jump in the CPU's load by
  itself does not bring the battery in.
- *What follows, as far as it goes.* The battery gave power in the run and not in the
  control, nor during FurMark alone (about 223 W for the whole machine, the voltage
  steady for thirteen minutes). The run began at about 285 W for the whole machine
  (256 W and the reserve). So somewhere between 223 W and 285 W this laptop, warm,
  lets its battery help; the owner's runs a month earlier put it near 295 W by the
  gauge. How much the battery gave is not known (the gauge moves in whole percents),
  and it is one trace.
- **At 100 % this laptop does not tell Windows that its battery is discharging on
  mains.** The drain guard as designed (slice 5) watches that flag and would have seen
  nothing; the battery's voltage is the only sign there is. The guard's design has to
  start from that.
- *A load beside a game runs at the lowest priority,* as the service's own does:
  otherwise it takes the game's processor time and the test measures less than it
  means to.
- *A total draw limit of 300 W is at the edge on this laptop,* not under it. At 280 W
  the rule gives 2600 MHz (61.8 W on the curve, read as 71.1 W) and a pair of about
  237 to 246 W under the heaviest work known. Not tried.
  **(Corrected two nights later by the experiment's first row: 300 W held for thirty
  seconds with the battery untouched; see "The drain guard, second design".)**

The budget was switched off after the run and the cap read back as gone. Nothing was
changed for the control.

**At a total draw limit of 280 W (2026-11-26, 03:32 to 03:35; the owner chose it and
started FurMark).** The limit gives an allowance of 252.2 W, a share of 77.2 W and a
standing cap of 2600 MHz (61.8 W on the curve, read as 71.0 W). Switched on with the
GPU idle, the service's own load on every processor drew 62.1 W under it. Then, beside
FurMark at 174 to 175 W, after twenty seconds of only watching, the app's work at the
lowest priority on 8, 16 and 32 threads, twenty seconds each, with the stops of the
runs before (the pair's at 260 W):

| threads | 8 | 16 | 32 |
|---|---|---|---|
| CPU (W) | 35 to 36 | 45 to 49 | 63 |
| the pair (W) | 210 to 211 | 219 to 224 | 237.5 |

- Every stage ran. On mains, the battery at 100 % and neither charging nor
  discharging. **The battery's voltage did not move:** 16.255 V before, through all
  three stages and after, but for single steps of the reading's last digit (23 mV),
  where the run at 256 W had it fall by about 0.2 V in its first seconds.
- *At the lowest priority the load left FurMark alone:* the GPU stayed at 173 to
  175 W and at 100 % use in all 202 readings; no brake, no slowdown flag, the driver's
  counters unmoved.
- So on this laptop, as it was that night, **a pair of 237.5 W (about 265 W for the
  whole machine) leaves the battery alone and one of 256 W (about 285 W) does not.**
  A total draw limit of 280 W is the highest shown to hold; 300 W is not shown to.
  Twenty seconds at the top, once.

The budget was switched off afterwards and the cap read back as gone. The stored limit
is 280 W.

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
- *The numbers,* each with its figure, where it came from and when, and its control:
  the adapter's rating (a box, Save, Clear); the total draw limit (a box, Save, "Use the
  rating"); the system reserve (measured or entered; "Measure", and a box to enter or
  adjust it); the CPU's curve ("Measure"). Under the limit a standing note: the rating
  is the adapter's own figure, and a laptop may let its battery help below it; how to
  tell (the battery's line on the dashboard while everything is busy) and that the
  limit is then to be lowered. *(Choice 2: what the limit is before the user has set
  one. As now, the rating; or a share of the rating, since the one laptop measured
  holds at 280 W of 330 W, which is 85 %. Recommended: the rating, with the note, until
  the drain guard can find the figure by itself; one laptop is not a rule.)*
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
- *Two sentences made right on the way.* The note under the limit said to watch for
  "discharging" on mains; the night before had shown that this laptop does not report
  it at 100 %, so the note names the falling charge as the sign as well. The command
  line's sentence for `let_go` still said the cap was taken away; it stays where it
  stands.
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

- *What the first design assumed and the machine does not do.* The guard was to watch
  for "on mains and discharging". On the development laptop, with the battery full, the
  battery gave power beside a busy CPU and GPU while Windows reported it as not
  discharging at a rate of 0 the whole time (the night of 2026-11-25). The first sign
  was the battery's voltage, down by about 0.2 V within seconds; the second, later, its
  charge leaving 100 %. So the flag alone would have seen nothing.
- *What there is to watch,* each from Windows' documented battery interface, readable
  without rights: the discharging flag and rate (where a machine reports them); the
  battery's **voltage**; its remaining charge; and whether it stops charging under
  load. What the voltage does is known from one trace on one laptop: steady to one step
  of the reading (23 mV) at rest and under loads the adapter carries; a fall of about
  200 mV in the first seconds of a load it does not carry. It also moves for other
  reasons (about 120 mV down, over minutes, when a charge ends), so a rule needs both
  the size and the speed of the fall, and the draw rising with it.
- *First step, with nothing steered:* the system sample gains the battery's voltage;
  the command line's monitor and the window's power card show it; and **an experiment
  on the machine** finds what the voltage does at a row of loads: the budget on at
  total draw limits from 270 W upwards in steps of 10 W, FurMark and the app's work at
  the lowest priority beside it, thirty seconds each, stopping at the first limit where
  the battery helps. That gives the laptop's own figure (it lies between about 265 W
  and 285 W for the whole machine) and the numbers the rule needs. Every step with the
  owner's agreement and the stops the runs so far had. *(Choice 1: this read-only step
  and its experiment first, or a rule built now from the one trace. Recommended: the
  step first; a rule from one trace would be a guess with a number on it.)*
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

**The experiment, first row (2026-11-26, 05:06 to 05:10; the owner agreed; FurMark
running at 174 to 175 W, the battery at 100 % and at rest, 16.185 V).** The budget on at
each limit in turn, ten seconds of watching, then the app's work at the lowest priority
on all 32 processors for thirty seconds, the battery's voltage read every two seconds:

| limit (W) | 270 | 280 | 290 | 300 |
|---|---|---|---|---|
| standing cap (MHz) | 2400 | 2600 | 2800 | 3000 |
| CPU (W) | 55.0 | 63.4 | 72.1 | 83.7 |
| the pair (W) | 229.4 | 237.9 | 246.7 | 258.0 |
| the battery's voltage under the load | unmoved | unmoved | unmoved | unmoved |

- **At none of the four did the battery help:** 16.185 V before, under and after each
  load, to the reading's last digit; never charging, never discharging, the remaining
  charge the same; the GPU at 174 to 175 W throughout; no brake. Every stage ran to its
  end. The budget was switched off afterwards and the limit put back to 280 W.
- **That corrects what was concluded the night before.** There the voltage fell by
  0.2 V with the pair between 210 and 256 W, and it was taken to mean that about 285 W
  for the whole machine is more than the adapter carries. Here 258 W for the pair
  (about 286 W for the machine) was carried for thirty seconds with nothing from the
  battery. What differed in the earlier run: the load ran at normal priority and took
  FurMark's processor time, so that the GPU's draw swung between 127 and 156 W from
  one second to the next; and the battery sat exactly at the edge of 100 %. A battery
  that covers quick swings of the draw while the adapter's regulation follows is one
  reading of it; it is not established.
- *So the laptop's own limit has not been found yet;* it is above 300 W. The row is to
  go on upwards (310, 320, 330 W), each step with the owner's agreement, since the
  adapter was lost that morning with the pair at 304 to 315 W and no cap.
- *For the guard's rule this matters:* a fall of the voltage alone, for a few seconds,
  is not yet proof that the limit is too high. The rule has to tell a battery that
  smooths a swing from one that carries a steady share.

**The experiment, second row (2026-11-26, 05:27 to 05:31; the owner agreed; the same
arrangement, the tool's stop for the pair held at 295 W).**

| limit (W) | 310 | 320 | 330 |
|---|---|---|---|
| standing cap (MHz) | 3100 | 3200 | 3300 |
| CPU (W) | 87.8 | 88.5 to 90.6 | 97 to 104 |
| GPU (W) | 174.4 | 174.5 | 128 to 163, about 146 on average |
| the pair (W) | 262.2 | 263 to 265 | 215 to 259 |
| the battery's voltage under the load | unmoved | unmoved | unmoved |

- *At 310 and 320 W* everything was as in the first row: the GPU at its 175 W, the
  battery untouched.
- **At 330 W the GPU lost about 25 to 30 W within a second of the CPU's load starting,**
  and had them back within a second of its end. Run twice, the second time with the
  GPU's limit, use and limiter flags read twice a second: its limit in force stayed
  175 W, no brake and no slowdown flag showed, its use stayed near 100 % at first, and
  its draw settled around 150 W. The first time the tool stopped the stage after ten
  seconds on its own rule (a reading under 120 W). The battery's voltage did not move
  either time.
- *What that is,* as far as it can be told from outside (**withdrawn; see "The GPU's
  logs of those runs, read again" below**): the GPU's 175 W on this laptop
  are 150 W and 25 W that the platform lends it while the CPU leaves room (the old
  app's notes on this machine say as much); with the CPU near 100 W the platform takes
  the 25 W back. It is the machine's own sharing between the two, not the adapter
  giving out, and not something this app sets or reads.
- (**Withdrawn by the observing run of 2026-11-26 noon, below.**) **So on this laptop a
  total draw limit of 320 W is the highest at which the GPU keeps
  all of its limit beside a CPU that is busy on every core:** cap 3200 MHz, CPU about
  90 W, the pair about 265 W, the battery untouched. At 330 W the cap is 100 MHz
  higher and the GPU pays 25 W for it.
- *The laptop's limit by its battery has still not been found:* the battery gave
  nothing at any of the seven limits. Above 320 W the platform's sharing comes first.
- *For the rule that sets the share this is new:* the share is worked out against the
  highest limit a GPU can be given (175 W), but the platform lends part of that limit
  only while the CPU stays low. A machine can therefore have a CPU level above which
  the GPU's real limit falls, and neither figure is on any interface this app reads.
  What can be seen is its effect: the GPU's draw well under its limit in force while
  it is fully used and the CPU is busy.
- *Thirty seconds at each limit, twice at the last.* Minutes at 320 W have not been
  run.

**Minutes at 320 W (2026-11-26, 05:33; the owner agreed).** Meant for five minutes; the
tool stopped it after two and a half on its own rule (a GPU reading under 120 W).

- The CPU drew 93.5 W this time, steady, at the same cap of 3200 MHz at which it had
  drawn 88.5 to 90.6 W six minutes before. **The GPU was without its lent watts from the
  first second:** 139 to 146 W on average over each half minute, between 118 and 173 W
  from one reading to the next; the pair about 235 W. Back at 174 W within a second of
  the load's end.
- The battery was untouched for the whole two and a half minutes: 16.185 to 16.208 V,
  never charging or discharging, the same charge. No brake, the driver's counters
  unmoved.
- (**Withdrawn by the observing run of 2026-11-26 noon, below.**) **So the edge is
  narrower than the row made it look:** at about 90 W on the CPU the
  GPU keeps its 175 W, at about 93 W it does not, and the same cap gave both within
  minutes of each other. A cap on frequency does not pin the watts to that precision
  (a warmer processor draws a few watts more at the same frequency).
- *Above the edge the machine does less, not more:* the pair was 235 W with the GPU
  cut back, against 258 W at a limit of 300 W with the GPU whole.
- **For this laptop the limit to live at is 300 W:** cap 3000 MHz, the CPU about 84 W,
  six or more watts under the edge, the pair 258 W, the GPU whole, the battery
  untouched. Thirty seconds were run there in the first row; minutes have not been.
- *For the guard this is the sign to act on* (**not established; see "The GPU's logs
  of those runs, read again" below**)*,* and a better one than the battery ever
  gave here: **a GPU that is fully used, on mains, whose draw stays well under its
  limit in force while the CPU is busy.** The platform is taking from the GPU what the
  CPU is using. The guard's learned limit is to come down until that stops. What "well
  under" and "stays" are in numbers is to be chosen from these logs: here the draw sat
  25 to 50 W under the limit from the first second and for as long as the load ran.
- *And for the rule of the share:* nothing in it knows of watts that are lent. On a
  machine like this one the share that the arithmetic gives (the allowance less 175 W)
  can be right by the adapter and still too much for the platform's own sharing.

- *The owner's own experience fits* (told the same morning): with the old tools he
  had raised the envelope the CPU and the GPU share, and the input current, and the GPU
  then reached 250 W, but only while the CPU's load was low (250 W in FurMark, 200 to
  220 W in most games). What this app reads as the "platform power budget" is 350 W on
  this machine (range 175 to 350 W, nothing applied by this app), which is far above
  the 265 W or so at which the GPU gave way here; and the GPU did not give way watt
  for watt, as a shared pool would have it, but by 25 to 50 W at once. So either
  another figure binds here, or that one is counted differently from the two draws
  this app adds up. Not known.

The budget was switched off afterwards, the cap read back as gone, and the stored limit
put back to 280 W.

The owner then chose **300 W as the stored limit** for this laptop (2026-11-26).

*The guard's first step is built (2026-11-26): the battery's voltage in every sample.*
Nothing is steered or judged by it.

- *Read* through Windows' documented battery interface (the battery device class, the
  battery's tag, its status), for reading only, by a reader that keeps its handles and
  lists the batteries anew, at most every two seconds, when a read fails; a read in
  those seconds is none. With several batteries the lowest; if one of them cannot be
  read, none. 0 and anything above 100 V are no reading. On the development laptop it
  read 16.185 V and 16.161 V.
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

**What the experiment changed in the guard's design** (as it was read that morning; **not
established, see the next record**): on this laptop the battery never gave the sign; the
GPU did. The rule's first sign was therefore to be a GPU on mains that is fully used and
whose draw stays well under its limit in force while the CPU is busy, with the battery's
voltage and flags second.

**The GPU's logs of those runs, read again (2026-11-26, midday, before any rule was
built). They do not show what the records above say they show.** The driver's own
readings, twice a second, for the second run at 330 W and for the minutes at 320 W:

| | before the load | 330 W, thirty seconds | 320 W, two and a half minutes |
|---|---|---|---|
| GPU's draw (W) | 172 to 175 | 129 to 163, about 147 | 117 to 173, about 142 |
| GPU's use (%) | 95 to 100 | 91 to 100 at first, 58 to 82 later | 53 to 87 on average over ten seconds, down to 28 |
| GPU's clock (MHz) | 2190 to 2310 | 2235 to 2355 | 2306 to 2355, at its top most of the time |
| the driver's power-cap flag | on | on | **off** in two readings of three |

- *A GPU that is held under a lower power limit* stays fully used, keeps the driver's
  power-cap flag and lowers its clock. Here the clock went **up** to its top as the
  draw fell, the use fell, and in the longer run the flag went off. That is the
  picture of a GPU that has less work to do, or whose work is interrupted, not of one
  whose 25 lent watts were taken back. **"The platform takes the 25 W back" (above,
  under the second row) and "the GPU was without its lent watts" (under the minutes
  at 320 W) are withdrawn as findings;** they were a reading of the draw alone.
- *"Its use stayed near 100 %"* was true of the first seven seconds at 330 W only.
- *"The driver's counters unmoved" proves nothing:* the driver's total for power
  capping read the same before and after five and a half minutes in which its own
  flag for it was on most of the time. Those totals are not kept up to the second.
- **What stands:** beside the app's work on all 32 processors the GPU's draw fell by
  25 to 50 W, swinging from one reading to the next, in the three runs from 05:29:50
  on (330 W twice, 320 W for minutes) and in none of the six before (270 to 320 W,
  thirty seconds each); it was back within a second of the load's end each time; the
  battery gave nothing in any of them.
- **Three readings, none established.** (a) *The platform's sharing lowers what the
  GPU is granted:* the owner's experience with the shared envelope speaks for it; the
  clock going up and the flag going off speak against it. (b) *FurMark is fed more
  slowly by a CPU that is busy on every processor:* the GPU's side looks like it; but
  the same work on every processor at lower caps, where FurMark's own thread runs
  slower still, left the GPU whole, and a starved GPU draws steadily less rather than
  swinging. (c) *The firmware brakes the GPU in short pulses when the machine's draw
  passes a level of its own* (about 265 W for the pair, 293 W or so for the machine):
  the level and the swinging fit; the driver's flag for a hardware brake was off in
  every reading, which may or may not mean anything at two readings a second.
- *It may also be time and not level:* the three runs in which the draw fell were the
  last three of the night, and 320 W held four minutes before it did not. The
  difference of 3 W on the CPU by which the record above explains that is thin.
- **What this changes.** The stored limit of 300 W stays: nothing fell there, the
  battery was untouched, and it is the owner's choice. "The edge is at 90 to 93 W on
  the CPU" stands as what was seen with FurMark beside the app's work, not as a
  property of the platform. And **the guard's rule is not built on "a fully used GPU
  under its limit":** in these runs the GPU was not fully used, and a rule that
  learns a limit and keeps it must not learn it from a GPU that is merely being fed
  slowly.
- *What settles it, with nothing new written to the machine:* two steps of the same
  experiment beside one and the same FurMark, 270 W and then 330 W, thirty seconds
  each, read through the service's own samples, which the build of that morning now
  keeps: what the platform grants the GPU from second to second, the limiter's
  reasons, the GPU's use, clock and core voltage, the battery's voltage; and beside
  them the processor seconds of FurMark's own busiest threads over each load. If the
  GPU is whole at 270 W, with every processor as busy and FurMark's thread slower,
  (b) is out; the grant and the limiter's reasons then tell (a) from (c). The
  readers for it are written (`local/analysis/cpu-cap/service_history.py`, and the
  experiment's script calls it after each step); the run waits for the owner's
  agreement.
- *Seen with the service installed that noon and FurMark alone* (the owner's own
  three minutes, read from the service's samples afterwards): draw 174 W, granted
  175.0 W in every sample, limiter reason "power" in all but a handful (those with
  "voltage reliability" beside it), use 98 to 99 %, clock about 2250 MHz, the
  battery at 16.161 to 16.185 V. So the service reads all of it on this machine.

**The observing run (2026-11-26, 12:42 to 12:44; the owner agreed; one FurMark at 174
to 175 W and about 200 frames a second, the battery at 100 % and 16.185 V).** The two
steps as described, the app's work at the lowest priority on all 32 processors for
thirty seconds at each, read from the service's own samples once a second:

| limit (W) | 270 | 330 |
|---|---|---|
| standing cap (MHz) | 2400 | 3300 |
| CPU (W) | 54.1 to 54.6 | 99.9 to 104.7 |
| GPU's draw (W) | 173.5 to 174.9 | 173.6 to 175.0 |
| what the platform granted the GPU (W) | 175.0 in every sample | 175.0 in every sample |
| GPU's use, limiter's reason | 100 %, power | 100 %, power |
| the pair (W) | about 229 | 275 to 279 |
| FurMark's frames a second, before and after | 231, 197 | 198, 200 |
| FurMark's busiest thread, processor seconds over the load | 5.3 | 4.0 |
| the battery | not used | not used |

- **The GPU kept all of its limit at 330 W, beside a CPU at 100 to 105 W and with the
  pair at 275 to 279 W.** That is more on the CPU and more for the pair than in any
  of the three runs of the night in which the GPU's draw fell. So neither a level of
  the CPU's draw nor a level of the pair's makes the GPU give way on this laptop:
  readings (a) and (c) above are out as levels, and with them **"the edge at 90 to
  93 W on the CPU" and "320 W is the highest limit at which the GPU keeps its limit"
  are withdrawn.**
- *What differed from the night is the GPU's load.* This FurMark is heavy by the
  frame: the GPU held 175 W at a clock of about 1700 MHz, 200 frames a second, and
  FurMark's busiest thread used about a sixth of one processor. The night's (and that
  noon's) held 175 W at about 2250 MHz, so with lighter frames and more of them for
  the CPU to prepare. That points at reading (b), the GPU being fed more slowly while
  every processor is busy; it does not prove it, since the night's FurMark was not
  read this way. **What a game loses to a CPU cap or to a busy CPU in its own frame
  rate is not the adapter's business and not the guard's.**
- *The battery:* never charging or discharging, the same charge. Its voltage was
  47 mV lower for twelve seconds of the load at 330 W and back while the load still
  ran; and 71 mV lower for three seconds before the load at 270 W had begun, with the
  CPU at 20 W. **So falls of 50 to 70 mV for seconds happen with nothing loaded;** the
  one trace of a battery that helped showed 200 mV.
- *Put back afterwards:* the budget off, no cap in the plan, the limit at 300 W, each
  read back.
- **For the stored limit:** 300 W was chosen for an edge that is not there. Thirty
  seconds at 330 W, the adapter's rating, have now been carried twice with the
  battery untouched, the second time with the GPU whole. Minutes have not been run
  at 330 W or at 300 W, and the adapter was lost on 2026-11-25 with the pair at 304
  to 315 W. Whether to raise it is the owner's choice.
- **For the guard:** "a GPU under its limit" is not a sign of anything this app
  steers, and is no part of the rule. The guard watches the battery, as the second
  design has it. On this laptop, under the standing cap, the battery has not helped
  at any limit up to the adapter's rating; the guard is a net for what was not
  measured: an adapter that gives less than its label, a reserve that is too small,
  another machine.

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
  two thirds of the limit in use or more. 150 mV lies between what was seen at rest
  (up to 71 mV, for seconds) and the one trace of a battery helping (200 mV); a
  charge that ends lowers the voltage by about 120 mV over minutes, which a
  comparison with the minute before does not catch. **(Changed on 2026-11-26: the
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
- *A sample without a battery* (this laptop's firmware withdraws it for seconds)
  breaks every run of samples and proves nothing.
- *Where a machine gives no voltage* the guard watches the flag alone; where it gives
  neither, it says that it cannot watch.
- *Storing a new adapter rating forgets the learned limit:* it was learned for the
  adapter before. Setting the user's own limit does not.
- *On the wire:* the budget's state gains `limit_in_use_mw` and `guard` (its status,
  the learned limit with its origin, the newest sag, the newest proof that was not
  learned from); one new method, `forget_learned_limit`, at the `configure` level.
- *Kept across restarts:* the learned limit, in the budget's own file. The newest
  sag and the proof not learned from are the running service's memory.

*The guard's rule is built (2026-11-26), against fakes; it has not run on the machine.*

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
  was learned" is the way back, and a machine that does this is not known. The 150 mV
  of a sag rest on one trace.
- **The sag as a share of the resting voltage** (owner, 2026-11-26: the app is for a
  large audience, not for the development laptop; "yes, make it relative"). A sag was
  150 mV under the resting value and over within 75 mV of it: figures in millivolts
  taken from one battery that rests at 16.185 V. Batteries rest at different voltages
  (three cells in series near 12 V, four near 16 V), and the same strain moves each by
  its own share, so the same millivolts would be too deaf on one machine and too jumpy
  on another. Now: **low is 0.9 % of the resting value or more under it, and back is
  within 0.45 % of it,** each to the nearest millivolt, of the resting value the guard
  already keeps (`SAG_PER_10000`, `SAG_END_PER_10000`, `sag_mv`, `sag_end_mv` in
  `gt_core::guard`). On the development laptop that is 146 mV and 73 mV, so nothing it
  showed is judged differently: its wobble at rest (71 mV, 0.44 %) is not low, its one
  trace of a battery that helped (200 mV, 1.2 %) is. On a battery resting at 12.4 V it
  is 112 mV and 56 mV. The log's sentence for a sag's end names the figure for the
  battery at hand ("back within 0.073 V of 16.185 V"). Nothing on the wire or in the
  clients changed: a sag carries its resting value and its fall, as before. Everything
  else of the rule is as it was. **The fraction itself still rests on one machine's
  readings;** what would correct it is traces from other batteries, which the service's
  log gives whenever a sag is recognised. 2,258 Rust tests (a three-cell battery beside
  the four-cell one, through the rule).
- *Added the same day, after the commit of the rule:* while a learned limit stands, the
  page says under the rating's box that saving another rating, or clearing it, forgets
  it; the switch-on question names a learned limit that is in use, with its proof and
  the way back; and `gputuner adapter set` and `adapter clear` say when the learned
  limit went with the old rating (`--json`: `forgot_learned_limit_mw`), for which they
  read the budget before the change and, when something was learned, after it. 2,247
  Rust tests; 706 in the window.

*The budget's fixed watts, read for machines other than the development laptop
(2026-11-26, after the owner's "this software is meant for a large audience").* Every
constant of the budget was read again for whether it is a share, a time, or a figure in
watts or megahertz that fits this laptop. The times, the shares (the curve's margin of
15 %, two thirds for "near the limit", a third for an idle GPU, 30 % of charge) and
the cap's floor and step carry to other machines. Three figures in watts do not:

- **The band of 8 W breaks the budget on a low-power CPU.** It is used for three
  different things. (1) *The clamp's band:* the governor leaves the cap alone within 8
  W under the allowance, the standing cap aims half a band under the share, a sag's
  trim is worth one band, and the guard learns in steps of one band. On a 65 W adapter
  8 W is an eighth of everything. (2) *What counts as a rise of the CPU's curve:* the
  calibration stops when two points in a row rose by less than 8 W ("the cap no longer
  binds"), and the standing cap never goes above the last point that a later one tops
  by 8 W. A CPU of the 15 to 45 W classes rises by less than 8 W for every 500 MHz
  over its whole range. Worked through the code as it is, for a curve of 5.0, 6.5 and
  8.0 W at 1000, 1500 and 2000 MHz: the calibration ends after those three points, the
  curve's last rise is its first point, and **the standing cap is the floor of 1000
  MHz whatever the share**. The development laptop's own first step (24.6 to 31.4 W)
  is under 8 W already. (3) *Whether a curve holds together:* a fall of more than 8 W
  between two points refuses it; on a small CPU no fall would ever be refused.
- **The calibration's headroom of 15 W** (it stops raising the cap that far under the
  allowance) is 5 % of this laptop's limit and a quarter of a 65 W adapter.

**Proposed 2026-11-26; the owner agreed the same day ("yes, as proposed"):** each of the
three takes the scale of the thing it judges. Each is taken to the nearest tenth of a watt.

| figure | today | proposed | on this laptop at 300 W | on a 65 W adapter |
|---|---|---|---|---|
| the clamp's band, and the guard's learning step | 8 W | 2.5 % of the total draw limit in use, at least 1 W | 7.5 W (8.3 W at 330 W) | 1.6 W |
| a rise or a fall of the curve | 8 W | 5 % of the highest draw the curve has reached, at least 0.5 W | 7.5 W at its top of 149.3 W | 0.8 W for a CPU that tops at 15 W |
| the calibration's headroom | 15 W | two bands: 5 % of the limit in use, at least 2 W | 15.0 W | 3.2 W |

- *On the development laptop nothing that was measured is judged differently:* its
  curve still ends its rise at 4000 MHz (149.3 W, with 147.6 and 140.4 W after it), the
  fall of 7.2 W at its end still passes, and the standing cap for 300 W is still 3000
  MHz (the target moves from 93.2 to 93.4 W; 3000 MHz reads 91.4 W and 3100 MHz 100.4
  W).
- *The curve's scale is "the highest draw reached so far" while it is being measured,*
  so that a small first step on a big CPU (6.8 W of 31.4 W) counts as the rise it is.
- *What it costs:* the band stops being one constant. The pure functions of `gt-core`
  that take it (`standing_cap`, `curve_rise_end_mhz`, `learned_limit_mw`) take a figure,
  the governor and the guard are given it with each reading, and the log's sentences
  name the figure in force. Neither client states the band today, so the wire need not
  change. Many tests pin 8 W and are worked again.
- *What stays one machine's evidence:* the 2.5 % and the 5 % are this laptop's 8 W
  turned into shares. No small machine has been measured.
- Also read, and left: the energy meter's instance is found by this laptop's names (an
  AMD processor's are not known; already under "Left open"); the cap is written for
  three efficiency classes, which is Windows' own number of them.

*The shares are built (2026-11-26), against fakes; the installed service is older.*

- *In `gt-core`:* `clamp_band_mw(limit in use)`, `curve_rise_mw(highest draw)`,
  `curve_headroom_mw(limit in use)` and `learn_step_mw(limit in use)` take the place of
  `CLAMP_BAND_MW`, `CURVE_HEADROOM_MW` and `LEARN_STEP_MW`; `standing_cap` takes the
  band; `curve_rise_end_mhz` judges a curve by its own highest draw.
- *In the engine* the band is worked out in every pass from the limit in use at that
  moment and handed to the governor with its reading and to the rule; a limit learned
  in a pass changes the band in that same pass. The calibration fixes its headroom at
  its start, as it does the allowance. "No longer binds" counts the newest point into
  "the highest draw measured so far". With no limit in use there is no band: the rule
  refuses, the governor moves nothing and a trim lowers nothing (the allowance's own
  refusal is what is said, since it comes first).
- *The sentences* name the figure in force: "less half the band of 8.3 W", "less one
  band of 8.3 W", "two points in a row each rose by less than 7.6 W (5 % of 152.0 W,
  the highest draw measured so far)", "by more than 3.0 W (5 % of 60.0 W, the curve's
  highest draw)". Before a calibration the command line says the rule, "the CPU and the
  GPUs together no closer to the allowance than 5 % of the total draw limit": it reads
  no state before `--yes`, so the figure for a state, which is written and tested, is
  not what a user sees today.
- *The wire and the clients* did not change. One example did: in `budget.event.json`
  the draw a limit was learned from, and its sag's, are 263 W where they were 262 W, so
  that the learned 285 W is still what the rule gives (294 W less 8.3 W).
- *What moved at limits other than the development laptop's:* figures that follow from
  a band of 8.3 W at 330 W in place of 8 W (a learned limit of 302 W for 303 W in one
  test, a standing cap a step lower for a share of 149 W). At 300 W the laptop's
  standing cap is 3000 MHz as before, its curve ends its rise at 4000 MHz and holds
  together; each is a test now, on the curve as it was measured.
- *A low-power machine, through the engine with fakes:* a CPU whose draw goes from 5 to
  15 W on a 65 W adapter with a reserve of 10 W is measured to its real end (ten points,
  not three), its curve stops rising at 4500 MHz, and beside a GPU of 40 W its standing
  cap is 3400 MHz, not the floor. The governor's band there is 1.6 W and the guard's
  step 1.6 W (54 W learned where 8 W would have given 48 W).
- Tested: 2,268 Rust tests; 233 and 504 in the window (737). The releases are built.
- Left open: no small machine has been measured, so 2.5 % and 5 % are the laptop's 8 W
  as shares; the floors of 1 W, 0.5 W and 2 W are judgement, not measurement.

*The rest of the code, read the same way (2026-11-26).* Every place outside the budget
where the code cites the development laptop was read for whether it is a figure that
fits only that machine. None was found:

- *The vendor interface's buffers* (sizes, version words, offsets of the power policies,
  the thermal limit and the platform controller) were confirmed on one GPU and one
  driver. They are interface facts, and a driver that does not know a version word is
  answered as refused with nothing decoded, so the control reads `unavailable` there.
  That is the largest thing a wide audience will test for this app: other GPU models
  and driver branches.
- *The platform controller's habits* (what its two values beside the target are, that it
  clears the policy's own limit after it took a target, that it follows the board power
  maximum) are recorded as seen, and the code does not rest on them: the wait for the
  clearing looks until it is gone and gives up after two seconds, and every write is
  read back and watched.
- *The app's own choices* that happen to have been tried here carry over: the cap's
  floor of 1000 MHz and its steps of 100 MHz, the soft limit at 1.5 times the factory
  maximum, the current ceilings' proportion.
- *One share is a measurement of this machine:* the curve's margin of 15 %, which is how
  far this app's load fell short of the heaviest work known on the laptop's processor.
  Another processor may differ; the governor steers by the measured draw whatever the
  curve says, and the guard watches the battery.
- **Which versions of Windows the app supports: Windows 10 and Windows 11** (owner,
  2026-11-26). Tuning and the override need nothing that Windows 10 lacks as far as is
  known. **The adapter budget needs the CPU's energy meter, which Windows 11 provides
  and Windows 10 usually does not;** on a machine without it the budget cannot be
  switched on, the capability `cpu_power` reads `unavailable`, and the reason every
  client shows now ends "(Windows 11 provides them on most machines; Windows 10
  usually does not)". The Windows the app runs on is not looked up for that sentence:
  it says what is usual. Left open: nothing has been run on Windows 10, so "as far as
  is known" is a reading of the code (the power plan's settings, the battery, the
  pipe and the service use interfaces that Windows 10 has), not a test. "Product", at
  the top of this document, names the versions.

*The guard's first look on the machine (2026-11-26, 18:45 to 18:48 local time; the owner
agreed to it; the service installed is the build of 17:22, with the guard and the
safeguard's battery part).* The machine idle on mains, the battery at 100 % and 16.208 V,
the GPU idle, no load of this app's or anybody's.

- `gputuner budget on` (18:45:34): the budget is on, the allowance 272.2 W, the CPU's
  share 97.2 W, and the standing cap of 3000 MHz was set at once: the cap's own command
  read it as applied by GPUTuner, and the Balanced plan held 3000 MHz on mains on every
  efficiency class six seconds later.
- *The guard* read `watching` at once and at every read for the 165 seconds, with no sag,
  nothing learned and nothing set aside as not learned; the limit in use stayed 300 W.
  The battery's voltage read 16.208 V in every sample, and its flag never said
  discharging. The clamp read `holding` at 3000 MHz with the CPU at 15 to 17 W and the
  GPU at 37 W.
- `gputuner budget off` (18:48): the cap was taken away, the plan held no cap on any
  class again, and the cap's control recorded no incident.
- *Not seen:* the guard's lines in the service's log (the settling of its first minute is
  said only there, and the data folder cannot be read without administrator rights; the
  state has no status of its own for settling, so it reads `watching` from the first
  second); a sag, a trim, a proof, a learning, or the safeguard's battery part, none of
  which an idle machine produces; the budget page of the window against this service.
  The samples of the three minutes are in `local/analysis/cpu-cap/guard_live_1845.csv`.

*Five minutes at 300 W beside a GPU load (2026-11-26, 19:10 to 19:17 local time; the
owner agreed to it and ran FurMark; the service installed is the build of 17:22).* The
run is `local/analysis/cpu-cap/minutes_run.sh`: checks, budget on, 100 seconds beside
the GPU's load alone (the guard's settling minute and forty resting readings), then this
app's work on 32 threads at the lowest priority for 300 seconds, the load stopped, the
budget off. Read from every column of its four logs:

| | FurMark alone, budget on (86 s) | first minute of load | last minute of load | 17 s after |
|---|---|---|---|---|
| GPU draw (median) | 174.5 W | 174.5 W | 174.4 W | 174.5 W |
| GPU limit, platform's grant | 175.0 W, 175.0 W | the same | the same | the same |
| GPU use, limiter | 100 %, power | the same | the same | the same |
| GPU clock (median) | 1650 MHz | 1605 MHz | 1575 MHz | 1575 MHz |
| GPU core voltage (median) | 735 mV | 720 mV | 715 mV | 715 mV |
| CPU package (median) | 19.1 W | 82.6 W | 83.7 W | 18.6 W |
| battery voltage | 16.161 to 16.185 V | 16.138 to 16.161 V | 16.138 to 16.161 V | 16.138 to 16.161 V |
| on mains, discharging, charge | yes, no, 100 % | the same | the same | the same |

- *The draw.* With the standing cap of 3000 MHz the CPU drew 81.8 to 84.0 W for the
  five minutes (the curve says 79.4 W there, read as 91.4 W with its margin), and the
  CPU and the GPU together 255.9 to 258.9 W by the load tool's readings, 257.6 W on
  average: 14.6 W under the allowance of 272.2 W. With the reserve of 27.8 W that is
  about 285 W for the machine, by this app's arithmetic; no meter at the wall was read.
- *The battery did not help.* In all 256 readings of the battery's own log it was on
  mains, not discharging and not charging, with both rates at 0 and 80,080 mWh
  remaining throughout. Its voltage moved by one step of the reading (23 mV) and stayed
  there after the load, so it is not the load's doing; nothing came near the 150 mV of
  a sag.
- *The guard* read `watching` in all 85 reads while the budget was on: no sag, nothing
  learned, nothing set aside as not learned. *The clamp* read `holding` at 3000 MHz in
  all 85: the governor had nothing to trim, the draw being under the allowance.
- *The GPU kept its power.* Its draw, its limit and the platform's grant did not move.
  Its clock fell from 1650 to 1575 MHz, and FurMark's rate from 172 to 164 frames a
  second, and **neither came back when the CPU's load ended**. FurMark had been started
  seconds before the run (its busiest thread had 10.75 s of processor time at the
  load's start), so this reads as a GPU warming up at a fixed power, not as the load
  taking something from it. No temperature was logged, so that is not shown.
- *Afterwards:* the budget off, no cap in the plan, no incident, the battery at 100 %
  and 16.161 V, the stored limit still 300 W.
- *What it settles:* 300 W as the total draw limit is carried for five minutes beside a
  fully used GPU without the battery's help. *What it does not:* longer than five
  minutes; a draw at the limit itself (the standing cap kept the machine about 15 W
  under it); a higher limit; the governor's trimming and the guard's trim, which a run
  under the allowance does not call for.

*The step at 315 W stopped itself, and showed why the GPU's draw fell the night before
(2026-11-26, 19:37 to 19:41; the owner had chosen 315 W and then 330 W, five minutes
each).* The same run with the stored limit at 315 W for its length (standing cap 3100
MHz, allowance 287.2 W) and 300 W stored again afterwards.

- *What happened:* after 102 of its 300 seconds the load tool stopped every thread by
  its own rule: the GPU's draw had fallen under 120 W (105.2 W in that reading). The
  step at 330 W was not run.
- *The battery had no part in it:* on mains, not discharging and not charging in all 154
  readings, 80,080 mWh throughout, its voltage within one step of the reading; the
  guard `watching` with no sag and nothing learned in all 46 reads; the platform's grant
  175.0 W in every sample.
- *FurMark's picture had changed,* between 19:36:45 and 19:37:05, seconds before the
  budget was switched on (19:37:14) and two minutes before the load: the GPU's clock
  went from 1575 to 2235 MHz and its core voltage from 715 to 900 mV at the same 174 W,
  and FurMark's title read 1776 frames a second where it had read 164 to 172. It is the
  same process (the same busiest thread). What changed it is not known; the owner had
  just answered a question in another window.
- *Under the load* that light picture lost its processor time: FurMark fell to 717
  frames a second, the GPU's use to between 30 % and 100 %, its draw swung between 105
  and 175 W (a median of 163.5 W in its last minute), and the limiter the driver
  named was `voltage_reliability` in 38 of 101 samples, the top of the GPU's own
  voltage, not `power`. With the cap alone, before the load, it had still read 1776
  frames a second at 100 % use. When the load stopped, the draw was 174 W again within
  a second.
- *What it shows:* a GPU load that the CPU feeds loses draw when every processor is
  busy, even with the other work at the lowest priority, with nothing of the platform
  taking anything back. This is the fall of the night before, now with frames a second
  and the limiter's reasons beside it, and the reading of it as "feeding" stands on
  that. For the adapter it errs on the safe side: the pair drew 247.9 W on average
  where 257.6 W had been drawn at 300 W.
- *What it does not show:* anything about 315 W as a limit. The run's script now refuses
  to start while the GPU's clock is above 1800 MHz, which is the sign of the light
  picture on this machine.

*Five minutes at 315 W and at 330 W (2026-11-26, 20:06 to 20:22; FurMark heavy again,
206 frames a second; the owner's go-ahead).* The same run, the stored limit raised for
its length and 300 W stored again after each. Both ran their 300 seconds. Beside the
first run of the evening:

| | 300 W (19:12) | 315 W (20:08) | 330 W (20:16) |
|---|---|---|---|
| FurMark running since | seconds | an hour | an hour |
| standing cap | 3000 MHz | 3100 MHz | 3300 MHz |
| CPU, first 20 s | 81.4 to 83 W | 80.1 to 88.4 W | 82.9 to 100.8 W |
| CPU, last minute (median) | 83.7 W | 72.9 W | 74.0 W |
| CPU and GPU together, highest reading | 258.9 W | 263.3 W | 275.2 W |
| CPU and GPU together, mean | 257.6 W | 249.5 W | 251.5 W |
| the machine by this app's arithmetic (mean, with the reserve) | 285 W | 277 W | 279 W |
| GPU draw, limit, grant | 174.5, 175, 175 W | 174.6, 175, 175 W | 174.6, 175, 175 W |
| FurMark before and after the load | 172, 164 fps | 206, 206 fps | 208, 206 fps |
| battery: on mains, discharging, mWh | yes, never, 80,080 | the same | the same |
| battery voltage | 16.138 to 16.185 V | 16.114 to 16.161 V | 16.114 to 16.161 V |
| guard; clamp | watching, no sag; holding | the same | the same |

- *The battery never helped,* at any of the three limits: every reading of its own log
  (249 and 251 in these two runs) on mains, not discharging, not charging, both rates 0,
  the charge unchanged, the voltage within one step of the reading. The guard saw no
  sag and learned nothing. The platform's grant stayed 175.0 W and the GPU's use 100 %.
- *The CPU did not stay where the cap puts it.* At 315 W and at 330 W it began high (up
  to 88 W and 101 W) and sank within a minute to 75 to 80 W and then slowly to 73 to 74
  W, under what it had held at 300 W with a lower cap. So a higher limit changed the
  first minute only: 275 W for the pair at most, about 303 W for the machine.
- *What held it was the CPU's temperature, not this app's cap* (read in the 330 W run
  from Windows' own counters, every two seconds; not logged in the two runs before). The
  thermal zone the firmware reports read 73 to 75 C beside FurMark alone, 87 C two
  seconds into the load, and 92 to 93 C from the fifth second to the last. Over the same
  time Windows' figure for the processors' speed fell from 146 % to 132 % of the nominal
  1900 MHz, about 2770 to 2510 MHz, which is under the cap of 3300 MHz. The zone was
  back at 78 C within twenty seconds of the load's end. Windows' "performance limit"
  read 86 % with flag 2 in every row, loaded or not, budget on or off, so it says
  nothing here. When the budget was switched off twenty seconds after the load (the cap
  gone), the zone read 92 C again at once with the CPU at 56 W and 15 % busy: it follows
  the hottest core, and 92 to 93 C is where something holds it. Which sensor the zone
  is, and whose rule that is, is not known; the manufacturer's program has a temperature
  limit of its own.
- *The first run was a cooler machine:* FurMark had just been started, and the CPU held
  83 W for the five minutes at 3000 MHz. No temperature was logged then, so that the
  difference is heat is a reading, not a measurement.
- *What this settles:* five minutes at each of 300, 315 and 330 W as the stored limit
  pass without the battery's help beside a fully used GPU. *What it does not:* a
  sustained draw near 330 W, which this machine, warm, did not reach whatever the limit
  (the highest sustained figure of the evening is the cool run's 285 W; about 306 W was
  carried for thirty seconds at noon); and so whether the adapter carries such a draw
  for minutes. The governor's trimming and the guard's trim were not called for.
- The logs are `local/analysis/cpu-cap/minutes_*_2006.*` and `minutes_*_2014.*`
  (`minutes_limits_2014.log` holds the counters); `minutes_read.py` reads a run's every
  column and gives its verdict.

*The battery's part of the safeguard. **Proposed 2026-11-26; the owner agreed the same
day ("yes, as proposed"); built against fakes, not run on the machine.***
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
  safeguard's line and the incident `set_aside` say: "the power limit of 190.0 W, above
  its factory maximum of 175.0 W, was set aside: the drain guard had proof that the
  battery helps on mains (the battery discharging on mains) while the CPU and the GPUs
  drew 200.0 W, with the CPU's cap at its floor already; what was applied was put back at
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
  dashboard and the override page show the incident); none of it has run on the machine,
  and it cannot be produced there on purpose without risking the adapter.

*Slices,* each with something to run: (1) read-only: the package's draw in the system
sample, a capability for it, the command line and the window; (2) the cap as a control
that is set by hand (journal, read-back, put-back, recovery at start, the plan's change),
with `tune`; (3) the calibration of the system reserve and of the CPU minimum, on
battery; (4) the clamp: the total draw limit, the split, the governor; (5) the drain
guard; (6) the clients' budget page, with the advice on the sustained limit.

**What Windows itself offers for the CPU on the development laptop** (read on 2026-11-25
from a terminal that was not elevated; nothing was changed). This is the ground for the
owner's decision on the privileged component, which was still open then (decided on
2026-11-25: none; see "The CPU's lever"):

- *Reading.* Windows' performance counter set "Energy Meter" is there and readable without
  rights: `rapl_package0_pkg` (the CPU package, 43 W at that moment), `rapl_package0_pp0`
  (the cores, 29 W), and `pp1` and `dram`, which read 0. So the package's draw can be read
  with no driver of this app's or anybody else's.
- *Setting.* The active power plan (Balanced) holds the processor settings Windows
  documents, each for mains and for battery, and for the three efficiency classes of this
  CPU's cores: "Maximum processor frequency" (0, which is no cap), "Maximum processor
  state" (100 %), and "Processor performance boost mode" (2, aggressive). They are written
  with Windows' power-setting calls by an administrator or a service. They cap frequency
  and turbo, not watts.
- *Not there without a kernel component:* the package's sustained and short-term power
  limits themselves, as numbers to read or to write.
- *Not tried:* how far those settings lower the package's draw under load on this laptop,
  how quickly, and what the manufacturer's control centre does to the plan when its mode
  changes.
- *Who sets the package's limits on this laptop today* (read the same day, from the lists
  of installed programs, services and drivers and their signatures; no program of
  theirs was opened). The manufacturer's control centre shows sliders for the sustained,
  the boost and the peak power limit (205 W, 205 W and 400 W in its custom mode) and a
  temperature limit. Two kernel drivers are there, both signed through Microsoft's
  hardware programme, neither a general-purpose hardware-access driver: the laptop
  maker's own ACPI driver (`UWACPIDriver.sys`, provider Uniwill, on the firmware's device
  `ACPI\INOU0000`), installed with the control centre and running; and Intel's
  overclocking driver (`iocbios2.sys`, with Intel's tuning service), installed and
  running. Which of the two carries the limits cannot be told without looking inside
  their programs, which the provenance rules do not allow. Either way the limits have an
  owner on this machine already (rule 5): the control centre.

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

## Milestone 2: core tuning with crash-safe apply

The first milestone that writes to hardware. Design agreed 2026-11-12; built in slices,
each of which leaves something to run.

**Controls.** A control is one hardware value, or one table, that the app can set. Each
has one owner (rule 5), a range read from the machine at the time of use (rule 1), a
current value, and the value this app applied, if any.

| Control | Unit | Range and rule | On the development laptop |
|---|---|---|---|
| GPU temperature limit | m°C | From the lowest value the GPU reports up to its factory value; never above (rule 6) | 75 to 87 °C |
| V/F curve | kHz of offset per curve point | Per point, the range NVML reports for the graphics clock offset (the table itself reports none; see "The V/F curve: design"), for the points that have an offset field. The curve owns core frequency: there is no separate core clock slider, and a uniform shift is an edit of the curve. | 127 points |
| Memory clock offset | kHz | As the GPU reports | -2000 to +6000 MHz, at 0 (read on 2026-12-08, see "The memory clock offset and the fans" below) |
| Power limit | mW | As the GPU reports | Settable through the driver's power policies (built, and applied on the laptop on 2026-11-19; this row said "not settable" until 2026-12-02) |
| Fans | a setting: automatic, a speed in percent, maximum, a curve or a temperature target | The speeds within what the GPU reports | Unavailable where the GPU reports no fans of its own (a laptop's firmware owns them); see "The fans: design" |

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
does not count: it reads back whether or not the driver takes values (since 2026-12-08,
see "The first writes on the development laptop").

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
  apply at start only once validation exists (milestone 3) and they have passed it (built
  2026-12-21: "Slice B as built" under milestone 3);
- its state is `kept`;
- the boot guard is clear. Before a start-up apply the service records that one is in
  progress; two minutes after it, with the values still in place, it records that the
  apply survived. A record still "in progress" at the next start means the last start-up
  apply may have brought the machine down: nothing is applied, the profile becomes
  `suspect`, and the user has to apply and keep it again by hand.

(Since 2026-12-22 there is a mark for mains and one for the battery, and a profile the guard tripped
on loses its marks: "Milestone 4: a profile for each power source".)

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

Slice 1 is built (2026-11-12), and its first real writes were made on the development
laptop the same day, through the upgraded installed service: the GPU temperature limit
was lowered to 86 °C from the CLI and to 85 °C from the window, read back through the
control and through telemetry, held across the 5 s checks, and put back to 87 °C each
time. Values outside 75 to 87 °C were refused with nothing written. The first write moved
the control from `unverified` to `available`. Not yet seen for real at that point: a dropped
value, the put-back at a stop (seen with slice 2, below), and recovery at start.

Slice 2 is built (2026-11-14): profiles with their states, apply by profile, keep, the
`profiles` event, recovery that can be repeated on a better engine, and start-up apply with
the boot guard and its settling, in the engine, the service, the command line (`gputuner
profile`) and the window.

It ran on the development laptop the same day, from the command line, through the installed
service once the owner had upgraded it. A profile with a temperature limit of 85 °C was
stored, applied (on trial), kept and marked to apply at start; the service and a direct read
of the hardware both showed 85 °C. The owner then stopped and started the service:

- At the stop the service put 87 °C back. That is the first put-back at a stop seen for
  real.
- The new process found nothing left applied and applied the profile by itself, with the
  source `start_up`. So the service, as LocalSystem, can read the start time of the Windows
  System process.
- Two minutes later, to the second, it recorded the apply as survived.

The limit was then put back, and the profile unmarked and deleted. Not yet seen for real: a
start-up apply after a real start of Windows, a second start of the service in the same run
of Windows, the boot guard tripping, a dropped value, recovery of values that were left
applied, and the profile list in the window.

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

**The memory clock offset and the fans (2026-12-08).** The owner, asked what was left to
build: "There are still more major features planned that haven't been added, no? We don't
need to wait on feedback from other people to continue." Slice 3 and the fans are next.
Looking at what the vendor documents for them changed how both are reached.

*What the NVML reference documents* (docs.nvidia.com, NVML API reference, "Device
Queries" and "Device Commands", read on 2026-12-08; every function named here is
exported by the `nvml.dll` installed on the development laptop):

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

*What the development laptop answers* (2026-12-08, RTX 4090 Laptop GPU, query calls only,
from an ordinary process, the override on trial):

- `nvmlDeviceGetClockOffsets` with a version word of the structure's size, 24, and the
  version 1 in the top byte (`0x01000018`) is accepted.
- Memory clock: -2000 to +6000 MHz, now 0. Graphics clock: -1000 to +1000 MHz, now 0.
  The answer is the same for the performance states 0, 8 and 15.
- The older `nvmlDeviceGetMemClkVfOffset` and `nvmlDeviceGetGpcClkVfOffset`, and their
  `MinMax` forms, answer "not supported" (3).
- `nvmlDeviceGetNumFans` answers 0, as before.

Not established, and not to be assumed: what one MHz of the memory offset does to the
memory clock that telemetry reports (9001 MHz on the laptop at the time); whether an
offset set for state 0 is the one that counts under load; what the driver does with an
offset when it reloads. (The graphics offset here and the per-point offsets of the V/F
curve table are two values: see "The first live write" of the V/F curve.)

*The memory clock offset: design.* It is the control of the table above, reached through
the two documented calls and no others.

- Wire name `mem_clock_offset`, in kHz like the curve; the values are whole MHz, because
  that is what the library takes. The range is what the library reports for the memory
  clock at performance state 0, read at the time of use (rule 1). The factory value is 0.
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
  writes"). The first on the development laptop is asked for first (the owner's rule on
  clocks and voltage), with what is written and how it is put back.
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
- The suite's existing test of this machine's controls now also makes the get call on
  the machine that runs it. It reads only.
- Read on the development laptop through the built code (2026-12-08): -2000 to
  +6000 MHz, now 0, and the set call is exported.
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
- Renderings: `local/shots/p60` (not in the repository).

*The first writes on the development laptop (2026-12-08, 13:35).* A setup was packed
from commit `d38d514` at 13:33 (57,557,111 bytes, SHA-256
`f54bc7d25af82f7e6b5fd51c92b90681c6a945443074134a93f7379c29f8aed2`) and the owner ran
it as an update over the build of 12:05. The owner had been told what would be written,
how it is put back and what to do if the screen did not come back, and answered
"Installed, go ahead". Everything went through the installed service from an ordinary
terminal, on mains, the GPU idle at about 40 W, the raised ceiling on trial throughout
and untouched by any of it.

| Time | Command | What happened |
|---|---|---|
| 13:35:48 | `tune set mem-clock-offset 0` | Accepted and read back as 0. The driver takes the set call from the service's account, with the range fields handed back as it gave them |
| 13:35:54 | `tune set mem-clock-offset +100` | Read back as +100 MHz at once, through the service and through the library's get call from a separate process. Still there after twenty seconds of the service's checks |
| 13:36:16 | `tune revert` | 0 MHz again, through both; nothing applied |

- **One MHz of offset moves the memory clock that telemetry reports by half a MHz:** it
  read 9001 MHz before, 9051 MHz with +100, 9001 MHz after. The row says nothing about
  the clock that results, and that stays; but a user who sets +100 and sees +50 on the
  Overview has a question nobody answers. Open with the owner.
- The get call reported the +100 for the performance states 0, 8 and 15 alike, though it
  was set for state 0. As the library reports it, the offset is not one per state.
- **A fault this showed, in "Confirmed writes", for every control:** the write of 0 over
  0 counted as the first write that read back, and the control went from `unverified`
  to `available` on it. A write of the value that is already there shows nothing about
  whether the driver takes a value. It should confirm only when what was written
  differs from what was read before. The harm is small (a later write that does not
  take still fails its read-back and is put back), but the announcement "the first
  change is a test" is spent on a change that was none. **Fixed the same day** on the
  owner's "Yes, fix it": an apply confirms only the controls whose value it changes,
  compared with what was read just before the write. Two tests showed the fault first
  (a write of 0 over 0; three controls written of which one changes). No existing test
  had relied on it. 2,926 Rust tests. The installed service is the build before the
  fix; on the development laptop the offset is already recorded as confirmed, and the
  +100 MHz that followed did confirm it properly.
- Still not known: whether every whole MHz is taken, anything under load, what a
  reload of the driver or a restart of Windows does with an offset, and what happens at
  an offset the memory cannot hold. The last is not for a live test here: the tests
  check the software, not this laptop's limits.
- The window's row has not been used for real.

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

A desktop card's fans are reached through the documented calls above. Nobody at hand has
such a card: the development laptop and the tester's laptop both report no fans. So this
is built against fakes only, every card starts `unverified`, and the first change on a
user's card is announced to that user as a test. That replaces "written only when there
is hardware to test them on" for the fans, on the owner's decision.

Interface facts added for it, from NVIDIA's `nvml.h` (the vendor's published header; read
as distributed in NVIDIA's own repository for its Go bindings, of which nothing else was
read) and the NVML reference:

- `nvmlFanControlPolicy_t` is an unsigned int: `NVML_FAN_POLICY_TEMPERATURE_CONTINOUS_SW`
  is 0 (the driver controls the fan by temperature), `NVML_FAN_POLICY_MANUAL` is 1.
- `nvmlDeviceGetFanSpeedRPM(device, nvmlFanSpeedInfo_t*)`: three unsigned ints, `version`,
  `fan` (in: the index), `speed` (out: RPM). The version word follows the rule the clock
  offsets proved on the laptop (the structure's size, with the version in the top byte):
  `0x0100000C`.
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
  another program over the fans. One case does write (as built): when another value of
  the same apply is found gone while the fans still hold this app's speed, the fans are
  handed to the driver, because the dropped entry would leave them at a speed that
  nothing watches.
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
- Only the fans. The other values of the same apply follow their own rule and stay
  dropped; the fan part alone is applied again and watched from then on.

**What nobody could look at,** and the first user with a desktop card will show: whether
the target speed reads back at once and exactly; whether the range the card reports is
the range it accepts; what the fans do across a sleep; whether the RPM call answers.

**Slice A as built (2026-12-08, against fakes; not in any installed build).**

- The setting is `FanSetting` in `gt-core`, in `TuningValues.fans`; the values stay
  `Copy` (a curve is a fixed list of at most 8 points). The control `fans` appears in
  `get_controls` after the memory clock offset with its range in percent; its `current`
  and `applied` are null, and the setting in force and the one applied travel in a field
  of their own, `fans`. A GPU without fans has it `unavailable`: "this GPU reports no
  fans of its own" (the older "fans are controlled by the laptop" was untrue of a
  desktop card cooled by something else).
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

**Slice B as built (2026-12-08, against fakes; not in any installed build).** 3,025 Rust
tests.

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
- Renderings: `local/shots/p61/` (each state light and dark, 720 and 1100 wide).

**Slices.** A: the library calls, the setting with all five modes on the wire and in
profiles, `automatic`, `fixed` and `max` through the apply path with the read-back, the
watch and the hand-back; the command line's words. B: the loop (curve, target), the
guard, what is decided about sleep. C: a Fans page in the window, shown only where the
GPU reports fans, as renderings to the owner first (the owner's laptop will never show
it live).

**The V/F curve: design (2026-12-08).** The owner, asked whether to start on the editor
after the fans: "Yes, start it". It is the control `vf_curve` of the table above: the
offset of every point of the graphics core's voltage/frequency curve. The curve owns core
frequency (rule 5): there is no separate core clock slider, and a uniform shift is an
edit of the curve.

*What the development laptop answers* (2026-12-08, get calls only, nothing written; the
three buffers are kept under `local/analysis/vf/`):

- The table has 133 slots. Slots 0 to 126 are the graphics core: 127 points from 0.450 V
  at 210 MHz to 1.240 V at 2,595 MHz, voltages 5 or 10 mV apart, every frequency a
  multiple of 15 MHz, every offset 0. Slot 0 has no offset field. Slots 127 to 132 belong
  to another domain and are not this control's.
- **The table reports no range.** The info table holds the mask of slots and one flag
  for each slot, and nothing else: the row above ("the offsets the GPU reports as
  allowed, for the points it marks as adjustable") described something that is not
  there.
- NVML's documented `nvmlDeviceGetClockOffsets` answers for the graphics clock
  (`NVML_CLOCK_GRAPHICS`, 0) at state 0: lowest -1000, highest +1000, present 0, in MHz.
  That is the one range for a core clock offset that the GPU reports.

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

*The command line:* `gputuner tune set vf-curve +45` (offset), `+45,limit=900` (offset
and a voltage limit in mV, taken at the nearest point at or below it), `0` (the GPU's
own curve); `--vf-curve` on `gputuner profile save` takes the same. (The examples read
`+50` until 2026-12-10; on the development laptop 50 is not on the GPU's steps.)

*The window: proposal, shown to the owner as renderings; not yet agreed.*
A page "Clocks" after Limits, with the curve on top and the memory clock offset's row
under it (moved from Limits, where a clock sat among limits). The curve is drawn:
voltage along the bottom, frequency up the side, the GPU's own curve muted behind the
edited one. Two sliders do most of the work: "Offset" and "Voltage limit". A second
mode, "Points", lets single points be moved, for a curve neither shape makes. Apply,
the trial and Keep as on every page. No sentence explains what a clock is.

*The first live write* is asked of the owner first, with exactly what is written, how
it is put back and what to do if the picture does not come back: an offset of +15 MHz on
every point, read back, then 0. It checks the software, not the laptop's limits.

*The first live write, as it went (2026-12-09 22:14 to 22:18 UTC; the owner agreed to
exactly this; installed build of 17:13 from `local/setup-p62`, on mains, idle).* Through
the installed service with `gputuner tune set vf-curve`, the tables read beside it with
the get calls only. The files are in `local/analysis/vf/trial/`.

- **Every offset 0** (22:14:13): taken. The control stayed `unverified`, as a write
  that changes nothing must leave it. The control table was byte for byte what it was
  on 8 December.
- **+15 MHz on each of the 126 points** (22:16:53): taken at the first attempt. Every
  offset read back as 15000 kHz. The frequency the status table reports rose by exactly
  15 MHz at all 126 points and not at the fixed first point; no voltage moved. The six
  slots of the other domain and the info table did not change by a byte. The service
  recorded the first confirmed write and the control became `available`. Read again
  after 30 s: the same.
- **NVML's graphics clock offset** read 0 before, during and after, at states 0, 8 and
  15. The table's offsets do not show in it.
- **Put back** with `gputuner tune revert` (22:17:35): the control table byte for byte
  as before the write, the status table byte for byte as after the zeros, "applied:
  nothing".

**Found by the trial: the GPU's own curve is not constant.** With every offset 0, the
status table of 9 December differs from that of 8 December at 43 of the 127 points, each
by one step of 15 MHz: 14 points between 470 mV and 775 mV read 15 MHz lower, 29
points from 925 mV up read 15 MHz higher (the top of the curve 2,610 MHz, where it
was 2,595 MHz). Within the trial's four minutes it did not move. The cause is not
established (the GPU's temperature is the likely one; neither reading recorded it).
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
- "The curve from 0.450 V at 210 MHz to 1.240 V at 2,595 MHz" above is one reading, not
  a constant of the laptop.

To be settled together with the rounding rule, since both decide what a voltage limit
is on the wire: either a profile holds the shape (offset and limit) and the curve is
made from it at each apply, or the rule against a falling curve and the recognition of
a shape allow for the GPU's own movement. Decided on 2026-12-10, below: the first.

*The second live write, as it went (2026-12-10 04:09 to 04:10 UTC; the owner agreed to
exactly this: +10 MHz on every point for 20 seconds, then put back; same installed
build, on mains, idle).* Files `4-` to `6-` and `dump-4` to `dump-6` in
`local/analysis/vf/trial/`.

- **+10 MHz on each of the 126 points** (04:09:33): taken. Every offset read back as
  10000 kHz, and again 16 s later.
- **The status table did not change by a byte**: with +10 MHz in force every point
  reports the frequency it reports with 0. With +15 MHz every point had risen by 15.
  So the driver keeps an offset as written, and the frequency follows it only in whole
  steps of 15 MHz, rounded down for the one value tried (rounding to the nearest step
  would have shown +15). A negative offset off the steps has not been tried.
- NVML's graphics offset read 0 throughout.
- **Put back** (04:10:01): the control and status tables byte for byte as before the
  write, "applied: nothing".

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

- **The step** of a curve is found from the curve: the largest number of kHz that
  every frequency the status table reports for the graphics core's points is a multiple
  of, made a whole number of MHz (the smallest whole number of MHz that is a multiple
  of it). 15 MHz on the development laptop. It does not depend on the offsets in force:
  the reported frequencies are on the steps whatever the offsets are. A curve with
  fewer than 16 points whose frequency was read has the step 1 MHz: that few numbers do
  not show a step (the lead's judgment; no such curve has been seen).
- It is the control's `step`. The control's `min` and `max` are the range NVML reports
  brought inward to the step (-990 and +990 MHz on the laptop, where NVML says -1000
  and +1000): every value from `min` to `max` in steps can be applied.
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
- No build with the earlier wire was handed out (one install on the development
  laptop); nothing reads the earlier form of a kept limit.

*The two decisions as built in the service and the command line (2026-12-10, against
fakes).* 3,114 Rust tests. "Slice A as built" below
describes the build before this one; where the two differ, this holds.

- The step is `gt-core::vf::vf_step_khz`; on the laptop's curve 15 MHz, and the control
  reports -990 to +990 MHz. Where the range brought inward holds no step but 0 the
  control is `read_only` with a sentence that says so.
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
- Renderings: `local/shots/p63/` (the rendering tests write there now; the pictures in
  `local/shots/p62/` can no longer be remade).

*Packed (2026-12-10 00:22 local): `local/setup-p63/GPUTuner-Setup.exe`*, 57,870,459
bytes, SHA-256 `f60f73eb0a7b7971fef59ab04bbb4cd7599556a22e66bc3f0b6eeafd396a8a2d`, its
image verified by the ten tests of `gt-setup`. It holds the service, the command line
and the window as above, the Clocks page included. The owner installed it on the
development laptop on 2026-12-10 (the program folder's files match the packed ones).

*On the laptop with that build (2026-12-10 09:02 UTC, on mains, idle):* `gputuner tune`
reports the curve's step as 15 MHz and its range as -990 MHz to +990 MHz.
`gputuner tune set vf-curve 0` (a shape with offset 0 and no limit) was taken and
changed nothing: the control table read afterwards is byte for byte the one from before.
Put back; nothing applied.

*The third live write: a voltage limit (2026-12-10 09:03 to 09:04 UTC; the owner agreed
to exactly this: +45 MHz with a voltage limit of 900 mV for 20 seconds, then put back).*
`gputuner tune set vf-curve +45,limit=900`; files `9-` to `11-` and `dump-9` to
`dump-11` in `local/analysis/vf/trial/`.

- Taken at the first attempt, and named "offset +45 MHz, voltage limit 900 mV" as
  applied and as in force.
- The table read beside it: +45 MHz at each of the 72 points up to 900 mV; above, the
  offsets the flat part needs (+30 MHz at 910 mV, +15 at 915, 0 at 920, down to -315
  MHz at 1,235 and 1,240 mV), every one on the step. **Every one of the 54 points above
  900 mV reports 2,295 MHz**, the frequency of the point at 900 mV with its offset. At
  all 126 points the reported frequency is the own frequency plus the offset, so an
  offset below zero that is on the step is followed exactly as one above zero is. No
  voltage moved. Only the slots of points 1 to 126 changed in the control table. Read
  again 14 s later: both tables the same.
- NVML's graphics offset read 0.
- Put back with `gputuner tune revert` (09:04:15): the control and status tables byte
  for byte as before the write, "applied: nothing".

**Not yet done on hardware with this build:** a refusal of an offset off the step, an
offset below zero that is off the step (this app writes none), the curve under load,
the Clocks page itself.

**Found on 2026-12-10: a window left open through an update goes on as the old build.**
The owner's window had been open since 2026-12-09 17:13:50 local, through the install
of `setup-p63` (the program folder's files were replaced under it; one window process,
started before the install). It showed no Clocks entry and the bar "Something went
wrong: What the window was doing was not finished. It goes on.", which the owner could
make nothing of ("No idea what this warning is saying."). What tripped the old window
is not established (its Details were not read); the curve was written through the
service three times while it was open. The new window, fed the controls the installed
service lists, shows the Clocks page and reports nothing (a test of the lead's, run and
removed).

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

*As built (2026-12-10, by the lead; the window only).* 344 tests of the client and 931
of the window. `MainViewModel.Update.cs`; the bar `ReplacedBar` in `PagesView.xaml`; the
main window notes its file when it is loaded and looks again when it is activated.
`Restart` starts the program without the shell, so the new window has this one's rights.
The picture of both bars: `local/shots/p64/`. **Not tried with a real update:** every
test puts its own file reading and its own start in. A window of an earlier build has
none of this, so the first update that shows the bar is the one after this build is
installed and its window opened.

*Packed (2026-12-10 04:45 local): `local/setup-p64/GPUTuner-Setup.exe`*, 57,849,979
bytes, SHA-256 `479f8951221c857d1d263cfaffa6b873fd921024eed7a7fd55066d5972ae35b6`, its
image verified by the ten tests of `gt-setup`. The service and the command line in it
are byte for byte those of `setup-p63`; only the window differs. The owner installed it
on 2026-12-10 at 05:37:09 local (the installed window is byte for byte the packed one).
A window of this build was running from 05:37:17; the window of 2026-12-09 17:13:50 was
still open beside it, as the old build, and shows no bar (it has no such code).

*Seen with a real update (2026-12-10).* The owner ran the same setup again with the new
window open: the setup wrote the files again (05:39:29 local, the same bytes), and the
owner reports "Bar appeared". Afterwards the window of 05:37:17 was gone and one started
at 05:40:43 was running. So an update that installs the same build over itself also
shows the bar (the file's time differs); whether the owner used "Restart" or closed and
opened the window was not asked.

*Found on 2026-12-21: a window whose program an update replaced did not end.* On the owner's
machine a program of `setup-p67` ran on without a window. The window's libraries lie in its one
file and are read from there, by its path, when first used. After an update that path holds
another build, and what was not used before cannot be read any more. WPF needs such a library
to shut down (`System.Diagnostics.Tracing`, from `Application.CriticalShutdown`); its
`FileNotFoundException` was caught as any other error of the window's, and the program went on.
Closing such a window left the program behind, unseen, reading from the service; "Restart"
opened the new window and left the old one open beside it (both repeated on a desktop that is never
shown, with `setup-p68` replaced by `setup-p69`). An update with the same bytes does not show it,
which is why 2026-12-10 did not. This is also the likely reason of the bar the owner saw that
day, whose cause was not established then. *Now* the program ends in every case (`App.End`): where
WPF cannot shut down, the process ends without it. Repeated with three other builds put in its
place: it ended each time, and after "Restart" only the new window was there.

*Slice A as built (2026-12-09, against fakes; installed on the development laptop the
same day with `local/setup-p62`, see "The first live write, as it went").* 3,089 Rust
tests.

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
- The shapes are `gt-core::vf`: `offset`, `voltage limit` and the way back from offsets
  to a shape. A voltage limit is the voltage of the point it was taken at (`limit=905`
  reads back as 900 mV); in a flat stretch of the GPU's own curve it is the stretch's
  last point. On the development laptop's curve a voltage limit down to about 720 mV
  stays inside the range of -1000 MHz (the top of the curve then sits 1065 MHz lower at
  700 mV, 345 MHz lower at 900 mV); below that the apply refuses it as out of range.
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
bad, but it doesn't feel intuitive." Looked at and measured on the development laptop's curve:

- *In Points a point hardly moves.* The rule that no point may lie above the next stops it: of 126
  points 34 do not move up at all and 91 stop after 15 to 45 MHz, 1.2 pixels at 900 mV. A page that
  is dragged on and does nothing feels broken.
- *Going back to Shape throws the moved points away,* without a word.
- *The curve is drawn from 0 MHz,* so that 90 MHz are seven pixels, and nothing on it says where the
  GPU is now.
- *The sliders are filled from their left end,* so that no change looks like half of something, and
  no limit like the most of it. An exact value cannot be typed, and the offset's slider spans the
  whole range of ±990 MHz.
- *A point's line gives the frequency without its offset.*
- The page does not stutter: 7 ms from a step of the slider to the page laid out.

*Drawn the same day* (`local/shots/p69-draft/`, its code in `local/scratch/clocks/`) *and agreed by the
owner* ("Yes, build it"), with two words on the terms: "Actually, not a big fan of the terms Points
and Shape", "Maybe look into what terminology other apps use for this kind of thing."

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
- *The voltage limit is a line on the curve,* dragged sideways; without a limit it waits, muted, at the
  right edge. It goes no lower than the control's range allows: below 720 mV on the development
  laptop the top of the curve would need more than -990 MHz, which the service would refuse. A
  core clock lowered after that can still ask for too much; then the service says so.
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
- The renderings are in `local/shots/p69/` (each state light and dark, 720 and 1100 wide). How it
  feels under a hand is the owner's to say.

*Packed (2026-12-21 22:11 local): `local/setup-p69/GPUTuner-Setup.exe`*, 58,297,560 bytes, SHA-256
`ac1ab8af122c1daa9150aef4858103e9dfb472f23cf9f4789176bff80256920f`, ten files, its image verified by
the ten tests of `gt-setup`. Only the window differs from `setup-p68`; the service, the command
line, the load and the removal are the same files, byte for byte, so that the Rust suites were not
run again. It takes the place of `setup-p68`.

The owner installed it at 22:13: "UI feels much better now though."

*Packed (2026-12-21 22:30 local): `local/setup-p70/GPUTuner-Setup.exe`*, 58,323,924 bytes, SHA-256
`7b89a5a2831fb1b308063813e9b67318b30f793d50da5131fc00cfce5d62a383`, ten files, its image verified by
the ten tests of `gt-setup`: the setup that closes the app and opens it again, and the window that
always ends. 3,238 Rust tests in both builds, 363 of the client and 983 of the window. The service,
the command line and the load are those of `setup-p69`, byte for byte.

*Seen with a real install (2026-12-21, 22:40).* The owner ran `setup-p70` with the app open; asked
whether it closed and came back by itself: "Yes, it did". The installed files are the packed ones, a
window started at 22:40:07 was running, and no file of the build before was set aside: the window had
ended before install put the new files in place.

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
  that follow the Rust tests case by case and two more on the development laptop's real
  curve. Nothing runs both and compares them.
- Apply, the trial, Keep, Put back and profiles are shared with the Limits and Fans
  pages: one Apply sends what waits on all three. A profile's text names the curve
  ("V/F curve offset +50 MHz", "V/F curve offset +50 MHz, voltage limit 900 mV", "V/F
  curve changed at 12 points").
- NVML's graphics offset is held by the client's types and shown nowhere.
- Left as they are, for the owner to see: the line "Applied · before the GPU's own"
  reads oddly for a curve; the navigation's icon is a gauge; a change of 15 MHz at one
  point cannot be seen on the drawn curve, only at the dot and in its text; an
  unavailable memory clock offset is no longer shown anywhere.
- Renderings: `local/shots/p62/` (each state light and dark, 720 and 1100 wide).

*Slices.* A: the set call, the setting on the wire and in profiles with its validation,
the apply path with read-back, watch and put-back, the two shapes, the command line;
against fakes. Then the live write, if the owner agrees. B: the window's page, as
renderings first.

**A laptop's fans without a kernel driver of this app's: what the development laptop
offers (2026-12-08).** The owner, told that a route through Windows' management interface
had never been looked for: "Check if it can work on my laptop. Even if it can, it
wouldn't let it work on everyone's, but it would at least open the door to allowing wider
access on models where the kernel driver wasn't needed."

*How it was looked at.* Under the owner's decision of the same day on examining
software ("Provenance rules"). Read: the definitions of the classes in `root\WMI` (no
instance queried, no method called); the firmware's ACPI tables as Windows keeps them in
the registry for any user to read, with a small reader written for this and kept outside
the repository; the names and values of the named constants in the maker's service
program, from its metadata, loaded for inspection only so that none of its code ran; the
names of its routines; the form of its fan table files. Not read: the code of the
maker's program. **No firmware method was called and nothing was written.** The tables
and the notes are under `local/analysis/fans`, which is not in the repository.

*The machine.* The firmware names it ELUKTRONICS HYDROC-16, firmware N.1.09ELUK. Its
control centre and that program's service and driver come from Uniwill.

*What the firmware offers.*

- Its ACPI-WMI device `ACPI\PNP0C14\TestDev` registers the block
  `{ABBC0F6F-8EA1-11D1-00A0-C90629100000}` with ten instances. Windows serves it with
  its own `WmiAcpi` driver as the class `AcpiTest_MULong` in `root\WMI`. (The class
  names and GUIDs are those of Microsoft's sample for ACPI-WMI; the firmware reuses
  them.)
- Method 4 of that class, `GetSetULong(UInt64 Data) -> UInt32`, is a general exchange
  with the embedded controller. As the firmware's code reads: the eight bytes are copied
  to a buffer, the handler acts on the upper four, and the lower four of the buffer are
  the answer.

  | Upper four bytes | What the firmware does |
  |---|---|
  | `0x00000100` | Reads the controller's memory at the 16-bit address in bytes 0 and 1. The value comes back in byte 0 of the answer |
  | `0` or `1` | **Writes** bytes 2 and 3 to the address in bytes 0 and 1 |
  | `0x00000200` | Sends byte 0 to the controller as a command |
  | `0x00000300` | The switch between the two graphics adapters |

  An exchange the controller does not complete answers `0xFEFEFEFE`. The exchanges are
  serialised by a mutex and a busy flag of the firmware's.
- An ordinary process is refused even the list of the block's instances ("Access
  denied"). The service's account has the rights.
- Windows' own fan devices (`PNP0C0B`, five of them) have none of the ACPI methods that
  report or set a speed. There is nothing to be had there.

*What the maker's program names.* It has routines whose names say that they read and
write the controller's memory through WMI, and it names `GetSetULong`: so the call above
is a way in that the maker uses, not a leftover. Its constants name, in the controller's
memory: the two fans' speeds (`0x464`, `0x465` and `0x46B`, `0x46C`), their duties
(`0x75B`, `0x75C`), a fan control byte (`0x751`), and fan tables from `0xF00`: for the
CPU sixteen temperatures going up, sixteen going down and sixteen duties, the same for
the GPU from `0xF30`, and a control byte at `0xF5F`. It also names a second layout of
the same addresses (a table for each of three fans, with CPU and GPU temperatures and
one column of duties), so the layout differs between models. Its fan table files hold sixteen rows of "up at", "down at" and
"duty" for each of the two. So the maker's custom fan control is **a table the
controller itself runs**: a curve written there goes on working when the program that
wrote it is gone.

*What follows.* There is a route on this laptop that needs no kernel driver of this
app's: the firmware's own call, through a driver that is part of Windows, with the
rights the service has. The paragraph "Laptop fans" above named the maker's kernel
driver as the way in; it is one way, not the only one. And the shape is a better one
for this app than a fixed speed held by a service: the curve lives in the controller.

*Not established, and not to be assumed.*

- That the call answers as its code reads. It has never been called.
- What the maker's program does to make the controller follow a table of the user's
  (which bits of which control byte, in what order), what the controller does with a
  table that makes no sense, and which of the two layouts this model uses. The names
  and addresses do not say; the program's code would, and so would reading the bytes
  before and after its own switch is used.
- Where a fan's duty really is. The firmware's own table of the controller's memory
  names a duty and a mode bit for each fan at `0xE8C` and `0xE9D`, and a speed at
  `0xE1C`, which no method of the firmware uses; the maker's program names other
  addresses. Reading both settles it.
- What happens with two writers. The maker's service is running and owns these bytes
  (rule 5).
- Which other models answer the same way. The call and the addresses are this
  firmware's. A machine is offered this only when its firmware's identity is one that
  was tried, never because the block is present.

*The hazard in the call.* The same call writes when the upper four bytes are 0 or 1. A
read whose upper half is lost on the way is a write of zero to that address. So the
first reads go only to addresses the controller itself keeps rewriting (a fan's speed),
and their answers are checked before anything else is read.

*Next, and the owner's:* a read-only trial from an administrator terminal, run by the
owner, of the fans' speeds, duties and control bytes; then the same bytes read while the
owner changes the fan mode in the maker's program. A write to the controller is not
made until the owner has agreed to that one write, told what is written and how it is
put back. The controller also runs charging and thermal protection.

## Milestone 3: validation

*Designed 2026-12-21, from the planning notes of 2026-11-10 and the audit of what is not
built. Slices A and B are built the same day: "Slice A as built" and "Slice B as built",
below.* It answers three questions about a tune: does the GPU
compute correctly with it, is it faster than the GPU's own settings, and does it hold when
everything is hot. The first decides whether a profile that changes clocks may be applied
at start ("Start-up and the boot guard"), and the later auto-tuner rests on it.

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

- That one GPU gives the same float answer in every group and at every clock is what the
  test assumes. It is established on the development laptop at the GPU's own settings
  before a wrong answer is ever called an error of a tune.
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
  (WARP, `EnumWarpAdapter`), which needs no GPU. Then its first run on the laptop at the
  GPU's own settings: it changes nothing, and it is what shows that the answers are the
  same every time.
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
- *What ends a run without the client:* no report for 10 seconds, a sleep, the adapter
  unplugged, what is applied changed or gone. The watch looks on every one of its waits. A
  "clean" end is judged against what is in force at that moment, so that a reset the watch
  has not seen yet is no pass.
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
- *Every build now holds four programs* besides the window, and the setup, `service stage`,
  `install`, `status` and `uninstall` know the load. It is moved into place after the remove
  program, so that a remove program that is held still leaves the earlier install as it was.
  The tests' earlier installs have no load, as the installs before this build have none.
- *Not tried on hardware:* a failure and what it puts back, a tested profile that is applied at
  start.

*Packed (2026-12-21 18:15 local): `local/setup-p66/GPUTuner-Setup.exe`*, 58,227,928 bytes,
SHA-256 `3edcd96a90c25a0cc5428afbb51ebeb367716deddc6e42eec1f203c44932a502`, ten files, its image
verified by the ten tests of `gt-setup`. It takes the place of `setup-p65`. Installed by the
owner at 18:24.

*Slice B's first real runs (2026-12-21), with the installed service at the GPU's own settings,
nothing applied, on mains, without the laptop's external liquid cooler.*

- A second start while a test ran was refused, a cancel from another client ended the test,
  and no load was left running.
- **The ten minutes passed**, 4.25 thousand million answers checked, 12.8 GB of memory gone
  through. The figures are those of the service's own 600 readings: 130 W on average and
  150 W at most, 90 °C and 106 °C at the hotspot at most. The GPU was busy in 76 % of them;
  a pass needs 50 %. The highest voltage, 940 mV, was reached in every one of the ten
  minutes.
- *The GPU held itself back for its temperature* in 151 of the 600 readings, from the third
  minute on: its limit is 87 °C. The average fell from 134 W in the second minute to 127 W
  in the last. That is no failure (the owner's decision is in "The safeguard"). **For
  slice D:** two settings compared while the temperature limits both would be compared by
  their heat; a comparison has to say so or to keep out of it.
- *Found and corrected:* the result named 640 mV as the lowest voltage tested. That was one
  reading in the pause between two kinds of work, at 58 % use. A voltage now counts as
  tested only in a reading that counts as busy (90 %); by that rule this run tested 720 to
  940 mV. The result stored on the laptop keeps the old figure until the next test. It
  changes no verdict.

*Slice C, the window's page (2026-12-21): drawn, shown to the owner, agreed ("Yes, build it") and
built the same day, against fakes.* `StabilityView`, `StabilityViewModel` (its words in `.Text`,
its calls in `.Calls`) and `StabilityProgram`. 3,200 Rust tests in both builds, 359 and 962 of the
window's. Renderings: `local/shots/p67/`.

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
- *Start runs `gputuner.exe test stability --gpu <id> --yes`* from the window's own folder, without
  a window of its own and with its standard error read for the case that the test does not begin.
  The window has no load and no second client. A window that is not installed has no such program
  beside it (its own file is then named `GPUTuner.exe`, which Windows takes for the same name; that
  is never started), and one that runs as administrator starts it only when it passes the trust
  check.
- *Closing the window does not end a test.* The command wrote its lines with `eprintln!`, which
  ends a program when nobody reads them any more; it no longer does. Tried with the installed
  service (2026-12-21): the command started as the window starts it, by a program that closed
  the pipe and ended at once, still ran its test after 81 seconds, past its next line.
- *Changed in the service for it:* a test the user stopped (Stop, `test cancel`, Ctrl+C) leaves no
  result, only its client is told; and one that was not finished no longer takes the place of the
  last pass or failure, but stands beside it until the next. In `setup-p66` a test that was
  stopped wiped the pass before it. Tried with the installed service: that same test was
  cancelled, and the pass of 18:36 stood as before.
- *Start and Stop pressed in the window* of the installed build by the owner (2026-12-21):
  "Both worked". Keep pressed there after the first test of a tune, below: the profile is kept.

*The first test of a tune (2026-12-21, 20:05 to 20:15, agreed by the owner beforehand):* the
profile "Test +30", the V/F curve 30 MHz up at every point, on the development laptop without
its liquid cooler. It **passed**: 129 W on average and 151 W at most, 90 °C and 106 °C at the
hotspot at most, 715 to 940 mV. The highest core clock was 2370 MHz, where the GPU's own
settings reached 2340 MHz at the same 940 mV earlier that evening: the tune under test was in
force. The profile stayed on trial, held the result, and the open window counted the time down
and then offered Keep. From the fourth minute on the temperature held the GPU back in a
quarter to a half of the readings, as in the run at its own settings.

*Packed (2026-12-21 19:15 local): `local/setup-p67/GPUTuner-Setup.exe`*, 58,248,920 bytes,
SHA-256 `60232a939024b0ce76eb16d6e79f9cbf08813ee8918f83d19f1d2cf046ef69ba`, ten files, its image
verified by the ten tests of `gt-setup`. It takes the place of `setup-p66` and holds the corrected
voltage range. Installed by the owner at 19:48; the open window lists the page.

*Slice D, the comparison: measured, designed and built (2026-12-21), but for the window's page
and the picture among the kinds of work. Its length is the owner's choice, below.*

**What was measured.** Six cycles of the load on the development laptop without its liquid cooler,
at settings that did not change (`local/analysis/compare/`). The load already counts its work by
the GPU's own clock, so its speed can be read second by second.

| Minute | Full load: speed against the median | Core | Clock | Limited by |
|---|---|---|---|---|
| 1 | +12.0 % | 79 °C | 1890 MHz | power |
| 2 | +1.7 % | 84 °C | 1705 MHz | power |
| 3 | +1.0 % | 86 °C | 1710 MHz | power |
| 4 | -1.0 % | 86 °C | 1660 MHz | temperature |
| 5 | -3.6 % | 87 °C | 1620 MHz | temperature |
| 6 | -3.6 % | 87 °C | 1620 MHz | temperature |

- *The narrow work and the memory hardly see the heat:* over the six minutes they stayed within
  0.05 % and 0.12 %. A comparison of the highest clock and of the memory needs no care.
- *The full load does.* Heat alone moved it by 15 %, where 30 MHz more is worth 1 to 2 %. Within a
  piece of some seconds it varied by 0.3 %, or by 1 % where the clock went down a step (15 MHz are
  0.9 % there).
- *No order of measuring makes up for a GPU that is still warming up.* The GPU was compared with
  itself on that measured drift, so that every difference is error: in turn, mirrored and mirrored
  twice came to between 0.2 and 2 % with a warm-up of two minutes or less, mostly about 1 %, and
  to 0.10 to 0.13 % with one of four minutes. One setting after the other, the obvious way, came to 7 % without a warm-up.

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

**The choice (owner, 2026-12-21: "Yes, wait").** *Waiting until the heat has settled* takes 3 to 8
minutes, depending on the cooling, and is what can tell a small tune from none. A fixed three and a
half minutes, with a warm-up of one, would be shorter and on this laptop wrong by about 1 % in
either direction.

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

*The GPU against itself (2026-12-21, development laptop without its liquid cooler, "Test +30"
applied and nothing switched):* the load's own comparison with every piece at the same settings, so
that all of it is error. The warm-up settled after 3 minutes, and the whole took 5 min 25 s.

| | Difference found | All eight pieces within |
|---|---|---|
| Full load | -0.05 % | 0.11 % |
| Highest clock | +0.01 % | 0.05 % |
| Memory | 0.00 % | 0.06 % |

None of the three was called a difference. A tune of 30 MHz, worth 1 to 2 % there, lies ten times
above that.

*Packed (2026-12-21 21:12 local): `local/setup-p68/GPUTuner-Setup.exe`*, 58,343,128 bytes, SHA-256
`0dc3334c75eaf837e989c235add76c427d484096c517adb1f63915f3553bf1bb`, ten files, its image verified by
the ten tests of `gt-setup`. It takes the place of `setup-p67`. Installed by the owner at 21:24.

*The first real comparison (2026-12-21, 21:25, agreed by the owner beforehand):* "Test +30", the V/F
curve 30 MHz up, against the GPU's own settings, on the development laptop without its liquid
cooler; 5 min 55 s, of which 3 min 30 s of warm-up.

| | Difference | |
|---|---|---|
| Full load | +0.19 % | not clear: "no measurable difference" |
| Highest clock | +1.35 % | clear |
| Memory | +0.03 % | not clear |
| Power at full load | 138.1 W against 142.2 W | |
| Core temperature | 87.4 °C against 87.6 °C | |

- *The switching worked.* By the service's own readings the narrow work ran at 2340, 2370, 2370,
  2340, 2370, 2340, 2340 and 2370 MHz, the order of the pieces, all at 940 mV. Afterwards the tune
  was applied as before, with its offsets unchanged and the profile kept.
- *Why it was not faster at full load:* the temperature limited every piece on both sides, at 1605
  to 1645 MHz. The tune ran that clock at 715 mV and the GPU's own settings at 720 to 728 mV, so
  what it gained went into 4 W less power. **For the page:** the result should say when both sides
  were held by the temperature.
- *Found on the way: the GPU's own curve moves with its temperature.* Read at 63 °C before and at
  about 85 °C after, with the same offsets, the frequencies of the points below 800 mV were 15 to
  45 MHz higher and those above 850 mV 15 to 45 MHz lower. That was the likely cause given in "Found
  by the trial: the GPU's own curve is not constant" (2026-12-09).

*The comparison in the window (2026-12-21): drawn* (`local/shots/p71-draft/tests-page.png`, its code
in `local/scratch/tests-page/`), *agreed by the owner ("Yes, build it") and built.* 3,239 Rust tests in
both builds, 363 of the client and 999 of the window.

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
- Renderings: `local/shots/p71/` (`all-states.png`).

*Packed (2026-12-21 22:59 local): `local/setup-p71/GPUTuner-Setup.exe`*, 58,404,308 bytes, SHA-256
`f4fe00e1845cd076ebee9113063376b92c453aad0d8be2adb526ac2f7260da68`, ten files, its image verified by
the ten tests of `gt-setup`. The load is that of `setup-p70`, byte for byte. Installed by the owner at
23:03 ("It worked"). At 23:08 a stability test of +30 MHz applied by hand was running in it; the newest
comparison was still that of 21:30, so a comparison started from the window has not been seen yet.

*The first failure on hardware (2026-12-21, 23:15), found by that test.* After 8 min 37 s Windows reset
the graphics driver (`nvlddmkm`, events 14 and 153: "Reset TDR", "Restarting TDR"), the only time since
the 20th. The service said so in its words: "what was applied was lost after 8 min 37 s: the V/F curve
reads other offsets at 126 points [...] the driver was reset or another program changed it", and
nothing is applied since. The same +30 MHz had passed ten minutes three hours before, so ten minutes do
not catch everything, as was said under "Not established". Two faults of this app showed, both corrected
in slice E's build:

- *The profile "Test +30" still said that it had passed.* The values had been applied by hand, so the
  failure was nobody's. **A result is of the values:** every profile of the GPU's model that holds
  exactly the values under test gets it, however they were applied. A failure takes the start mark of
  each.
- *The running service no longer read the GPU's power, use and limiter.* NVML answered every such query
  with "unknown error" (999), still so an hour later; a program started then read all of it. No display
  adapter goes away in such a reset, so the watch over them saw nothing. The next test would have had
  nothing to judge itself by. **When nothing was read of a GPU for ten seconds that was read before**
  (power, use and limiter all gone, a GPU left alone apart), the service closes the engine, unless an
  operation is under way, and runs discovery at once, which opens the vendor's libraries anew: the way
  it goes when an adapter comes back. Not again within five minutes, and never for a GPU that did not
  give these readings before. Whether the libraries answer again within the same process after such a
  reset was not established then; they do (01:03 on the 22nd, below).

*Slice E, the heat and the raised limits: designed on 2026-12-21, its choices answered by the owner the
same day; agreed ("Yes, build it") and built by 2026-12-22, against fakes. As built, below the design.*

**What was measured first** (`local/analysis/soak/`, from the service's samples of the two stability
tests and the comparison of that day; development laptop without its liquid cooler). The plan was a
third test of 15 minutes at a steady full load. What it would add, by those runs:

| | Core | Hotspot | Power |
|---|---|---|---|
| Stability test, minutes 7 and 8 | 84.6 to 84.8 °C | 97.0 to 97.6 °C | 127 W |
| Stability test, minutes 9 and 10 | 84.3 to 84.6 °C | 97.3 to 97.6 °C | 125 to 128 W |
| Steady full load, once settled | 86.1 °C | 97.1 °C | 139 W |

- *The stability test is hot already.* Two minutes against the two before differ by less than 1 °C from
  minute 8 on in both runs, and the last three minutes run within 2 °C of a steady full load, the
  hotspot as hot as there. A test of its own would repeat them.
- *Ten minutes are not enough everywhere.* A large air cooler or a water loop takes longer to warm up
  than a laptop. There the test would end before the GPU is hot.
- *A pass says something of the power that was drawn, not of the ceiling that was set.* At a ceiling
  of 250 W this laptop, held by its temperature at 140 W, would pass and have shown nothing of 250 W.
  And the window always writes the same ceiling, 1.5 times the factory maximum, whatever value is
  asked for. So "10 % above the highest ceiling that passed" would be asked at every first raise and
  mean nothing.

**The design, as recommended.**

1. *No third test: the stability test goes on until the heat has settled.* Ten minutes at least, as
   now. It ends when the core, the hotspot and the memory, each over the last two minutes, are less
   than 1 °C above the two minutes before; at most after 20 minutes. On the development laptop that is
   10 minutes. A GPU that still got warmer after 20 has passed all the same, and Details say so.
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

**As built (2026-12-22), against fakes.** 3,242 Rust tests in the ordinary and in the optimised build,
361 of the window's client and 1,006 of the window. Renderings: `local/shots/p72/`.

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

*Packed (2026-12-22 00:11 local): `local/setup-p72/GPUTuner-Setup.exe`*, 58,399,188 bytes, SHA-256
`cf868288a03c596ad9b3c5b97d0e040c9a36f2bf8dbf3d54a8b21006b63cc481`, ten files, its image verified by
the ten tests of `gt-setup`. Installed by the owner on 2026-12-22 at 00:30, the window open again a
second later. With the new process the service reads the GPU's power, use and limiter again and the V/F
curve can be written: the fault after the reset lay in the old process alone. Neither correction after
the first failure has run on hardware yet.

*Slice E's stability test on hardware (2026-12-22, 00:37 to 00:47; the owner: "Yes, start it")*, at the
GPU's own settings, on mains, without the liquid cooler. **It passed and ended after ten minutes**, the
heat having settled: worked out again from the service's 600 samples (`local/analysis/soak/p72/`), the
last two minutes lay 0.24 °C (core) and 0.21 °C (hotspot) above the two before. By the same rule it had
settled from minute 7 on, though at minute 8 it was 0.98 °C, close to the bound. The end as it was
stored agrees with the samples: 138 W under the full load, held there by the temperature in all of its
readings, 85.9 °C and 98.5 °C at the hotspot, no help of the battery. 128 W on average and 151 W at
most, 92 and 108 °C at most, 710 to 940 mV. The driver was not reset. Not seen: a test that goes on past
ten minutes, a raised limit that is not reached, a pass on an older driver.

*A second driver reset under a test (2026-12-22, 01:03; the owner: "Yes, test it"), and both corrections
seen on hardware* (`local/analysis/soak/p72-tune/`). The profile "Test +30" was applied and tested from
00:55. At 01:03:45 Windows reset the driver again, the same five events as at 23:15; the load said "device
reset, 0x887A0007" and the service "the GPU stopped answering after 8 min 31 s [...] What was applied was
put back". By then +30 MHz had passed once and failed twice, and the GPU's own settings had passed both
times: the tune is not stable on this laptop.

- *The profile is `failed`*, no longer "passed", and cannot be marked to start with Windows.
- *The readings came back by themselves.* Two seconds after the reset power, use and limiter were gone,
  as the evening before. At 01:03:56, nine seconds after it, the new engine's first sample had all three.
  **NVML does answer again within the same process once it was closed and opened,** which was open until
  now. The process of the service was the same before and after. Nothing is applied, the raised ceilings
  are in force, and the V/F curve can be written.
- *What it costs:* the history of the readings begins anew with the new engine, as after an adapter's
  return, so the samples before the reset were gone when they were to be looked at.
- *Beside it* a script of another project ran on the laptop from 00:53. The load checked as many answers
  a second as in the +30 MHz run that passed (7.01 against 7.02 million) and had as much memory, so it
  took no share of the GPU that shows; whether it touched the GPU just then is not known.

*Decided by the owner (2026-12-21), each as recommended:* the test runs unseen, with its
progress in the window; it has to run 10 minutes without an error to count; and a tested
profile is not applied at start after a driver update until it has been tested again.

*Not established, and not to be assumed:* that float answers agree across groups and clocks
on other GPUs than the development laptop's (there they do, below); how much power this load
draws beside a heavy game; whether ten minutes catch what an hour would; how the load behaves
while a game runs beside it.

*Slice A as built (2026-12-21).* The crate `gt-load`: 37 tests, ten of them through
Direct3D on Windows' software adapter, 3,151 in the workspace that day, all of them in an ordinary and
in an optimised build.

- `gputuner-load --list`; `gputuner-load [--luid <number>] [--work
  cycle|integers|floats|narrow|memory] [--seconds N] [--memory-mb N]`. It prints one JSON line
  a second and one at the end, and ends with 0 (every answer right), 2 (one was wrong), 3 (the
  GPU could not be used) or 1. `--software` runs it without a GPU.
- *The driver may compile a shader anew while it runs*, by default, and only Windows'
  developer mode can forbid it (Microsoft Learn, "D3D12_BACKGROUND_PROCESSING_MODE"). It may
  then round differently. So when **every** group of a float submission gives another answer,
  the answers are established anew: new ones mean a new shader and are counted, not judged;
  the old ones again mean that the submission was wrong. Not seen on the laptop so far.
- The first wrong answer ends the run, and so does a group that does not answer. The memory's
  patterns stay in place while other work runs, so it has to hold them as well.
- Up to three submissions are under way in the phases without rests, so that the GPU has no
  gap; one in the phases with rests. Four fifths of the memory Windows grants are tested.
- Windows lists its own basic display driver among the GPUs without the flag for software; it
  is left out by its ids, as in `gt-gpu-generic`.
- *The software adapter is used by one test at a time.* With several threads on it at once
  it crashed inside itself (`d3d10warp.dll`, Windows build 26340): in 2 of 20 ordinary runs of
  the tests, and in 7 of 8 under a debugger's heap checks with two threads. One at a time: none
  in 145 runs, 25 of them under the debugger. The program has one device and one thread. Why
  WARP fails is not established.

*Its first runs on the development laptop (2026-12-21), at the GPU's own settings, nothing
applied, on mains.* Every answer was right: twice a minute of the cycle and some seconds of
each kind. 12.8 GB of memory were gone through several times a second: 546 GB/s read and 522
written, where 256 bits at 18 Gbit/s are 576. The longest submission took 31 ms. The second
minute, by the service's readings:

| Phase | Power (W) | Core voltage (mV) | Core clock (MHz) | Mostly limited by |
|---|---|---|---|---|
| Heavy | up to 150 | 740 to 775 | 1680 to 1800 | power |
| Memory | 149 to 150 | 740 to 850 | 1680 to 2085 | power |
| Middle | 122 to 150 | 790 to 910 | 1845 to 2250 | power |
| Integers | 127 to 147 | 765 to 870 | 1755 to 2010 | power, temperature |
| Narrow | 75 to 89 alone | 940 | 2340 | its highest voltage |
| Bursts | 101 to 134 | 745 to 940 | 1695 to 2340 | in turn |

- The first cycle had a light phase of integers with rests instead of the narrow one and
  reached 940 mV only in the bursts. In the narrow phase the GPU names its own highest voltage
  as the limit, so on this machine the cycle goes from the voltage of full power to the
  highest the GPU uses. Lower voltages are used at low clocks and are not tested.
- The laptop reached 89 °C and 102 °C at the hotspot within the first minute, at its own
  settings. (The ten minutes: "Slice B's first real runs", above.)

**Rust before 1.100 compiles correct code wrongly (found 2026-12-21).** The load failed in the
optimised build and not in the ordinary one: a number cut to at most 1024 came out as 3072.
Reduced to nine lines of safe code, `rustc 1.97.1 -C opt-level=2` gets it wrong: where a branch
guards a `min` or `max`, the optimiser removes the branch and keeps a bound that was true only
behind it. It is rust-lang/rust#163728, fixed in LLVM 23.1.4 and so in Rust 1.100.0. The
development machine builds with 1.97.1 (GNU) and has 1.99.1 (MSVC); both have it.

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

*Packed (2026-12-21 17:14 local): `local/setup-p65/GPUTuner-Setup.exe`*, 57,804,480 bytes,
SHA-256 `331e624ea7d160979aefd044dc510f8b54c1ef4516b8fbe6539fb05158e30533`, its image verified
by the ten tests of `gt-setup`. The Rust programs are built by Rust 1.100.1; their source is
that of `setup-p64`. The window and its libraries are the files of `setup-p64`. The load is not
in it. The new command line and the installed one were asked for the same six reports of the
real machine, one of them read directly from the driver: no line differed. Not installed yet.

## Milestone 4: a profile for each power source

**Designed on 2026-12-22 (the owner: "Yes, design it"); slice 1 agreed ("Yes, build it") and built the
same day, against fakes. As built, below the design.** Drawing: `local/shots/p73-draft/profiles.png`.

**What it is for.** A tune that is right at the desk is the wrong one on battery. Today a profile
starts with Windows or does not, whatever feeds the machine, and stays until somebody changes it.

**What was looked at first,** on the development laptop:

- *How often the source changes.* Windows' own record (Kernel-Power, event 105) has 16 unpluggings
  between 2026-11-23 and 2026-12-15. Three were over within ten seconds (1, 1 and 5 s): a plug that is
  touched, not a machine that goes on battery.
- *What an applied tune costs there.* By "The idle GPU" anything of this app's on a GPU keeps it
  awake. The laptop runs in hybrid mode now; its unused discrete GPU, kept awake for the raised
  ceiling alone, draws 4 to 6 W and Windows holds its device on (D0). On battery that is the largest
  thing this app does, whichever profile is applied.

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

**The GPU's sleep.** The careful rule of 2026-11-27 was choice 2 (a) of "The idle GPU": whatever this app
has on a GPU keeps it awake. With it, only "nothing marked for battery" lets the GPU sleep, and not even
that where a ceiling is raised. The other way: on battery a GPU that nothing uses rests although
something of this app's is on it, and the watch and the hold look at it in the pass in which it wakes.
It rests on what the driver does with a limit, an offset and a raised ceiling across the GPU's sleep,
which is not known and can be tried now that the laptop runs in hybrid mode.

**The owner's choices (2026-12-22), each as recommended.** A tune applied by hand: "Power source
decides", over a switching that pauses while it is on. The GPU's sleep: "Yes, after a trial", over
keeping it awake; so slice 2 begins with a trial on the development laptop, and is built if the settings
survive the sleep.

**Slice 1 as built (2026-12-22), against fakes.** 3,255 Rust tests in the ordinary and in the optimised
build, 361 of the window's client and 1,016 of the window. Renderings: `local/shots/p73/`.

- *The marks* are `Profile.automatic`, `{ mains, battery }`, in the file, on the wire and in a draft.
  `apply_at_start` is still read, as both. `can_apply_at_start` is now `can_apply_automatically`. In the code
  what feeds the machine is the *supply* (`gt_core::Supply`).
- *The switching* is `profiles/switching.rs`. The service's sampler reads the supply once a second; the ten
  seconds are counted on the clock that stands still while the machine sleeps, and a reading that cannot
  tell counts for neither. The watch's thread hands the samples on (`applied/supply.rs`), and the change
  passes through the gate for changes to hardware.
- *What is applied is put back first, then the profile is applied,* in one operation. An apply on top of
  another keeps the controls the new profile does not name, which is right when somebody asks for it and
  wrong here: the profile is to be all there is.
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

*Packed (2026-12-22 02:06 local): `local/setup-p73/GPUTuner-Setup.exe`*, 58,430,932 bytes, SHA-256
`66cf064a4f34530dcbf5f6941dd00cda95d7e9f503fe3a35403e1cffeeb17fe5`, ten files, its image verified by
the ten tests of `gt-setup`. Installed by the owner on 2026-12-22 at 10:02.

**The first unplug (2026-12-22, 10:04 to 10:12 local).** Two profiles for the trial, each kept and marked:
a power limit of 120 W for mains, applied beforehand, and one of 100 W for the battery. The owner unplugged
the laptop for seven and a half minutes. `local/analysis/switching/p73/watch-first-unplug.txt`.

- *The switching did what it was built to do:* twelve seconds after the unplug the battery's profile was
  applied, "on battery".
- *It did not last.* The 120 W were gone within five seconds of the unplug, before the switch, and the
  100 W within three seconds of being applied. Each time the `total_board_power` policy held no limit of
  its own any more, which the control shows as the raised maximum, 262 W. The service said "dropped: the
  driver was reset or another program changed it", which was not so.
- *Back on mains* the rule for a profile lost under way then refused the 120 W (`switch_refused`), although
  nothing had gone wrong with it.

**What the driver does when the power source changes (measured 2026-12-22, two more unplugs, the owner
agreeing to each test beforehand).** Lowered values only, put back afterwards: core -15 MHz, memory -50 MHz,
85 C, 185 A, 12 A, and power limits of 100 W and 30 W on battery. Read ten times a second by `supply_watch`,
an example of `gt-gpu-nvidia` that only reads (`probe2.txt`, `probe3.txt`, `trial2.txt` and `trial3.txt` in
`local/analysis/switching/p73/`).

- *The temperature limit, both current limits, the memory clock offset and the V/F curve stay* through an
  unplug and a plug-in. So does the platform power budget: the controller's packet did not change at all.
- *The power limit goes each time,* within a tenth of a second of the moment Windows reports the change.
  The policy then holds none.
- *On battery it goes now and again:* three to five times in the first twenty seconds, then with seconds to
  minutes between. The limit in force there was the driver's own, 25 to 49 W. In between a limit holds: with 30 W
  written the driver enforced 30 W. (The guess written here first, that nothing can stay on battery, was
  wrong.)
- *Under load on battery* (a program of the owner's used the GPU) the driver gave power and its software
  thermal slowdown as the reasons, and no hardware brake.

**Found on the way: the memory clock offset takes the V/F curve away.** NVML's set call for it leaves every
point of the curve at 0, within a second, also when it writes the value that is there. The other way round
nothing happens. An apply writes the curve before the memory clock, so every tune with both lost its core
part, and five seconds later the watch dropped it. No test had seen it, because the first live write of the
memory clock was this one, and each control is read back right after its own write.

**The two rules, as built (p74).**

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

*Packed (2026-12-22 12:06 local): `local/setup-p74/GPUTuner-Setup.exe`*, 58,447,528 bytes, SHA-256
`d68f22dbbc03859c79bfffb1621251f1496afd57e4f9e6d73059b7035584ff11`, ten files, its image verified by the ten
tests of `gt-setup`. 3,269 Rust tests in the ordinary and in the optimised build; the window is byte for
byte that of p73. Installed by the owner the same day at 12:11. A first package made at 12:02 had
the window without its libraries, because a publish with nothing new to publish leaves them out; it was
deleted, and `gputuner-pack` now refuses such a folder.

**Both rules seen on the development laptop (2026-12-22; `local/analysis/switching/p74/`).**

- *Core -15 MHz and memory -50 MHz hold together,* written in one apply and one after the other, eight
  seconds each. The write of the memory clock takes some 70 ms longer for it: the driver takes the curve
  away at once.
- *The switching, with a real plug.* Unplugged at 12:34:43.9 (as the driver acted): the 120 W for mains were
  let go of and written again 1.6 s later; at 12:34:55.6 the battery's 100 W took their place and held for
  the eight minutes on battery. Plugged in at 12:42:47.8: the 100 W were let go of and written again
  3.2 s later, and at 12:42:58.1 the 120 W were back, "plugged in". No incident. Both profiles were deleted
  and the limit put back afterwards.
- *Not seen:* a limit above the factory maximum through an unplug, and the case of the adapter that cuts out.

**Slice 2, the GPU's sleep on battery: the trial build (2026-12-22; the owner: "Yes, start it").**

*Found before it:* **the development laptop has no Intel graphics driver.** Windows runs the processor's
graphics, and so the screen, on its own fallback, "Microsoft Basic Display Adapter". The device appeared on 2026-12-05 at 11:40, when the owner changed the laptop to hybrid mode;
Windows Update offers the driver ("Intel Corporation - Display - 31.0.101.5445") and has not installed it.
So the NVIDIA GPU is the only one with a driver of its own, and the desktop, the taskbar and the Start menu
held 252 MB on it: a trial of its sleep would very probably show nothing. The driver comes first; the owner installs it.

Installed on 2026-12-22 with Intel's own installer (32.0.101.7095), after a third failure of Windows Update; p75
was installed the same day. *Then, still before the trial:* the NVIDIA driver's global 3D settings on the
laptop are "High-performance NVIDIA processor" and "Prefer maximum performance" (read with
`local/analysis/idle-gpu/nv_profile.py`). So the Start menu, the search and other programs open the NVIDIA GPU, and with
them open it stood at 2040 MHz and 38 W without work. They are the owner's to change.

*The rule on battery.* Of what keeps a GPU awake ("The idle GPU"), on battery only this does: a start-up or
switched apply inside its two minutes; a change of the source that the profiles have yet to follow, unless
the GPU is off already; an override that has not passed its check, or with something owed; a fan setting of this
app's; a calibration; anything that cannot be read. What is applied and settled does not, nor a checked
override, nor the adapter budget, which does nothing on battery. On mains nothing changes.

*While it is left alone* the watch of what is applied and the hold pass over it. In the pass in which it is
in use again the watch looks at once.

*What the trial is to show,* on battery, the app's window closed and nothing using the NVIDIA GPU:

1. that Windows switches the device off with the service running, its libraries open, and how soon;
2. what a power limit, the temperature limit, both current limits, the core and memory offsets and the
   raised ceiling read after a sleep. A setting that is gone is then found by the watch as "dropped": that is
   the trial's answer. If the driver loses any, the watch has to write it again, or the rule falls;
3. what the battery gains.

*As built, against fakes:* `idle.rs` (`EngineWatch`), `Gate::take_woke`. The clients' words for a GPU kept awake
are as before and are gone through after the trial.

*Packed (2026-12-22 13:03 local): `local/setup-p75/GPUTuner-Setup.exe`*, 58,452,136 bytes, SHA-256
`207b0be69d9cd3af5e808d245330ec9a2416ba8b3db55fbd854b948145152635`, ten files, its image verified by the ten
tests of `gt-setup`. 3,272 Rust tests in both builds; the window is byte for byte that of p73. Not yet
installed.

**The trial (2026-12-22, 14:55 to 14:58 local, on battery; `local/analysis/switching/p75/`).** The owner had set the
NVIDIA settings to auto-select and optimal power and restarted: no program held the NVIDIA GPU any more.

- *Windows switches the GPU off with the service running and its libraries open:* for good 15 seconds after the
  unplug (the wait for the profiles is 12 of them), and a second after a request that had woken it. A request
  to a GPU that is off takes 1.6 to 2.6 seconds.
- *Settings survive the sleep.* After 60 seconds off: 85 C, 185 A, 12 A, core -15 MHz and memory -50 MHz as applied, and
  the raised ceilings (262 W, 283 A, 18.7 A). **The power limit alone was gone.** Whether the sleep or the battery
  took it cannot be told; on battery the watch writes it again once the GPU is in use (`tuning/sharing.rs`).
- *What the battery gains was not measured:* the laptop drew 42 to 97 W in all, which its processor decides.

**On mains the careful rule does harm.** With the raised ceiling in the key the service asks the GPU every second. In
hybrid mode as it is now the GPU goes off between two questions, and each wakes it: 66 C and full memory clock
with nothing using it. The library then answers nonsense for the draw, 1.2 W or 593.506 W, in most samples.
So the rule for battery is wanted on mains as well, except for the adapter budget, a test and a calibration.

**The owner's choice (2026-12-22): "Yes, both"**, over keeping the rest to battery.

**Slice 2 as built (p76).**

- *One rule, whatever feeds the machine* (`idle.rs`, `EngineWatch`). An unused GPU without a display rests although
  settings or raised ceilings of this app's are on it. It is kept awake by: an automatic apply inside its two
  minutes; a change of the power source the profiles have yet to follow, unless the GPU is off already; an
  override before its check, or with something owed; a fan setting of this app's; a test or a calibration; what
  cannot be read. This replaces choice 2 (a) of "The idle GPU".
- *The adapter budget was one more reason in p76, and is none since p77.* On the owner's laptop, where it is on, p76 went on
  waking the GPU every second. Its guard goes by the battery alone; the GPU's draw is only part of the total it
  shows, and a GPU that is left alone counts as 0 W there.
- *When it is in use again* the watch and the hold look at once. A power limit found gone within 30 seconds of that
  is written again, like one lost to the plug. Anything else gone is a loss: on the development laptop the driver
  keeps the rest, and a driver that did not would be seen by it.
- *With a raised ceiling and no limit applied* the driver holds no limit after a sleep until the hold has written it,
  a second or so into the use.
- *A draw above twice the limit in force* (and above 300 W) is no reading. NVML's 1.2 W of a GPU that is about to sleep
  is left: it cannot be told from a true one. Both came from asking a GPU that slept, which no longer happens.
- *`gputuner tune`, `override` and `profile`* mean the only GPU of which anything can be set, where there is one. With
  two such GPUs `--gpu` is asked for as before.
- *What was there before* an apply is never the raised maximum: the factory maximum is recorded in its place.
- *The clients' words* for a GPU kept awake say what is still true, in one short line each.

*Packed (2026-12-22 15:22 local): `local/setup-p76/GPUTuner-Setup.exe`*, 58,452,136 bytes, SHA-256
`e4e5b9e31242fef086f5134cbb82c87871b275b421e0a7fce585966ec02ba2f3`, ten files, its image verified by the ten
tests of `gt-setup`. 3,276 Rust tests in both builds, 361 of the window's client and 1,016 of the window. Not yet installed.

*Packed (2026-12-22 16:04 local): `local/setup-p77/GPUTuner-Setup.exe`*, 58,449,064 bytes, SHA-256
`373296b2a333948457dc54aa6e86a7d0d39e9140dd2c9d4d0f7dbf6a3f8f1fe2`, ten files, its image verified by the ten
tests of `gt-setup`. 3,276 Rust tests in both builds; the window is byte for byte that of p76. Installed by the owner
the same day.

*Seen on the development laptop on mains (16:05 local; `local/analysis/switching/p77/asleep.py`):* with the raised ceilings in the
key, the battery guard on and the app's window open, the NVIDIA GPU was off (D3) in all 120 looks of a minute.

*Not known until it is tried:* whether a power limit survives the sleep on mains (it is written again either way), and
the wake by a program, with the look that follows it.

**The laptop crashed (2026-12-22, 15:26 local; bugcheck 0xF7, a driver's stack buffer overrun),** plugged in, with p75
installed, nothing applied, and the service waking the NVIDIA GPU every second as above. The owner copied the dumps
(`local/analysis/crash/compare.py` reads them):

- *Where:* inside the NVIDIA driver (`nvlddmkm.sys`, called by Windows' graphics scheduler), in the System process, 39 minutes
  after the start. In that time the service had woken the GPU well over a thousand times.
- *On which core:* logical processor 8. Windows has logged corrected machine checks (internal parity and TLB errors) since
  2026-10-26, every one on APIC ids 32 and 33, which are logical processors 8 and 9; two of the four older dumps crashed
  on 9, in Windows' own code. There were ten other bugchecks since 2026-10-06, eight of them before this project's first build.

So a faulty core and a driver under a load this app made came together; which of the two did it cannot be told from
one dump. Microcode is no way out on this laptop: there is no newer BIOS, and the fix for this family of processors
is said to work only from one. **What follows for the app: polling a GPU that Windows wants to switch off is not only a cost, it is a risk,**
on any hybrid laptop with a raised ceiling or a tune and an older build. p76 ends it.

*Open:* when a real loss closes an apply, what of it is still in place stays in the driver, is not watched, and
cannot be put back from the app; a restart of Windows or a reload of the driver takes it away. It was so
before, and the trials left the GPU that way until the values were set to the factory's by hand.

## Milestones 4 and 6: power limits, the laptop power budget and the power-ceiling override

Design proposed 2026-11-14 and gone through with the owner the same day. Of its six slices
the first two are built, and neither writes to the GPU or the registry; see "Slices". The
owner's decisions are listed at its end.

It covers three things that depend on each other: setting the GPU's power and current
limits at run time, the laptop's platform power budget (milestone 4), and raising power and
current ceilings beyond the factory values (milestone 6). The third is the reason for the
app. It is designed here from requirements; how the old app did it was read for behaviour
and interface facts only (spec pages 9 to 18).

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
- *The override mechanism* (the name and the 14-byte form of the registry values; spec
  pages 16 and 17): confirmed on the development laptop by the seven values the old app
  left there and by what the driver reports under them.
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
(5 001 000 in the laptop's firmware): it means "no limit" and is never a control either.
The table has 255 places, so index 255 is never a policy. A limit in force of 0xFFFFFFFF
means that the driver holds no limit of its own for that policy: it is reported as none,
never as a number.

*The power limit in force* is the lowest of these that answer, and the answer names its
source: NVML's power management limit; the platform controller's GPU target, on a machine
that has that controller; the `total_board_power` policy's own limit, when it holds one;
and the limit NVML reports as enforced, which counts every limiter. Of two that are equally
low, the one named first is the source. The GPU obeys the lowest: on the development laptop
the enforced limit followed the policy's own limit down within 0.3 s while the controller's
target stayed where it was (2026-11-18). A telemetry sample takes the lowest of the three it
can afford every second: NVML's two values and the controller's target. The range is
NVML's, and the `total_board_power` policy's where NVML reports none. So the `power_limit`
capability no longer depends on NVML's management limit, which laptops do not have. The
enforced limit is also reported by itself: it is what shows whether a raised limit has
taken effect.

On the development laptop (probe of 2026-11-14, driver 621.14, reads only) the driver
accepts all three buffers as the spec describes them. It reports 13 policies:

- Exactly one fits each of three roles: policy 2 is `total_board_power` (5, 150 and 175 W),
  policy 9 is `board_input_current` (12.434 A) and policy 13 is `core_rail` (189 A).
  Nothing fits `memory_rail`.
- Seven are placeholders at 5 001 000. Three more are real limits without a role: 1 001 W on
  another power channel, 76 W on an input channel, and a power limit on the core rail
  (10 to 400 W, default 267 W).
- Policy 2 holds no limit of its own. NVML reports no management limit either; the platform
  controller's GPU target reads 175 W, and NVML reports 175 W as enforced. Every other
  policy's limit equals its default.
- Policy info took 1.2 ms to read, the limits 0.6 ms whether one policy was asked for or
  all, and the platform controller's packet 0.03 ms.
- The driver's "client power policies" (a limit in percent, which desktop cards offer)
  answer with no entry, so that is not a lever here.

**Controls.** They join the milestone 2 control model. Their values live in the driver or
in the platform controller and are gone when Windows or the driver restarts.

| Control | Unit | Written through | On the development laptop |
|---|---|---|---|
| `power_limit` | mW | NVML, or the `total_board_power` policy | Factory: 5 to 175 W, default 150 W: the firmware image's numbers, and the driver's own since the old override was removed on 2026-11-14 (it reported 250 W under it). |
| `core_rail_current_limit` | mA | Its policy | Factory: 189 A, default and maximum alike |
| `input_current_limit` | mA | Its policy | Factory: 12.434 A, default and maximum alike |
| `memory_rail_current_limit` | mA | Its policy | The laptop's driver reports no limit for it (read 2026-11-19) |
| `platform_envelope` | mW | The platform controller | 350 W is the platform's own value, read on 2026-11-18 after a restart of Windows; 305 W before that, left by an earlier write |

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
- *A policy without a limit of its own.* On the development laptop the `total_board_power`
  policy holds none after a driver load, and the platform controller's target is the limit
  in force. The driver takes a limit for such a policy and does not take "none" back (it
  answers -1; see "The first writes"). So the control's value is then the policy's
  maximum, which is what no limit below the ceiling comes to, and a put-back writes that
  maximum. This is offered only where a platform controller's target is read, the one
  arrangement it has been seen in. A policy with no limit of its own on a machine without
  that controller makes the control `read_only`, until such a machine has been tested.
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
- *Who may set.* The driver's set calls answer "invalid user privilege" (-137) to a
  process that is not elevated, while the reads need no rights (seen on the development
  laptop on 2026-11-18, with writes that changed nothing). So only the service sets,
  which is the rule for every control anyway. The service's account is accepted, and so
  is an elevated administrator's: their writes that day were answered with success.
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
  factory: another program may have set it since Windows started. On the development laptop
  the envelope still read 305 W on 2026-11-14, days after the old app last set it and with
  the old app gone. The platform's own values are whatever is read in a run of Windows in
  which nothing has written them, and this app can vouch only for itself. A restart of
  Windows is the true reset. The lower and the upper value, at 0x30 and 0x34 of the packet,
  read 150 W and 175 W on the laptop: the GPU's factory default and maximum. Whether they
  follow a raised ceiling is seen when one is first raised, by reading them before and
  after.
- *What the controller takes* (probe of 2026-11-18; each value was lowered and put back).
  The envelope takes a write; one below the target reads back as the target. The lower and
  the upper value take a write, even an upper value below the lower one. The target written
  alone is answered with success and ignored: at 170, 160 and 150 W, read for three
  seconds. Written together with the upper value, both at 170 W, it holds, and the enforced
  limit follows within a second. An upper value lowered alone leaves the target where it
  was. This fits a target that the controller itself holds at the upper value while the
  machine is idle. That, and what brings the target down under load, is not confirmed.
- *Write.* Read-modify-write of the whole packet. This app changes the envelope and nothing
  else in it: the controller's target and the two values beside it are left alone. An
  envelope below the target read in the same packet is refused. Journal, read-back, watch,
  put-back at a stop and recovery at start are those of milestone 2.
- *Adapter budget.* On such a laptop the envelope may be the natural lever for layer 1 of
  the adapter budget: one value that caps CPU and GPU together. Whether lowering it lowers
  the CPU's package power is tested in milestone 4. A first look on 2026-11-18 found no
  sign of it: with the GPU idle, an all-core CPU load ran as fast under an envelope of
  200 W and of 175 W as under 305 W. The test with the GPU loaded as well is still owed.

**Opening the platform controller.** Established on 2026-11-14 by examining the vendor's
library (driver 621.14, branch r621_02), as the provenance rules allow, and then confirmed by
one read on the development laptop:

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
- Read on the laptop that day: envelope 305 W, the two values 150 W and 175 W, target 175 W.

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

**Reading the firmware image through the vendor's library.** Established on 2026-12-03
by examining the vendor's library, as the provenance rules allow (driver 621.47, installed
on 2026-11-29; the same id is in the table of driver 621.14), and then confirmed by one read on
the development laptop from an ordinary process, not elevated. Asked for by the owner, who
did not want a new user to have to find a file ("I don't expect most people would know
where to find this file").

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
- *What came back on the development laptop:* 0 in 8.9 ms; 666,624 bytes, the size of the
  image the old app had saved; an option ROM for vendor 10DE, device 2757 at offset 0 and
  a second image (code type 3) at 0xFE00. Against the old app's factory copy exactly five
  bytes differ, in two places: the board power maximum reads 250,000 mW where the factory
  copy has 175,000, and the input current maximum 17,000 mA where it has 12,434. Those
  are the two ceilings on trial there. So **the call returns the driver's own copy, with
  the key's `romOverride` values applied**, which settles the point the second review
  left open for the driver's own read (other tools' saved images are still not known).
- *Not known:* whether it answers on other GPUs, on desktop cards, or on other driver
  branches (one GPU was read, on 621.47; the id was also found in 621.14's table and not
  called there); whether it answers for
  LocalSystem in the service's session; what an image longer than 1,024,000 bytes does
  beyond the -174 the code shows. The handler first tests a flag of the library's and,
  when it is set, hands the request to a second handler that was not examined.
- *A mistake of the examination, recorded:* the id table holds the pointer first and the
  id after it, and the first reading paired each id with its neighbour's function. The
  probe therefore first called `0xE1D5DABA`, which was then examined: it reads one BIOS
  information value (index 6, control 0x20800802) into a 32-bit field and writes nothing.
  It answered -104, not supported. The loader's own answer for an id (module and address)
  is now compared with the file before anything is called.

**The service reads the firmware image itself** (owner, 2026-12-03: "Yes, build it").
The file stays as the other way in, for a driver without the id or a GPU that does not
answer. Tightened from the draft the owner saw in one point, towards caution: an image is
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
the key looks empty and the driver's copy is still the patched one. Nothing the service
can read tells the two apart (the key's time of last write is no evidence: the driver
writes its key in ordinary use; on the development laptop it was written ten hours and
forty minutes after the adapter last arrived). Such an image reconciles until the driver loads again.
No ceiling can come of it: the proof reloads the driver, which then reports the real
values, and the proof fails. What can come of it is a proof recorded as failed on a
machine where it would have passed, and a baseline taken again from the patched values.
A restart of Windows before the first raise avoids both. Open: whether the service
should read the image again after a reload it made with the key empty, and void rather
than fail a proof when the two differ.

**As built (2026-12-03), against fakes, with one live read.** Not installed, not
committed.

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
- *One live read through this code* on the development laptop, not elevated (an ignored
  test, `backend/ceiling/tests_machine_read.rs`, run on purpose): 666,624 bytes, two
  images, firmware version 95.03.40.00.12, accepted as this GPU's.
- *Tested:* 2,701 in the Rust workspace (the live test apart, which is ignored), and 280
  and 805 in the window's two suites. The release build passed.
- *Not tried:* the method against the installed service (it needs the `override` level,
  and on the development laptop it would rightly answer "already held"); a GPU for
  which no image is held; another GPU or driver branch; an image longer than
  1,024,000 bytes.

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

The five version bytes are the firmware version as it is written, pair by pair
("95.03.40.00.12" is `95 03 40 00 12`). That order was the spec's claim (page 17), and
the values the old app left on the development laptop all held zeros there. The proof of
2026-11-18 confirmed it: the driver took a value that names the version in that order.

These are new kinds of write, and the only ones this section adds:

- `romOverride` values in the driver key of the display adapter, created and deleted by the
  service, and deleted by the offline removal and by uninstall. Nothing else in that key is
  created, changed or deleted.
- The service's name under the two `SafeBoot` keys, written by install and removed by
  uninstall, so that the service also starts in Safe Mode (see "The safeguard").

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

On the development laptop (read 2026-11-14, nothing written) the documented walk reaches the
table directly: version 0x30, a 52-byte header, 20 entries of 91 bytes. The image the old
app cached before its first override holds 5, 150 and 175 W for policy 2, which confirms the
old journal's numbers from the firmware itself, and 189 A and 12.434 A for the two rails.
The seven values the old app left decode as the default, the maximum and the rated value of
that policy at 250 W, and the default and maximum of the rails at 270 A and 17.8 A, all with
zeros for the version.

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

On the development laptop the owner removed the old app's seven values on 2026-11-14 with
another tool, which reloaded the driver. The driver then reported 5, 150 and 175 W, the
image's numbers.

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

On the development laptop the first of these begins above 262 W. What the old app applied
(250 W on a factory 175 W, with 270 A and 17.8 A) is below it and within proportion.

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
not so. On the development laptop it cannot be so: with nothing applied the limit in force
is the factory maximum already, because the platform controller holds its target at its
upper value. Where the proof shows that the controller follows the maximum, a raised
ceiling is in force as soon as the driver has loaded. The service then holds the limit at
the factory maximum through the `total_board_power` policy from its start, unless a kept
profile asks for more. The time before the service starts is not covered by that: the boot
guard, the record of an unclean shutdown, the removal in Safe Mode and the offline removal
are what cover it. Where the controller does not follow, the first rule stays.

The proof of 2026-11-18 showed that the development laptop's controller follows: with the
maximum at 174 W and nothing applied, its GPU target read 174 W after the restart and the
driver enforced 174 W, while the policy held no limit of its own. So on this laptop a
raised ceiling is in force from the driver's load, and the service holds it down.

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
`power_limit` or of a current limit, one that needs the `override` level. Everything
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
- *What the user sees.* The screen goes black for a moment (one to two seconds on the
  development laptop, 2026-11-20), and a program that is
  using the GPU at that moment may lose its picture or end. The clients say so in the
  confirmation, name the GPU's utilisation when it is not idle, and offer "at the next
  restart of Windows" as the other way, which stays as built. The service waits on no
  answer (rule 7): a reload is a request of its own.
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
  As the probe of 2026-11-20 showed it has to be done: the service holds a handle to each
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
- *First, an experiment* on the development laptop, which raises nothing: with the proof's
  value in the key (the board power maximum lowered by 1 W), Windows' own
  `pnputil /restart-device` on the adapter, from an administrator terminal. To be read
  before and after: the policies' maximum (174 W would show that a reload reads the key),
  the platform controller's values, how long the screen is black, whether Windows asks for
  a restart, and what the installed service does (it is expected to end inside `nvml.dll`
  and be started again). Then the removal and a second reload: 175 W again.

*Adapter budget.* Before a ceiling is written, the service works out whether that ceiling
plus the CPU minimum plus the system reserve exceeds the total draw limit: the adapter
rating, or the lower limit the user has set (see "Adapter power budget"). That is one of the
soft limits above. An input that is missing (no rating stored, no reserve measured, no CPU
minimum before the CPU module exists) is named in the warning, not assumed. The drain guard
is the backstop.

*The warning with the adapter budget's numbers. Built 2026-11-26, against fakes; the
installed service does not have it yet.* Until then the warning came with every power
ceiling, because the CPU's part did not exist. Now:

- *What is added up:* the ceiling; the highest power limits of the machine's other GPUs,
  where it has any (the top of each one's range, as the clamp counts them); the CPU's
  floor draw (the higher of the measured CPU minimum and the highest package draw seen
  with the cap at its floor); and the system reserve.
- *What it is held against:* the total draw limit in use, as the budget works it out: the
  user's own limit or the rating, never above the rating, and the limit the drain guard
  learned where that is lower. The sentence names it as what it is: "the power adapter's
  stored rating of 330.0 W", "the total draw limit of 300.0 W set for this machine",
  "the total draw limit of 285.0 W that the drain guard learned".
- *Everything known and the sum at most the limit:* **no warning**, and nothing to
  acknowledge. A request that acknowledges it all the same is not refused for that.
- *Everything known and the sum above the limit:* "a power ceiling of 280.0 W, the CPU's
  lowest draw of 26.4 W and the system reserve of 31.0 W come to 337.4 W, 7.4 W above the
  power adapter's stored rating of 330.0 W".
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
- *On the development laptop* (330 W rating, the user's limit of 300 W, a reserve of
  27.8 W, a CPU minimum of 24.6 W, nothing seen higher at the floor): 52.4 W stand beside
  the GPU, so a ceiling up to 247 W will come without this warning, and from 248 W with
  it. Not seen there: the command line's direct mode cannot read the data folder without
  administrator rights, so it has no map and no warnings at all, and the service that is
  installed is older.
- Tested: 2,252 Rust tests (each case of the sentence, each name of the limit, the
  other GPUs, and the engine's plan with numbers stored and changed under it). The
  window was not built again: nothing of it changed.
- *With the budget switched off* (owner, 2026-11-26: "warn while it is off"; built the
  same day): a ceiling that fits is warned of all the same, because nothing holds the
  CPU at its lowest then: "a power ceiling of 185.0 W, the CPU's lowest draw of 24.6 W
  and the system reserve of 27.8 W come to 237.4 W, within the total draw limit of 300.0
  W set for this machine, but only with the CPU held at its lowest draw, and the adapter
  budget, which holds it there, is switched off". It needs acknowledging like every soft
  limit. With the budget on and the sum within the limit there is no warning. The other
  cases read the same either way. On the development laptop the budget is off today, so
  every power ceiling is warned of there until it is switched on.
- *Seen on the installed service (2026-11-26, about 17:32; the owner had installed the build of
  17:22, which a comparison of the two files confirmed).* `gputuner override plan --power
  185`, which only reads, answered with the warning in this machine's numbers and the
  budget off, as designed, and showed one flaw: "the CPU's lowest draw of 24.588 W and
  the system reserve of 27.811 W come to 237.399 W", where every other page says 24.6 W
  and 27.8 W. **Closed the same day:** the two measured figures are counted to the
  nearest tenth of a watt, in the judgement and in the sentence alike, so that the sum
  said is the sum of the parts named (237.4 W). The installed service still has the
  three decimals until it is installed again. 2,256 Rust tests.

*Baseline.* This app's own override is not an external modification: values that equal the
journal are reported as the app's own. While they are in the key, a baseline records the
map's factory values for the fields they touch, not what the driver reports. (Not built
so: such a baseline is stored as untrusted, with the reason, and records no map values.) A baseline that
was stored as untrusted is taken again once the machine is shown to be back at factory, and
the earlier one is kept: the laptop's stored baseline still names the seven values that are
gone. A clean key is not enough for that, because the driver keeps what it loaded; the rule
is in "Baseline" above. The old app's leftover journal is a note only (owner, 2026-11-14):
it is listed, and it no longer makes a baseline untrusted. Both changes to the baseline are
built with slice 2 of this section.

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
   controller and reading its packet. `power_limit` and `platform_power_budget` become
   readable on the laptop. A probe records the buffers.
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

Slice 4 and `power_limit` are built first, together; the current limits follow. That build
began with the platform controller's GPU target as the laptop's lever for `power_limit`. The
first writes showed that it is not one; see "The first writes".

Slice 1 is built (2026-11-14), and it only reads: the three policy reads with roles and
placeholders, the platform controller's client and its packet, NVML's enforced limit, the
power limit in force with its source, `get_power_policies`, `gputuner policies`, a "Power
limits" card in the window, the capabilities `power_policies` and `power_ceiling_override`
(the second is `unavailable`: not built yet), and the power reading in the compatibility
report. No call that sets anything was added. Read in-process on the development laptop the
same day, from an ordinary terminal, it gives what the probe gave: 13 policies with the three
roles, 175 W in force from the platform controller's GPU target, 175 W enforced, an envelope
of 305 W. `power_limit`, `platform_power_budget` and `power_policies` are `read_only` there.
The owner then upgraded the installed service, and the same reading came through it: as
LocalSystem the service opens the platform controller, answers `get_power_policies`, and
carries the envelope and the target in every sample. Not yet seen: the controller being
opened when the service starts with Windows, before anyone has logged in; a machine without
a platform controller; another machine's policies.

As built, where the text above does not say:

- A version word the driver refuses is "not supported", not a failure. The laptop's driver
  answers -9 to a version word it does not know and leaves the buffer untouched. A driver
  with other buffer versions therefore has no power policies, and nothing else is held back.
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
baseline. Tried in-process on the development laptop the same day, from an ordinary
terminal, with the factory image: the walk and the reconciliation give a map with every
field confirmed and nothing in the key (board power 5, 150 and 175 W; input current
12.434 A; core rail 189 A), and a baseline built there is trusted and carries the old
app's journal as a note.

The owner then upgraded the installed service and handed it the same image from an elevated
terminal. The service kept it in the data folder and answered with the same map. Within
half a minute it took the laptop's baseline again, because the map shows that the driver
reports factory values: the baseline that had named the old app's seven values since
2026-11-11 is kept behind a trusted one that records 5, 150 and 175 W. From a terminal that
is not elevated the same command stopped with exit code 3. Not yet seen: values in a real
key (the laptop's key holds none, so "in effect", "not in effect" and the unconfirmed fields
have only been seen with images and keys built for the tests), and a baseline taken again
because of an earlier run of Windows.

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

**The first writes (2026-11-18).** The first build of these writes gave `power_limit` the
platform controller's GPU target as its lever on the laptop, beside `platform_envelope`:
both with `tune`, through the engine's one apply, with `gputuner tune set power-limit` and
`platform-budget` and the matching profile options. The owner upgraded the installed
service, and the first writes were made through it that day. Each lowered a value and put
it back.

- *The envelope takes a write.* 305 W to 300 W read back exactly, held, and was put back.
  The same at 200 W and at 175 W. `platform_envelope` is confirmed on this GPU model and
  driver.
- *The GPU target does not.* A packet with only the target changed, from 175 W to 170 W,
  was answered with success, and the target still read 175 W at once. The engine put it
  back, recorded the incident and made the control `read_only` for that run of the
  service, as designed. The old app wrote the same field (spec page 10). Whether the field
  ever took a write from it has not been seen: the controller could not be read while its
  override was in place.
- *The controller did not react to the envelope.* With the GPU idle (42 W) and an all-core
  CPU load of 10 s, the target, the two values beside it and the enforced limit stayed
  where they were under an envelope of 305 W, 200 W and 175 W.

A development probe then lowered each candidate and put it back. The owner ran it from an
administrator terminal, since the set calls refuse an ordinary process. What it found about
the controller is under "The platform power budget". About the policies:

- *The `total_board_power` policy takes a limit of its own.* Set to 170 W it read back
  exactly, the enforced limit followed within 0.3 s, and the controller did not replace it
  in the three seconds it was held. That is the laptop's lever for `power_limit`.
- *It does not take "none" back.* The value it held before, 0xFFFFFFFF, was answered with
  -1 and the 170 W stayed. The probe wrote the maximum, 175 W, instead, and the policy
  holds that until the driver next loads. It is the same ceiling.
- *Both current limits take a write to the milliampere:* the core rail at 188.000 A and at
  187.223 A, the input current at 12.000 A. Each held for two seconds and went back to its
  own value. A set call takes about 5 ms.

So the lever was changed. `power_limit` goes through the policy, and the platform
controller is written only for its envelope. With that the envelope and the power limit no
longer depend on each other, and the limit in force became the lowest of its sources
instead of the first that answers.

To be checked for the override, at the proof and at the first raised ceiling: the
controller's target sits at its upper value by itself. If the upper value follows a raised
maximum, the raised limit is in force as soon as the driver has loaded, before the service
has applied anything. "With nothing applied the GPU runs at its factory limit" would then
not hold on this laptop: the service would hold the limit at the factory maximum through
the policy from its start, and the time before that is the safeguard's to cover.

The limit writes are built (2026-11-18): `power_limit` through the `total_board_power`
policy and `platform_envelope` through the platform controller's packet, both with `tune`,
through the engine's one apply. `gputuner tune set` takes `temp-limit`, `power-limit` and
`platform-budget` in one command, and `gputuner profile save` the matching options. Three
calls now change driver state: the temperature limit's, the policy limit's and the
controller packet's. The owner upgraded the installed service again, and through it, the
same day, each value lowered and put back:

- The power limit at 170 W read back exactly and held for over a minute. The enforced limit
  followed, and the controller's target stayed at 175 W. At 140 W and at 100 W, both below
  the controller's lower value, the enforced limit followed as well.
- The power limit at 160 W and a budget of 250 W in one request were applied together and
  put back together.
- A budget of 170 W, below the controller's target, was refused before anything was written.
- Both controls are confirmed on this GPU model and driver.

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
- When one of several applied values is dropped, the others stay applied and the journal
  does not say so.
- Listing the controls reads the whole policy table, and the engine builds the map, on
  every call.
- A put-back is checked against the reported range only when both ends are reported. The
  budget reports only its lowest value.
- The window has no controls for the two values.
- Not yet seen: the GPU under load at a lowered limit (what was read is the driver's
  enforced limit); a power limit applied at start; a machine without a platform
  controller, or with NVML's lever.

The current limits are built (2026-11-18): `core_rail_current_limit`,
`input_current_limit` and `memory_rail_current_limit`, each through its own policy with the
call that sets the power limit's, with `tune`, through the engine's one apply. On the
command line they are `core-current`, `input-current` and `memory-current`, and `profile
save` has the matching options. With that, slices 3 and 4 are complete. The owner upgraded
the installed service, and through it, the same day, each value lowered and put back:

- The core rail at 188 A read back exactly, held, and went back to 189 A. The input current
  at 12 A read back exactly and went back to 12.434 A, a value off the grid.
- Five values in one request (temperature limit, power limit, both currents and the
  budget) were applied together and put back together.
- Refused before anything was written: 184.05 A (off the grid), 12.5 A for the input
  current (above its range), and any value for the memory rail, which this laptop's driver
  reports no limit for.
- Both current limits are confirmed on this GPU model and driver.

As built: the policy table is read once for all the policy writes of one call, and every
refusal for every named control comes before the first write. The window knows the three
controls and the unit, and has no controls for them yet.

Not yet seen: what a lowered current limit does to a GPU under load; a machine whose
driver reports a memory rail limit.

Part (a) of slice 5, the plan, is built (2026-11-18), and it writes nothing: no code that
writes the registry exists yet. `plan_override` (with `read`) and `gputuner override plan`,
with `--proof`, or `--power`, `--core-amps`, `--input-amps` and `--acknowledge`; the
encoder of a value in the NVIDIA backend, the exact inverse of its decoder; the two soft
limits that need no adapter rating. Through the upgraded service on the development laptop
the same day, reads only:

- The proof plans one value, `romOverride00`, bytes `95 03 40 00 12`, `1b 73 09 00`, `04`,
  `b0 a7 02 00`: 174 W at offset 0x9731B, the board power maximum. Nothing stands in its
  way.
- Ceilings of 250 W, 270 A and 17.8 A plan three values, at 0x9731B, 0x97704 and 0x97598.
  Those are the offsets the old app's journal names for the three maxima, and the plan
  passes no soft limit, as "Bounds" says of those numbers.
- 270 W is warned of as 1.54 times the factory maximum, and 20 A of input current as more
  than the 19.2 A the power's proportion comes to. A ceiling of 175 W is refused: it raises
  nothing.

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

The owner agreed to the first write and made it from an administrator terminal the same
day, without a restart of Windows:

- `override apply --proof --yes` wrote `romOverride00` as planned. Read from an ordinary
  terminal afterwards: the status `written`, the value in the key byte for byte and marked
  as the app's own, a restart still needed, the driver's numbers and the limit in force
  unchanged, the baseline still trusted with no modification listed.
- `override remove` deleted it. The key was empty again, the status `none`, with nothing
  pending, and the same proof could be planned again.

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

**The proof (2026-11-18).** The owner agreed to it, wrote the proof value from an
administrator terminal and restarted Windows. Read from an ordinary terminal afterwards:

- *It passed.* Three minutes after the write's restart the status was `on_trial`. The
  driver reported the board power maximum at 174 W, as written, and every other minimum,
  default and maximum of the 13 policies as before. The proof is recorded as passed for
  this GPU model, firmware version and driver.
- *What that confirms:* the registry write and its key, the name `romOverride00`, the
  five version bytes in the order they are written, the offset arithmetic for the very
  field a ceiling uses, and that the driver applies a value that names a version.
- *The platform controller follows the maximum.* Its GPU target read 174 W and the driver
  enforced 174 W, with nothing applied and the policy holding no limit of its own.
- *The controller's own values were seen for the first time,* in a run of Windows in
  which nothing had written them: an envelope of 350 W, and 150 W in both values beside
  the target. The 305 W and the 150 and 175 W read before were what earlier writes had
  left in a run that had lasted since. So the two values beside the target do not bound
  it: the target stood at 174 W above both.
- *The removal.* `override remove` and a second restart brought the machine back: the key
  empty, the status `none`, the maximum, the controller's target and the enforced limit at
  175 W. The proof's record and its check stayed, and a ceiling's plan is now held back by
  one thing only, the machine switch.

As built, where the text above does not say:

- `on_trial` is not stored: the journal stays `written` and holds a check that passed.
- After a deletion in a run in which the driver may have loaded the values, the state is
  `removal_pending` for the rest of that run; the closure (`ineffective`, `unexpected`,
  `removed_at_start`, `identity_changed`) shows from the next run until the next apply.
- A deletion that cannot be made yet (the GPU is missing, the key cannot be read) is
  recorded as owed and made at a later start. The journal records it before the key is
  touched.
- A run of Windows that cannot be told from the last has the values deleted at start: the
  first run could not be watched.
- A check that cannot read the policies is no verdict and is tried again.
- A missing or degraded GPU has the values deleted while the override is not kept.

Left open: a shutdown of Windows within the two minutes is not settled as an orderly
stop, so the next start deletes the values as `removed_at_start`; "its device reports a
problem" is not looked at; a proof store that cannot be read counts as no record
(fixed on 2026-12-02, see "The sixth round"); with
the proof in force the power limit's range still ends at the map's factory maximum,
1 W above what the driver now takes.

The second half is built (2026-11-18): the machine switch
(`set_allow_unvalidated_overrides`, `gputuner override allow-unvalidated on|off`),
`keep_override` (`gputuner override keep`), a ceiling written from the state `none`, and
the hold. With a proof passed and the switch on a ceiling can be written; the service
holds the limit at the factory maximum, and no level can apply a limit above it yet: that
is slice 6. (The switch, its method and its command are gone since 2026-12-22.)

**The first ceiling (2026-11-18).** The owner agreed to it, switched "allow unvalidated
overrides" on, wrote a ceiling of 180 W on the factory 175 W from an administrator
terminal (`romOverride00`, bytes `95034000121b7309000420bf0200`) and restarted Windows.
Read from an ordinary terminal three minutes after signing in:

- The check passed and the override is `on_trial`: the driver reports the board power
  maximum at 180 W and every other minimum, default and maximum as before.
- *The hold holds.* The `total_board_power` policy has a limit of its own of 175 W, where
  a start of Windows leaves it with none; nothing is applied by this app; the driver
  enforces 175 W; the power limit's range still ends at 175 W.
- The platform controller's target read 175 W at the check, not 180 W. So the target goes
  by the limit in force, the lower of the policy's own limit and its maximum, not by the
  maximum alone; the proof read 174 W because the policy then held no limit of its own.
  What the target read in the seconds before the hold's first write was not seen from
  this side: the service's log has it.
- `override remove` and a second restart brought the machine back: the key empty, the
  status `none`, the maximum and the enforced limit at 175 W, and the policy without a
  limit of its own again.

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

Part (c), the ways out, is built (2026-11-18). On the development laptop the same day,
the owner upgraded the service, wrote the proof value and removed it with `override
remove --offline --yes`, without a restart. Read from an ordinary terminal afterwards: the
service is registered for Safe Mode (both `SafeBoot` keys hold the default value
`Service`), the key is empty and the status `none`.

The owner then started Windows in Safe Mode once (2026-11-19), with no override written.
The service's log of that run shows: the service started there, which the registration is
for; it found itself in Safe Mode; before anything else it looked for the app's override
values and found no open journal, so it deleted nothing; discovery found no GPU, the
vendor's library not answering, as expected without the driver; and tuning recovery, the
decision about the override, the hold and the start-up apply were each passed over with
their Safe Mode line. The next normal start was as usual. Not yet seen: a value actually
deleted in Safe Mode. The deletion itself is the offline removal's, which was seen to work
outside Safe Mode.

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

**The first limit above the factory maximum (2026-11-19).** The owner agreed to it, wrote a
ceiling of 185 W and restarted; the override was `on_trial`, the hold at 175 W, and the
power limit showed a `ceiling` of 185 W. From an administrator terminal the owner then
applied a power limit of 180 W.

- *The apply worked.* The `total_board_power` policy took 180 W, read back exactly, and
  held; the revert put 175 W back. The same request from an ordinary terminal was refused
  with `access_denied` and exit code 3, and nothing was written.
- *The GPU's limit did not rise.* The platform controller's GPU target stayed at 175 W,
  and the driver went on enforcing 175 W, the lower of the two. So on this laptop the
  controller is a second limiter with a ceiling of its own, 175 W, which does not come
  from the GPU's firmware image and is not moved by the override: with the maximum at
  174 W the target read 174 W, with it at 180 W and at 185 W it read 175 W.
- *What follows.* Above the factory maximum the policy's limit is not enough on a machine
  with a platform controller: the controller's target has to be raised as well, which is
  the one value of the controller the old app wrote and this app has left alone. Every
  earlier observation fits a controller that takes a target at or above the value beside
  it at 0x34 and ignores a lower one, so a raise should be taken where a lowering was
  not. A development probe that raises the target to the applied limit, reads, and puts it
  back was run by the owner, who agreed to it, the same day:

  - *A raise is taken.* The target written from 175 W to 180 W read 180 W at once and for
    the ten seconds it was left, and went back to 175 W when written back.
  - *The enforced limit follows the target,* about a second late: 175 W at once and after
    0.3 s, 180 W from one second on. For those seconds the GPU's limit really was 180 W.
  - *Writing the target clears the policy's own limit.* 0.3 s after the write the
    `total_board_power` policy held none (0xFFFFFFFF), where it had held 180 W; the same
    after the write that put the target back. An envelope write does not do this.
  - *The service reacted as designed.* Its watch found the applied 180 W gone and dropped
    the apply, and the hold wrote 175 W at its next look: five seconds after the target
    was raised the driver enforced 175 W again, although the target still read 180 W.

  So above the factory maximum the controller's target is the limit that counts, and the
  policy's own limit has to be written after it, because the target's write clears it.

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

The first run of it on the development laptop (2026-11-19) was dropped by the watch
within seconds: the controller clears the policy's limit a fraction of a second after it
has taken a target, and the engine had written the limit before that moment. It read back
and was then cleared; the watch dropped the apply and the hold wrote 175 W, so nothing
stayed raised. The NVIDIA backend's write of the target therefore waits for the
controller before it returns: it looks at the policy's limit every 50 ms until it is gone,
for two seconds at most, and where the policy held no limit before, so that nothing can be
seen to go, it waits one second.

**The first limit that stayed raised (2026-11-19).** With that wait built and the service
upgraded, the owner applied 180 W again from an administrator terminal, the ceiling of
185 W still in force. Read from an ordinary terminal: the controller's GPU target 180 W,
the policy's own limit 180 W, the driver enforcing 180 W, the power limit in force 180 W,
all unchanged over more than a minute with the GPU idle. `tune revert` from the ordinary
terminal put it back: target and policy at 175 W at once, the enforced limit about a
second later.

**Under load (2026-11-19).** The owner applied 180 W again and ran a program that kept the
GPU at 100 % utilisation. Read from an ordinary terminal twice a second:

| Limit | Seconds | Draw, mean | Draw, highest | Controller's target | Temperature |
|---|---|---|---|---|---|
| 180 W | 75 | 179.4 W | 180.1 W | 180 W throughout | 66 to 70 °C |
| 175 W, after `tune revert` under the same load | 60 | 174.4 W | 176.1 W, in the first sample | 175 W throughout | 70 °C |

So the raised limit is real: the GPU drew 5 W more, up to the limit, and came back down
with it. The controller did not move its target in either minute, with the GPU loaded and
the CPU not; the policy's limit and the enforced limit stayed with it. Not yet seen: the
controller with the CPU loaded as well, and a limit further above the factory maximum. Afterwards
the owner removed the ceiling and restarted: the key empty, the status `none`, the maximum,
the target and the enforced limit at 175 W.

Part (b) of slice 6 is built (2026-11-19), tested against fakes: start-up of a raised
limit, and the safeguard, as item 6 (b) of "Slices" says.

**Start-up and the safeguard on the development laptop (2026-11-19).** The owner agreed to
it, wrote a ceiling of 185 W and restarted, then from an administrator terminal stored a
profile with a power limit of 180 W, applied it, kept it and marked it to be applied at
start.

- *Start-up.* After the next restart of Windows, with nobody applying anything, the
  service had applied the profile ("requested by the service when it started"): the
  controller's target, the policy's limit and the enforced limit read 180 W, and six
  minutes later it was still applied with no incident. That is the owner's first
  requirement, seen.
- *The safeguard.* The owner then ended the service's process. Windows started it again,
  and within seconds: the limit was back at 175 W (target, policy and enforced limit); the
  incident `set_aside` said that the limit was found in the tuning journal at start, so
  the run that applied it had not ended with it put back, and that it was still applied
  and was put back; the profile was `suspect`, with its start mark gone.

Not yet seen on hardware: a driver reset under a raised limit, the boot guard tripping,
the brake count, and a start of Windows after a set-aside (the profile had no mark left,
so there was nothing for it to apply). Afterwards the test profile was deleted, and the
owner removed the ceiling and restarted: the machine was at factory again.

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

Seen on the development laptop, from a window that was not elevated: both pages at the
default size; the state, the two records, the factory values and the empty key as the
command line gives them; a plan for 300 W and 400 A from the installed service, with both
warnings in its sentences and the write disabled; the power limit lowered to 170 W from
its slider, read back, in force, and put back to 175 W from the window.

Not seen yet: anything from an elevated window (the write, the proof, keep, remove, the
"allow" switch, a slider above the factory maximum and its question, a raised profile);
the `override` event, which the installed service does not send; the coloured stretch.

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

**The first elevated window and the reload experiment (2026-11-20).** The owner upgraded
the service to the build with the `override` event and ran the window as administrator.

- *The page's write.* A ceiling of 185 W was written from the page, after its two
  questions (the adapter warning, then what is written): `romOverride00`, bytes
  `95034000121b73090004a8d20200`, as the plan said. It was never loaded: the owner removed
  it from the page again and wrote the proof from the page instead (`romOverride00`,
  bytes `95034000121b73090004b0a70200`, the maximum at 174 W). The "Restart as
  administrator" button was not seen: the window had been started elevated.
- *A reload reads the key.* The owner then ran `pnputil /restart-device` on the display
  adapter from an administrator terminal, with no restart of Windows. The device arrived
  again at 14:14:26 local time with no problem code. Read afterwards: the maximum of
  policy 2 is 174.0 W and every other policy as before; the platform controller's target
  is 174.0 W (envelope 350 W, 150 W and 150 W beside the target); the driver enforces
  174.0 W; the policy holds no limit of its own. That is what the proof's restart of
  Windows gave on 2026-11-18.
- *The service did not survive it,* as expected: one second after the device arrived it
  ended with an access violation inside `nvml.dll` (the Application log, fault offset
  0xfd6e0, the same module as on 2026-11-14), and Windows started it again five seconds
  later. Started again, it still says `written` and "a restart of Windows is still
  needed", while its own reading of the key says the values are in effect: the run of
  Windows is the wrong evidence, as the design says.
- *A reload takes it away as well.* The owner removed the proof from the page and
  restarted the adapter a second time (14:18:50). Read afterwards: the maximum of policy 2
  is 175.0 W, the controller's target 175.0 W, the enforced limit 175.0 W, the key empty,
  the state `none`, nothing applied. No restart of Windows was made from the first write
  to the last read. The service ended inside `nvml.dll` again; Windows waited thirty
  seconds this time before starting it (its second failure), and in between the command
  line read the hardware directly.
- *What the owner saw:* the screen was black for one to two seconds each time, nowhere
  near the thirty the design allows as its longest wait. Windows did not ask for a
  restart.

So the design's premise holds on the development laptop: a restart of the adapter's device
loads the values and unloads them. Not seen: a reload with a raised maximum in the key, a
reload while a program is using the GPU heavily, and a reload the service itself makes.

**What a process sees across a reload (probe of 2026-11-20).** An owner-run script
(`probe_reload.py`, read-only but for one `pnputil /restart-device`) ran five small
processes through a third reload, with the key empty. Times are seconds after `pnputil`
began; it returned after 2.2 s with "Device restarted successfully".

| At | Seen |
|---|---|
| 0.04 | A process that holds the adapter's display interface open is asked: *query remove*. Windows waits for its answer. It closed NVML, the platform controller's client and NVAPI, freed both libraries and closed its handle in under 0.1 s; *remove pending* followed |
| 0.2 to 0.3 | NVML's enforced limit reads the default, 150 W, where it read 175 W. The process that only polls NVML ends at its next call (the installed service ended inside `nvml.dll` again) |
| 2.0 | *Interface removal* and *instance enumerated*, the first thing a process without a handle is told. The process that only polls NVAPI gets "device not found" and "not initialized" here and nothing worse |
| 2.2 | *Instance started* |
| 3.4 | *Interface arrival*. NVML and NVAPI load and initialise again in the same process and read; the NVAPI-only process reads again with its old handle |
| 5.8 | The enforced limit, 150 W since the libraries opened, is 175 W again: the platform controller needs about 2.4 s after the arrival |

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
- The service's third failure of the day made Windows wait five minutes before starting it.

**The first step of part (d) is built (2026-11-20): the service is meant to survive a
restart of its adapter.** Tested against fakes (1787 Rust tests) and, read-only, on the
development laptop. It writes nothing anywhere. **No real restart of the adapter has been
run against it yet.**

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
  before. On the laptop a close took under 5 ms and discovery read everything again
  afterwards. `nvml.dll` is still loaded in the process after its shutdown and the free,
  as it was in the probe's processes, which came through.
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

*The first live run (2026-11-20).* The owner upgraded the service to this build (started
16:41:31 local time, process 21136) and restarted the adapter with `pnputil` ten seconds
later (the device arrived at 16:41:41). The service kept its process: half a minute later
it was still process 21136, Windows' logs held no failure of it, and it answered with the
hardware's values again (175.0 W in force and enforced, nothing applied). Every earlier
restart of the adapter that day had ended it. The service's log (the owner saved it) shows
the designed path, in UTC:

| At | The log says |
|---|---|
| 21:41:31 | The watch is on the engine's one adapter, and "Windows asks the service before it stops the display adapter": LocalSystem can open the adapter's interface |
| 21:41:39 | "Windows is about to stop the display adapter … and waits for the service; the engine in use was closed", in 7 ms; the service answered Windows after 7 ms and refused nothing |
| 21:41:41 | The adapter has gone; the engine was closed before it went |
| 21:41:43 | The adapter is there; discovery runs now, and what its engine decides waits until 3 s after the arrival |
| 21:41:46 | The repeated discovery's engine (1 GPU, complete) replaced the closed one; the connected clients were disconnected so that they read the system again; recovery found nothing applied; the watch is on the adapter again |

So from the stop's announcement to a working engine the service was without its hardware
for seven seconds, three of them the wait after the arrival.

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

*The first reload the service made (2026-11-25).* The owner upgraded the service and ran
`gputuner override apply --proof --now --yes`. From the service's log, in UTC:

| At | The log says |
|---|---|
| 05:23:30 | The proof is written: `romOverride00`, bytes `95034000121b73090004b0a70200` |
| 05:23:30 | The journal records that the reload begins; the engine is closed (2 ms); Windows is asked to restart the adapter. Windows asks the watch on the way, which finds the engine closed already and answers in 0 ms |
| 05:23:33 | Windows restarted the adapter: the call took about three seconds. The request is answered `restarting` |
| 05:23:34 | The adapter is there; discovery runs |
| 05:23:37 | The new engine is in use, 4.3 s after Windows' answer. The check is made at once and passes: the maximum of policy 2 reads 174.0 W, everything else as before; the controller's target is 174.0 W and the enforced limit 174.0 W. The proof is recorded as passed and the override is on trial |

So a value written at 05:23:30 was in force and checked seven seconds later, with no
restart of Windows. The service kept its process throughout.

The command's chain then stopped before its removal: "No process is on the other end of
the pipe". The service had taken the new engine into use and only then told the connected
clients to leave, so the command read the reload's end through its old connection and
sent its next request on it; that request never arrived. Nothing was changed by it: the
proof stayed in force, on trial. Both sides were put right the same day (1865 Rust tests):

- *The service* tells every session to leave before the engine that replaces another can
  be read, and a session that has been told to leave handles no further request: it looks
  after it has read a request and again when it fetches the engine, and drops the
  connection without an answer. So a connection never answers from an engine newer than
  the one it first answered from. A request already being handled is finished on the
  engine it began with. The first engine of a run disconnects nobody: every client before
  it was only ever answered `starting`.
- *The command line* sends every step that follows a reload through a connection made
  after the wait ended. A step whose connection is lost before an answer is tried again on
  a new connection, once a second for ten seconds: a removal is sent again; a reload is
  sent again only if the state read first does not already say that one is under way. A
  request that could not be written at all says, for every command, that it did not reach
  the service and changed nothing; "whether it changed anything is not known" is kept for
  a request that was written and lost its answer.

*The proof from one command (2026-11-25).* With the fixed build installed the owner ran
`gputuner override apply --proof --now --yes` again, and it ran to its end by itself. From
the service's log, in UTC: the check after the first reload passed at 05:38:14 and the
proof was recorded as passed, 4.2 s after Windows' answer; the command's removal arrived
at 05:38:16 on its new connection and deleted `romOverride00`; the second reload was
asked for and answered at 05:38:18; at 05:38:22, 4.1 s after Windows' answer, the new
engine found every touched maximum at its factory value and closed the removal: the
override is `none`. Read afterwards: the key is empty, 175.0 W in force and enforced,
nothing applied, the service the same process, no failure in Windows' logs. The whole
proof took about fifteen seconds.

The owner then ran `gputuner override remove --now --yes`, which removed the value and had
the driver reloaded a second time (the adapter arrived again at 05:28:02). Read
afterwards: the state is `none`, the key is empty, the maximum of policy 2 is 175.0 W, the
limit in force and the enforced limit are 175.0 W, nothing is applied, and the service is
the same process as before both reloads. **So the whole proof (write, load, check, remove,
unload, back at factory) ran on the development laptop without a restart of Windows,**
with two commands where the fixed chain needs one.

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

*The window, elevated, on the development laptop (2026-11-25).* The owner started the
window without administrator rights and went through six steps, all of which worked:

1. "Restart as administrator" on the page: Windows asked, the first window closed and an
   elevated one opened.
2. "Run the proof..." with "Run the whole proof now": two short black screens, the four
   lines, and the state back at no override.
3. A power ceiling of 185 W, checked, then written with the adapter warning answered and
   "Write and reload now": `romOverride00`, bytes `95034000121b73090004a8d20200`. From the
   service's log (UTC): at 06:20:30, 4.2 s after Windows' answer, the new engine found the
   power limit reading 185.0 W with nothing applied and **held it at 175.0 W first**, "it
   was written at 175.0 W and reads back so"; the check then passed at once and the
   override was on trial. This is the first raised ceiling put in force by a reload.
4. "Keep" (06:20:49): kept.
5. On the dashboard the power limit's slider ran to 185 W with the stretch above 175 W
   coloured; moved to 180 W, its question answered, "Apply" (06:21:25): applied with the
   override level, above the factory maximum; "Put back" (06:21:33): 175.0 W again.
6. "Remove..." with "Remove and reload now" (06:22:02): the value deleted, the reload
   answered at 06:22:04, and at 06:22:08 the new engine found every touched maximum at
   its factory value: the override is `none`.

Read afterwards: the key empty, 175.0 W in force and enforced, nothing applied, the
service the same process throughout, no failure in Windows' logs. No restart of Windows
was made at any point.

Not seen: a reload while a program is using the GPU heavily; any of the paths for a
reload that goes wrong (a check that fails, an adapter that does not come back, Windows
asking for a restart); the limit of 180 W under load after a reload (it was seen under
load on 2026-11-19 after a restart); "at the next restart" chosen in the new dialog.

Left open by this step: after an override is closed as `unexpected` following a driver
load this app did not make, the driver holds what it loaded until it next loads, and
`reload_driver` is refused in that state, so only a restart of Windows clears it; a proof
on a machine where Windows asks for a restart does not say in its record that it went the
long way; the thirty seconds' removal sends no `override` event (it sends one since
2026-12-02 where the engine is open and has the GPU, see "The sixth round"); a reload record left by
another process keeps the built wait of a minute.

Left open: a shutdown of Windows in the middle of an adapter's restart leaves a raised
limit's journal entry, which the next start takes for a crash and sets aside (fixed on
2026-12-02 for a shutdown, see "The fifth round"; a stop of the service alone in that
moment still leaves the entry, on purpose); a machine
whose interface cannot be opened is only told after the fact. Not seen: a restart of the
adapter with something applied, with an override in the key, or while a client is in the
middle of a request.

As built, where the text above does not say:

- The apply records which of its values are above their factory maximum in the tuning
  journal, in the same write as the entry; that is how recovery, the watch and the boot
  guard know a raised entry.
- The level a start mark was made with is stored with the profiles. A mark made with
  `tune` on a profile that is raised is passed over at start, with a line in the log.
- The start-up apply applies a marked, kept, raised profile with the `override` level its
  mark was made with, which replaces "the start-up apply always runs with `tune`" above.
  With no ceiling of this app's `on_trial` or `kept` at that moment it passes over the
  profile and leaves it and its mark alone.
- **A shutdown of Windows puts a raised limit back** and closes its entry, as an orderly
  stop does, although a shutdown writes nothing else: an entry left behind is the
  safeguard's sign of a run that did not end in an orderly way. (Since 2026-12-02 an
  engine that has closed its hardware for an adapter's restart closes the entry at a
  shutdown without putting anything back, and its incident says so.)
- The brake count is in samples of the sampler, five in a row, one a second by default.
- When the watch sets a raised limit aside and the put-back fails, it is tried again at
  every look; after a brake, after five more braking samples.
- A raised limit applied by hand and set aside leaves no profile to mark: it is put back
  and the incident says so.

Left open: one crash under a raised start-up apply can be set aside twice, by recovery and
by the boot guard; a draft that marks a raised profile and changes its values at once
leaves no profile of that model marked (both fixed on 2026-12-02, see "The fifth
round"); whether a "Shut down" with Windows' fast start-up
reaches the service as a shutdown, and counts as a new run of Windows afterwards, has not
been looked at; `Profile::can_apply_at_start` does not know about raised values.

As built, where the text above does not say:

- The service reads the client's level from its token and passes it to the engine's
  apply; the engine does not guess it. The start-up apply always runs with `tune`.
  (Replaced: it runs with the level its mark was made with, see the list before this
  one.)
- A control shows a `ceiling` only when it lies above its `max`. Only the power limit, the
  core rail and the input current can have one.
- A value above `max` is checked against the range and the step first, then against the
  level: a `tune` client is answered `access_denied`, with both numbers.
- Storing a profile with a raised value needs only `tune`, while the value lies within the
  ceiling in force; applying it needs `override`. Marking it to be applied at start is
  refused, and the start-up apply passes over it with a line in the log. (Replaced by
  the same list: a mark made with `override` on a kept raised profile is accepted.)
- `remove_override` waits for an apply or revert in progress. When something applied is
  above its factory maximum, or cannot be told to be below it, the whole apply is put back
  first; when that fails nothing is deleted.

Left open: `Profile::can_apply_at_start` still says yes for a profile with a raised
value, although the service refuses the mark; the command line tells the two kinds of
`access_denied` apart by reading the controls again.

**Live tests on the development laptop.** Reads, and writes that only lower a limit and put
it back, may run without asking (the owner's rule of 2026-11-12). Before each test that
writes a `romOverride` value, the proof included, or that raises any limit or ceiling, the
owner is told exactly what will be written, how it is put back and what to do if the machine
does not come back, and agrees first.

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

1. *The old app's override on the development laptop:* gone. The owner removed its seven
   values that day, and the driver reports factory values. The old app's program is deleted;
   its two data folders remain and are not touched. The firmware image in its `rom-cache` is
   the factory image and is worth keeping.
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

*Needs the real machine, and shows whether the software does what it is designed to
do* (in the audit's order of value; none is about this laptop's limits):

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
  found" (2) for a power setting it does not define; Microsoft's pages name no code,
  so this was found by reading a setting id that no Windows defines and is pinned by
  a test that only reads. A plan that does not exist answers the same, so a class
  counts as absent only when both its mains and its battery read answer so and the
  plan is among the machine's plans; every other failure stays a failure. The cap
  then works on the classes that are there: the write, the read-back, the watch's
  "somebody else changed it", every put-back, a plan change and the budget's and the
  calibration's cap never write an absent class and never expect a value from it.
  Without class 0 the cap is `unavailable` and says why. The journal's form is
  unchanged; an earlier build's three numbers are read and an absent class is never
  written from them. The state carries `absent_classes` (empty from an older service),
  and the command line says "class 2: not on this Windows", never "no cap". **Not run
  on a Windows that lacks a class:** the development laptop has all three.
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

1. **Read-only foundation.** Built and running on the laptop (2026-11-11). Follow-ups
   that still write nothing to hardware: battery and adapter telemetry (built), service
   install and the service's life as a LocalSystem service (built; see the list of things
   to check on its first run below), AMD and Intel vendor backends, the move to the
   .NET 10 and MSVC toolchains, and:
   - *Idle GPU.* (Built: "The idle GPU"; the measurement in hybrid mode is owed.)
     The sampler must not keep a powered-down discrete GPU awake when no
     client is subscribed. To be built as its own step and measured with the laptop
     switched to hybrid graphics mode.
   - *Discovery on events.* Repeat discovery on device-change and resume notifications,
     not only on a timer while degraded. Seen on the development laptop on 2026-11-14:
     another tool reloaded the graphics driver while the installed service was running, and
     the service ended with an access violation inside `nvml.dll`. Windows restarted it five
     seconds later and it carried on. The service has to stop calling the vendor's libraries
     when the display adapter goes away and open them again when it is back. Owed before any
     public release, and before this app ever restarts the adapter itself. (Built and seen
     live on 2026-11-20, for display adapters: see "The first step of part (d) is built".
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
5. **Overlay.** Layouts, then drawing inside the game, then the window fallback.
6. **Beyond factory limits.** The power-ceiling override and raised amperage limits
   (with the adapter-budget warning), the auto-tuner, and XBAR if testing shows a gain.

Open questions that block later milestones:

- Which privileged kernel component reads and sets CPU limits (milestone 4). Bundling
  someone else's signed driver is the owner's decision. **Decided on 2026-11-25: none.**
  The CPU is capped through Windows' own processor settings and read through Windows'
  energy meter; see "The CPU's lever" under "Adapter power budget". The CPU temperature
  limit stays out of reach without such a component and is not built.
- How laptop fans can be driven (milestone 4). On the development laptop they belong to
  the embedded controller behind the manufacturer's own driver, and neither that driver's
  interface nor the controller's values are documented. It needs the privileged
  component above and a source for that map which the provenance rules allow:
  manufacturer documentation, or a description of the interface written by the owner.
  **Decided on 2026-12-08: desktop cards only, for the time being.** The owner: "I'd
  just make it work on desktops as you suggested for the time being." Fans are driven
  where the GPU itself reports them, through the vendor's driver interface, as the
  controls table of milestone 2 has it; a laptop's fans stay out. The source of the
  map is no longer the obstacle (see the owner's decision under "Provenance rules").
  What remains: the controller's interface differs from maker to maker and from model
  to model; nothing checks a write to an embedded controller, which also runs charging
  and thermal protection; and writing its registers directly needs the privileged
  component the owner decided against on 2026-11-25. Whether the development laptop
  offers a route without one (methods its maker exposes through Windows' management
  interface) was looked at the same day on the owner's word: it does. See "A laptop's
  fans without a kernel driver of this app's" under milestone 2.
- The laptop power-budget module and the power-ceiling override. Their design is in
  "Milestones 4 and 6" above (2026-11-14, from requirements; spec pages 9 to 18 were read
  for behaviour and interface facts only). Its first two slices, which only read, are
  built (2026-11-14 and 2026-11-18); the slices that write follow, each with its own live
  test. (They are built: the override, the CPU's cap, the clamp and the guard all write.)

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

The service writes to hardware, so what the optimiser makes of correct code is part of what has
to be checked. (Since 2026-12-21; how it was found is under "Milestone 3: validation".) Known
faults that a build of this project could meet, each tried on the development machine with its
reporter's own program, a close copy of it or that of a duplicate report:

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
- Backends: a `probe` example per backend that dumps what it reads; run on this laptop.
- Protocol: schema round-trip tests in both languages.
- End to end: service in `--console` mode, CLI `status` and `monitor`, then the window.
- Service install: the install, uninstall, start and stop steps are tested against a fake
  service control manager and temporary folders. Tests only ever query the real service
  control manager; they never create, change, start, stop or delete a service, and never
  write under `\ProgramData` or the Program Files folder. The run as LocalSystem is done
  by the owner from an administrator terminal and then checked through `status`.
