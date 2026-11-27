//! What the `budget` commands print of the drain guard (`docs/ARCHITECTURE.md`,
//! "The drain guard, second design" and "The guard's rule, in numbers"): the
//! total draw limit in use and the limit the guard learned, what the guard
//! is doing, its newest sag and its newest proof that was not learned from;
//! and the answers of `budget forget`. Rendered from the state the service
//! answered; nothing here judges a number, and every figure of the rule
//! comes from `gt_core::guard`.
//!
//! A state from a service older than the guard carries neither the limit in
//! use nor a guard; it reads as "off, nothing learned", and nothing is said
//! of either ([`guard_known`]).

use std::fmt::Write as _;

use gt_core::budget::{total_draw_limit_in_use, BudgetState};
use gt_core::guard::{
    self, BatteryAside, GuardProof, GuardState, GuardStatus, LearnedLimit, Sag,
    HOLD_AFTER_SAG_SECONDS, SECOND_SAG_SECONDS, SETTLE_SECONDS,
};
use gt_core::GpuId;

use super::text::{heading, moment, state_lines, watts};
use crate::tune::when;

/// How to forget the learned limit.
pub(crate) const FORGET: &str = "gputuner budget forget";

/// What `budget forget` does and does not do, said with its answer: why it
/// needs no `--yes`.
pub(crate) const ONLY_PUTS_BACK: &str = "Forgetting only puts back the limit you chose, or the \
                                         adapter's rating; the drain guard learns a limit again \
                                         on new proof that the battery helps on mains.";

/// A number of seconds in words: `a minute`, `ten minutes`, or seconds
/// where it is no whole number of minutes.
pub(crate) fn duration_words(seconds: u32) -> String {
    const WORDS: [&str; 11] =
        ["two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"];
    if seconds == 0 || seconds % 60 != 0 {
        return format!("{seconds} s");
    }
    match seconds / 60 {
        1 => "a minute".to_owned(),
        minutes @ 2..=12 => format!("{} minutes", WORDS[minutes as usize - 2]),
        minutes => format!("{minutes} minutes"),
    }
}

/// Millivolts as volts with three decimals: `16.185 V`.
pub(crate) fn volts(mv: u32) -> String {
    format!("{}.{:03} V", mv / 1_000, mv % 1_000)
}

/// What a proof was, in words.
pub(crate) fn proof_words(proof: GuardProof) -> String {
    match proof {
        GuardProof::Discharging => "the battery was discharging on mains".to_owned(),
        GuardProof::ChargeFell => {
            "the battery's voltage sagged under load and its charge fell".to_owned()
        }
        GuardProof::SecondSag => format!(
            "the battery's voltage sagged under load twice within {}",
            duration_words(SECOND_SAG_SECONDS)
        ),
    }
}

/// Whether the service that answered knows the guard: it gave the limit in
/// use, or a guard that is not the empty one an older service's state reads
/// as. A service of today gives no limit in use only where neither a limit
/// of the user's nor a rating is stored; then the budget cannot be on and
/// nothing is learned, and nothing is lost by saying nothing.
pub(crate) fn guard_known(state: &BudgetState) -> bool {
    state.limit_in_use_mw.is_some() || state.guard != GuardState::default()
}

/// The user's own limit, or without one the adapter's rating.
fn base_mw(state: &BudgetState) -> Option<u32> {
    total_draw_limit_in_use(state.adapter_rating_mw, state.total_draw_limit_mw)
}

/// The user's own limit or the rating, in words.
fn base_words(state: &BudgetState) -> &'static str {
    if state.total_draw_limit_mw.is_some() {
        "your own total draw limit"
    } else {
        "the adapter's rating"
    }
}

/// The total draw limit in use: the service's figure, or, from a service
/// that gave none, the same rule.
pub(crate) fn limit_in_use(state: &BudgetState) -> Option<u32> {
    state.limit_in_use_mw.or_else(|| {
        guard::limit_in_use_mw(base_mw(state), state.guard.learned.map(|learned| learned.mw))
    })
}

/// The learned limit when it is the one in use: below the user's own limit
/// or the rating, and the limit the service goes by.
pub(crate) fn learned_in_use(state: &BudgetState) -> Option<LearnedLimit> {
    let learned = state.guard.learned?;
    let base = base_mw(state)?;
    (learned.mw < base && limit_in_use(state) == Some(learned.mw)).then_some(learned)
}

/// A learned limit with its origin: `285.0 W, learned by the drain guard on
/// <moment> while the CPU and the GPUs drew 263.0 W: <proof>`.
pub(crate) fn learned_words(learned: &LearnedLimit, now_unix_s: u64) -> String {
    format!(
        "{}, learned by the drain guard on {} while the CPU and the GPUs drew {}: {}",
        watts(learned.mw),
        moment(learned.at_unix_s, now_unix_s),
        watts(learned.draw_mw),
        proof_words(learned.proof)
    )
}

