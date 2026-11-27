//! Keeping identities and baselines current, and taking an untrusted
//! baseline again once the machine is shown to be back at factory.
//!
//! One pass over the GPUs ([`Lookout::pass`]) does all of it, when an engine
//! starts and while it runs:
//!
//! - a GPU with no baseline for its key (hardware, VBIOS, driver) gets one
//!   built;
//! - a baseline that was held back, because something it is built from
//!   could not be read, is built again;
//! - a key whose baseline is untrusted is looked at again. When that look
//!   reads everything and finds no modification, and an earlier run of
//!   Windows had found none either, or the firmware image held for the GPU
//!   proves it, a new baseline is taken and the untrusted one stays behind
//!   it. The rule is in [`crate::baseline_store::retake`].
//!
//! A trusted baseline is never looked at again, and never replaced.
//! Everything here only reads hardware; the one file written is the
//! baseline file.

use std::path::PathBuf;
use std::time::Instant;

use gt_core::{Baseline, BaselineKey, ExternalModification, GpuBackend, GpuId, GpuIdentity};

use super::{start, BootSessionSource, Engine, EngineGpu, Live, HELD_BACK_RETRY, IDENTITY_RECHECK};
use crate::baseline_store::retake::{self, Verdict};
use crate::baseline_store::{Built, Kept};
use crate::ceiling::{self, journal, Images, OverrideJournal};
use crate::settings_store::Trust;

/// What a pass over the GPUs needs to know about the engine it is made for.
pub(super) struct Lookout<'a> {
    /// The GPUs, in the order of `Live::identities`.
    pub gpus: &'a [EngineGpu],
    /// The old app's journal, when one was found: a note on every baseline
    /// that is built.
    pub journal_note: Option<&'a ExternalModification>,
    /// The data folder, when the engine has one.
    pub store: Option<&'a (PathBuf, Trust)>,
    /// The firmware images the engine holds in memory.
    pub images: &'a Images,
    /// Tells this run of Windows from the last one.
    pub boot_session: &'a BootSessionSource,
    /// Whether this engine takes an untrusted baseline again.
    pub retakes: bool,
    /// Whether the pass may ask the backend of a GPU: a GPU it may not ask
    /// is passed over, and everything held for it stays as it is.
    pub may_ask: &'a dyn Fn(&GpuId) -> bool,
}

/// When a pass is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pass {
    /// Once, when the engine starts: discovery has just read the
    /// identities, and every GPU without a baseline gets one.
    Start,
    /// While the engine runs: driver and VBIOS versions are re-read first.
    /// `again` says whether held-back baselines are built again and
    /// untrusted ones looked at again in this pass.
    Refresh {
        /// True at most once per [`HELD_BACK_RETRY`].
        again: bool,
    },
}

/// What a pass does about one GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Nothing: its baseline stands.
    Skip,
    /// Build a baseline and offer it to the book.
    Build,
    /// Build one to see whether the untrusted baseline may be taken again.
    Look,
}

/// A baseline built for a key whose baseline is untrusted.
struct Look {
    /// Which GPU, as an index into `Lookout::gpus`.
    index: usize,
    key: BaselineKey,
    built: Built,
}

