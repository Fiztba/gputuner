use super::*;

/// `count` presents of a series, `every_us` apart, beginning at `from_us`.
fn presents(log: &mut PresentLog, from: PresentFrom, picture: u64, from_us: u64, every_us: u64, count: u64) {
    for i in 0..count {
        log.add(from, picture, (from_us + i * every_us) * 10);
    }
}

#[test]
fn a_program_that_presented_nothing_has_no_frames() {
    let mut log = PresentLog::default();
    assert_eq!(log.since(0, 0), NewFrames::default());
    log.add(PresentFrom::Dxgi, 1, 500);
    let one = log.since(0, 0);
    assert_eq!((one.series, one.next, one.frames_us.len()), (1, 1, 0), "one present is no frame yet");
}

#[test]
fn each_frame_is_handed_out_once() {
    let mut log = PresentLog::default();
    presents(&mut log, PresentFrom::Dxgi, 7, 0, 10_000, 4);
    let first = log.since(0, 0);
    assert_eq!(first.frames_us, [10_000; 3]);
    assert_eq!(log.since(first.series, first.next).frames_us, [0u32; 0]);
    presents(&mut log, PresentFrom::Dxgi, 7, 45_000, 5_000, 2);
    let more = log.since(first.series, first.next);
    assert_eq!(more.frames_us, [15_000, 5_000]);
    assert_eq!(more.next, 6);
    // A client that lost its place gets what is kept.
    assert_eq!(log.since(99, 5).frames_us.len(), 5);
}

#[test]
fn what_nobody_asked_for_is_let_go_and_counted_on() {
    let mut log = PresentLog::default();
    presents(&mut log, PresentFrom::Kernel, 7, 0, 10_000, 1_000);
    let kept = log.since(0, 0);
    assert_eq!(kept.next, 1_000);
    assert_eq!(kept.frames_us.len(), 500, "five seconds");
    let late = log.since(kept.series, 3);
    assert_eq!(late.frames_us.len(), 500, "the rest is gone, and none is given twice");
    presents(&mut log, PresentFrom::Kernel, 8, 10_000_000, 10, 20_000);
    assert!(log.since(0, 0).frames_us.len() < KEPT_COUNT);
}

#[test]
fn a_clock_that_goes_back_makes_no_negative_frame() {
    let mut log = PresentLog::default();
    for at in [100_000, 90_000, 200_000] {
        log.add(PresentFrom::Dxgi, 1, at);
    }
    assert_eq!(log.since(0, 0).frames_us, [0, 10_000]);
}

#[test]
fn the_programs_own_calls_count_unless_the_kernel_saw_clearly_more() {
    let mut log = PresentLog::default();
    presents(&mut log, PresentFrom::Dxgi, 1, 0, 10_000, 100);
    presents(&mut log, PresentFrom::Kernel, 2, 0, 10_000, 100);
    assert_eq!(log.since(0, 0).series, 1);
    assert_eq!(log.rates(), (100, 100));
    // Frames made between the game's own.
    let mut log = PresentLog::default();
    presents(&mut log, PresentFrom::Dxgi, 1, 0, 10_000, 100);
    presents(&mut log, PresentFrom::Kernel, 2, 0, 5_000, 200);
    assert_eq!(log.since(0, 0).series, 2);
    // A small picture of the program's own beside one the kernel alone sees.
    let mut log = PresentLog::default();
    presents(&mut log, PresentFrom::Dxgi, 1, 0, 100_000, 10);
    presents(&mut log, PresentFrom::Kernel, 2, 0, 7_000, 140);
    assert_eq!(log.since(0, 0).series, 2);
}

