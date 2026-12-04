//! The power-ceiling side of the fake backend: what is in the GPU's driver
//! key, what map a firmware image gets, and how override values are
//! encoded. Nothing here touches hardware, the registry or a real firmware
//! image: the driver key is a list held in memory, which the backend's two
//! writing calls change, with faults on request ([`WriteFault`],
//! [`DeleteFault`], [`FakeCeiling::interfere_after_next_change`]).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gt_core::{
    GpuError, KeyEffect, MapError, MapField, MapPolicy, OverrideRecord, OverrideValue, PowerMap,
    PowerPolicyEntry, PowerPolicyRole, PowerPolicyUnit, PowerReading,
};

/// What the fake answers for an image it was not told about.
pub const UNKNOWN_IMAGE: &str = "the fake backend was not told about this image";

/// What a write to the fake key does wrong, when it is told to.
#[derive(Debug, Clone, PartialEq)]
pub enum WriteFault {
    /// The call fails and nothing is written.
    Fails(GpuError),
    /// The first `n` values are written and the call then fails, as a
    /// registry write can stop half way.
    FailsAfter(usize, GpuError),
    /// The call succeeds, but every value is stored with its last digit
    /// changed, so that it reads back differently.
    ReadsBackDifferently,
}

/// What a deletion from the fake key does wrong, when it is told to.
#[derive(Debug, Clone, PartialEq)]
pub enum DeleteFault {
    /// The call fails and nothing is deleted.
    Fails(GpuError),
    /// The call succeeds and nothing is deleted.
    Ignored,
}

/// A check the fake makes before every change of its key; it remembers
/// whether the check held. Tests use it to see that a journal is on disk
/// before the key changes.
pub type KeyCheck = Arc<dyn Fn() -> bool + Send + Sync>;

struct CeilingState {
    key: Vec<OverrideValue>,
    key_error: Option<GpuError>,
    write_fault: Option<WriteFault>,
    delete_fault: Option<DeleteFault>,
    interference: Option<Vec<OverrideValue>>,
    check: Option<KeyCheck>,
    checked: Vec<bool>,
    writes: Vec<Vec<OverrideValue>>,
    deletes: Vec<Vec<String>>,
    power: Option<PowerReading>,
    power_error: Option<GpuError>,
    maps: Vec<(Vec<u8>, Result<PowerMap, MapError>)>,
    other_images: Result<PowerMap, MapError>,
    handed: Vec<Vec<u8>>,
    key_reads: usize,
    encoding: Option<GpuError>,
    encoded: Vec<Vec<(u32, u32)>>,
    driver_image: Option<Result<Vec<u8>, GpuError>>,
    image_lookups: usize,
    image_reads: usize,
    arrive_with_read: Option<Vec<OverrideValue>>,
}

impl CeilingState {
    /// What somebody else does right after a change, when a test asked.
    fn interfere(&mut self) {
        for value in self.interference.take().unwrap_or_default() {
            upsert(&mut self.key, value);
        }
    }
}