/// The lines under the total draw limit: the limit in use when the guard
/// learned a lower one, and that the user's own limit or the rating does
/// not count while it stands; or a learned limit that does not count.
/// Nothing when nothing is learned.
pub(crate) fn limit_in_use_lines(out: &mut String, state: &BudgetState, now_unix_s: u64) {
    let Some(learned) = state.guard.learned else { return };
    let words = learned_words(&learned, now_unix_s);
    if learned_in_use(state).is_some() {
        let _ = writeln!(out, "  limit in use: {words}; to forget it: {FORGET}");
        if let Some(base) = base_mw(state) {
            let _ = writeln!(
                out,
                "    {} of {} is higher and does not count while the learned limit stands",
                base_words(state),
                watts(base)
            );
        }
        return;
    }
    let why = match base_mw(state) {
        None => "it does not count until the adapter rating is stored".to_owned(),
        Some(base) if base == learned.mw => format!(
            "it is the same as {} and changes nothing while both stand",
            base_words(state)
        ),
        Some(base) => format!(
            "it does not count: {} of {} is lower and is the limit in use",
            base_words(state),
            watts(base)
        ),
    };
    let _ = writeln!(out, "  learned limit: {words}; {why}; to forget it: {FORGET}");
}

/// The words for how long the guard holds its cap: until a moment, or
/// until the voltage has been back for the hold.
fn until_words(sag: Option<&Sag>) -> String {
    let hold = duration_words(HOLD_AFTER_SAG_SECONDS);
    match sag.and_then(|sag| sag.ended_at_unix_s) {
        Some(ended) => format!(
            "until {}, {hold} after the battery's voltage came back",
            when::utc(ended.saturating_add(u64::from(HOLD_AFTER_SAG_SECONDS)))
        ),
        None => format!("until the battery's voltage has been back for {hold}"),
    }
}

/// The words of a guard that settles until `until`: what it does meanwhile,
/// and until when.
fn settling_words(until: u64, now_unix_s: u64) -> String {
    let left = until
        .checked_sub(now_unix_s)
        .filter(|&left| left > 0)
        .map_or_else(String::new, |left| format!(", in {left} s"));
    format!(
        "settling: the machine came onto mains, or a limit was learned or forgotten, so for {} \
         the guard gathers the battery's resting voltage and judges nothing, until {}{left}",
        duration_words(SETTLE_SECONDS),
        when::utc(until)
    )
}

/// The line of what the guard is doing.
fn status_line(out: &mut String, state: &BudgetState, now_unix_s: u64) {
    let guard = &state.guard;
    let settling = guard.settling_until_unix_s.filter(|_| guard.status == GuardStatus::Watching);
    if let Some(until) = settling {
        let _ = writeln!(out, "  drain guard: {}", settling_words(until, now_unix_s));
        return;
    }
    let sentence = match guard.status {
        GuardStatus::Off => {
            "off, as the budget is: it watches the battery only while the budget is on".to_owned()
        }
        GuardStatus::NotWatching => format!(
            "not watching: {}",
            guard.reason.clone().unwrap_or_else(|| "the service gave no reason".to_owned())
        ),
        GuardStatus::Watching => "watching: while the machine runs on mains it watches for the \
                                  battery helping the adapter (a discharge, or its voltage \
                                  sagging under load) and learns a lower limit only on proof of \
                                  it; nothing is learned from a single sag"
            .to_owned(),
        GuardStatus::Trimming => {
            let sag = guard.last_sag.as_ref();
            let cap = sag.and_then(|sag| sag.trimmed_to_mhz).or(state.clamp.cap_mhz);
            let held = match (cap, state.clamp.standing_cap_mhz) {
                (Some(cap), Some(standing)) => {
                    format!("holds the cap at {cap} MHz, under the standing cap of {standing} MHz")
                }
                (Some(cap), None) => format!("holds the cap at {cap} MHz"),
                (None, _) => "holds the cap under the standing cap".to_owned(),
            };
            format!(
                "trimming: the battery's voltage sagged under load, so the guard {held}, {}",
                until_words(sag)
            )
        }
    };
    let _ = writeln!(out, "  drain guard: {sentence}");
}

/// The line of the newest sag.
fn sag_line(out: &mut String, sag: &Sag, now_unix_s: u64) {
    let did = match sag.trimmed_to_mhz {
        Some(cap) => format!("the guard lowered the cap to {cap} MHz"),
        None => "the guard lowered nothing (no cap could be set, or it was at its floor)".to_owned(),
    };
    let ended = match sag.ended_at_unix_s {
        Some(at) => format!("it ended {}", moment(at, now_unix_s)),
        None => "it has not ended".to_owned(),
    };
    let _ = writeln!(
        out,
        "  newest sag: {}: the battery's voltage fell as far as {} under its resting value of {} \
         while the CPU and the GPUs drew {}; {did}; {ended}",
        moment(sag.at_unix_s, now_unix_s),
        volts(sag.fall_mv),
        volts(sag.resting_mv),
        watts(sag.draw_mw)
    );
}

