//! Apply: the operation that writes new values to hardware, for values
//! named by hand, for a profile and for start-up alike.
//!
//! The discipline is the same everywhere. The journal in the data folder is
//! written and flushed before the backend is asked to write anything; the
//! control is read back after every write; and a write that fails or does
//! not read back is undone by writing what was there before, read back in
//! its turn (`finish` holds both endings).
//!
//! A value above a control's factory maximum is accepted only while a
//! ceiling of this app's is in force for the control, up to that ceiling
//! (`view::Own::ceiling`), and only for a client with the `override` level
//! ([`ApplyLevel::Override`]). The level is decided by the service and
//! handed in with the request; the engine never works it out.

use gt_core::{
    fans_in_place, fans_present, resolve_vf, validate_fans, validate_gpu_temp_limit,
    validate_value, Applied, CapabilityState, ControlId, ControlInfo, ControlReading,
    ControlValue, FanBounds, FanPolicy, FanSetting, FansReading, InPlace, Partial, Present,
    Profile, ProfileState, TuningSource, TuningValues, VfOffsets, VfSetting,
};

use super::boot::BootSession;
use super::store::{self, JournalEntry, Phase, RaisedValue, TuningStoreError};
use super::view::{self, Known, Seen};
use super::above::{above_factory_max, needs_override, AboveMax};
use super::target::{plan_for_limit, raise_refused, TargetPlan};
use super::write::{current_of, named, write_with_target, Stopped};
use super::{unix_now, ApplyLevel, Home, Target, Tuning, TuningError};

/// What a profile of another GPU model is refused with.
const GPU_MISMATCH: &str =
    "these values were made for a different GPU model and are not applied to this one";

/// What an apply is asked to do, and on whose behalf.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Request<'p> {
    /// The values to apply.
    pub values: TuningValues,
    /// Who asks: a client by hand, a client with a profile, or the service
    /// at start.
    pub source: TuningSource,
    /// The profile the values are those of; `None` for values named by
    /// hand.
    pub profile: Option<&'p Profile>,
    /// The access level of the client the apply is made for; for the
    /// service's own apply at start, `Tune`, or the level the profile's
    /// start mark was made with for a limit above the factory maximum.
    pub level: ApplyLevel,
}

/// Why nothing is applied to a GPU during a comparison.
const COMPARED: &str = "a comparison is under way on this GPU, which switches what is applied \
                        off and on; stop it first, then apply";

/// Why nothing is applied while a search is under way.
const SEARCHED: &str = "the auto-tuner is at work; stop it first, then apply";

impl<'p> Request<'p> {
    /// Values a client with `level` named directly.
    pub(crate) fn manual(values: &TuningValues, level: ApplyLevel) -> Self {
        Self { values: *values, source: TuningSource::Manual, profile: None, level }
    }

    /// The values of `profile`, asked for by `source` at `level`.
    pub(crate) fn of_profile(
        profile: &'p Profile,
        source: TuningSource,
        level: ApplyLevel,
    ) -> Self {
        Self { values: profile.values, source, profile: Some(profile), level }
    }
}

/// What the check of a request comes to when nothing in it is refused.
struct Checked {
    /// The controls named whose write would be their first test.
    unverified: Vec<ControlId>,
    /// The values above their control's factory maximum, each within its
    /// ceiling.
    above: Vec<AboveMax>,
    /// The values as the apply writes them: as they were asked, but for a
    /// shape of the V/F curve, which is the offsets made from the curve read
    /// now, with the shape they were made from.
    values: TuningValues,
}

/// What a look at the hardware says about a request that is not refused.
struct Look {
    /// The controls as they were read.
    read: Partial<Vec<ControlReading>>,
    /// The same, with what is known of each.
    seen: Vec<Seen>,
    /// The temperatures a fan setting starts from.
    temps: Temps,
    /// What the check of the values came to.
    checked: Checked,
}

/// Why nothing is applied to a GPU whose journal entry could not be looked
/// at; `why` is the incident that says what was in the way.
fn held_back(why: &str) -> String {
    format!(
        "nothing more is applied to this GPU for now, because what is applied to it is not \
         known: {why}. Putting back what was there before settles it"
    )
}

/// The sentence for a control that cannot be changed.
pub(super) fn not_available(id: ControlId, why: &str) -> TuningError {
    TuningError::NotAvailable(format!("{} cannot be changed here: {why}", id.label()))
}

/// Why the data folder cannot take the journal, as the client is told.
fn blocked_by(error: &TuningStoreError) -> String {
    let hint = if error.needs_administrator_rights() {
        ". Applying needs the installed service, or a foreground run of it with administrator \
         rights"
    } else {
        ""
    };
    format!(
        "nothing can be applied here, because the journal that is written first cannot be kept: \
         {error}{hint}"
    )
}