/// The power-ceiling override as a [`super::Fake`] backend sees it: the
/// values in the GPU's driver key, and the map each firmware image gets.
/// Clones share one state, so a test keeps a handle to what it has handed
/// to an engine, changes the answers while the engine runs, and sees which
/// bytes the backend was handed and what it was asked to write.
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
            key: Vec::new(),
            key_error: None,
            write_fault: None,
            delete_fault: None,
            interference: None,
            check: None,
            checked: Vec::new(),
            writes: Vec::new(),
            deletes: Vec::new(),
            power: None,
            power_error: None,
            maps: Vec::new(),
            other_images: Err(MapError::NotThisGpu(UNKNOWN_IMAGE.to_owned())),
            handed: Vec::new(),
            key_reads: 0,
            encoding: None,
            encoded: Vec::new(),
            driver_image: None,
            image_lookups: 0,
            image_reads: 0,
            arrive_with_read: None,
        };
        Self { state: Arc::new(Mutex::new(state)) }
    }

    fn lock(&self) -> MutexGuard<'_, CeilingState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the values the key holds, as another tool would, and makes
    /// the key readable again.
    pub fn set_key_values(&self, values: Vec<OverrideValue>) {
        let mut state = self.lock();
        state.key = values;
        sort(&mut state.key);
        state.key_error = None;
    }

    /// Makes every read of the key fail with `error`, until values are set
    /// again. What the key holds stays as it is, and writes still change it.
    pub fn fail_key(&self, error: GpuError) {
        self.lock().key_error = Some(error);
    }

    /// What the key holds now, sorted by name, whether reads fail or not.
    /// Not counted as a read.
    pub fn key_now(&self) -> Vec<OverrideValue> {
        self.lock().key.clone()
    }

    /// Makes every write from now on go wrong as `fault` says, or, with
    /// `None`, work again.
    pub fn set_write_fault(&self, fault: Option<WriteFault>) {
        self.lock().write_fault = fault;
    }

    /// Makes every deletion from now on go wrong as `fault` says, or, with
    /// `None`, work again.
    pub fn set_delete_fault(&self, fault: Option<DeleteFault>) {
        self.lock().delete_fault = fault;
    }

    /// Somebody else puts `values` into the key (each in place of the value
    /// of its name) right after the next write or deletion, before anything
    /// can read the key again. Once.
    pub fn interfere_after_next_change(&self, values: Vec<OverrideValue>) {
        self.lock().interference = Some(values);
    }

    /// Makes the fake ask `check` before every change of its key, and
    /// remember the answer ([`FakeCeiling::checks`]). The change is made
    /// either way.
    pub fn check_before_change(&self, check: KeyCheck) {
        self.lock().check = Some(check);
    }

    /// The answers of the check before each change of the key, in order.
    pub fn checks(&self) -> Vec<bool> {
        self.lock().checked.clone()
    }

    /// Every list of values the backend was asked to write, in order.
    pub fn writes(&self) -> Vec<Vec<OverrideValue>> {
        self.lock().writes.clone()
    }

    /// Every list of names the backend was asked to delete, in order.
    pub fn deletes(&self) -> Vec<Vec<String>> {
        self.lock().deletes.clone()
    }

    /// Says what a read of the power side returns when the backend is given
    /// no power reading of its own (`Fake::power`); `None` is nothing. The
    /// driver's numbers can be changed this way between a write and the
    /// check after the next driver load, as a restart of Windows would.
    pub fn set_power(&self, power: Option<PowerReading>) {
        self.lock().power = power;
    }

    /// Makes every read of the power side fail with `error` (no policies,
    /// and the error beside them), or, with `None`, answer again.
    pub fn fail_power(&self, error: Option<GpuError>) {
        self.lock().power_error = error;
    }

    /// The maximum of the `total_board_power` policy as the driver reports
    /// it now ([`FakeCeiling::set_power`]); `None` while the power side
    /// does not answer or reports no such policy.
    pub fn board_max(&self) -> Option<i64> {
        let state = self.lock();
        if state.power_error.is_some() {
            return None;
        }
        let board = state.power.as_ref()?.policies.iter().find(|policy| {
            policy.role == PowerPolicyRole::TotalBoardPower
        })?;
        board.max_raw.map(i64::from)
    }

    pub(super) fn power(&self) -> Option<gt_core::Partial<PowerReading>> {
        let state = self.lock();
        if let Some(error) = &state.power_error {
            let mut failed = gt_core::Partial::complete(PowerReading::default());
            failed.push_error("power_policies", error.clone());
            return Some(failed);
        }
        state.power.clone().map(gt_core::Partial::complete)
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

    /// Makes every encoding of override values fail with `error` from now
    /// on, or, with `None`, encode again.
    pub fn refuse_encoding(&self, error: Option<GpuError>) {
        self.lock().encoding = error;
    }

    /// Every list of changes the backend was asked to encode, in order.
    pub fn encoded(&self) -> Vec<Vec<(u32, u32)>> {
        self.lock().encoded.clone()
    }

    pub(super) fn encode(
        &self,
        map: &PowerMap,
        changes: &[(u32, u32)],
    ) -> Result<Vec<OverrideValue>, GpuError> {
        let mut state = self.lock();
        state.encoded.push(changes.to_vec());
        if let Some(error) = &state.encoding {
            return Err(error.clone());
        }
        let version = fake_version_bytes(&map.firmware_version)?;
        let version_hex: String = version.iter().map(|byte| format!("{byte:02x}")).collect();
        let encode = |(number, &(offset, value)): (usize, &(u32, u32))| {
            let mut bytes = version.to_vec();
            bytes.extend(offset.to_le_bytes());
            bytes.push(4);
            bytes.extend(value.to_le_bytes());
            let data_hex = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            let record = OverrideRecord { version_hex: Some(version_hex.clone()), offset, value };
            let name = format!("romOverride{number:02X}");
            OverrideValue { name, data_hex, record: Some(record) }
        };
        Ok(changes.iter().enumerate().map(encode).collect())
    }

    pub(super) fn read_key(&self) -> Result<Vec<OverrideValue>, GpuError> {
        let mut state = self.lock();
        state.key_reads += 1;
        match &state.key_error {
            Some(error) => Err(error.clone()),
            None => Ok(state.key.clone()),
        }
    }

    /// Runs the check before a change of the key, when one is set. The
    /// lock is not held meanwhile: the check may read anything.
    fn run_check(&self) {
        let check = self.lock().check.clone();
        if let Some(check) = check {
            let held = check();
            self.lock().checked.push(held);
        }
    }

    /// The fake's `write_override_values`: changes the key held in memory,
    /// with the fault a test asked for.
    pub(super) fn write(&self, values: &[OverrideValue]) -> Result<(), GpuError> {
        self.run_check();
        let mut state = self.lock();
        state.writes.push(values.to_vec());
        let (count, failure, garble) = match state.write_fault.clone() {
            None => (values.len(), None, false),
            Some(WriteFault::Fails(error)) => (0, Some(error), false),
            Some(WriteFault::FailsAfter(n, error)) => (n.min(values.len()), Some(error), false),
            Some(WriteFault::ReadsBackDifferently) => (values.len(), None, true),
        };
        for value in &values[..count] {
            let mut stored = value.clone();
            if garble {
                stored.data_hex = changed_last_digit(&stored.data_hex);
            }
            upsert(&mut state.key, stored);
        }
        state.interfere();
        failure.map_or(Ok(()), Err)
    }

    /// The fake's `delete_override_values`: changes the key held in memory,
    /// with the fault a test asked for. A name that is not there is no
    /// error.
    pub(super) fn delete(&self, names: &[String]) -> Result<(), GpuError> {
        self.run_check();
        let mut state = self.lock();
        state.deletes.push(names.to_vec());
        match state.delete_fault.clone() {
            Some(DeleteFault::Fails(error)) => return Err(error),
            Some(DeleteFault::Ignored) => {}
            None => state.key.retain(|value| !names.contains(&value.name)),
        }
        state.interfere();
        Ok(())
    }

    /// Says what a read of the firmware image from the driver comes to from
    /// now on: `None` is a backend without such a read (the default; it
    /// answers as a backend that does not override the trait's calls), and
    /// `Some` the image the driver hands over, or why it does not.
    pub fn set_driver_image(&self, answer: Option<Result<Vec<u8>, GpuError>>) {
        self.lock().driver_image = answer;
    }

    /// Somebody else puts `values` into the key while the next read of the
    /// firmware image from the driver runs, so that they are there when the
    /// key is read again after it. Once.
    pub fn values_arrive_with_read(&self, values: Vec<OverrideValue>) {
        self.lock().arrive_with_read = Some(values);
    }

    /// How often the backend was asked whether it can read the firmware
    /// image at all (a lookup, no call into the driver).
    pub fn image_lookups(&self) -> usize {
        self.lock().image_lookups
    }

    /// How often the firmware image was read from the driver: the call that
    /// wakes a sleeping GPU.
    pub fn image_reads(&self) -> usize {
        self.lock().image_reads
    }

    pub(super) fn can_read_image(&self) -> Result<(), GpuError> {
        let mut state = self.lock();
        state.image_lookups += 1;
        match &state.driver_image {
            Some(_) => Ok(()),
            None => Err(GpuError::not_supported(gt_core::backend::IMAGE_READ_NOT_SUPPORTED)),
        }
    }

    pub(super) fn read_image(&self) -> Result<Vec<u8>, GpuError> {
        let mut state = self.lock();
        state.image_reads += 1;
        for value in state.arrive_with_read.take().unwrap_or_default() {
            upsert(&mut state.key, value);
        }
        match &state.driver_image {
            Some(answer) => answer.clone(),
            None => Err(GpuError::not_supported(gt_core::backend::IMAGE_READ_NOT_SUPPORTED)),
        }
    }

    pub(super) fn build_map(&self, image: &[u8]) -> Result<PowerMap, MapError> {
        let mut state = self.lock();
        state.handed.push(image.to_vec());
        let known = state.maps.iter().find(|(known, _)| known == image);
        known.map_or_else(|| state.other_images.clone(), |(_, answer)| answer.clone())
    }
}

