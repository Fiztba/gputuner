//! Tests of `override remove --offline`: the elevation check before
//! anything else, that without `--yes` only the read-only look is made and
//! nothing is removed, what `--yes` passes on, and the texts. A fake machine
//! answers; nothing here reads or changes the registry or any folder.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use super::text::{ALL_SAYS, HEADING, NOTHING_CHANGED, OWN_SAYS, UNFINISHED, WITHOUT_SERVICE};
use super::{
    run, AdapterSeen, JournalSeen, JournalState, JournalSummary, Look, OfflineMachine, Outcome,
    Removal, Value,
};
use crate::source::CliError;

/// The data folder the fake names.
pub(crate) const DATA: &str = r"C:\Fake\ProgramData\GPUTuner2";

/// The bytes of the value this app wrote, in the fake.
const OWN_BYTES: &str = "950625004af4a3080004c0d40100";

/// A machine that answers from memory and notes what it was asked.
pub(crate) struct FakeMachine {
    pub elevated: Option<bool>,
    pub data_dir: Result<PathBuf, String>,
    pub look: Look,
    pub removal: Removal,
    /// What was asked, in order: `elevated`, `data_dir`, `look(<dir>)`,
    /// `remove(<dir>, all=<bool>)`.
    pub asked: RefCell<Vec<String>>,
}

/// A value, for the fakes.
fn value(name: &str, data_hex: &str) -> Value {
    Value { name: name.to_owned(), data_hex: data_hex.to_owned() }
}

/// One open journal of an RTX 4070 Laptop GPU (10de:2860) naming one
/// value, one closed one, one that cannot be read; two NVIDIA adapters of
/// that model, one of them with this app's value and another tool's, the
/// other with this app's name but other bytes.
pub(crate) fn sample_look() -> Look {
    let open = JournalSummary {
        gpu: "nvidia:2860:0".to_owned(),
        pci: Some((0x10de, 0x2860)),
        state: JournalState::Open,
        values: vec![value("romOverride00", OWN_BYTES)],
    };
    let closed = JournalSummary {
        gpu: "nvidia:2860:1".to_owned(),
        pci: Some((0x10de, 0x2860)),
        state: JournalState::Closed("removed".to_owned()),
        values: vec![value("romOverride01", "00")],
    };
    Look {
        journals: Ok(vec![
            JournalSeen { file: "override-a.json".to_owned(), read: Ok(Some(open)) },
            JournalSeen { file: "override-b.json".to_owned(), read: Ok(Some(closed)) },
            JournalSeen {
                file: "override-c.json".to_owned(),
                read: Err("it is not valid JSON".to_owned()),
            },
        ]),
        adapters: Ok(vec![
            AdapterSeen {
                subkey: "0001".to_owned(),
                matching_device_id: r"PCI\VEN_10DE&DEV_2860&SUBSYS_3FA817AA".to_owned(),
                driver_desc: "NVIDIA GeForce RTX 4070 Laptop GPU".to_owned(),
                values: vec![
                    value("romOverride00", &OWN_BYTES.to_uppercase()),
                    value("romOverride05", "0102"),
                ],
            },
            AdapterSeen {
                subkey: "0002".to_owned(),
                matching_device_id: r"pci\ven_10de&dev_2860&subsys_00000000".to_owned(),
                driver_desc: "NVIDIA GeForce RTX 4070 Laptop GPU".to_owned(),
                values: vec![value("romOverride00", "ffff")],
            },
        ]),
    }
}

impl FakeMachine {
    /// An elevated terminal on the sample machine, whose removal finishes.
    pub(crate) fn new() -> Self {
        Self {
            elevated: Some(true),
            data_dir: Ok(PathBuf::from(DATA)),
            look: sample_look(),
            removal: Removal {
                lines: vec![
                    "Deleted romOverride00 = 950625004af4a3080004c0d40100 in the driver key 0001 \
                     (NVIDIA GeForce RTX 4070 Laptop GPU)."
                        .to_owned(),
                    "Restart Windows: the graphics driver may still hold the values it loaded \
                     until it loads again."
                        .to_owned(),
                ],
                restart_needed: true,
                complete: true,
            },
            asked: RefCell::new(Vec::new()),
        }
    }

    fn note(&self, what: String) {
        self.asked.borrow_mut().push(what);
    }

    pub(crate) fn asked(&self) -> Vec<String> {
        self.asked.borrow().clone()
    }
}

impl OfflineMachine for FakeMachine {
    fn elevated(&self) -> Option<bool> {
        self.note("elevated".to_owned());
        self.elevated
    }

    fn data_dir(&self) -> Result<PathBuf, String> {
        self.note("data_dir".to_owned());
        self.data_dir.clone()
    }

    fn look(&self, data_dir: &Path) -> Look {
        self.note(format!("look({})", data_dir.display()));
        self.look.clone()
    }