/// Checks the value asked for one control against the range the control's
/// own rule gives it, and its step. Each control is judged on its own: no
/// value asked for another control, and no value another control holds,
/// plays any part.
///
/// The GPU temperature limit is checked against exactly what clients are
/// shown. Every other control holds one number with a range of its own
/// (`view::Own`): for the power limit and the current limits, from the
/// minimum the driver reports up to the factory maximum, in whole watts or
/// tenths of an ampere; for the platform power budget, from the
/// lowest envelope the platform controller keeps up to the value that was
/// there before this app's first change; for the memory clock offset, the
/// range the library reports now, in whole MHz and nothing off that grid
/// (a value that is not whole MHz is refused as out of range, in a sentence
/// that says so).
///
/// Above the factory maximum a value is accepted only while the control has
/// a ceiling, up to that ceiling and on the step (the ceiling itself
/// whatever the grid); such a value is returned, for the check of the
/// client's level. Without a ceiling, or above it, it is out of range.
///
/// The fans are checked by their own rules ([`validate_fans`]) against
/// their range and `temps`: a refusal of a value is out of range; a speed
/// this app would hold where the GPU's temperature or its limit cannot be
/// read is not available.
///
/// The V/F curve is checked by its own rules ([`resolve_vf`]) against the
/// range of its offsets brought inward to the curve's step, the step and
/// the curve read with it: points are judged as they are (its changeable
/// points, every offset a multiple of the step within the range, a curve
/// that does not fall); a shape is first made into offsets from that curve,
/// and those are judged the same way; a setting that names both is refused.
/// What is returned beside it is what the apply writes: for a shape, the
/// offsets made with the shape they were made from. A refusal of the values
/// is out of range; a curve whose frequencies or voltages could not be read
/// is not available.
fn check_value(
    seen: &Seen,
    value: ControlValue,
    temps: &Temps,
) -> Result<(Option<AboveMax>, ControlValue), TuningError> {
    let info = &seen.info;
    let refused = |refusal: String| TuningError::OutOfRange(refusal);
    let number = match value {
        ControlValue::Number(number) => number,
        ControlValue::Fans(setting) => {
            let Some(own) = &seen.own else {
                let why =
                    view::why_not_writable(info).unwrap_or_else(|| view::NO_RANGE_NOTE.to_owned());
                return Err(not_available(info.id, &why));
            };
            let bounds = FanBounds {
                min_percent: own.min,
                max_percent: own.max,
                temp_mc: temps.temp_mc,
                limit_mc: temps.limit_mc,
                to_apply: temps.to_apply,
            };
            return match validate_fans(&setting, &bounds) {
                Ok(()) => Ok((None, value)),
                Err(refusal) if refusal.is_out_of_range() => Err(refused(refusal.to_string())),
                Err(refusal) => Err(TuningError::NotAvailable(refusal.to_string())),
            };
        }
        ControlValue::Curve(setting) => {
            let own = seen.own.as_ref();
            let Some((own, curve)) = own.and_then(|own| own.curve.as_ref().map(|curve| (own, curve)))
            else {
                let why =
                    view::why_not_writable(info).unwrap_or_else(|| view::NO_RANGE_NOTE.to_owned());
                return Err(not_available(info.id, &why));
            };
            return match resolve_vf(&setting, curve, own.min, own.max) {
                Ok(written) => Ok((None, ControlValue::Curve(written))),
                Err(refusal) if refusal.is_out_of_range() => Err(refused(refusal.to_string())),
                Err(refusal) => Err(TuningError::NotAvailable(refusal.to_string())),
            };
        }
    };
    let value = number;
    let as_asked = ControlValue::Number(value);
    if info.id == ControlId::GpuTempLimit {
        let (Some(min), Some(upper), Some(step)) = (info.min, info.max, info.step) else {
            return Err(not_available(info.id, view::NO_RANGE_NOTE));
        };
        return validate_gpu_temp_limit(value, min, upper, step)
            .map(|()| (None, as_asked))
            .map_err(|e| refused(e.to_string()));
    }
    // A control without a range says in its note why it has none.
    let no_range = || {
        let why = view::why_not_writable(info).unwrap_or_else(|| view::NO_RANGE_NOTE.to_owned());
        not_available(info.id, &why)
    };
    let Some(own) = &seen.own else { return Err(no_range()) };
    let raised = own.ceiling.filter(|_| value > own.max);
    let top = raised.unwrap_or(own.max);
    validate_value(info.id, value, own.min, top, own.step, &own.reported)
        .map_err(|e| refused(e.to_string()))?;
    Ok((raised.map(|_| AboveMax { id: info.id, value, max: Some(own.max) }), as_asked))
}

