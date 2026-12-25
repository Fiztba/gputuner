//! The usage text `gputuner --help` prints, and that follows the message
//! of every usage error. Every line is within 100 columns.

/// The usage text.
pub const USAGE: &str = "\
Usage: gputuner <command> [--json] [--direct]
       gputuner service <action>

Commands:
  status             system, GPUs, capabilities, limits, baseline trust, latest sample
  monitor <seconds>  watch telemetry, then print power, temperature, clock and limiter summary
  history [30m|4h]   the highest temperature, power and clock of the last 4 hours, and what
                     held each GPU back (needs the service)
  frames <seconds> [<process id>]
                     measure the frame rate of a game, by default the one in front 5 s from
                     now: average, 1% low and slowest frame (needs the service)
  baseline           recorded baseline of every GPU
  report             compatibility report as JSON
  adapter            show the stored power adapter rating
  adapter set <watts>
                     store the rating printed on the adapter's label (20 to 1000 W)
  adapter clear      forget the stored rating
  tune               the controls of every GPU (state, range, step, current, applied) and
                     what is applied to it; --gpu <id> shows one GPU
  tune set temp-limit <degrees C>
                     set the GPU temperature limit, in whole degrees C, at or below the
                     machine's own value
  tune set power-limit <watts>
                     set the power limit, in watts (up to three decimals: 150, 150.5)
  tune set core-current <amperes>
                     set the core rail current limit, in amperes (up to three decimals: 180,
                     12.434)
  tune set input-current <amperes>
                     set the input current limit, in amperes
  tune set memory-current <amperes>
                     set the memory rail current limit, in amperes
  tune set platform-budget <watts>
                     set the platform power budget the CPU and GPU share, in watts
  tune set mem-clock-offset <MHz>
                     set the memory clock offset, in whole MHz, with or without its sign
                     (+150, -200, 0)
  tune set vf-curve <MHz>
                     move every point of the V/F curve by an offset in whole MHz, on the
                     GPU's step (+45, -30, 0 for the GPU's own curve; 'tune' shows the
                     step); +45,limit=900 also holds the curve flat from 900 mV up
  tune set fans <setting>
                     set every fan of the GPU: automatic (the driver's own control), max, a
                     speed in percent (60 or 60%), curve:40=30,60=55,80=100 (degrees C =
                     percent) or target:70 (degrees C; target:70,floor=30 with a lowest
                     speed). Curves and targets can be stored in a profile but not applied
                     yet. A put-back always gives the fans to the driver
                     Several go in one command, in any order, and are checked and applied
                     together (needs the service; with several GPUs, --gpu <id>):
                     tune set power-limit 150 core-current 180 input-current 12
                     Above factory maximum: a raised ceiling (gputuner override), elevated terminal
  tune revert        put back what was there before this app's first change (needs the
                     service; with several GPUs, --gpu <id>)
  tune auto          what the auto-tuner does, one under way, and how the last one ended
  tune auto [faster | quieter | memory] [--gpu <id>] --yes
                     find how far the core clock can go: raise it until something fails, test
                     what held for 20 minutes and measure what it gains (40 to 50 minutes;
                     the screen may go black for a moment). The result is applied on trial.
                     quieter: the GPU's own speed for the least power. memory: how far the
                     memory clock can go. Ctrl+C stops it (needs the service)
  tune auto continue --yes
                     go on with one that was stopped, or that the machine went down under,
                     below the value it was at
  tune auto stop     stop it; what was applied before is applied again
  tune auto discard  forget one that was cut short, and the last result
  profile            the stored profiles: what each sets, its state, whether it applies when
                     Windows starts, and which one is applied now
  profile save <name> [--temp-limit <degrees C>] [--power-limit <watts>]
                     [--core-current <amperes>] [--input-current <amperes>]
                     [--memory-current <amperes>] [--platform-budget <watts>]
                     [--mem-clock-offset <MHz>] [--vf-curve <MHz>] [--fans <setting>]
                     store a profile for the GPU's model with one or more of these values,
                     or change those values of the one with that name
  profile apply <name>
                     apply a profile; it is on trial until it is kept
  profile keep       keep the profile that is applied, after using it
  profile automatic <name> plugged-in|battery|both|off
                     apply the profile by itself: at the start of Windows and ten seconds after
                     the machine is plugged in or unplugged (only once it is kept)
  profile at-start <name> on|off
                     the same as both and off
                     Above factory maximum: only once kept and tested, from an elevated terminal
  profile delete <name>
                     delete a profile
                     Every profile command but the list needs the service. A name is matched
                     without regard to case among the profiles of the GPU's model; with
                     several GPUs, --gpu <id> where a name alone does not say which.
  policies           what decides each GPU's power limit: the limit in force and where it
                     was read, the limit the driver enforces, the platform power budget and
                     the driver's power policies; --gpu <id> shows one GPU
  override           the power-ceiling override of every GPU: what this app has done, the
                     firmware image, the factory values it gives, and the values in the
                     GPU's driver key; --gpu <id> shows one GPU. It only reads
  override image     ask the service to read the GPU's firmware image from the driver itself,
                     keep it and build the map of factory values from it (needs the service
                     and an elevated administrator terminal; with several GPUs, --gpu <id>).
                     Nothing is read while a usable image is held, or while the GPU's driver
                     key holds override values; the file stays the other way in
  override image <file>
                     hand a firmware image file to the service, which keeps it and builds
                     the map of factory values from it (needs the service and an elevated
                     administrator terminal; with several GPUs, --gpu <id>). With --direct
                     nothing is stored and no rights are needed: it only shows what the
                     image gives
  override plan --proof
                     plan the proof, which raises nothing: the total board power maximum
                     goes down by 1 W
  override plan [--power <watts>] [--core-amps <amperes>] [--input-amps <amperes>]
                [--acknowledge <warning>]...
                     plan raised ceilings, with at least one of the three values; acknowledge
                     a warning by its name (far_above_factory, current_beyond_proportion,
                     adapter_rating), once for each. A plan shows the values that would be
                     written, every warning, what stands in the way and whether it could be
                     applied now. It only reads and writes nothing (with several GPUs,
                     --gpu <id>)
  override apply --proof [--now] [--yes]
  override apply [--power <watts>] [--core-amps <amperes>] [--input-amps <amperes>]
                 [--acknowledge <warning>]... [--now] [--yes]
                     write the override that 'override plan' with the same options plans
                     (needs the service and an elevated administrator terminal; with several
                     GPUs, --gpu <id>). Without --yes it writes nothing: it shows the plan and
                     what to do if the machine does not come back. With --yes it writes the
                     values to the GPU's driver key; nothing changes for the GPU until the
                     driver loads again: 'override reload', or the next restart of Windows.
                     With --now the driver is reloaded at once after the write, and the
                     command waits for what came of it; --proof --now runs the whole proof:
                     write, reload, check, remove, reload, check. It has no --direct form
  override remove    delete this app's override values from the GPU's driver key; a value
                     somebody else has changed is left alone (needs the service and an
                     elevated administrator terminal; with several GPUs, --gpu <id>). The
                     driver holds the values until it loads again
  override remove --offline [--all] [--yes]
                     the same without the service or the NVIDIA driver, for a machine on
                     which the service does not run: the one command that changes something
                     without the service (needs an elevated administrator terminal; no --gpu,
                     no --direct, no --json). Without --yes it only reads and shows the
                     journals, the NVIDIA adapters and the override values it finds; with
                     --yes it deletes the values GPUTuner wrote. With --all it deletes every
                     romOverride value of every NVIDIA adapter, another tool's included,
                     after saving them all to a file in the data folder
  override remove --now [--yes]
                     'override remove', then the graphics driver is reloaded at once and the
                     command waits until it reports the factory values. Without --yes it
                     changes nothing: it shows the state and what the reload does
  override reload [--yes]
                     reload the graphics driver, so that it loads the override written to its
                     key, or lets go of one that was removed, without a restart of Windows:
                     the service restarts the GPU's display adapter, the screen may go black for
                     a moment, and a program that is using the GPU may lose its picture or
                     end (needs the service and an elevated administrator terminal; with
                     several GPUs, --gpu <id>; no --direct form). Without --yes it changes
                     nothing: it shows the state, what a reload does and how busy the GPU is.
                     With --yes it reloads and waits up to 90 s for what came of it
  override remove-foreign [--yes]
                     delete the romOverride values in the GPU's driver key that GPUTuner did
                     not write, another tool's, which stand in the way of every override
                     (needs the service and an elevated administrator terminal; with several
                     GPUs, --gpu <id>). Without --yes it writes nothing: it shows them. With
                     --yes the service saves them to a file in its data folder first, then
                     deletes them. Where the other tool has its own way back to the factory
                     values, that is the better one. Restart Windows afterwards, before
                     GPUTuner writes an override. It has no --direct form
  override keep      keep raised ceilings that are on trial, once the machine has run well
                     with them; the proof cannot be kept (needs the service and an elevated
                     administrator terminal; with several GPUs, --gpu <id>)
  cpu-cap            the cap on the processor's frequency on mains, which lowers what the CPU
                     draws (not a limit in watts): whether GPUTuner has one applied, what the
                     active power plan holds, and the range a request may name
  cpu-cap set <MHz>  cap the processor's frequency on mains, in whole megahertz, in the active
                     power plan; GPUTuner only lowers what the plan holds (needs the service)
  cpu-cap set performance <MHz> efficiency <MHz>
                     a limit for each group of cores; none takes one away; middle and all
                     where the machine has them (needs the service)
  cpu-cap clear      put back what the power plan held before GPUTuner's first change (needs
                     the service)
  budget             the adapter budget: on or off, the guard, the measured total against the
                     limit, the rating, the limit, the reserve, the newest drain, what is missing
  budget on          switch it on: the guard steps the CPU down when the battery drains on
                     mains. Needs a rating, a reserve and a battery (needs the service)
  budget off         switch it off (needs the service)
  budget limit <watts>
                     a total draw limit below the rating, such as 300 (needs the service)
  budget limit clear use the rating again (needs the service)
  budget calibrate reserve [--yes]
                     measure the system reserve on battery, about 90 s. Without --yes it only
                     says what it does. Ctrl+C cancels (needs the service)
  budget cancel      cancel the calibration under way (needs the service)
  budget reserve <watts>
                     enter the system reserve, such as 35.5 (needs the service)
  budget reserve clear
                     forget the stored reserve (needs the service)
  test               a test under way, and the newest results
  test stability [--gpu <id>] [--yes]
                     keep the GPU at full load for 10 minutes, and on until the heat has settled
                     (20 at most), and check its answers, with what is applied now; a tune that
                     fails is put back. Without --yes it only says what it does. Ctrl+C stops it
                     (needs the service)
  test compare [--gpu <id>] [--yes]
                     measure how much faster what is applied now makes the GPU: warm it up
                     (1 to 5 minutes), then switch it off and on in turn and measure each
                     (about 3 minutes). Without --yes it only says what it does. Ctrl+C
                     stops it (needs the service)
  test cancel        stop the test under way (needs the service)

