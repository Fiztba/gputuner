//! The power-ceiling side of the fake backend: what is in the GPU's driver
//! key, and what map a firmware image gets. Nothing here touches hardware,
//! the registry or a real firmware image.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gt_core::{
    GpuError, KeyEffect, MapError, MapField, MapPolicy, OverrideRecord, OverrideValue, PowerMap,
    PowerPolicyRole, PowerPolicyUnit,
};

/// What the fake answers for an image it was not told about.
pub const UNKNOWN_IMAGE: &str = "the fake backend was not told about this image";

struct CeilingState {
    key: Result<Vec<OverrideValue>, GpuError>,
    maps: Vec<(Vec<u8>, Result<PowerMap, MapError>)>,
    other_images: Result<PowerMap, MapError>,
    handed: Vec<Vec<u8>>,
    key_reads: usize,
}

/// The power-ceiling override as a [`super::Fake`] backend sees it: the
/// values in the GPU's driver key, and the map each firmware image gets.
/// Clones share one state, so a test keeps a handle to what it has handed
/// to an engine, changes the answers while the engine runs, and sees which
/// bytes the backend was handed.
#[derive(Clone)]
pub struct FakeCeiling {
    state: Arc<Mutex<CeilingState>>,
}

impl Default for FakeCeiling {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeCeiling {
    /// A key that holds no override value, and a backend to which no image
    /// is this GPU's ([`MapError::NotThisGpu`] with [`UNKNOWN_IMAGE`]) until
    /// it is told otherwise.
    pub fn new() -> Self {
        let state = CeilingState {
            key: Ok(Vec::new()),
            maps: Vec::new(),
            other_images: Err(MapError::NotThisGpu(UNKNOWN_IMAGE.to_owned())),
            handed: Vec::new(),
            key_reads: 0,
        };
        Self { state: Arc::new(Mutex::new(state)) }
    }

    fn lock(&self) -> MutexGuard<'_, CeilingState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the values the key holds, as another tool would.
    pub fn set_key_values(&self, values: Vec<OverrideValue>) {
        self.lock().key = Ok(values);
    }

    /// Makes every read of the key fail with `error`, until values are set
    /// again.
    pub fn fail_key(&self, error: GpuError) {
        self.lock().key = Err(error);
    }

    /// Says what building the map of exactly `image` comes to from now on:
    /// a map, or why there is none.
    pub fn set_map(&self, image: &[u8], answer: Result<PowerMap, MapError>) {
        let mut state = self.lock();
        state.maps.retain(|(known, _)| known != image);
        state.maps.push((image.to_vec(), answer));
    }

    /// Says what building the map of every image the fake was not told
    /// about comes to.
    pub fn set_map_for_other_images(&self, answer: Result<PowerMap, MapError>) {
        self.lock().other_images = answer;
    }

    /// Every image the backend was handed to build a map from, in order,
    /// byte for byte, whatever came of it.
    pub fn handed(&self) -> Vec<Vec<u8>> {
        self.lock().handed.clone()
    }

    /// How often the key has been read.
    pub fn key_reads(&self) -> usize {
        self.lock().key_reads
    }

    pub(super) fn read_key(&self) -> Result<Vec<OverrideValue>, GpuError> {
        let mut state = self.lock();
        state.key_reads += 1;
        state.key.clone()
    }

    pub(super) fn build_map(&self, image: &[u8]) -> Result<PowerMap, MapError> {
        let mut state = self.lock();
        state.handed.push(image.to_vec());
        let known = state.maps.iter().find(|(known, _)| known == image);
        known.map_or_else(|| state.other_images.clone(), |(_, answer)| answer.clone())
    }
}

/// A map with two policies, built in a test's memory: board power (5, 150
/// and 175 W) and the core rail (189 A). Nothing is in the key and every
/// field is confirmed, so it proves factory. Change its fields to make one
/// that does not.
pub fn fake_map() -> PowerMap {
    let field = |offset, factory| MapField { offset, factory, confirmed: true };
    PowerMap {
        firmware_version: "1.0".into(),
        table_offset: 0x1000,
        entry_bytes: 64,
        entries: 4,
        field_position: 2,
        policies: vec![
            MapPolicy {
                index: 0,
                role: PowerPolicyRole::TotalBoardPower,
                unit: PowerPolicyUnit::Milliwatt,
                min: field(0x1002, 5_000),
                default: field(0x1006, 150_000),
                max: field(0x100A, 175_000),
            },
            MapPolicy {
                index: 1,
                role: PowerPolicyRole::CoreRail,
                unit: PowerPolicyUnit::Milliampere,
                min: field(0x1042, 1),
                default: field(0x1046, 189_000),
                max: field(0x104A, 189_000),
            },
        ],
        key_effect: KeyEffect::NoValues,
    }
}

/// [`fake_map`] with two more current policies: the board input current
/// (12.434 A, from 1 A) and the memory rail (30 A, from 1 A). Every field is
/// confirmed.
pub fn fake_current_map() -> PowerMap {
    let field = |offset, factory| MapField { offset, factory, confirmed: true };
    let mut map = fake_map();
    let policy = |index: u32, role, base: u32, max| MapPolicy {
        index,
        role,
        unit: PowerPolicyUnit::Milliampere,
        min: field(base + 2, 1_000),
        default: field(base + 6, max),
        max: field(base + 10, max),
    };
    map.policies.push(policy(2, PowerPolicyRole::BoardInputCurrent, 0x1080, 12_434));
    map.policies.push(policy(3, PowerPolicyRole::MemoryRail, 0x10C0, 30_000));
    map
}

/// A value in the key, in the form this build knows, that puts `value` at
/// `offset` for any firmware version.
pub fn fake_key_value(name: &str, offset: u32, value: u32) -> OverrideValue {
    let mut bytes = vec![0u8; 5];
    bytes.extend(offset.to_le_bytes());
    bytes.push(4);
    bytes.extend(value.to_le_bytes());
    let data_hex = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let record = OverrideRecord { version_hex: None, offset, value };
    OverrideValue { name: name.to_owned(), data_hex, record: Some(record) }
}