/// Checks `values` against what was read, the way an apply does before it
/// writes anything. In this order, and the first refusal is the answer:
///
/// 1. every control named is there, and can be read; `to_apply` asks more:
///    that it can be written at this moment;
/// 2. every value is inside the range of its control and on its step, or,
///    above the factory maximum, within the ceiling in force and on the
///    step.
///
/// A request that names several controls is checked control by control and
/// nothing else: there is no rule across them. Whether the client may ask
/// for a value above the factory maximum is the caller's to decide, from
/// what this returns.
///
/// Returns the controls named whose write would be their first test, the
/// values above their factory maximum, and the values as they are written
/// (a shape of the V/F curve made into offsets). Pure: `seen` is what the engine
/// sees of each control in `read`, and `temps` what a fan setting is
/// checked against besides its range.
fn validate(
    seen: &[Seen],
    read: &Partial<Vec<ControlReading>>,
    values: &TuningValues,
    temps: &Temps,
) -> Result<Checked, TuningError> {
    let to_apply = temps.to_apply;
    let find = |id: ControlId| seen.iter().find(|one| one.info.id == id);
    let mut unverified = Vec::new();
    for (id, _) in named(values) {
        let Some(one) = find(id) else {
            return Err(not_available(id, &view::why_missing(read, id)));
        };
        let in_the_way = match &one.info.state {
            CapabilityState::Unavailable { reason } => Some(reason.clone()),
            _ if to_apply => view::why_not_writable(&one.info),
            _ => None,
        };
        if let Some(why) = in_the_way {
            return Err(not_available(id, &why));
        }
        if one.info.state == CapabilityState::Unverified {
            unverified.push(id);
        }
    }
    let mut above = Vec::new();
    let mut written = *values;
    for (id, value) in named(values) {
        if let Some(one) = find(id) {
            let (over, value) = check_value(one, value, temps)?;
            above.extend(over);
            written = written.with_setting(id, value).unwrap_or(written);
        }
    }
    Ok(Checked { unverified, above, values: written })
}

/// What a fan setting is checked against besides its range: the GPU's
/// temperature and its temperature limit, and whether the check is for an
/// apply (only an apply needs the two to be read).
#[derive(Debug, Clone, Copy, Default)]
struct Temps {
    /// The GPU's temperature now, in milli-degrees C.
    temp_mc: Option<i64>,
    /// The GPU temperature limit: the one named in the same values, else
    /// the one in force.
    limit_mc: Option<i64>,
    /// Whether the check is for an apply.
    to_apply: bool,
    /// The highest speed the fans were driven to in the same sample, in
    /// percent: where a temperature target starts when the fans are not
    /// under manual control.
    fan_duty: Option<u32>,
}

/// The first speed of a setting the fan loop runs, written by the apply
/// itself, in percent, within the card's range in `reading`: a curve at the
/// temperature of the apply's sample (its maximum when there is none); a
/// target at the fans' current speed (the speed they are driven to where
/// every fan is under manual control, else the speed the sample says they
/// were driven to, else the card's maximum), kept between the target's floor
/// and the card's maximum. `None` for every other setting, which is written
/// as such. Pure.
fn first_speed(setting: &FanSetting, reading: &FansReading, temps: &Temps) -> Option<u32> {
    let (min, max) = (reading.min_percent, reading.max_percent.max(reading.min_percent));
    match setting {
        FanSetting::Curve { points } => {
            let at = temps.temp_mc.and_then(|temp| points.percent_at(temp));
            Some(at.unwrap_or(max).clamp(min, max))
        }
        FanSetting::Target { floor_percent, .. } => {
            let manual = !reading.fans.is_empty()
                && reading.fans.iter().all(|fan| matches!(fan.policy, Ok(FanPolicy::Manual)));
            let commanded = reading.fans.iter().map(|fan| fan.target_percent.as_ref().ok().copied());
            let commanded: Option<Vec<u32>> = commanded.collect();
            let now = commanded
                .filter(|_| manual)
                .and_then(|speeds| speeds.into_iter().max())
                .or(temps.fan_duty)
                .unwrap_or(max);
            let floor = floor_percent.unwrap_or(min).clamp(min, max);
            Some(now.clamp(floor, max))
        }
        FanSetting::Automatic | FanSetting::Fixed { .. } | FanSetting::Max => None,
    }
}

