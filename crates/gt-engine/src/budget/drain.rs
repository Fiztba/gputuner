//! The drain guard in the engine ("The guard's rule, in numbers"): each
//! sampling pass with the budget on and no calibration under way feeds the
//! pure rule ([`super::guard`]) the same sample the governor is fed, before
//! the governor; what it says is carried out here.
//!
//! - *The trim:* when a sag is recognised, a ceiling on the cap is worked
//!   out: the standing cap less as many steps as take one band
//!   ([`gt_core::budget::clamp_band_mw`] of the total draw limit in use)
//!   off the CPU's draw by the curve in use, at least
//!   one, never under the floor. The governor holds the cap under it
//!   ([`super::governor::Governor::set_ceiling`]) for as long as the guard
//!   wants a trim; the move goes through the cap control like every move of
//!   the clamp, **which writes the power plan**. Then the ceiling is lifted
//!   and the cap comes back up to the standing cap as after any trim.
//! - *Learning:* the learned limit is written to the numbers' file first;
//!   only once it is stored does it count, and then the allowance, the
//!   share and the standing cap follow in the same pass. A store that fails
//!   learns nothing, and the guard goes on watching.
//! - *Forgetting:* by the client ([`Budget::forget_learned`]), and when a
//!   new adapter rating is stored ([`Budget::forget_for_rating`]). Both
//!   write the numbers' file and nothing else; the standing cap follows at
//!   the next pass, as for a change of the user's own limit. Both make the
//!   guard forget its evidence too (the sag a second one would be paired
//!   with, the watch on the charge), also when nothing is learned yet
//!   ([`super::guard::Guard::forget`]).
//! - *A gap in the readings* (a suspend, a sampler held up, a calibration,
//!   during which the guard is not fed): the guard starts anew
//!   ([`super::guard::GAP_SECONDS`]); a trim it held ends here like any
//!   other, with a line that names the gap. What is stored is not touched.

use gt_core::budget::watts_text;
use gt_core::cpu_cap::{CPU_CAP_FLOOR_MHZ, CPU_CAP_STEP_MHZ};
use gt_core::guard::{GuardProof, LearnedLimit, HOLD_AFTER_SAG_SECONDS, SETTLE_SECONDS};
use gt_core::SystemSample;

use super::clamp::{allowance, limit_in_use};
use super::curve::{self, Rule};
use super::governor::{gpus_total, GpuDraw, Reading};
use super::guard::GuardReading;
use super::{file, Budget, BudgetChange, BudgetError, BudgetFile, Ctx};

fn w(mw: u32) -> String {
    watts_text(i64::from(mw))
}

/// What the guard's part of a pass came to.
pub(super) struct Fed {
    /// The numbers' file as it is now, a limit just learned in it.
    pub file: BudgetFile,
    /// Whether a sag was recognised.
    pub new_sag: bool,
    /// Whether the clients are to be told.
    pub notable: bool,
}

/// The trim for a sag: the ceiling, and what it was worked out from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Trim {
    /// The ceiling on the cap, in megahertz.
    pub ceiling_mhz: u32,
    /// The standing cap it lies under.
    pub standing_mhz: u32,
    /// How many steps under it.
    pub steps: u32,
    /// The band it takes off the CPU's draw, in milliwatts: the rule's.
    pub band_mw: u32,
}

/// The ceiling for a sag's trim, from the rule now, the highest cap the
/// budget may hold and the cap it holds; or why nothing is lowered. Pure.
pub(super) fn trim_ceiling(rule: &Result<Rule, String>, highest_mhz: Option<u32>, held_mhz: Option<u32>) -> Result<Trim, String> {
    let rule = rule.as_ref().map_err(|why| format!("there is no standing cap to lower the cap under ({why})"))?;
    let Some(held) = held_mhz else {
        return Err("the budget holds no cap yet, so there is none to lower".to_owned());
    };
    let mut standing = rule.standing.cap_mhz();
    if let Some(highest) = highest_mhz {
        standing = standing.min(highest / CPU_CAP_STEP_MHZ * CPU_CAP_STEP_MHZ);
    }
    if standing <= CPU_CAP_FLOOR_MHZ || held <= CPU_CAP_FLOOR_MHZ {
        return Err(format!("the cap is at its floor, {CPU_CAP_FLOOR_MHZ} MHz, already"));
    }
    let steps = match curve::slope_at(&rule.curve, standing) {
        Some((mw, mhz)) => {
            let need_mhz = (u64::from(rule.band_mw) * u64::from(mhz)).div_ceil(u64::from(mw.max(1)));
            u32::try_from(need_mhz.div_ceil(u64::from(CPU_CAP_STEP_MHZ))).unwrap_or(u32::MAX).max(1)
        }
        None => 1,
    };
    let ceiling_mhz = standing.saturating_sub(steps.saturating_mul(CPU_CAP_STEP_MHZ)).max(CPU_CAP_FLOOR_MHZ);
    Ok(Trim { ceiling_mhz, standing_mhz: standing, steps: (standing - ceiling_mhz) / CPU_CAP_STEP_MHZ, band_mw: rule.band_mw })
}

