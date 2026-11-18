use super::*;
use crate::baseline_store::build_baseline;
use crate::testing::{identity, Fake};
use gt_core::baseline::ModificationKind;
use gt_core::{ExternalModification, GpuError};

const MONDAY: u64 = 134_072_352_000_000_123;
const TUESDAY: u64 = 134_073_216_000_000_456;

fn built(driver: &str, at: u64, fake: &Fake) -> Built {
    build_baseline(fake, &identity("g0", 0x10de, driver), None, None, at)
}

fn failing() -> Fake {
    Fake { limits_error: Some(GpuError::DeviceNotFound), ..Fake::default() }
}

/// A backend that finds override values in the key.
fn modified() -> Fake {
    let found = ExternalModification {
        kind: ModificationKind::RomOverridePresent,
        description: "override values are in the key".into(),
        evidence: "2 value(s)".into(),
    };
    Fake { modifications: vec![found], ..Fake::default() }
}

fn clean(driver: &str, at: u64) -> Baseline {
    built(driver, at, &Fake::default()).baseline
}

fn untrusted(driver: &str, at: u64) -> Baseline {
    let baseline = built(driver, at, &modified()).baseline;
    assert!(!baseline.is_trusted());
    baseline
}

fn file_of(baselines: Vec<Baseline>) -> StoredBaselines {
    StoredBaselines { baselines, seen_clean: Vec::new() }
}

/// What the baseline file would hold if it were empty and this book were
/// stored now.
fn would_store(book: &Book) -> StoredBaselines {
    let mut file = StoredBaselines::default();
    book.merge_into(&mut file);
    file
}

/// Stores the book as the engine does: merge into the file, then take the
/// file as the record.
fn store(book: &mut Book, file: &mut StoredBaselines) -> bool {
    let changed = book.merge_into(file);
    book.mark_stored(file);
    changed
}

#[test]
fn a_held_back_baseline_is_replaced_until_one_is_complete() {
    let mut book = Book::default();
    let first = built("1", 10, &failing());
    let key = first.baseline.key.clone();
    book.offer(first);
    assert!(matches!(book.kept(&key), Some(Kept::HeldBack(reason)) if reason.contains("limits")));
    assert_eq!(book.get(&key).unwrap().recorded_at_unix_s, 10);
    assert!(!book.has_unstored(), "a held-back baseline is never offered for storing");
    assert!(would_store(&book).baselines.is_empty());
    // Still failing: the newer build takes its place.
    book.offer(built("1", 20, &failing()));
    assert_eq!(book.get(&key).unwrap().recorded_at_unix_s, 20);
    // Complete at last: it stays from now on and waits to be stored.
    book.offer(built("1", 30, &Fake::default()));
    assert_eq!(book.kept(&key), Some(&Kept::Memory));
    book.offer(built("1", 40, &Fake::default()));
    book.offer(built("1", 50, &failing()));
    assert_eq!(book.get(&key).unwrap().recorded_at_unix_s, 30);
    assert!(book.has_unstored());
    assert_eq!(would_store(&book).baselines.len(), 1);
    assert_eq!(book.len(), 1);
    assert!(book.behind(&key).is_empty());
}

