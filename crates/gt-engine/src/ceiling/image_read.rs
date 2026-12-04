//! What decides whether the service may read the firmware image from the
//! driver, and the sentences it says when it may not ("The service reads the
//! firmware image itself" in `docs/ARCHITECTURE.md`). Pure: the engine reads
//! the key and works out the status; nothing here reads or writes anything.
//!
//! The driver's copy of the image carries whatever override values it
//! loaded with, so it is read only while nothing says that the driver may
//! hold any (rule 2): the key holds no `romOverride` value and could be read,
//! and the override's status is none of `written`, `on_trial`, `kept`,
//! `removal_pending`, `removed_externally` and `unknown`. The key is read
//! again after the image has come; an image that arrived beside values is
//! dropped ([`after_read`]).
//!
//! No sentence here names a client program or a button: each says what the
//! user can do, and every failure ends in the other way in, a file.

use gt_core::{OverrideStatus, OverrideValue};

// A sentence that says why the image is not read now is the reason alone:
// it reads the same before a read (the state's `image_read`) and as the
// refusal of one, and every client shows it after words that already say
// that the image was not, or cannot be, read.

/// The other way in, said at the end of every refusal and failure.
pub const AS_A_FILE: &str = "the image can be given as a file";

/// Why the image cannot be read from the driver for this GPU at all (step 1):
/// `why` is the backend's sentence. Pure.
pub fn cannot_read(why: &str) -> String {
    format!("the firmware image cannot be read from the driver for this GPU: {why}; {AS_A_FILE}")
}

/// Why a GPU whose PCI ids are not known gets no read: an image is kept per
/// model, and it has none. Pure.
pub fn no_model(gpu: &str) -> String {
    format!(
        "the firmware image cannot be read from the driver for {gpu}, because its PCI ids are not \
         known, so no image can be kept for its model"
    )
}

/// The names of the values in `key`, joined for a sentence.
fn names(key: &[OverrideValue]) -> String {
    let names: Vec<&str> = key.iter().map(|value| value.name.as_str()).collect();
    names.join(", ")
}

/// Why the image may not be read now (rule 2), from the key as it was read
/// (`Err` with why it could not be) and the override's status; `None` when
/// it may. The key comes first: values in it are the plainest reason, and
/// every status that stands in the way while values are there says the same
/// thing less directly. Pure.
pub fn refusal(status: OverrideStatus, key: &Result<Vec<OverrideValue>, String>) -> Option<String> {
    match key {
        Err(why) => {
            return Some(format!(
                "the GPU's driver key could not be read ({why}), so whether the driver holds \
                 override values is not known; {AS_A_FILE}"
            ))
        }
        Ok(values) if !values.is_empty() => {
            return Some(format!(
                "the GPU's driver key holds override values ({}), and the driver's copy of the \
                 image carries what it loaded from them. Remove the values and restart Windows, \
                 then ask again; or {AS_A_FILE}",
                names(values)
            ))
        }
        Ok(_) => {}
    }
    const REMOVE: &str = "Remove the override and restart Windows, then ask again";
    const RESTART: &str = "Restart Windows, then ask again";
    let (why, what_to_do) = match status {
        OverrideStatus::Written => (
            "GPUTuner's override is written to the driver key, and the driver may have loaded it",
            Some(REMOVE),
        ),
        OverrideStatus::OnTrial | OverrideStatus::Kept => (
            "GPUTuner's override is in force, and the driver's copy of the image carries it",
            Some(REMOVE),
        ),
        OverrideStatus::RemovalPending => (
            "override values were removed and the driver has not loaded since, so its copy of the \
             image may still carry them",
            Some(RESTART),
        ),
        OverrideStatus::RemovedExternally => (
            "the values GPUTuner wrote were removed or changed by somebody else, and what the \
             driver holds is not known",
            Some(RESTART),
        ),
        OverrideStatus::Unknown => {
            ("the override journal cannot be read, so what the driver holds is not known", None)
        }
        OverrideStatus::None
        | OverrideStatus::Ineffective
        | OverrideStatus::Unexpected
        | OverrideStatus::RemovedAtStart
        | OverrideStatus::IdentityChanged
        | OverrideStatus::RemovedInSafeMode
        | OverrideStatus::ReloadFailed => return None,
    };
    Some(match what_to_do {
        Some(what) => format!("{why}. {what}; or {AS_A_FILE}"),
        None => format!("{why}; {AS_A_FILE}"),
    })
}

/// Why an image the driver handed over is dropped: the key, read again after
/// the read, holds values or could not be read. `None` when it is still
/// empty. Pure.
pub fn after_read(key: &Result<Vec<OverrideValue>, String>) -> Option<String> {
    match key {
        Ok(values) if values.is_empty() => None,
        Ok(values) => Some(format!(
            "the firmware image read from the driver was dropped, because override values ({}) \
             were in the GPU's driver key when it came, so it may carry them. Nothing was kept; \
             remove the values and restart Windows, then ask again; or {AS_A_FILE}",
            names(values)
        )),
        Err(why) => Some(format!(
            "the firmware image read from the driver was dropped, because the GPU's driver key \
             could not be read again after it came ({why}), so whether it carries override values \
             is not known. Nothing was kept; {AS_A_FILE}"
        )),
    }
}