/// The one sentence of a setting aside the safeguard made for a proof of
/// the guard's.
pub(crate) fn aside_words(aside: &BatteryAside, now_unix_s: u64) -> String {
    let gpus: Vec<&str> = aside.gpus.iter().map(GpuId::as_str).collect();
    let (whose, it) = match gpus.as_slice() {
        [one] => (format!("the limit above its factory maximum on {one}"), "it"),
        _ => (format!("the limits above their factory maximum on {}", gpus.join(", ")), "they"),
    };
    let how = if aside.put_back {
        format!("{it} {} put back", if it == "it" { "was" } else { "were" })
    } else {
        format!(
            "the put-back has failed so far and is tried again at every pass of the sampler, so \
             {it} may still be in place"
        )
    };
    format!(
        "{}: the drain guard had proof that the battery helps on mains while the CPU's cap was at \
         its floor already, so the safeguard set {whose} aside; {how}",
        moment(aside.at_unix_s, now_unix_s)
    )
}

/// The line of a setting aside for the battery.
fn aside_line(out: &mut String, aside: &BatteryAside, now_unix_s: u64) {
    let _ = writeln!(out, "  set aside for the battery: {}", aside_words(aside, now_unix_s));
}

/// The lines of the guard, after the clamp's: what it is doing, its newest
/// sag, its newest setting aside for the battery and its newest proof not
/// learned from. Nothing for an older service.
pub(crate) fn guard_lines(out: &mut String, state: &BudgetState, now_unix_s: u64) {
    if !guard_known(state) {
        return;
    }
    status_line(out, state, now_unix_s);
    if let Some(sag) = &state.guard.last_sag {
        sag_line(out, sag, now_unix_s);
    }
    if let Some(aside) = &state.guard.battery_aside {
        aside_line(out, aside, now_unix_s);
    }
    if let Some(proof) = &state.guard.not_learned {
        let _ = writeln!(
            out,
            "  newest proof not learned from: {}, while the CPU and the GPUs drew {}: {}; at so low \
             a draw that points to a weak charger or the firmware's own doing, not to the limit, so \
             nothing was learned",
            moment(proof.at_unix_s, now_unix_s),
            watts(proof.draw_mw),
            proof_words(proof.proof)
        );
    }
}

/// The line said after `budget limit` when a learned limit lower than what
/// was just stored still holds. Nothing otherwise.
pub(crate) fn still_holds_line(out: &mut String, state: &BudgetState) {
    if let Some(learned) = learned_in_use(state) {
        let _ = writeln!(
            out,
            "  the limit the drain guard learned, {}, is lower and still holds: it is the limit in \
             use (to forget it: {FORGET})",
            watts(learned.mw)
        );
    }
}

/// The limit in use after a forget, with where it comes from and the
/// standing cap that follows from it.
fn now_in_use_line(out: &mut String, state: &BudgetState) {
    let standing = match (state.clamp.standing_cap_mhz, state.enabled) {
        (Some(cap), true) => format!("the standing cap that follows from it is {cap} MHz"),
        (Some(cap), false) => {
            format!("the standing cap that follows from it once the budget is on is {cap} MHz")
        }
        (None, _) => "no standing cap follows from it now".to_owned(),
    };
    match (limit_in_use(state), learned_in_use(state)) {
        (Some(limit), None) => {
            let _ = writeln!(
                out,
                "  the limit in use is now {}, {}; {standing}",
                watts(limit),
                base_words(state)
            );
        }
        (Some(limit), Some(_)) => {
            let _ = writeln!(
                out,
                "  the limit in use is now {}, still a learned one; {standing}",
                watts(limit)
            );
        }
        (None, _) => {
            let _ = writeln!(
                out,
                "  no limit is in use until the adapter rating is stored; {standing}"
            );
        }
    }
}

/// `budget forget`: what was forgotten, or that nothing was learned, then
/// the numbers. `before` is the state read just before the forget was
/// sent, when it could be read.
pub fn forgotten(
    source: &str,
    before: Option<&BudgetState>,
    state: &BudgetState,
    now_unix_s: u64,
) -> String {
    let mut out = String::new();
    let before_learned = before.map(|before| before.guard.learned);
    match (before_learned, state.guard.learned) {
        (_, Some(_)) => {
            let _ = writeln!(
                out,
                "the service answered, but a learned limit is still stored (source: {source})"
            );
        }
        (Some(Some(learned)), None) => {
            let _ = writeln!(
                out,
                "learned limit forgotten, source: {source}: {}",
                learned_words(&learned, now_unix_s)
            );
            now_in_use_line(&mut out, state);
            let _ = writeln!(out, "  {ONLY_PUTS_BACK}");
        }
        (Some(None), None) => {
            let _ =
                writeln!(out, "no limit learned by the drain guard was stored, source: {source}");
            let _ = writeln!(out, "  nothing was changed");
        }
        (None, None) => {
            let _ = writeln!(
                out,
                "forget sent, source: {source}; no limit learned by the drain guard is stored now"
            );
            now_in_use_line(&mut out, state);
        }
    }
    let _ = writeln!(out);
    heading(&mut out, source, state);
    state_lines(&mut out, state, now_unix_s);
    out
}