/// What the CPU package and the GPUs draw together, as the clamp counts
/// them; `None` when the clamp has none.
fn pair_draw(sample: &SystemSample, gpus: &[GpuDraw], gpu_count: usize) -> Option<u32> {
    if gpus.len() < gpu_count {
        return None;
    }
    Some(sample.cpu_package_power_mw?.saturating_add(gpus_total(gpus)?))
}

fn proof_words(proof: GuardProof) -> &'static str {
    match proof {
        GuardProof::Discharging => "the battery discharging on mains",
        GuardProof::ChargeFell => "the charge falling after a sag",
        GuardProof::SecondSag => "a second sag",
    }
}

impl Budget {
    /// The guard's part of a pass, before the governor's: fed the sample
    /// unless a calibration is under way, its lines taken, a limit it
    /// proves stored, a trim that ended lifted. Called with the operation
    /// held.
    pub(super) fn guard_pass(
        &self,
        ctx: &Ctx<'_>,
        file: BudgetFile,
        sample: &SystemSample,
        gpus: &[GpuDraw],
        lines: &mut Vec<String>,
    ) -> Fed {
        if self.under_way() {
            let mut mem = self.mem();
            mem.guard_trimming = false;
            mem.guard_ceiling = None;
            mem.governor.set_ceiling(None);
            return Fed { file, new_sag: false, notable: false };
        }
        let reading = GuardReading {
            steady_ms: ctx.steady_ms,
            unix_ms: ctx.now_ms,
            on_ac: sample.on_ac,
            battery_present: sample.battery_present,
            discharging: sample.discharging,
            battery_percent: sample.battery_percent,
            battery_voltage_mv: sample.battery_voltage_mv,
            draw_mw: pair_draw(sample, gpus, ctx.gpu_count),
            reserve_mw: file.reserve.map(|reserve| reserve.mw),
            limit_mw: limit_in_use(&file, ctx.rating_mw),
        };
        let answer = {
            let mut mem = self.mem();
            let before = mem.guard.status();
            let settling = mem.guard.settling_until_steady_ms();
            let answer = mem.guard.feed(&reading);
            // The settling's start and end are told as a change of status
            // is: a client then stops saying "settling" on time. Compared by
            // the steady clock, so that a wall clock that is set is no
            // change.
            let settled = settling != mem.guard.settling_until_steady_ms();
            if answer.sag.is_some() {
                mem.last_sag = answer.sag;
            }
            if let Some(not_learned) = answer.not_learned {
                mem.not_learned = Some(not_learned);
            }
            let changed = settled || before != Some((answer.status, answer.reason.clone()));
            (answer, changed)
        };
        let (answer, changed) = answer;
        lines.extend(answer.lines.iter().map(|line| format!("budget: {line}")));
        let mut notable = changed || answer.new_sag || answer.sag_ended || answer.broken || answer.not_learned.is_some();
        let mut file = file;
        if let Some(learned) = answer.learn {
            notable = true;
            match self.nothing_to_gain(ctx, &file, sample, gpus) {
                // The cap stands at its floor already: a lower limit would
                // change nothing, so none is learned ("it steers the CPU's
                // cap only"). What can still give way is a GPU's limit above
                // its factory maximum: that is the safeguard's, which is told.
                Some((why, at_floor)) => {
                    let safeguard = if at_floor {
                        "; where a GPU's limit above its factory maximum is applied, the safeguard sets it aside"
                    } else {
                        ""
                    };
                    lines.push(format!(
                        "budget: the battery helps on mains ({}) while the CPU and the GPUs draw {} W, and \
                         {why}: a lower total draw limit would change nothing, because the drain guard \
                         steers the CPU's cap only, so the limit of {} W is not learned{safeguard}.",
                        proof_words(learned.proof),
                        w(learned.draw_mw),
                        w(learned.mw)
                    ));
                    if at_floor {
                        self.owe_battery_aside(format!(
                            "the drain guard had proof that the battery helps on mains ({}) while the CPU \
                             and the GPUs drew {} W, with the CPU's cap at its floor already",
                            proof_words(learned.proof),
                            w(learned.draw_mw)
                        ));
                    }
                }
                None => {
                    if let Some(next) = self.learn(ctx, &file, learned, lines) {
                        file = next;
                    }
                }
            }
        }
        let mut mem = self.mem();
        let was = std::mem::replace(&mut mem.guard_trimming, answer.trim);
        if was && !answer.trim {
            mem.guard_ceiling = None;
            mem.governor.set_ceiling(None);
            notable = true;
            lines.push(if answer.broken {
                // The guard has said why: the gap in its readings.
                "budget: with that gap in its readings the drain guard's trim ends, and the clamp brings \
                 the cap back up to the standing cap a step at a time while the draw leaves room."
                    .to_owned()
            } else {
                format!(
                    "budget: the sag has ended and the {HOLD_AFTER_SAG_SECONDS} s after it are over: the drain \
                     guard's trim ends, and the clamp brings the cap back up to the standing cap a step at a \
                     time while the draw leaves room."
                )
            });
        }
        Fed { file, new_sag: answer.new_sag, notable }
    }