/// What `values` are checked against for the fans on `target`. Asks the
/// backend for nothing unless `values` name a fan setting that needs the
/// temperature: then the temperature is taken from a sample made now
/// (`core_temp_mc`), and the limit is the one `values` names, else the
/// GPU temperature limit read now in `read`, else the sample's. Reads only.
fn temps_for(
    target: &Target<'_>,
    read: &Partial<Vec<ControlReading>>,
    values: &TuningValues,
    to_apply: bool,
) -> Temps {
    let named_limit = values.gpu_temp_limit_mc.map(i64::from);
    let needs = values.fans.is_some_and(|setting| setting.needs_temperature());
    if !needs || !to_apply {
        let limit_mc = named_limit.or_else(|| current_of(read, ControlId::GpuTempLimit).ok());
        return Temps { temp_mc: None, limit_mc, to_apply, fan_duty: None };
    }
    let sample = target.backend.sample(target.id, 0).value;
    let limit_mc = named_limit
        .or_else(|| current_of(read, ControlId::GpuTempLimit).ok())
        .or(sample.temp_limit_mc.map(i64::from));
    let fan_duty = sample.fans.iter().filter_map(|fan| fan.duty_percent).max();
    Temps { temp_mc: sample.core_temp_mc.map(i64::from), limit_mc, to_apply, fan_duty }
}

/// What this apply does with the platform controller's GPU target
/// ([`plan_for_limit`]): only an apply that names the power limit can do
/// anything with it, and `recorded` is the target the entry being replaced
/// holds from before. The factory maximum is the power limit's `max` as
/// `seen` shows it. The target, and the platform power budget beside it,
/// are read only when the limit lies above the factory maximum or a target
/// is recorded; on a machine without a controller nothing is written.
///
/// A raise of the target above the factory maximum is refused, before
/// anything is written, when it would lie above the platform power budget
/// or above the maximum the driver reports for the power limit now
/// ([`raise_refused`]).
pub(super) fn plan_target(
    target: &Target<'_>,
    seen: &[Seen],
    read: &Partial<Vec<ControlReading>>,
    values: &TuningValues,
    recorded: Option<u32>,
) -> Result<TargetPlan, TuningError> {
    let kept = TargetPlan { write: None, before: recorded };
    let Some(limit) = values.power_limit_mw else { return Ok(kept) };
    let own = seen.iter().find(|one| one.info.id == ControlId::PowerLimit);
    // Validation found the power limit's range, so it is there.
    let factory = own.and_then(|one| one.own.as_ref()).and_then(|own| u32::try_from(own.max).ok());
    let Some(factory) = factory else { return Ok(kept) };
    if recorded.is_none() && limit <= factory {
        return Ok(kept);
    }
    let platform = target.backend.read_power(target.id).value.platform;
    let now = platform.and_then(|platform| platform.target_mw);
    let plan = plan_for_limit(limit, factory, recorded, now);
    if let Some(raised) = plan.write.filter(|&wanted| wanted > factory) {
        let envelope = platform.and_then(|platform| platform.envelope_mw);
        let reading = read.value.iter().find(|reading| reading.id == ControlId::PowerLimit);
        if let Some(refusal) = raise_refused(raised, envelope, reading.and_then(|r| r.max)) {
            return Err(TuningError::OutOfRange(refusal));
        }
    }
    Ok(plan)
}

/// What the hardware holds now for the controls an apply names.
struct PresentValues {
    /// The values, as the journal records them as what was there before.
    values: TuningValues,
    /// The controls whose value the apply would not change: a number that is
    /// there already, or fans that hold one setting and hold the one asked
    /// for already. Writing them shows nothing, so they cannot be confirmed
    /// by this apply.
    unchanged: Vec<ControlId>,
}

/// The values the hardware holds now for the controls `values` names.
///
/// The fans are read through the backend's read of the fans. Where they
/// hold one setting (`automatic`, or `fixed` at one speed) that setting is
/// recorded; where they hold none, `automatic` is recorded, which is what
/// any put-back gives them anyway, and any apply over them counts as a
/// change. Fans that cannot be read cannot be changed.
///
/// The V/F curve is read through the backend's read of the curve, and the
/// offset of every changeable point is recorded as points, as the driver
/// keeps them (off the step where another program left them so): what a
/// put-back restores. A curve whose offsets cannot all be read cannot be
/// changed.
fn present_values(
    target: &Target<'_>,
    read: &Partial<Vec<ControlReading>>,
    values: &TuningValues,
) -> Result<PresentValues, TuningError> {
    let mut present = TuningValues::default();
    let mut unchanged = Vec::new();
    for (id, wanted) in named(values) {
        match wanted {
            ControlValue::Number(wanted) => {
                let now = current_of(read, id).map_err(|why| not_available(id, &why))?;
                let held = present.with(id, now);
                present = held.ok_or_else(|| not_available(id, "its value is out of range"))?;
                if now == wanted {
                    unchanged.push(id);
                }
            }
            ControlValue::Fans(wanted) => {
                let reading = target.backend.read_fans(target.id);
                let reading = reading.map_err(|error| not_available(id, &error.to_string()))?;
                let (now, one) = match fans_present(&reading) {
                    Present::One(setting) => (setting, true),
                    Present::NotOne(_) => (FanSetting::Automatic, false),
                    Present::Unread(why) => return Err(not_available(id, &why)),
                };
                present.fans = Some(now);
                if one && matches!(fans_in_place(&wanted, &reading), InPlace::Yes(_)) {
                    unchanged.push(id);
                }
            }
            ControlValue::Curve(wanted) => {
                let now = curve_in_force(target).map_err(|why| not_available(id, &why))?;
                present.vf_curve = Some(VfSetting::of_points(now));
                // Whether the write changes an offset: the offsets it
                // writes (for a shape, those made now) against those in
                // force. A shape whose earlier offsets are in force but
                // that makes others now changes them.
                if wanted.offsets() == Some(now) {
                    unchanged.push(id);
                }
            }
        }
    }
    Ok(PresentValues { values: present, unchanged })
}