#[test]
fn two_pictures_of_about_one_rate_do_not_take_turns() {
    let mut log = PresentLog::default();
    presents(&mut log, PresentFrom::Dxgi, 1, 0, 10_000, 100);
    assert_eq!(log.since(0, 0).series, 1);
    presents(&mut log, PresentFrom::Dxgi, 2, 0, 9_000, 111);
    assert_eq!(log.since(0, 0).series, 1);
    // One that has stopped gives way.
    presents(&mut log, PresentFrom::Dxgi, 2, 1_000_000, 9_000, 111);
    assert_eq!(log.since(0, 0).series, 2);
}

#[test]
fn a_program_that_keeps_making_pictures_does_not_grow_the_log() {
    let mut log = PresentLog::default();
    for picture in 0..1_000u64 {
        log.add(PresentFrom::Dxgi, picture, picture * 1_000);
    }
    assert_eq!(log.series.len(), SERIES);
}

#[test]
fn the_rate_is_that_of_the_last_second() {
    let mut times = FrameTimes::default();
    assert!(times.is_empty() && times.fps().is_none() && times.low_fps().is_none());
    times.add(&vec![20_000; 200]);
    times.add(&vec![10_000; 100]);
    assert!((times.fps().unwrap() - 100.0).abs() < 1e-9);
    assert!((times.mean_us().unwrap() - 10_000.0).abs() < 1e-9);
    // A frame that took longer than a second is the rate by itself.
    times.add(&[2_000_000]);
    assert!((times.fps().unwrap() - 0.5).abs() < 1e-9);
    times.clear();
    assert!(times.is_empty());
}

#[test]
fn the_low_is_the_99th_percentile_and_needs_a_hundred_frames() {
    let mut times = FrameTimes::default();
    times.add(&vec![10_000; 98]);
    times.add(&[40_000]);
    assert!(times.low_fps().is_none(), "99 frames");
    times.add(&[20_000]);
    // Sorted: 98 of 10 ms, one of 20, one of 40; the 99th is the one of 20.
    assert!((times.low_fps().unwrap() - 50.0).abs() < 1e-9);
}

#[test]
fn thirty_seconds_are_held_and_no_more() {
    let mut times = FrameTimes::default();
    times.add(&vec![50_000; 200]);
    times.add(&vec![10_000; 3_000]);
    assert_eq!(times.held_us, LOW_OVER_US);
    assert!((times.low_fps().unwrap() - 100.0).abs() < 1e-9, "the slow start is gone");
}

#[test]
fn a_stutter_is_in_the_line_and_never_averaged_away() {
    let mut times = FrameTimes::default();
    times.add(&[5_000; 10]); // 50 ms
    times.add(&[30_000]); // to 80 ms
    times.add(&[5_000; 4]); // to 100 ms
    // Stretches of 25 ms: the frame of 30 ms begins at 50 and ends at 80.
    assert_eq!(times.line(4, 25_000), [Some(5_000), Some(5_000), Some(30_000), Some(30_000)]);
    assert_eq!(times.line(6, 25_000)[..2], [None, None], "nothing is known before the first frame");
    assert!(times.line(0, 25_000).is_empty());
    assert_eq!(FrameTimes::default().line(2, 25_000), [None, None]);
    // One very long frame covers every column.
    times.add(&[10_000_000]);
    assert_eq!(times.line(3, 25_000), [Some(10_000_000); 3]);
}

#[test]
fn a_run_is_summed_up() {
    assert_eq!(summary(&[]), None);
    assert_eq!(summary(&[0, 0]), None);
    let mut run = vec![10_000; 297];
    run.extend([25_000, 30_000, 45_000]);
    let sum = summary(&run).unwrap();
    assert_eq!((sum.frames, sum.length_us, sum.slowest_us), (300, 3_070_000, 45_000));
    assert!((sum.average_fps - 300.0 / 3.07).abs() < 1e-9);
    // 300 frames: the 297th in order is still one of 10 ms.
    assert!((sum.low_fps.unwrap() - 100.0).abs() < 1e-9);
    assert_eq!(summary(&[10_000; 99]).unwrap().low_fps, None);
}