    /// Whether a lower limit would change nothing: the standing cap for the
    /// numbers as they are is the floor already, or nothing is left for the
    /// CPU and the GPUs beside the reserve. `Some` says which, as part of a
    /// sentence, and whether it is the floor (true); `None`: a lower limit
    /// lowers the cap. Where the rule cannot be worked out for another
    /// reason (a GPU's highest limit is not known) a limit is learned all
    /// the same and holds once the rule is back.
    fn nothing_to_gain(&self, ctx: &Ctx<'_>, file: &BudgetFile, sample: &SystemSample, gpus: &[GpuDraw]) -> Option<(String, bool)> {
        let reading = self.reading(ctx, file, Some(sample), gpus.to_vec());
        if reading.allowance_mw.is_err() {
            let why = "nothing is left for the CPU and the GPUs beside the system reserve as it is";
            return Some((why.to_owned(), false));
        }
        let rule = curve::rule(&reading.curve, &reading.allowance_mw, &reading.gpu_limits_mw, reading.band_mw).ok()?;
        match rule.standing {
            curve::Standing::Floor { over_by_mw } => Some((
                format!(
                    "the standing cap is at its floor of {CPU_CAP_FLOOR_MHZ} MHz already, where the CPU's draw \
                     is over its share by {} W",
                    w(over_by_mw)
                ),
                true,
            )),
            curve::Standing::Cap(cap) if cap <= CPU_CAP_FLOOR_MHZ => {
                Some((format!("the standing cap is at its floor of {CPU_CAP_FLOOR_MHZ} MHz already"), true))
            }
            curve::Standing::Cap(_) => None,
        }
    }

    /// Stores a limit the guard proved: the file first. Returns the file
    /// with it, or `None` when it could not be stored and nothing is
    /// learned.
    fn learn(&self, ctx: &Ctx<'_>, file: &BudgetFile, learned: LearnedLimit, lines: &mut Vec<String>) -> Option<BudgetFile> {
        let next = BudgetFile { learned: Some(learned), ..file.clone() };
        match self.save_file(ctx, next.clone()) {
            Ok(()) => {
                self.mem().guard.learned(ctx.steady_ms);
                let limit = limit_in_use(&next, ctx.rating_mw).map_or("none".to_owned(), |mw| format!("{} W", w(mw)));
                let allowance = allowance(&next, ctx.rating_mw)
                    .map_or_else(|why| format!("none ({why})"), |mw| format!("{} W", w(mw)));
                lines.push(format!(
                    "budget: the learned total draw limit of {} W, proved by {}, is stored: the limit in \
                     use is {limit} and the allowance {allowance} from now on, the CPU's share and the \
                     standing cap follow at once, and the drain guard judges nothing for {SETTLE_SECONDS} s.",
                    w(learned.mw),
                    proof_words(learned.proof)
                ));
                Some(next)
            }
            Err(why) => {
                lines.push(format!(
                    "budget: the total draw limit of {} W the drain guard would learn could not be stored \
                     ({why}), so nothing is learned, and the guard goes on watching.",
                    w(learned.mw)
                ));
                None
            }
        }
    }