#[test]
fn the_stored_record_wins_over_what_is_in_memory() {
    let on_disk = clean("1", 5);
    let mut book = Book::default();
    book.offer(built("1", 30, &Fake::default()));
    book.offer(built("2", 31, &Fake::default()));
    // Another start stored driver 1 first; this engine stores driver 2.
    let mut file = file_of(vec![on_disk.clone()]);
    assert!(store(&mut book, &mut file), "driver 2 is new to the file");
    let newer = clean("2", 31);
    assert_eq!(file.baselines, [on_disk.clone(), newer.clone()]);
    assert_eq!(book.get(&on_disk.key), Some(&on_disk));
    assert_eq!(book.get(&newer.key), Some(&newer));
    assert_eq!(book.kept(&on_disk.key), Some(&Kept::Stored));
    assert!(!book.has_unstored());
    assert_eq!(book.len(), 2);
    // Nothing replaces a stored baseline afterwards.
    book.offer(built("1", 99, &Fake::default()));
    book.offer(built("1", 99, &failing()));
    book.offer(built("1", 99, &modified()));
    assert_eq!(book.get(&on_disk.key), Some(&on_disk));
    // A held-back baseline gives way to the file's as well.
    let mut book = Book::default();
    book.offer(built("1", 30, &failing()));
    book.mark_stored(&file);
    assert_eq!(book.get(&on_disk.key), Some(&on_disk));
    assert_eq!(book.kept(&on_disk.key), Some(&Kept::Stored));
}

#[test]
fn for_a_key_the_first_trusted_baseline_is_current_otherwise_the_first() {
    let (first, second) = (untrusted("1", 1), untrusted("1", 2));
    let (trusted, later) = (clean("1", 3), clean("1", 4));
    let other = clean("2", 5);
    let key = first.key.clone();
    assert_eq!(key, trusted.key);

    // No trusted one: the first is current, as "the first wins" always had it.
    let book = Book::from_stored(&file_of(vec![first.clone(), second.clone(), other.clone()]));
    assert_eq!(book.get(&key), Some(&first));
    assert_eq!(book.behind(&key), [&second]);
    assert_eq!(book.len(), 3);
    // A trusted one behind an untrusted one is current, and the first of
    // several trusted ones is.
    let all = vec![first.clone(), second.clone(), trusted.clone(), later.clone()];
    let book = Book::from_stored(&file_of(all.clone()));
    assert_eq!(book.get(&key), Some(&trusted));
    assert_eq!(book.behind(&key), [&first, &second, &later]);
    assert_eq!(book.kept(&key), Some(&Kept::Stored));
    // A trusted one in front stays current whatever follows it.
    let book = Book::from_stored(&file_of(vec![trusted.clone(), first.clone()]));
    assert_eq!(book.get(&key), Some(&trusted));
    assert_eq!(book.behind(&key), [&first]);
    // One baseline per key, as every file before held: it is the current one.
    let book = Book::from_stored(&file_of(vec![first.clone(), other.clone()]));
    assert_eq!(book.get(&key), Some(&first));
    assert_eq!(book.get(&other.key), Some(&other));
    assert!(book.behind(&key).is_empty() && book.behind(&other.key).is_empty());
    // The same rule for baselines that are taken as given, in memory.
    let memory = Book::from_memory(all);
    assert_eq!(memory.get(&key), Some(&trusted));
    assert_eq!(memory.kept(&key), Some(&Kept::Memory));
    assert_eq!(memory.len(), 4);
    assert!(Book::default().get(&key).is_none() && Book::default().kept(&key).is_none());
}

#[test]
fn an_untrusted_baseline_is_taken_again_and_kept_behind_the_new_one() {
    let (old, new) = (untrusted("1", 10), clean("1", 20));
    let key = old.key.clone();
    // Nothing is held for the key: that is not a retake.
    let mut book = Book::default();
    assert!(!book.retake(new.clone()));
    assert_eq!(book.len(), 0);
    // A baseline that was held back, untrusted or not, is replaced by an
    // offer and never retaken: it is no record to keep behind another.
    let unread = Fake { limits_error: Some(GpuError::DeviceNotFound), ..modified() };
    book.offer(built("1", 5, &unread));
    assert!(matches!(book.kept(&key), Some(Kept::HeldBack(_))));
    assert!(!book.get(&key).unwrap().is_trusted());
    assert!(!book.retake(new.clone()));
    assert_eq!(book.len(), 1);
    book.offer(built("1", 6, &Fake::default()));
    assert_eq!(book.get(&key), Some(&clean("1", 6)));
    assert_eq!(book.len(), 1);

    let mut book = Book::from_stored(&file_of(vec![old.clone()]));
    book.see_clean(&key, MONDAY);
    // An untrusted baseline takes nothing's place.
    assert!(!book.retake(untrusted("1", 15)));
    // Another key is not a retake either.
    assert!(!book.retake(clean("2", 15)));
    assert_eq!(book.len(), 1);

    assert!(book.retake(new.clone()));
    assert_eq!(book.get(&key), Some(&new));
    assert_eq!(book.kept(&key), Some(&Kept::Memory));
    assert_eq!(book.behind(&key), [&old], "the untrusted one is kept");
    // What the wait was for has happened.
    assert_eq!(book.seen_clean_in(&key), None);
    assert!(book.has_unstored());

    // A trusted baseline is never replaced: not by a retake, not by an
    // offer, whatever the later one found.
    assert!(!book.retake(clean("1", 30)));
    book.offer(built("1", 40, &Fake::default()));
    book.offer(built("1", 50, &modified()));
    assert_eq!(book.get(&key), Some(&new));
    assert_eq!(book.len(), 2);
}