/// `present` with the factory maximum in place of a power limit above it,
/// while a raised ceiling of this app's is in force. A driver that holds no
/// limit of its own reads as the raised maximum; nothing is to go back to
/// that, and the hold keeps the factory maximum there anyway. Pure.
fn held_down(present: TuningValues, seen: &[Seen]) -> TuningValues {
    let own = seen.iter().find(|one| one.info.id == ControlId::PowerLimit);
    let own = own.and_then(|one| one.own.as_ref()).filter(|own| own.ceiling.is_some());
    let factory = own.and_then(|own| u32::try_from(own.max).ok());
    match (present.power_limit_mw, factory) {
        (Some(now), Some(factory)) if now > factory => {
            TuningValues { power_limit_mw: Some(factory), ..present }
        }
        _ => present,
    }
}

/// The offsets the V/F curve of `target` holds now at every changeable
/// point, from a read of the curve, or why they could not be read. Reads
/// only.
pub(super) fn curve_in_force(target: &Target<'_>) -> Result<VfOffsets, String> {
    let read = target.backend.read_curve(target.id);
    let error = read.errors.first().map(|error| error.error.to_string());
    let curve = read.value.ok_or_else(|| error.unwrap_or_else(|| "the curve could not be read".to_owned()))?;
    VfOffsets::in_force(&curve)
        .ok_or_else(|| "the offset of a point of the curve could not be read".to_owned())
}

impl Tuning {
    /// The controls of `target` as clients see them, from a fresh read.
    /// Read-only.
    pub(crate) fn controls(&self, home: &Home<'_>, target: &Target<'_>) -> Vec<ControlInfo> {
        let read = target.backend.read_controls(target.id);
        self.seen(home, target, &read).into_iter().map(|seen| seen.info).collect()
    }

    /// Turns what the backend read into what the engine sees of each
    /// control: what clients are shown, and what a value is checked
    /// against. The map of the GPU's firmware image is built at most once,
    /// and only when the read holds a control that can use it; the ceilings
    /// in force are looked up in the same case, once.
    pub(crate) fn seen(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        read: &Partial<Vec<ControlReading>>,
    ) -> Vec<Seen> {
        // Before the lock is taken: building the map asks the backend, and
        // so does the look at the ceilings.
        let (map, raised) = if view::wants_map(read) {
            ((target.map)(), (target.raised)())
        } else {
            (None, Vec::new())
        };
        // The fans' own read, where the backend reports them as a control.
        let has_fans = read.value.iter().any(|reading| reading.id == ControlId::Fans);
        let fans = has_fans.then(|| target.backend.read_fans(target.id));
        // The curve's own read, where the backend reports it as a control.
        let has_curve = read.value.iter().any(|reading| reading.id == ControlId::VfCurve);
        let curve = has_curve.then(|| target.backend.read_curve(target.id));
        let mem = self.mem();
        let journal = mem.journal.as_ref();
        let entry = journal.ok().and_then(|journal| journal.entry(target.id));
        // What could not be looked at is not shown as applied, and nothing
        // is applied on top of it.
        let not_seen = mem.unknown_because(target.id).map(|why| held_back(&why.detail));
        let applied = entry.filter(|entry| not_seen.is_none() && mem.in_force(entry));
        let (pci, branch) = (target.pci.as_ref(), target.driver_branch.as_deref());
        // Why this engine cannot apply anything, if it cannot: it has no
        // folder for its journal, the journal cannot be read, or the newest
        // attempt to get the folder ready failed.
        let unknown = journal.err().map(|unreadable| {
            let reason = &unreadable.reason;
            format!("nothing can be applied here: the tuning journal cannot be used ({reason})")
        });
        let blocked =
            home.folder().err().or(unknown).or(not_seen).or_else(|| mem.blocked.clone());
        let fan_loop =
            self.fan_loop_info(target.id, applied.and_then(|entry| entry.applied.fans).as_ref());
        let known = |id: ControlId| {
            let failed =
                mem.failed.iter().find(|(gpu, control, _)| gpu == target.id && *control == id);
            Known {
                baseline: target.baseline.as_ref(),
                applied: applied.and_then(|entry| entry.applied.value(id)),
                applied_fans: applied
                    .filter(|_| id == ControlId::Fans)
                    .and_then(|entry| entry.applied.fans),
                fan_loop: (id == ControlId::Fans).then_some(&fan_loop),
                applied_curve: applied
                    .filter(|_| id == ControlId::VfCurve)
                    .and_then(|entry| entry.applied.vf_curve),
                before: applied.and_then(|entry| entry.before.value(id)),
                confirmed: mem.confirmed.as_ref().is_ok_and(|c| c.holds(pci, branch, id)),
                failed: failed.map(|(_, _, reason)| reason.as_str()),
                blocked: blocked.as_deref(),
                unrecorded: mem.unrecorded.as_deref(),
                raised: view::raised_value(id, &raised),
                raised_factory: view::raised_factory(id, &raised),
            }
        };
        view::all(read, fans.as_ref(), curve.as_ref(), known, map.as_ref())
    }