    /// For a sag recognised in this pass: works out the trim and gives the
    /// governor its ceiling, or says why nothing is lowered. Returns the
    /// trim to be noted once the pass is carried out.
    pub(super) fn place_ceiling(&self, fed: &Fed, reading: &Reading, lines: &mut Vec<String>) -> Option<Trim> {
        if !fed.new_sag {
            return None;
        }
        let rule = curve::rule(&reading.curve, &reading.allowance_mw, &reading.gpu_limits_mw, reading.band_mw);
        let mut mem = self.mem();
        let held = mem.governor.cap_mhz();
        match trim_ceiling(&rule, reading.highest_mhz, held) {
            Ok(trim) => {
                let ceiling = mem.guard_ceiling.map_or(trim.ceiling_mhz, |had| had.min(trim.ceiling_mhz));
                mem.guard_ceiling = Some(ceiling);
                mem.governor.set_ceiling(Some(ceiling));
                Some(Trim { ceiling_mhz: ceiling, ..trim })
            }
            Err(why) => {
                mem.guard.note_trim(None);
                mem.last_sag = mem.guard.last_sag();
                lines.push(format!("budget: the drain guard lowers nothing for this sag: {why}."));
                None
            }
        }
    }

    /// After the pass is carried out: the cap the trim holds, noted on the
    /// sag, with its line. Returns whether there was a trim to note.
    pub(super) fn note_trim(&self, trim: Option<Trim>, lines: &mut Vec<String>) -> bool {
        let Some(trim) = trim else { return false };
        let mut mem = self.mem();
        let held = mem.governor.cap_mhz();
        let line = match held {
            Some(cap) if cap <= trim.ceiling_mhz => {
                mem.guard.note_trim(Some(cap));
                if cap == trim.ceiling_mhz {
                    format!(
                        "budget: the drain guard lowers the cap to {cap} MHz, {} step(s) under the standing \
                         cap of {} MHz (one band, {} W, off the CPU's draw by the curve), until the voltage \
                         has recovered and for {HOLD_AFTER_SAG_SECONDS} s after.",
                        trim.steps,
                        trim.standing_mhz,
                        w(trim.band_mw)
                    )
                } else {
                    format!(
                        "budget: the cap is at {cap} MHz already, under the drain guard's {} MHz, and is held \
                         there until the voltage has recovered and for {HOLD_AFTER_SAG_SECONDS} s after.",
                        trim.ceiling_mhz
                    )
                }
            }
            _ => {
                mem.guard.note_trim(None);
                let at = held.map_or("no cap".to_owned(), |cap| format!("{cap} MHz"));
                format!(
                    "budget: the drain guard could not lower the cap to {} MHz: it stays at {at}, and the \
                     clamp lowers it as soon as it can while the trim lasts.",
                    trim.ceiling_mhz
                )
            }
        };
        mem.last_sag = mem.guard.last_sag();
        lines.push(line);
        true
    }

    /// Makes the guard forget what it has seen (the sag before, the watch
    /// on the charge, the flagged run, the pairing of a sag under way) and
    /// settle again from now: what a forget does, with a limit learned or
    /// not ([`guard::Guard::forget`]). Returns whether the guard had
    /// evidence that a later reading could have used as proof. Memory only.
    fn forget_evidence(&self, ctx: &Ctx<'_>) -> bool {
        self.mem().guard.forget(ctx.steady_ms)
    }