#[test]
fn a_retaken_baseline_is_written_behind_the_untrusted_one_which_is_written_back() {
    let (old, new, other) = (untrusted("1", 10), clean("1", 20), clean("2", 5));
    let key = old.key.clone();
    let mut file = file_of(vec![old.clone(), other.clone()]);
    let mut book = Book::from_stored(&file);
    assert!(book.retake(new.clone()));
    assert!(store(&mut book, &mut file));
    assert_eq!(file.baselines, [old.clone(), other.clone(), new.clone()]);
    assert_eq!(book.get(&key), Some(&new));
    assert_eq!(book.kept(&key), Some(&Kept::Stored));
    assert_eq!(book.behind(&key), [&old]);
    assert!(!book.has_unstored());
    // A book read from that file comes to the same.
    let again = Book::from_stored(&file);
    assert_eq!(again.get(&key), Some(&new));
    assert_eq!(again.behind(&key), [&old]);
    // Storing again changes nothing.
    assert!(!store(&mut book, &mut file));
    assert_eq!(file.baselines.len(), 3);

    // The untrusted one was only in memory: both are stored, in order.
    let mut book = Book::default();
    book.offer(built("1", 10, &modified()));
    assert!(book.retake(new.clone()));
    assert_eq!(would_store(&book).baselines, [old.clone(), new.clone()]);
}

#[test]
fn the_file_never_gets_a_second_baseline_for_a_key_except_as_a_retake() {
    let (old, new) = (untrusted("1", 10), clean("1", 20));
    let key = old.key.clone();
    // This book never saw the untrusted baseline (it could not read the
    // file when it started) and built a clean one. That is not a retake:
    // nobody decided that the machine is back at factory. The stored record
    // wins.
    let mut book = Book::default();
    book.offer(built("1", 20, &Fake::default()));
    let mut file = file_of(vec![old.clone()]);
    assert!(!store(&mut book, &mut file));
    assert_eq!(file.baselines, [old.clone()]);
    assert_eq!(book.get(&key), Some(&old));
    assert_eq!(book.len(), 1);

    // Another engine took the baseline again first: its trusted one stays
    // the record, and this book's is dropped.
    let theirs = clean("1", 15);
    let mut book = Book::from_stored(&file_of(vec![old.clone()]));
    assert!(book.retake(new.clone()));
    let mut file = file_of(vec![old.clone(), theirs.clone()]);
    assert!(!store(&mut book, &mut file));
    assert_eq!(file.baselines, [old.clone(), theirs.clone()]);
    assert_eq!(book.get(&key), Some(&theirs));
    assert_eq!(book.behind(&key), [&old]);
    assert_eq!(book.len(), 2);

    // A trusted baseline in the file is never followed by a later one.
    let mut book = Book::default();
    book.offer(built("1", 30, &modified()));
    let mut file = file_of(vec![new.clone()]);
    assert!(!store(&mut book, &mut file));
    assert_eq!(file.baselines, [new.clone()]);
    assert_eq!(book.get(&key), Some(&new));
}