    fn remove(&self, data_dir: &Path, all: bool) -> Removal {
        self.note(format!("remove({}, all={all})", data_dir.display()));
        self.removal.clone()
    }
}

fn outcome(machine: &FakeMachine, all: bool, delete: bool) -> Outcome {
    run(machine, all, delete).unwrap()
}

#[test]
fn a_terminal_that_is_not_elevated_is_refused_before_anything_is_read() {
    for elevated in [Some(false), None] {
        let machine = FakeMachine { elevated, ..FakeMachine::new() };
        for (all, delete) in [(false, false), (false, true), (true, true)] {
            let error = run(&machine, all, delete).unwrap_err();
            assert!(matches!(error, CliError::OfflineNeedsElevation), "{error:?}");
            assert_eq!(crate::failure_code(&error), 3);
            assert!(error.to_string().contains("needs an elevated administrator terminal"));
            assert!(error.to_string().contains("Nothing was read or changed"));
        }
        // Only the question; never the folder, the look or the removal.
        assert!(machine.asked().iter().all(|asked| asked == "elevated"), "{:?}", machine.asked());
    }
}

#[test]
fn without_yes_it_only_looks_and_removes_nothing() {
    for all in [false, true] {
        let machine = FakeMachine::new();
        let done = outcome(&machine, all, false);
        assert!(done.complete);
        assert_eq!(machine.asked(), ["elevated", "data_dir", &format!("look({DATA})")]);
        assert!(done.text.contains(NOTHING_CHANGED), "{}", done.text);
    }
}

#[test]
fn with_yes_it_removes_once_with_all_as_given() {
    for all in [false, true] {
        let machine = FakeMachine::new();
        let done = outcome(&machine, all, true);
        assert!(done.complete);
        assert_eq!(
            machine.asked(),
            ["elevated", "data_dir", &format!("remove({DATA}, all={all})")],
            "the look is not made: the removal reads for itself"
        );
    }
}

#[test]
fn a_data_folder_that_cannot_be_located_stops_it_before_anything_is_read() {
    let machine = FakeMachine { data_dir: Err("no known folder".to_owned()), ..FakeMachine::new() };
    let error = run(&machine, false, true).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the data folder cannot be located: no known folder. The command stops here, because \
         machine state is never read from another place"
    );
    assert_eq!(machine.asked(), ["elevated", "data_dir"]);
}

#[test]
fn the_preview_without_all_says_what_yes_deletes_and_what_stays() {
    let text = outcome(&FakeMachine::new(), false, false).text;
    let expected = format!(
        "{HEADING}
{WITHOUT_SERVICE}
{OWN_SAYS}
{NOTHING_CHANGED}

Data folder: {DATA}
Override journals:
  override-a.json: GPU nvidia:2860:0: open (its values may be in a key); it names 1 value
    romOverride00: bytes {OWN_BYTES}
  override-b.json: GPU nvidia:2860:1: closed (removed); nothing is deleted for it
  override-c.json: cannot be read (it is not valid JSON); nothing is deleted for it
NVIDIA adapters in the display class key:
  0001 NVIDIA GeForce RTX 4070 Laptop GPU (PCI\\VEN_10DE&DEV_2860&SUBSYS_3FA817AA): 2 override \
values
    romOverride00: bytes {}: GPUTuner's, as the journal of GPU nvidia:2860:0 says it was \
written; --yes deletes it
    romOverride05: bytes 0102: no journal names it as GPUTuner's with these bytes; it stays
  0002 NVIDIA GeForce RTX 4070 Laptop GPU (pci\\ven_10de&dev_2860&subsys_00000000): 1 override \
value
    romOverride00: bytes ffff: no journal names it as GPUTuner's with these bytes; it stays

--yes would delete 1 value, marked so above, and update its journal.
To delete them, run from this terminal:
  gputuner override remove --offline --yes
",
        OWN_BYTES.to_uppercase()
    );
    assert_eq!(text, expected);
}

#[test]
fn the_preview_with_all_says_plainly_that_another_tools_values_go_too() {
    let text = outcome(&FakeMachine::new(), true, false).text;
    assert!(text.starts_with(&format!("{HEADING}\n{WITHOUT_SERVICE}\n{ALL_SAYS}\n")), "{text}");
    assert!(ALL_SAYS.contains("every romOverride value of every NVIDIA adapter, another tool's"));
    assert!(ALL_SAYS.contains("saved to a file in the data folder"));
    for part in [
        "    romOverride00: bytes 950625004AF4A3080004C0D40100: GPUTuner's (the journal of GPU \
         nvidia:2860:0); --yes deletes it\n",
        "    romOverride05: bytes 0102: not GPUTuner's; with --all, --yes deletes it too\n",
        "    romOverride00: bytes ffff: not GPUTuner's; with --all, --yes deletes it too\n",
        "\n--yes would save 3 values, marked so above, to a file in the data folder, then delete \
         them, and update every open journal.\nTo delete them, run from this terminal:\n  gputuner \
         override remove --offline --all --yes\n",
    ] {
        assert!(text.contains(part), "{part:?} missing from:\n{text}");
    }
}