    /// Checks `values` against what `target` allows now, the way an apply
    /// does before it writes anything: every control named must be there
    /// with its range, and every value inside the range and on the step, or
    /// within the ceiling in force above the factory maximum. Reads the
    /// controls and writes nothing. Whether the control can be written at
    /// this moment is not asked: that is for the apply to say; nor is the
    /// client's level, which only an apply needs. Returns the values above
    /// their control's factory maximum.
    pub(crate) fn check_values(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        values: &TuningValues,
    ) -> Result<Vec<AboveMax>, TuningError> {
        let read = target.backend.read_controls(target.id);
        let seen = self.seen(home, target, &read);
        let temps = temps_for(target, &read, values, false);
        validate(&seen, &read, values, &temps).map(|checked| checked.above)
    }

    /// The values of `values` above their control's factory maximum on
    /// `target`, from a fresh read; a control whose factory maximum is not
    /// known counts as above it (fail closed). Reads only.
    pub(crate) fn above_max_now(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        values: &TuningValues,
    ) -> Vec<AboveMax> {
        let read = target.backend.read_controls(target.id);
        above_factory_max(&self.seen(home, target, &read), values)
    }

    /// Makes sure the journal has a home before anything else happens: the
    /// data folder is there and trusted, the journal in it is known, and
    /// the file is not behind memory.
    fn ready(&self, home: &Home<'_>) -> Result<(), TuningError> {
        let prepared = home.folder().and_then(|(dir, trust)| {
            store::ensure_dir(dir, trust)
                .and_then(|()| self.reload_if_unknown(home))
                .and_then(|()| self.flush_stale(home))
                .map_err(|error| blocked_by(&error))
        });
        let mut mem = self.mem();
        match prepared {
            Ok(()) => {
                mem.blocked = None;
                Ok(())
            }
            Err(reason) => {
                mem.blocked = Some(reason.clone());
                Err(TuningError::NotAvailable(reason))
            }
        }
    }