#[test]
fn the_run_that_first_saw_a_key_clean_is_remembered_until_it_is_forgotten() {
    let old = untrusted("1", 10);
    let key = old.key.clone();
    let mut file = file_of(vec![old.clone()]);
    let mut book = Book::from_stored(&file);
    assert_eq!(book.seen_clean_in(&key), None);
    assert!(!book.has_unstored());
    assert!(!book.forget_clean(&key), "nothing to forget");
    assert!(!book.has_unstored());

    book.see_clean(&key, MONDAY);
    assert_eq!(book.seen_clean_in(&key), Some(MONDAY));
    assert!(book.has_unstored(), "the file does not know yet");
    // The first run counts: a later sighting does not move it.
    book.see_clean(&key, TUESDAY);
    assert_eq!(book.seen_clean_in(&key), Some(MONDAY));
    assert!(store(&mut book, &mut file));
    assert_eq!(file.seen_clean_in(&key), Some(MONDAY));
    assert!(!book.has_unstored());
    assert!(!store(&mut book, &mut file), "stored once");
    // A book read from the file knows it.
    assert_eq!(Book::from_stored(&file).seen_clean_in(&key), Some(MONDAY));

    // A modification came back: forgotten, in the book and then in the file.
    assert!(book.forget_clean(&key));
    assert_eq!(book.seen_clean_in(&key), None);
    assert!(book.has_unstored());
    assert!(store(&mut book, &mut file));
    assert_eq!(file.seen_clean_in(&key), None);
    assert!(file.seen_clean.is_empty());
}

#[test]
fn a_book_that_is_behind_the_file_does_not_undo_another_engines_sighting() {
    let (old, other) = (untrusted("1", 10), untrusted("2", 11));
    let (key, other_key) = (old.key.clone(), other.key.clone());
    let mut file = file_of(vec![old.clone(), other.clone()]);
    // Two engines read the file; the first sees driver 1 clean and stores it.
    let mut first = Book::from_stored(&file);
    let mut second = Book::from_stored(&file);
    first.see_clean(&key, MONDAY);
    assert!(store(&mut first, &mut file));
    // The second, which never heard of that, sees driver 2 clean.
    second.see_clean(&other_key, MONDAY);
    assert!(store(&mut second, &mut file));
    assert_eq!(file.seen_clean_in(&key), Some(MONDAY), "left alone");
    assert_eq!(file.seen_clean_in(&other_key), Some(MONDAY));
    // And having stored, it knows what the file knows.
    assert_eq!(second.seen_clean_in(&key), Some(MONDAY));

    // A book that still waits for a key another engine has taken again in
    // the meantime: nothing waits for a key with a trusted baseline. Its
    // sighting is not written, and the file's record is what it holds.
    let taken = clean("1", 20);
    let mut behind = Book::from_stored(&file_of(vec![old.clone()]));
    behind.see_clean(&key, TUESDAY);
    let mut ahead = file_of(vec![old.clone(), taken.clone()]);
    assert!(!store(&mut behind, &mut ahead), "nothing to write");
    assert!(ahead.seen_clean.is_empty());
    assert_eq!(behind.get(&key), Some(&taken));
    assert_eq!(behind.seen_clean_in(&key), None);
    assert!(!behind.has_unstored());

    // A sighting for a baseline that is not stored yet travels with it.
    let mut book = Book::default();
    book.offer(built("3", 12, &modified()));
    let newest = untrusted("3", 12).key;
    book.see_clean(&newest, TUESDAY);
    assert!(store(&mut book, &mut file));
    assert_eq!(file.seen_clean_in(&newest), Some(TUESDAY));
    assert_eq!(file.baselines.len(), 3);
    assert!(!book.has_unstored());
}