impl Lookout<'_> {
    /// What to do about a GPU whose key has the baseline `held` (with where
    /// it stands), or none. `new_key` is true when the key has just changed.
    fn step(&self, held: Option<(&Baseline, &Kept)>, new_key: bool, pass: Pass) -> Step {
        let again = pass != Pass::Refresh { again: false };
        match held {
            // At start every GPU without a baseline gets one. Later only a
            // key that has just changed does: a driver update while running.
            None if pass == Pass::Start || new_key => Step::Build,
            None => Step::Skip,
            Some((_, Kept::HeldBack(_))) if pass == (Pass::Refresh { again: true }) => Step::Build,
            Some((_, Kept::HeldBack(_))) => Step::Skip,
            Some((current, _)) if !current.is_trusted() && self.retakes && again => Step::Look,
            // A trusted baseline is the record, whatever is found later.
            Some(_) => Step::Skip,
        }
    }

    /// One pass over every GPU. Returns whether the book changed in a way
    /// the baseline file may have to follow. Asks the backends, so it takes
    /// as long as their calls do.
    pub(super) fn pass(&self, live: &mut Live, pass: Pass) -> bool {
        let mut changed = false;
        let mut built_now: Vec<BaselineKey> = Vec::new();
        let mut looks: Vec<Look> = Vec::new();
        for (index, gpu) in self.gpus.iter().enumerate() {
            if !(self.may_ask)(&gpu.identity.id) {
                continue;
            }
            let identity = &mut live.identities[index];
            let old_key = BaselineKey::from_identity(identity);
            if pass != Pass::Start {
                // A field the re-read could not provide keeps its old
                // value, so a transient failure changes nothing.
                if let Some(now) = gpu.backend.current_identity(&identity.id) {
                    if now.vbios_version.is_some() {
                        identity.vbios_version = now.vbios_version;
                    }
                    if now.driver.version.is_some() {
                        identity.driver = now.driver;
                    }
                }
            }
            let key = BaselineKey::from_identity(identity);
            if key != old_key {
                // What the last look said was about another key.
                live.look_notes[index] = None;
            }
            let held = live.book.get(&key).zip(live.book.kept(&key));
            let step = match self.step(held, key != old_key, pass) {
                // A baseline another GPU of the same key got in this very
                // pass says what was found now; it is not second-guessed.
                Step::Look if built_now.contains(&key) => Step::Skip,
                step => step,
            };
            if step == Step::Skip {
                continue;
            }
            let journal = self.override_journal(&identity.id);
            let now = journal.as_ref().and_then(|_| (self.boot_session)());
            let built = gpu.build(identity, self.journal_note, journal.as_ref(), now);
            live.build_errors[index].clone_from(&built.errors);
            if step == Step::Build {
                live.book.offer(built);
                built_now.push(key);
                changed = true;
            } else {
                looks.push(Look { index, key, built });
            }
        }
        self.settle(live, looks) || changed
    }

    /// The override journal of `gpu` in the data folder, when one can be
    /// read. One that cannot be read is none here: the app's own values are
    /// then not told from anybody else's (fail closed). Read-only.
    fn override_journal(&self, gpu: &GpuId) -> Option<OverrideJournal> {
        let (dir, trust) = self.store?;
        journal::load(dir, trust, gpu).ok().flatten()
    }

    /// Whether the firmware image held for a GPU proves, now, that the
    /// machine is at factory.
    fn proves_factory(&self, index: usize) -> bool {
        let gpu = &self.gpus[index];
        let backend: &dyn GpuBackend = gpu.backend.as_ref();
        let model = gpu.identity.pci.as_ref();
        ceiling::proves_factory(self.images, self.store, backend, &gpu.identity.id, model)
    }

    /// Judges the looks of one pass, key by key, and does what they come
    /// to: takes a baseline again, remembers that a key was seen clean, or
    /// forgets it. GPUs that share a key are judged together: every one of
    /// them must have read everything and found nothing. Returns whether
    /// the book changed.
    fn settle(&self, live: &mut Live, mut looks: Vec<Look>) -> bool {
        if looks.is_empty() {
            return false;
        }
        // Read once per pass, and only when a look needs it.
        let boot_session = (self.boot_session)();
        let mut changed = false;
        while let Some(first) = looks.first() {
            let key = first.key.clone();
            let (group, rest): (Vec<Look>, Vec<Look>) =
                looks.into_iter().partition(|look| look.key == key);
            looks = rest;
            let builds: Vec<&Built> = group.iter().map(|look| &look.built).collect();
            let proves = || group.iter().all(|look| self.proves_factory(look.index));
            let seen_clean_in = live.book.seen_clean_in(&key);
            let note = match retake::judge(&builds, seen_clean_in, boot_session, proves) {
                // Nothing new is known: what was said before still holds.
                Verdict::Unchanged => continue,
                Verdict::Modified => {
                    let forgotten = live.book.forget_clean(&key);
                    changed |= forgotten;
                    // Said when it happens, and it stands for as long as the
                    // modification is found: the log is written from the
                    // state, and may be written after a later look.
                    let said = live.look_notes[group[0].index].as_deref();
                    let again = forgotten || said == Some(retake::MODIFIED_AGAIN);
                    again.then(|| retake::MODIFIED_AGAIN.to_owned())
                }
                Verdict::Retake(proof) => {
                    if !live.book.retake(group[0].built.baseline.clone()) {
                        continue;
                    }
                    changed = true;
                    Some(retake::retaken(proof))
                }
                Verdict::FirstSeenClean(session) => {
                    live.book.see_clean(&key, session);
                    changed = true;
                    Some(retake::WAITING.to_owned())
                }
                Verdict::Waiting => Some(retake::WAITING.to_owned()),
                Verdict::RunUnknown => Some(retake::RUN_UNKNOWN.to_owned()),
            };
            for look in &group {
                live.look_notes[look.index].clone_from(&note);
            }
        }
        changed
    }
}

impl Engine {
    /// What a pass over the GPUs needs to know about this engine, asking
    /// only the GPUs `may_ask` names.
    fn lookout<'a>(&'a self, may_ask: &'a dyn Fn(&GpuId) -> bool) -> Lookout<'a> {
        Lookout {
            gpus: &self.gpus,
            journal_note: self.journal.hint.as_ref(),
            store: self.store.as_ref(),
            images: &self.images,
            boot_session: &self.boot_session,
            retakes: self.retakes,
            may_ask,
        }
    }