    /// Applies what `request` asks to `target`, as one operation: waits for
    /// an apply, revert or change of a profile in progress.
    /// See [`Tuning::apply_locked`].
    pub(crate) fn apply<'a>(
        &self,
        home: &Home<'_>,
        target: impl FnOnce() -> Target<'a>,
        request: &Request<'_>,
    ) -> Result<Applied, TuningError> {
        let _op = self.begin();
        self.not_while_searching()?;
        self.apply_locked(home, target, request)
    }

    /// Refuses what a client asks for while the auto-tuner searches: it puts
    /// its own values in force, one after the other.
    fn not_while_searching(&self) -> Result<(), TuningError> {
        if self.search.under_way() {
            return Err(TuningError::NotAvailable(SEARCHED.to_owned()));
        }
        Ok(())
    }

    /// Applies the stored profile `id` to `target`, with the source
    /// `profile`, for a client with `level`. The profile is looked up once
    /// the operation is held, so that its values cannot change between the
    /// look and the apply.
    ///
    /// The profile is all there is afterwards: what is applied and it does
    /// not name is put back first ([`Tuning::make_way`]). A `kept` profile
    /// is applied with any level, also one with a limit above the factory
    /// maximum: only `override` applies such values for the first time, which
    /// a keep needs, and changed values make it untested. The ceiling in force
    /// holds as ever. See [`Tuning::apply_locked`].
    pub(crate) fn apply_profile<'a>(
        &self,
        home: &Home<'_>,
        target: impl FnOnce() -> Target<'a>,
        id: &str,
        level: ApplyLevel,
    ) -> Result<Applied, TuningError> {
        let _op = self.begin();
        self.not_while_searching()?;
        self.profiles.reload_if_unreadable(home);
        if let Some(unreadable) = self.profiles.unreadable() {
            return Err(TuningError::NotAvailable(format!(
                "no profile can be applied here, because the stored profiles cannot be read: {}",
                unreadable.reason
            )));
        }
        let found = self.profiles.get(id);
        let profile = found.ok_or_else(|| TuningError::NoSuchProfile(id.to_owned()))?;
        let kept = profile.state == ProfileState::Kept;
        let level = if kept { ApplyLevel::Override } else { level };
        let request = Request::of_profile(&profile, TuningSource::Profile, level);
        // Before any backend is asked for the target.
        self.ready(home)?;
        let target = target();
        self.make_way(home, &target, &request)?;
        self.apply_locked(home, move || target, &request)
    }

    /// Puts back what is applied to `target` when it holds a control that
    /// `request` does not name, which an apply on top would leave as it is.
    /// **Writes to hardware** then. A request that would be refused is
    /// refused here, before anything is put back.
    fn make_way(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        request: &Request<'_>,
    ) -> Result<(), TuningError> {
        self.not_in_the_way(target, request)?;
        let journal = self.journal().unwrap_or_default();
        let entry = journal.entry(target.id).filter(|entry| entry.pci == target.pci);
        let named = request.values.controls();
        let left = |entry: &JournalEntry| entry.applied.controls().iter().any(|id| !named.contains(id));
        if request.values.is_empty() || !entry.is_some_and(left) {
            return Ok(());
        }
        let look = self.look(home, target, request)?;
        present_values(target, &look.read, &look.checked.values)?;
        self.revert_locked(home, target).map(|_| ())
    }

    /// What refuses `request` whatever its values are: a profile of another
    /// GPU model, a comparison under way, values whose fate is not known.
    fn not_in_the_way(&self, target: &Target<'_>, request: &Request<'_>) -> Result<(), TuningError> {
        if request.profile.is_some_and(|profile| target.pci != Some(profile.gpu_model)) {
            return Err(TuningError::GpuMismatch(GPU_MISMATCH.to_owned()));
        }
        // Half of the time the values it would build on are switched off.
        if self.validation.compares(target.id) {
            return Err(TuningError::NotAvailable(COMPARED.to_owned()));
        }
        if self.is_unknown(target.id) {
            let why = self.state(target.id).last_incident.map(|incident| incident.detail);
            let why = why.unwrap_or_else(|| "an earlier run left it in the journal".to_owned());
            return Err(TuningError::NotAvailable(held_back(&why)));
        }
        Ok(())
    }

    /// Checks `request` against what the hardware reports now, its level
    /// with it. Reads only.
    fn look(
        &self,
        home: &Home<'_>,
        target: &Target<'_>,
        request: &Request<'_>,
    ) -> Result<Look, TuningError> {
        let read = target.backend.read_controls(target.id);
        let seen = self.seen(home, target, &read);
        let temps = temps_for(target, &read, &request.values, true);
        let checked = validate(&seen, &read, &request.values, &temps)?;
        if request.level < ApplyLevel::Override {
            if let Some(first) = checked.above.first() {
                return Err(needs_override(first));
            }
        }
        Ok(Look { read, seen, temps, checked })
    }

    /// Applies the values of `request` to `target`: validates them against
    /// ranges read now, writes the journal entry, writes the hardware, and
    /// reads it back. On any failure nothing stays applied (see the module
    /// documentation). Applying while something is applied keeps the
    /// original "before" values, so a revert always goes back to what was
    /// there before this app's first change.
    ///
    /// A profile is applied only to a GPU of the model it was made for. The
    /// journal entry names the profile; values named by hand name none, so
    /// that applying by hand on top of a profile ends the profile's hold on
    /// what is applied. Nothing is applied on top of values whose fate is
    /// not known.
    ///
    /// A value above its control's factory maximum, within the ceiling in
    /// force, is applied only when the request's level is `override`;
    /// otherwise the apply is refused ([`TuningError::NeedsOverride`]) once
    /// every value has been found in range, and nothing is written.
    ///
    /// `target` is asked for only once the journal has a home, so that an
    /// engine with no usable data folder refuses before any backend is
    /// asked anything. The caller holds the operation ([`Tuning::begin`]).
    pub(crate) fn apply_locked<'a>(
        &self,
        home: &Home<'_>,
        target: impl FnOnce() -> Target<'a>,
        request: &Request<'_>,
    ) -> Result<Applied, TuningError> {
        let values = &request.values;
        if values.is_empty() {
            return Err(TuningError::NothingToApply);
        }
        // Before anything is read from or written to hardware.
        self.ready(home)?;
        let target = &target();
        self.not_in_the_way(target, request)?;

        // 1. Validate against what the hardware reports now.
        let Look { read, seen, temps, checked } = self.look(home, target, request)?;
        let Checked { unverified, above, values: resolved } = checked;
        // From here on the values are those that are written: a shape of the
        // V/F curve made into offsets from the curve read just now. The
        // shape as it was asked is kept beside them for the comparison with
        // a profile (`rules::carries`).
        let asked_shape = values.vf_curve.and_then(|asked| asked.shape());
        let values = &resolved;
        // A fan setting of this app's is run by the fan loop from here on,
        // within the card's range read now. A curve or a target is never
        // written as such: the apply writes its first speed, and the journal
        // records the setting.
        let guarded = values.fans.filter(FanSetting::guarded);
        let fans_now = match guarded {
            Some(_) => Some(
                target
                    .backend
                    .read_fans(target.id)
                    .map_err(|error| not_available(ControlId::Fans, &error.to_string()))?,
            ),
            None => None,
        };
        let first = guarded.zip(fans_now.as_ref()).and_then(|(setting, now)| match setting {
            FanSetting::Fixed { percent } => Some(percent),
            _ => first_speed(&setting, now, &temps),
        });
        let written = match (values.fans, first) {
            (Some(setting), Some(percent)) if setting.run_by_loop() => {
                TuningValues { fans: Some(FanSetting::Fixed { percent }), ..*values }
            }
            _ => *values,
        };
        let range = fans_now.as_ref().map(|now| (now.min_percent, now.max_percent.max(now.min_percent)));

        // 2. The present values, read just now.
        let PresentValues { values: present, unchanged } = present_values(target, &read, &written)?;
        let present = held_down(present, &seen);
        // A value that is already there reads back whether or not the driver
        // takes values, so writing it shows nothing: only a control whose
        // value this apply changes can be confirmed by it.
        let unverified: Vec<ControlId> =
            unverified.into_iter().filter(|id| !unchanged.contains(id)).collect();
        let journal = self.journal().unwrap_or_default();
        let previous = journal.entry(target.id);
        // An entry that names another GPU model under this id is not built on.
        let existing = previous.filter(|entry| entry.pci == target.pci);
        let recorded = existing.and_then(|entry| entry.platform_target_before_mw);
        let plan = plan_target(target, &seen, &read, values, recorded)?;
        let entry = JournalEntry {
            gpu: target.id.clone(),
            pci: target.pci,
            phase: Phase::Pending,
            applied: existing.map_or(*values, |entry| entry.applied.overlaid_with(values)),
            before: existing.map_or(present, |entry| present.overlaid_with(&entry.before)),
            applied_at_unix_s: unix_now(),
            source: request.source,
            profile: request.profile.map(|profile| profile.id.clone()),
            boot_session: BootSession::current(),
            platform_target_before_mw: plan.before,
            // An apply that names the curve says what it was asked; one that
            // does not keeps what the entry it builds on said.
            vf_shape_asked: match values.vf_curve {
                Some(_) => asked_shape,
                None => existing.and_then(|entry| entry.vf_shape_asked),
            },
        };

        // What lies above the factory maximum is written with the entry, so
        // that the safeguard knows a raised entry for as long as it lasts.
        let named_ids: Vec<ControlId> = named(values).into_iter().map(|(id, _)| id).collect();
        let raised: Vec<RaisedValue> = above
            .iter()
            .filter_map(|above| {
                let factory_max = above.max?;
                let (gpu, control, value) = (target.id.clone(), above.id, above.value);
                Some(RaisedValue { gpu, control, value, factory_max })
            })
            .collect();

        // 3. Journal first: on disk and flushed before the backend is called.
        let committed = self.commit(home, |journal| {
            journal.set_entry(entry.clone());
            journal.set_raised(target.id, &named_ids, raised);
        });
        if let Err(reason) = committed {
            let reason = format!(
                "nothing can be applied here, because the journal that is written first cannot \
                 be kept: {reason}"
            );
            self.mem().blocked = Some(reason.clone());
            return Err(TuningError::NotAvailable(reason));
        }
        // The entry is this run's own now, and what it replaces was taken
        // away on purpose.
        self.settle(target.id);
        self.replaced(home, previous, entry.profile.as_deref());

        // 4. Write and read back: the platform controller's GPU target
        //    first, when it is to be made right, then control by control in
        //    the fixed order.
        //    A setting the fan loop runs is written as its first speed.
        match write_with_target(target, &written, plan.write) {
            Ok(notes) => {
                let applied = self.finish(home, target, entry, unverified, notes);
                // The loop starts at the speed written and read back; an
                // apply of `max` or `automatic` ends the one that ran.
                let temps = (temps.limit_mc, temps.temp_mc);
                self.fans_applied(target.id, values, first, range, temps);
                Ok(applied)
            }
            Err(Stopped { failure, .. }) => Err(self.undo(home, target, &entry, failure)),
        }
    }
}
