//! The usage text `gputuner --help` prints, and that follows the message
//! of every usage error. Every line is within 100 columns.

/// The usage text.
pub const USAGE: &str = "\
Usage: gputuner <command> [--json] [--direct]
       gputuner service <action>

Commands:
  status             system, GPUs, capabilities, limits, baseline trust, latest sample
  monitor <seconds>  watch telemetry, then print power, temperature, clock and limiter summary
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
                     Several go in one command, in any order, and are checked and applied
                     together (needs the service; with several GPUs, --gpu <id>):
                     tune set power-limit 150 core-current 180 input-current 12
                     Above factory maximum: a raised ceiling (gputuner override), elevated terminal
  tune revert        put back what was there before this app's first change (needs the
                     service; with several GPUs, --gpu <id>)
  profile            the stored profiles: what each sets, its state, whether it applies when
                     Windows starts, and which one is applied now
  profile save <name> [--temp-limit <degrees C>] [--power-limit <watts>]
                     [--core-current <amperes>] [--input-current <amperes>]
                     [--memory-current <amperes>] [--platform-budget <watts>]
                     store a profile for the GPU's model with one or more of these values,
                     or change those values of the one with that name
  profile apply <name>
                     apply a profile; it is on trial until it is kept
  profile keep       keep the profile that is applied, after using it
  profile at-start <name> on|off
                     apply the profile when Windows starts (only once it is kept), or not
                     Above factory maximum: only once kept, and marked from an elevated terminal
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
                     GPU's driver key, and whether \"allow unvalidated overrides\" is on for
                     this machine; --gpu <id> shows one GPU. It only reads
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
                     the service restarts the GPU's display adapter, the screen goes black for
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
  override allow-unvalidated <on|off>
                     switch \"allow unvalidated overrides\" for this machine. While it is on, a
                     power ceiling may be raised here although no validation of it exists
                     yet; it stays on until it is switched off. Switching it off leaves an
                     override already written alone (needs the service and an elevated
                     administrator terminal)
  cpu-cap            the cap on the processor's frequency on mains, which lowers what the CPU
                     draws (not a limit in watts): whether GPUTuner has one applied, what the
                     active power plan holds, and the range a request may name
  cpu-cap set <MHz>  cap the processor's frequency on mains, in whole megahertz, in the active
                     power plan; GPUTuner only lowers what the plan holds (needs the service)
  cpu-cap clear      put back what the power plan held before GPUTuner's first change (needs
                     the service)
                     While the adapter power budget is on, it owns the cap, and the service
                     refuses both of these (switch the budget off first: gputuner budget off)
  budget             the adapter power budget: whether it is on, the adapter rating, the total
                     draw limit, the system reserve, the CPU minimum and the CPU's curve, the
                     allowance, the CPU's share of it and the standing cap that holds the CPU
                     to it, what the clamp is doing (the draws, the cap it holds), the sustained
                     limit that would fit beside the GPUs' limits, what is still missing, a
                     calibration under way and how the newest one ended. While it is on, the
                     service holds the CPU to its share at all times by capping its frequency,
                     so that the CPU's and the GPUs' draw stay within the allowance. It also
                     shows the drain guard: what it is doing, the limit it learned, its newest
                     sag of the battery's voltage and its newest proof not learned from
  budget on          switch the budget on; it needs the adapter rating, a system reserve, the
                     CPU's curve, an energy meter and the highest power limit of every GPU, and
                     no cap set with cpu-cap set (needs the service)
  budget off         switch the budget off, so that it holds nothing down (needs the service)
  budget limit <watts>
                     a total draw limit below the adapter's rating, in watts with at most one
                     decimal (300, 299.5), for an adapter to be spared (needs the service)
  budget limit clear go by the adapter's rating again (needs the service)
  budget forget      forget the total draw limit the drain guard learned; it only puts back the
                     limit you chose, or the adapter's rating, so it needs no --yes (needs the
                     service)
  budget calibrate cpu-minimum [--yes]
                     measure the CPU's curve: what the CPU draws with every core busy, its
                     frequency capped at the floor and then raised step by step; its first point
                     is the CPU minimum. On mains, with every game and program that uses the GPU
                     closed (it is refused while the GPU is busy), up to about three minutes, the
                     machine slow at first and the fans loud. 'budget calibrate curve' is another
                     name for it
  budget calibrate reserve [--yes]
                     measure the system reserve, what all but the CPU and the GPUs draws: on
                     battery (unplug the adapter first), about a minute and a half
                     Without --yes a calibration is not started: it says what the step does and
                     what to do first. With --yes the service runs it (needs the service) and
                     the command watches it until it ends; Ctrl+C cancels it
  budget cancel      cancel the calibration under way (needs the service)
  budget reserve <watts>
                     enter the system reserve yourself, in watts with at most one decimal (35,
                     35.5); it replaces the stored one (needs the service)
  budget reserve clear
                     forget the stored system reserve (needs the service)

The Windows service (all but status need an administrator terminal):
  service status     the registration, whether it is registered for Safe Mode, the state,
                     who serves the pipe, whether the folders and the installed programs
                     pass the trust check, and whether a staging folder is there (--json)
  service stage [--from <folder>]
                     copy gputuner.exe and gputuner-service.exe to the staging folder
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
                     staging folder, as stage says
  service uninstall  stop the service, remove GPUTuner's override values, the registration,
                     the Safe Mode registration, the installed programs and the staging
                     folder; the data folder is kept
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