    /// Stores what the book holds and the baseline file lacks: complete
    /// baselines, a baseline that was taken again, and which run of Windows
    /// first saw a key clean. Without a folder, or in an engine that only
    /// reads, all of it stays in memory.
    fn store_pending(&self, live: &mut Live) {
        if !self.writes {
            return;
        }
        let Some((dir, trust)) = &self.store else { return };
        match start::store_unstored(&mut live.book, dir, trust) {
            Ok(_) => live.refresh_failures.clear(),
            Err(error) => live.refresh_failures = vec![error.to_string()],
        }
    }

    /// Keeps identities and baselines current, at most once per
    /// [`IDENTITY_RECHECK`].
    ///
    /// Driver and VBIOS versions are re-read. When a GPU's baseline key has
    /// changed (a driver update while running), the cached identity is
    /// updated and a baseline for the new key is built. A field the re-read
    /// could not provide keeps its old value, so a transient failure
    /// changes nothing.
    ///
    /// At most once per [`HELD_BACK_RETRY`], and at once after a firmware
    /// image was kept: a baseline that was held back because something
    /// could not be read is built again and replaces the one in memory; and
    /// a key whose baseline is untrusted is looked at again, to see whether
    /// a new baseline may be taken (see the module documentation). Whatever
    /// is complete and not yet stored is then stored; a store that failed
    /// earlier is tried again at the same pace, with the folder judged
    /// afresh each time. A stored baseline is never changed, and a trusted
    /// one is never built again or replaced.
    ///
    /// A GPU that the newest sampling pass left alone ("The idle GPU": it
    /// rests or is powered down) is not asked anything in it, unless it is
    /// `about`, the GPU the call that led here is about (a client's
    /// request, or work of this app's on that GPU): what it held is kept,
    /// and it is looked at again in the first pass after it is awake.
    fn refresh(&self, live: &mut Live, about: Option<&GpuId>) {
        // A closed engine builds nothing from what its backends answer now.
        if self.is_closed() {
            return;
        }
        let asked = std::mem::take(&mut live.look_now);
        if !asked && live.checked.is_some_and(|t| t.elapsed() < IDENTITY_RECHECK) {
            return;
        }
        live.checked = Some(Instant::now());
        let again = asked || live.rebuilt.is_none_or(|t| t.elapsed() >= HELD_BACK_RETRY);
        if again {
            live.rebuilt = Some(Instant::now());
        }
        let may_ask = |gpu: &GpuId| about == Some(gpu) || self.idle.may_ask(gpu);
        let changed = self.lookout(&may_ask).pass(live, Pass::Refresh { again });
        if changed || again {
            self.store_pending(live);
        }
    }

    /// Keeps identities and baselines current: re-reads driver and VBIOS
    /// versions, builds a baseline for a new driver, builds a held-back
    /// baseline again, takes an untrusted baseline again once the machine is
    /// shown to be back at factory, and stores what is complete. Reading an
    /// identity, a baseline or the report does this by itself; whoever runs
    /// the engine may call it from a timer as well, so that a baseline that
    /// was held back at start is completed and stored even when no client
    /// ever asks. Cheap to call often: it does nothing more than once in two
    /// seconds, and builds again at most every thirty. Read-only toward
    /// hardware.
    ///
    /// It asks the backends, so it can take as long as a vendor call does.
    /// Do not call it from the thread that watches the sampler.
    pub fn refresh_baselines(&self) {
        let mut live = self.live();
        self.refresh(&mut live, None);
    }

    /// The identity of a GPU as last re-read.
    pub fn identity(&self, gpu: &GpuId) -> Option<GpuIdentity> {
        let mut live = self.live();
        self.refresh(&mut live, Some(gpu));
        live.identities.iter().find(|i| &i.id == gpu).cloned()
    }

    /// The baseline recorded for a GPU's hardware, VBIOS and current driver:
    /// the current one of that key, with its notes. When an untrusted
    /// baseline was taken again, this is the new one; the untrusted one is
    /// kept behind it and is not handed out. It may be one that is held in
    /// memory only; see [`Engine::discovery_lines`] for where each baseline
    /// stands.
    pub fn baseline(&self, gpu: &GpuId) -> Option<Baseline> {
        let mut live = self.live();
        self.refresh(&mut live, Some(gpu));
        let identity = live.identities.iter().find(|i| &i.id == gpu)?;
        live.book.get(&BaselineKey::from_identity(identity)).cloned()
    }

    /// Why the newest attempt to store a baseline after start failed; empty
    /// when it worked or none was made. Plain sentences for the log.
    pub fn refresh_failures(&self) -> Vec<String> {
        self.live().refresh_failures.clone()
    }
}