    /// Forgets the learned limit for the client `who`, and with it what the
    /// guard had seen before (a sag a later one would be paired with, the
    /// watch on the charge after one), and begins the guard's settling
    /// again. Writes the numbers' file and nothing else; the standing cap
    /// follows the limit in use at the next pass. With nothing learned the
    /// file is not changed, and the guard forgets what it had seen all the
    /// same (without settling again: no limit changed, and the state stays
    /// as it was). Refused while a calibration is under way.
    pub(crate) fn forget_learned(&self, ctx: &Ctx<'_>, who: &str) -> Result<BudgetChange, BudgetError> {
        let fetched = self.fetch_for_request(ctx);
        let (_op, ctx) = self.begin(ctx);
        let ctx = &ctx;
        self.keep_if(fetched);
        if self.under_way() {
            return Err(BudgetError::Underway(
                "a calibration is under way: the learned limit can be forgotten once it has ended".to_owned(),
            ));
        }
        let learned = self.mem().file.as_ref().ok().and_then(|file| file.learned);
        let Some(learned) = learned else {
            // No limit changes, so the guard does not settle again and the
            // state stays as it was: only what it had seen is forgotten.
            let seen = self.mem().guard.forget_evidence(ctx.steady_ms);
            let mut line = format!(
                "budget: forgetting the learned limit was asked by {who}, and none is learned, so the budget's \
                 numbers were not changed"
            );
            if seen {
                line.push_str("; what the drain guard had seen so far is forgotten, so that it proves nothing");
            }
            return Ok(BudgetChange { state: self.state(ctx), lines: vec![line] });
        };
        let (current, (dir, trust)) = self.writable(ctx)?;
        let next = BudgetFile { learned: None, ..current };
        file::save(dir, trust, &next).map_err(BudgetError::Store)?;
        let limit = limit_in_use(&next, ctx.rating_mw).map_or("none".to_owned(), |mw| format!("{} W", w(mw)));
        let allowance = allowance(&next, ctx.rating_mw)
            .map_or_else(|why| format!("none ({why})"), |mw| format!("{} W", w(mw)));
        self.mem().file = Ok(next);
        self.forget_evidence(ctx);
        let line = format!(
            "budget: the learned total draw limit of {} W (learned at {} s since 1970 from a draw of {} W, \
             proved by {}) was forgotten by {who}: the limit in use is {limit} and the allowance \
             {allowance}, the standing cap follows, and the drain guard forgets what it had seen and \
             settles for {SETTLE_SECONDS} s.",
            w(learned.mw),
            learned.at_unix_s,
            w(learned.draw_mw),
            proof_words(learned.proof)
        );
        Ok(BudgetChange { state: self.publish(ctx), lines: vec![line] })
    }

