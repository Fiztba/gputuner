//! What the CPU package draws, from Windows' own energy meter.
//!
//! Windows keeps a performance counter set named "Energy Meter" on machines
//! whose processor reports its energy use; on the development laptop it has
//! the instances `rapl_package0_pkg` (the package), `rapl_package0_pp0` (the
//! cores) and two that read nothing. It is read like any performance counter,
//! needs no rights and no driver of this app's, and nothing here writes
//! (`docs/ARCHITECTURE.md`, "The CPU's lever").
//!
//! The counter read is `Power`. Its own description, as Windows gives it on
//! the development laptop, says that it "measures average power over each
//! sampling interval in milliwatts", and its type is an average over the
//! interval between two collections. So it is read in milliwatts, with the
//! counter's display scale switched off (it would otherwise be applied by the
//! formatting), and the first collection after opening gives no reading.
//!
//! Which instances are a package is decided by [`is_package_instance`]; the
//! rule is pure so that it can be tested on made-up lists, and so is the sum
//! of one reading ([`sum_packages`]).

mod query;

use query::Query;

/// The counter set's English name, which Windows accepts on a Windows in any
/// language.
pub const COUNTER_SET: &str = "Energy Meter";

/// The largest draw accepted from one package, in milliwatts. An input
/// sanity bound, not a hardware value: no processor package sold today
/// draws a kilowatt (the largest server parts are rated at about half of
/// that), so anything above it is a broken reading and becomes `None`.
pub const PACKAGE_SANITY_LIMIT_MW: u32 = 1_000_000;

/// True when the counter instance `name` is a CPU package's draw.
///
/// The rule, in any letter case: the name is made of letters, digits and
/// underscores only; its last part is `pkg`; and one part before it is
/// `package` followed by the package's number. So `rapl_package0_pkg` and
/// `RAPL_Package1_PKG` are packages; `rapl_package0_pp0` (the cores),
/// `rapl_package0_pp1`, `rapl_package0_dram` and `_Total` are not. `_Total`
/// is never counted, whatever it holds: the packages are summed here.
pub fn is_package_instance(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower == "_total" || !lower.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return false;
    }
    let parts: Vec<&str> = lower.split('_').collect();
    let Some((last, before)) = parts.split_last() else { return false };
    *last == "pkg"
        && before.iter().any(|part| {
            part.strip_prefix("package")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
}

/// The package instances among `names`, in the order given, each once (a
/// name that differs only in letter case is the same instance).
pub fn package_instances<'a, I>(names: I) -> Vec<String>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut found: Vec<String> = Vec::new();
    for name in names {
        let name = name.trim();
        if is_package_instance(name) && !found.iter().any(|f| f.eq_ignore_ascii_case(name)) {
            found.push(name.to_owned());
        }
    }
    found
}

/// One package's reading in whole milliwatts, or `None` when it is not a
/// reading: not a finite number, negative, zero (the package that runs this
/// very code cannot draw nothing, and zero is what this meter shows for a
/// channel it does not fill), or above [`PACKAGE_SANITY_LIMIT_MW`].
pub fn package_reading_mw(value: f64) -> Option<u32> {
    if !value.is_finite() || value <= 0.0 || value > f64::from(PACKAGE_SANITY_LIMIT_MW) {
        return None;
    }
    // In range: 0 < value <= 1e6, so the rounded value fits a u32.
    let rounded = value.round();
    (rounded >= 1.0).then(|| rounded as u32)
}

/// The packages' draw summed, in milliwatts. `None` when there is no package
/// at all, or when any one package's reading is missing or not a reading
/// ([`package_reading_mw`]): a sum over some of the packages would be a
/// number that is too low, not a reading.
pub fn sum_packages<I>(readings: I) -> Option<u32>
where
    I: IntoIterator<Item = Option<f64>>,
{
    let mut total: Option<u32> = None;
    for reading in readings {
        let mw = package_reading_mw(reading?)?;
        total = Some(total.unwrap_or(0).checked_add(mw)?);
    }
    total
}

/// The reason, in a sentence, when none of the counter set's instances is a
/// package. `instances` are the names it does list.
pub fn no_package_reason(instances: &[String]) -> String {
    if instances.is_empty() {
        format!("Windows' \"{COUNTER_SET}\" performance counters list no instance at all, so no CPU package's draw can be read")
    } else {
        format!(
            "none of the instances of Windows' \"{COUNTER_SET}\" performance counters is a CPU \
             package (it lists {}), so the CPU package's draw cannot be read",
            instances.join(", ")
        )
    }
}

/// An open reading of the CPU packages' draw.
pub struct EnergyMeter {
    query: Query,
    /// The package instances, as the counter set named them at opening.
    packages: Vec<String>,
    /// Whether a collection has been made since opening, so that the next
    /// one has an interval to average over.
    primed: bool,
}

impl EnergyMeter {
    /// Opens the counters of every CPU package's draw.
    ///
    /// An error is the reason, in a sentence, why this machine gives none:
    /// it has no such counter set, or none of its instances is a package.
    /// Only reads; needs no rights.
    pub fn open() -> Result<Self, String> {
        let names = query::instance_names()?;
        let packages = package_instances(names.iter().map(String::as_str));
        if packages.is_empty() {
            return Err(no_package_reason(&names));
        }
        let query = Query::open(&packages)?;
        Ok(Self { query, packages, primed: false })
    }

    /// The package instances this meter reads, as the counter set named them.
    pub fn packages(&self) -> &[String] {
        &self.packages
    }

    /// What the CPU packages draw now, in milliwatts, summed over the
    /// packages. `None` when this reading could not be made: the first one
    /// after opening has nothing to compare with, and a counter can fail.
    /// A reading is never a number from before: each one is a fresh
    /// collection, averaged over the time since the one before it.
    pub fn package_power_mw(&mut self) -> Option<u32> {
        let collected = self.query.collect();
        if !collected {
            return None;
        }
        if !self.primed {
            self.primed = true;
            return None;
        }
        sum_packages(self.query.values())
    }
}

#[cfg(test)]
mod tests;