The Windows service (all but status need an administrator terminal):
  service status     the registration, whether it is registered for Safe Mode, the state,
                     who serves the pipe, whether the folders and the installed programs
                     pass the trust check, and whether a staging folder is there (--json)
  service stage [--from <folder>]
                     copy the programs of a build (with the window, where it has
                     one) to the staging folder
                     beside the program folder, which only administrators can change, and
                     print their SHA-256 values to compare with the published ones before
                     install (--json). With --from, from that folder: this is how the
                     GPUTuner that is installed stages a new build, which it only reads,
                     so that nothing from the new build's folder runs as administrator.
                     Without it, from the folder this program is in (a first install)
  service install    copy the programs into the program folder, register the service and
                     register it for Safe Mode, start it and check that it answers; also the
                     upgrade, safe to repeat. It takes the programs only from a folder that
                     SYSTEM or Administrators own and nobody else can write: run it from the
                     staging folder, as stage says. Also writes the Start menu shortcut
                     and the entry under Installed apps
  service uninstall [--at-restart] [--reload-driver]
                     stop the service, remove GPUTuner's override values, the registration,
                     the Safe Mode registration, the installed programs, the Start menu
                     shortcut, the entry under Installed apps and the staging folder; the
                     data folder is kept. With --at-restart, a program file that is in use
                     is renamed aside and deleted by Windows at its next restart; the
                     program folder is removed at that restart if it is empty then. With
                     --reload-driver, where the graphics driver holds GPUTuner's override
                     values, the service first removes them and reloads the driver (the
                     screen may go black for a moment), so that no restart is needed for them
  service uninstall --will-reload
                     only says whether uninstall with --reload-driver would reload the
                     graphics driver now; needs no rights. Exit code 0 it would, 1 nothing
                     to reload, 2 it cannot be told or done
  service start      start the installed service
  service stop       stop the installed service

Options:
  --json     machine-readable output
  --direct   read the hardware in-process instead of asking the service
  --gpu <id> the GPU a tune, profile, policies or override command is about;
             'gputuner tune' shows the ids
  --help     show this text

Exit codes: 0 done, 1 failed (a reload that did not end where it was meant to included),
            2 wrong usage, 3 administrator rights needed";
