//! The guard's proofs: the charge falling after a sag, the discharging flag
//! in runs, and what a proof comes to (a limit to learn, or a proof not
//! learned from).

use gt_core::guard::{
    learned_limit_mw, limit_to_learn_mw, near_limit, GuardProof, LearnedLimit, NotLearned,
    CHARGE_FALL_PERCENT, FLAG_SAMPLES,
};

use super::{average, words, Guard, GuardAnswer, GuardReading};

impl Guard {
    /// The charge against its figure at the sag's recognition, while the
    /// watch runs: one whose end has passed is never counted
    /// ([`Guard::charge_watch`]).
    pub(super) fn charge_check(&mut self, r: &GuardReading, a: &mut GuardAnswer) {
        let Some(watch) = self.charge_watch(r.steady_ms) else { return };
        let Some(percent) = r.battery_percent else { return };
        let from = *watch.from_percent.get_or_insert(percent);
        if percent.saturating_add(CHARGE_FALL_PERCENT) > from {
            return;
        }
        let draw_mw = watch.draw_mw;
        self.charge = None;
        let why = words::charge_fell(from, percent);
        self.prove(GuardProof::ChargeFell, draw_mw, &why, r, a);
    }

    /// The discharging flag, counted in runs.
    pub(super) fn flag(&mut self, r: &GuardReading, settling: bool, a: &mut GuardAnswer) {
        if settling || r.discharging != Some(true) {
            self.flagged = 0;
            self.flag_said = false;
            self.flag_proposed = false;
            return;
        }
        self.flagged = self.flagged.saturating_add(1);
        if self.flagged < FLAG_SAMPLES || self.flag_proposed || a.learn.is_some() {
            return;
        }
        let known: Vec<u32> = self.draws.iter().flatten().copied().collect();
        if known.is_empty() {
            if !self.flag_said {
                self.flag_said = true;
                a.lines.push(words::flag_without_draw());
            }
            return;
        }
        let draw_mw = average(known.iter().copied());
        let why = words::flagged(known.len());
        self.prove(GuardProof::Discharging, draw_mw, &why, r, a);
    }

    /// A proof, from a draw: a limit to learn, or a proof not learned from
    /// (said once per flagged run). One learning per reading at most.
    pub(super) fn prove(&mut self, proof: GuardProof, draw_mw: u32, why: &str, r: &GuardReading, a: &mut GuardAnswer) {
        if a.learn.is_some() {
            return;
        }
        let flag = proof == GuardProof::Discharging;
        let at_unix_s = r.unix_ms / 1_000;
        let (Some(reserve_mw), Some(limit_mw)) = (r.reserve_mw, r.limit_mw) else {
            if !(flag && self.flag_said) {
                a.lines.push(words::nothing_to_judge_by(why));
            }
            self.flag_said |= flag;
            return;
        };
        match learned_limit_mw(draw_mw, reserve_mw, limit_mw) {
            Some(mw) => {
                a.learn = Some(LearnedLimit { mw, at_unix_s, draw_mw, proof });
                a.lines.push(words::learned(why, mw, draw_mw, reserve_mw, limit_mw));
                // Used: neither the sags nor the run prove it again.
                self.previous = None;
                self.charge = None;
                self.flag_proposed |= flag;
            }
            None => {
                if flag && self.flag_said {
                    return;
                }
                self.flag_said |= flag;
                a.not_learned = Some(NotLearned { at_unix_s, draw_mw, proof });
                // Near the limit, it is the limit it points to that would
                // leave no allowance beside the reserve.
                a.lines.push(if near_limit(draw_mw, reserve_mw, limit_mw) {
                    let mw = limit_to_learn_mw(draw_mw, reserve_mw, limit_mw);
                    words::no_allowance_left(why, mw, draw_mw, reserve_mw, limit_mw)
                } else {
                    words::not_learned(proof, why, draw_mw, reserve_mw, limit_mw)
                });
            }
        }
    }
}