/// Why the driver did not hand the image over: `why` is the backend's
/// sentence. Pure.
pub fn failed(why: &str) -> String {
    format!(
        "the firmware image could not be read from the driver: {why}. Nothing was kept; {AS_A_FILE}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(name: &str) -> OverrideValue {
        OverrideValue { name: name.into(), data_hex: "00".repeat(14), record: None }
    }

    const ALL: [OverrideStatus; 13] = [
        OverrideStatus::None,
        OverrideStatus::Written,
        OverrideStatus::RemovalPending,
        OverrideStatus::OnTrial,
        OverrideStatus::Kept,
        OverrideStatus::Ineffective,
        OverrideStatus::Unexpected,
        OverrideStatus::RemovedAtStart,
        OverrideStatus::IdentityChanged,
        OverrideStatus::RemovedInSafeMode,
        OverrideStatus::RemovedExternally,
        OverrideStatus::ReloadFailed,
        OverrideStatus::Unknown,
    ];

    #[test]
    fn with_an_empty_key_only_the_statuses_that_may_hold_values_refuse() {
        let empty = Ok(Vec::new());
        let refusing = [
            OverrideStatus::Written,
            OverrideStatus::OnTrial,
            OverrideStatus::Kept,
            OverrideStatus::RemovalPending,
            OverrideStatus::RemovedExternally,
            OverrideStatus::Unknown,
        ];
        for status in ALL {
            let said = refusal(status, &empty);
            assert_eq!(said.is_some(), refusing.contains(&status), "{status:?}: {said:?}");
            if let Some(said) = said {
                assert!(said.ends_with(AS_A_FILE), "{said}");
                // No client program and no button is named.
                for word in ["gputuner override", "override image", "button", "click", "page"] {
                    assert!(!said.to_lowercase().contains(word), "{word}: {said}");
                }
            }
        }
    }

    #[test]
    fn each_refusal_is_its_own_sentence() {
        let empty = Ok(Vec::new());
        let said = |status| refusal(status, &empty).unwrap();
        assert_eq!(
            said(OverrideStatus::Written),
            "GPUTuner's override is \
             written to the driver key, and the driver may have loaded it. Remove the override and \
             restart Windows, then ask again; or the image can be given as a file"
        );
        assert_eq!(
            said(OverrideStatus::OnTrial),
            "GPUTuner's override is \
             in force, and the driver's copy of the image carries it. Remove the override and \
             restart Windows, then ask again; or the image can be given as a file"
        );
        assert_eq!(said(OverrideStatus::Kept), said(OverrideStatus::OnTrial));
        assert_eq!(
            said(OverrideStatus::RemovalPending),
            "override values were \
             removed and the driver has not loaded since, so its copy of the image may still carry \
             them. Restart Windows, then ask again; or the image can be given as a file"
        );
        assert_eq!(
            said(OverrideStatus::RemovedExternally),
            "the values GPUTuner \
             wrote were removed or changed by somebody else, and what the driver holds is not \
             known. Restart Windows, then ask again; or the image can be given as a file"
        );
        assert_eq!(
            said(OverrideStatus::Unknown),
            "the override journal \
             cannot be read, so what the driver holds is not known; the image can be given as a \
             file"
        );
    }

    #[test]
    fn values_in_the_key_or_a_key_that_cannot_be_read_refuse_whatever_the_status() {
        let held = Ok(vec![value("romOverride00"), value("romOverride01")]);
        let unread: Result<Vec<OverrideValue>, String> = Err("access denied".into());
        for status in ALL {
            let said = refusal(status, &held).unwrap();
            assert_eq!(
                said,
                "the GPU's driver \
                 key holds override values (romOverride00, romOverride01), and the driver's copy \
                 of the image carries what it loaded from them. Remove the values and restart \
                 Windows, then ask again; or the image can be given as a file"
            );
            let said = refusal(status, &unread).unwrap();
            assert_eq!(
                said,
                "the GPU's driver \
                 key could not be read (access denied), so whether the driver holds override \
                 values is not known; the image can be given as a file"
            );
        }
    }

    #[test]
    fn an_image_that_came_beside_values_is_dropped_with_a_sentence() {
        assert_eq!(after_read(&Ok(Vec::new())), None);
        assert_eq!(
            after_read(&Ok(vec![value("romOverride00")])).unwrap(),
            "the firmware image read from the driver was dropped, because override values \
             (romOverride00) were in the GPU's driver key when it came, so it may carry them. \
             Nothing was kept; remove the values and restart Windows, then ask again; or the image \
             can be given as a file"
        );
        let unread = after_read(&Err("gone".into())).unwrap();
        assert!(unread.contains("could not be read again after it came (gone)"), "{unread}");
        assert!(unread.ends_with(AS_A_FILE), "{unread}");
    }

    #[test]
    fn a_failure_and_a_backend_without_the_read_end_in_the_file() {
        assert_eq!(
            failed("NVAPI failed with vendor status -5"),
            "the firmware image could not be read from the driver: NVAPI failed with vendor status \
             -5. Nothing was kept; the image can be given as a file"
        );
        assert_eq!(
            cannot_read("not supported on this hardware: x"),
            "the firmware image cannot be read from the driver for this GPU: not supported on this \
             hardware: x; the image can be given as a file"
        );
        assert!(no_model("g0").contains("its PCI ids are not known"));
    }
}