    /// Forgets the learned limit because a new adapter rating was stored
    /// (`before` was the rating until now): it was learned for the adapter
    /// before. Writes the numbers' file and nothing else. What the drain
    /// guard had seen under the adapter before (a sag a later one would be
    /// paired with, the watch on the charge after one) is forgotten too,
    /// also when nothing is learned, and also when the file cannot be
    /// written. Returns the lines for the log; none when nothing is learned
    /// and the guard had seen nothing.
    pub(crate) fn forget_for_rating(&self, ctx: &Ctx<'_>, before: Option<u32>) -> Vec<String> {
        let fetched = self.fetch_for_request(ctx);
        let (_op, ctx) = self.begin(ctx);
        let ctx = &ctx;
        self.keep_if(fetched);
        let rating = |mw: Option<u32>| mw.map_or("none".to_owned(), |mw| format!("{} W", w(mw)));
        let (was, now) = (rating(before), rating(ctx.rating_mw));
        let seen = self.forget_evidence(ctx);
        let Ok(current) = self.mem().file.clone() else { return Vec::new() };
        let Some(learned) = current.learned else {
            if !seen {
                return Vec::new();
            }
            self.publish(ctx);
            return vec![format!(
                "budget: the adapter rating is now {now} (it was {was}): no total draw limit was learned, and \
                 what the drain guard had seen under the adapter before is forgotten, so that it proves nothing; \
                 it settles for {SETTLE_SECONDS} s."
            )];
        };
        let next = BudgetFile { learned: None, ..current };
        match self.save_file(ctx, next.clone()) {
            Ok(()) => {
                let limit = limit_in_use(&next, ctx.rating_mw).map_or("none".to_owned(), |mw| format!("{} W", w(mw)));
                self.publish(ctx);
                vec![format!(
                    "budget: the adapter rating is now {now} (it was {was}), so the learned total draw limit \
                     of {} W, learned for the adapter before, is forgotten, with what the drain guard had seen \
                     under that adapter: the limit in use is {limit}, and the guard settles for {SETTLE_SECONDS} s.",
                    w(learned.mw)
                )]
            }
            Err(why) => vec![format!(
                "budget: the adapter rating is now {now} (it was {was}), but the learned total draw limit \
                 of {} W could not be forgotten ({why}): it stays in use, which only lowers the limit, \
                 until it is forgotten; what the drain guard had seen under the adapter before is forgotten.",
                w(learned.mw)
            )],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gt_core::budget::CurvePoint;

    fn laptop() -> Vec<CurvePoint> {
        [(1_000, 26_000), (1_500, 34_000), (2_000, 47_000), (3_000, 87_000), (4_000, 152_000)]
            .into_iter()
            .map(|(cap_mhz, mw)| CurvePoint { cap_mhz, mw })
            .collect()
    }

    #[test]
    fn the_trim_takes_one_band_off_by_the_curve_and_never_goes_under_the_floor() {
        let ok = |mw: u32| Ok::<u32, String>(mw);
        // A limit of 330 W: a band of 8.3 W. A share of 124 W: the standing
        // cap is 3200 MHz, where the curve rises 65 W per 1000 MHz: 8.3 W
        // takes 128 MHz, two steps.
        let band = curve::band_of(Some(330_000));
        let rule = curve::rule(&laptop(), &ok(299_000), &ok(175_000), band);
        let trim = trim_ceiling(&rule, None, Some(3_200)).unwrap();
        assert_eq!(trim, Trim { ceiling_mhz: 3_000, standing_mhz: 3_200, steps: 2, band_mw: 8_300 });
        // Held to a lower highest cap: from there, where the curve rises 40 W
        // per 1000 MHz: 8.3 W takes 208 MHz, three steps.
        let trim = trim_ceiling(&rule, Some(2_950), Some(2_900)).unwrap();
        assert_eq!((trim.standing_mhz, trim.ceiling_mhz), (2_900, 2_600));
        // Between 1000 and 1500 MHz the curve rises 8 W per 500 MHz: 8.3 W
        // takes 519 MHz, six steps, but never under the floor.
        let low = curve::rule(&laptop(), &ok(212_000), &ok(175_000), band);
        let trim = trim_ceiling(&low, None, Some(1_400)).unwrap();
        assert!((1_100..1_500).contains(&trim.standing_mhz), "{trim:?}");
        assert_eq!(trim.ceiling_mhz, CPU_CAP_FLOOR_MHZ);
        assert_eq!(trim.steps, (trim.standing_mhz - CPU_CAP_FLOOR_MHZ) / CPU_CAP_STEP_MHZ);
        // At the floor, with no cap, with no rule: nothing.
        let floor = curve::rule(&laptop(), &ok(170_000), &ok(175_000), band);
        assert!(trim_ceiling(&floor, None, Some(1_000)).unwrap_err().contains("floor"));
        assert!(trim_ceiling(&rule, None, Some(1_000)).unwrap_err().contains("floor"));
        assert!(trim_ceiling(&rule, None, None).unwrap_err().contains("holds no cap"));
        let none = Err("no rating".to_owned());
        assert!(trim_ceiling(&none, None, Some(3_200)).unwrap_err().contains("no rating"));
    }

    #[test]
    fn on_a_small_adapter_the_trim_is_one_small_band() {
        // A 65 W adapter: a band of 1.6 W. A CPU that tops at 15 W, its
        // standing cap 3300 MHz for a share of 16 W, where the curve rises
        // 2 W per 500 MHz: 1.6 W takes 400 MHz, four steps. The old 8 W
        // would have taken 2000 MHz, down to the floor.
        let small: Vec<CurvePoint> = [(1_000, 5_000), (2_000, 8_000), (3_000, 12_000), (3_500, 14_000), (4_000, 15_000)]
            .into_iter()
            .map(|(cap_mhz, mw)| CurvePoint { cap_mhz, mw })
            .collect();
        let rule = curve::rule(&small, &Ok(51_000), &Ok(35_000), curve::band_of(Some(65_000)));
        let trim = trim_ceiling(&rule, None, Some(3_300)).unwrap();
        assert_eq!(trim, Trim { ceiling_mhz: 2_900, standing_mhz: 3_300, steps: 4, band_mw: 1_600 });
    }
}