fn sort(key: &mut [OverrideValue]) {
    key.sort_by(|a, b| a.name.cmp(&b.name));
}

/// Puts `value` into `key` in place of the value of its name.
fn upsert(key: &mut Vec<OverrideValue>, value: OverrideValue) {
    key.retain(|held| held.name != value.name);
    key.push(value);
    sort(key);
}

/// `hex` with its last digit changed.
fn changed_last_digit(hex: &str) -> String {
    let mut out: String = hex.chars().take(hex.chars().count().saturating_sub(1)).collect();
    out.push(if hex.ends_with('0') { '1' } else { '0' });
    out
}

/// The five version bytes the fake encodes for `version`: each part
/// between dots read as a hexadecimal byte, pair by pair, and zeros after
/// the last part (`95.06.25.00.4A` is `95 06 25 00 4a`, `1.0` is
/// `01 00 00 00 00`). More than five parts, or a part that is no byte, is
/// refused.
pub fn fake_version_bytes(version: &str) -> Result<[u8; 5], GpuError> {
    let refused = || {
        GpuError::other(format!(
            "the fake backend cannot encode for the firmware version `{version}`"
        ))
    };
    let mut bytes = [0u8; 5];
    let parts: Vec<&str> = version.split('.').collect();
    if parts.len() > bytes.len() {
        return Err(refused());
    }
    for (byte, part) in bytes.iter_mut().zip(parts) {
        *byte = u8::from_str_radix(part, 16).map_err(|_| refused())?;
    }
    Ok(bytes)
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

/// The power policies the driver reports for [`fake_map`]: the board power
/// at 5, 150 and 175 W with 150 W in force, and the core rail at 1 mA,
/// 189 A and 189 A.
pub fn fake_policies() -> PowerReading {
    let entry = |index, role, unit, (min, default, max)| PowerPolicyEntry {
        index,
        policy_type: 0,
        unit,
        min_raw: Some(min),
        default_raw: Some(default),
        max_raw: Some(max),
        current_raw: Some(default),
        channel: None,
        monitor_kind: None,
        monitor_id: None,
        role,
        placeholder: false,
    };
    let (board, rail) = (PowerPolicyRole::TotalBoardPower, PowerPolicyRole::CoreRail);
    PowerReading {
        policies: vec![
            entry(0, board, PowerPolicyUnit::Milliwatt, (5_000, 150_000, 175_000)),
            entry(1, rail, PowerPolicyUnit::Milliampere, (1, 189_000, 189_000)),
        ],
        ..PowerReading::default()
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