#[test]
fn a_preview_with_nothing_to_delete_offers_no_command() {
    let mut machine = FakeMachine::new();
    machine.look = Look { journals: Ok(Vec::new()), adapters: Ok(Vec::new()) };
    let text = outcome(&machine, false, false).text;
    assert!(text.ends_with(
        "Override journals: none\nNVIDIA adapters in the display class key: none\n\nThere is \
         nothing for --yes to delete now (no override values found).\n"
    ));
    assert!(!text.contains("--offline --yes"), "{text}");
    machine.look = Look {
        journals: Err("the folder is not trusted".to_owned()),
        adapters: Err("access denied".to_owned()),
    };
    let text = outcome(&machine, false, false).text;
    assert!(text.contains("\nOverride journals: cannot be read (the folder is not trusted)\n"));
    assert!(text.contains(
        "\nNVIDIA adapters in the display class key: cannot be read (access denied)\n"
    ));
}

#[test]
fn an_open_journal_without_pci_ids_matches_no_adapter() {
    let mut machine = FakeMachine::new();
    if let Ok(journals) = &mut machine.look.journals {
        if let Ok(Some(journal)) = &mut journals[0].read {
            journal.pci = None;
        }
    }
    let text = outcome(&machine, false, false).text;
    assert!(text.contains(
        "  override-a.json: GPU nvidia:2860:0: open, but it names no PCI ids, so no adapter can \
         be matched to it\n"
    ));
    assert!(text.contains("nothing for --yes to delete now (3 override values found)"), "{text}");
}

#[test]
fn a_journal_closed_as_removed_externally_shows_what_yes_deletes_of_it() {
    // The closed journal of the sample is one somebody else partly removed:
    // its core rail's value is gone, its board power's is in 0002 as written.
    let mut machine = FakeMachine::new();
    if let Ok(journals) = &mut machine.look.journals {
        if let Ok(Some(journal)) = &mut journals[1].read {
            journal.state = JournalState::PartlyRemoved;
            journal.values = vec![value("romOverride00", "ffff"), value("romOverride01", "00")];
        }
    }
    let text = outcome(&machine, false, false).text;
    for part in [
        "  override-b.json: GPU nvidia:2860:1: closed (removed externally): somebody else removed \
         or changed part of its override before; what of it is still in a key byte for byte as \
         written is still GPUTuner's own, and --yes deletes it; it names 2 values\n    \
         romOverride00: bytes ffff\n    romOverride01: bytes 00\n",
        "    romOverride00: bytes ffff: GPUTuner's, left of an override somebody else partly \
         removed, as the journal of GPU nvidia:2860:1 says it was written; --yes deletes it\n",
        "--yes would delete 2 values, marked so above, and update their journals.\n",
    ] {
        assert!(text.contains(part), "{part:?} missing from:\n{text}");
    }
    // Without PCI ids nothing can be matched to it.
    if let Ok(journals) = &mut machine.look.journals {
        if let Ok(Some(journal)) = &mut journals[1].read {
            journal.pci = None;
        }
    }
    let text = outcome(&machine, false, false).text;
    assert!(text.contains(
        "  override-b.json: GPU nvidia:2860:1: closed (removed externally), and it names no PCI \
         ids, so no adapter can be matched to it; nothing is deleted for it\n"
    ));
    assert!(text.contains("--yes would delete 1 value,"), "{text}");
}

#[test]
fn the_report_of_a_removal_is_printed_as_it_came() {
    let machine = FakeMachine::new();
    let done = outcome(&machine, false, true);
    let expected = format!(
        "{HEADING}
{WITHOUT_SERVICE}
{OWN_SAYS}

Data folder: {DATA}
{}
",
        machine.removal.lines.join("\n")
    );
    assert_eq!(done.text, expected);
    assert!(!done.text.contains(NOTHING_CHANGED));
}

#[test]
fn a_removal_that_did_not_finish_says_so_and_is_not_complete() {
    let mut machine = FakeMachine::new();
    machine.removal = Removal {
        lines: vec!["Nothing was deleted: the data folder does not pass its check.".to_owned()],
        restart_needed: false,
        complete: false,
    };
    let done = outcome(&machine, true, true);
    assert!(!done.complete);
    assert!(done.text.starts_with(&format!("{HEADING}\n{WITHOUT_SERVICE}\n{ALL_SAYS}\n")));
    assert!(done.text.ends_with(&format!(
        "Nothing was deleted: the data folder does not pass its check.\n\n{UNFINISHED}\n"
    )));
}
