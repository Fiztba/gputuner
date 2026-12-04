//! The guard's proofs: the charge falling after a sag, the discharging flag
//! in runs, and whether a proof is acted on (near the limit) or only said.

use gt_core::guard::{near_limit, DrainSign, GuardProof, CHARGE_FALL_PERCENT, FLAG_SAMPLES};

use super::{words, Guard, GuardAnswer, GuardReading};

impl Guard {
    /// The charge against its figure at the sag's recognition, while the
    /// watch runs: one whose end has passed is never counted.
    pub(super) fn charge_check(&mut self, r: &GuardReading, a: &mut GuardAnswer) {
        let Some(watch) = self.charge_watch(r.steady_ms) else { return };
        let Some(percent) = r.battery_percent else { return };
        let from = *watch.from_percent.get_or_insert(percent);
        if percent.saturating_add(CHARGE_FALL_PERCENT) > from {
            return;
        }
        let draw_mw = watch.draw_mw;
        // Used: the same sag proves it once.
        self.charge = None;
        let why = words::charge_fell(from, percent);
        self.prove(GuardProof::ChargeFell, draw_mw, &why, r, a);
    }

    /// The discharging flag, counted in runs: proof at every reading of a
    /// run of [`FLAG_SAMPLES`] or more, said once for the run. Its first
    /// proof near the limit begins the flag's sign.
    pub(super) fn flag(&mut self, r: &GuardReading, settling: bool, a: &mut GuardAnswer) {
        if settling || r.discharging != Some(true) {
            self.flagged = 0;
            self.flag_said = false;
            return;
        }
        self.flagged = self.flagged.saturating_add(1);
        if self.flagged < FLAG_SAMPLES {
            return;
        }
        let Some(draw_mw) = self.average_draw() else {
            if !self.flag_said {
                self.flag_said = true;
                a.lines.push(words::flag_without_draw());
            }
            return;
        };
        let why = words::flagged();
        if self.prove(GuardProof::Discharging, draw_mw, &why, r, a) && !self.flag_sign {
            self.flag_sign = true;
            self.flag_clear = 0;
            if a.sign.begins.is_none() {
                a.sign.begins = Some(DrainSign::Discharging);
            }
        }
    }

    /// A proof at `draw_mw`: acted on near the limit ([`GuardAnswer::proof`]),
    /// else said (once for a flagged run). Returns whether it is acted on.
    pub(super) fn prove(&mut self, proof: GuardProof, draw_mw: u32, why: &str, r: &GuardReading, a: &mut GuardAnswer) -> bool {
        let flag = proof == GuardProof::Discharging;
        let quiet = flag && self.flag_said;
        self.flag_said |= flag;
        let (Some(reserve_mw), Some(limit_mw)) = (r.reserve_mw, r.limit_mw) else {
            if !quiet {
                a.lines.push(words::nothing_to_judge_by(why));
            }
            return false;
        };
        if !near_limit(draw_mw, reserve_mw, limit_mw) {
            if !quiet {
                a.lines.push(words::low_draw(why, draw_mw, reserve_mw, limit_mw));
            }
            return false;
        }
        a.proof = Some(proof);
        if !quiet {
            a.lines.push(words::proved(why, draw_mw, reserve_mw));
        }
        if !flag {
            // A sag-based proof is used: the same sags prove nothing again.
            self.previous = None;
            self.charge = None;
        }
        true
    }
}
