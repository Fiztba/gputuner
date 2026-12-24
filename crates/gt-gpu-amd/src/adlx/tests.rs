//! The access to the library over tables of the tests' own. Every function
//! the app does not use is there too, and says when it is called.
//!
//! The library that `tests/library` makes from AMD's header is read by
//! [`the_library_made_from_amds_header_is_read`], which has to be asked for.

use std::cell::RefCell;

use super::*;

/// What the tests' library has and what was done to it. One for each thread,
/// and so for each test.
#[derive(Default)]
struct World {
    gpus: Vec<Listed>,
    /// Newest version of the metrics' interfaces: 0, 1 or 3.
    metrics_version: usize,
    /// The library is from before `IADLXGPU2`.
    old: bool,
    /// From the call with this number on every call answers with the code;
    /// the first number after the start of the library is 0.
    fails_from: Option<(u32, i32)>,
    /// The call with this number alone answers with the code.
    fails_once: Option<(u32, i32)>,
    /// These functions of the metrics' table answer with this code.
    refused: Vec<(usize, i32)>,
    /// Every place for an interface stays empty.
    gives_nothing: bool,
    init: i32,
    calls: u32,
    /// References that are out.
    references: i32,
    ended: u32,
    /// Calls after the end, and of functions this app must not call.
    wrong: Vec<&'static str>,
}

#[derive(Clone, Copy)]
struct Listed {
    luid: [u32; 2],
    kind: i32,
    /// Positions of the functions that say yes.
    supported: &'static [usize],
}

thread_local!(static WORLD: RefCell<World> = RefCell::default());

fn world<T>(with: impl FnOnce(&mut World) -> T) -> T {
    WORLD.with_borrow_mut(with)
}

/// Counts a call and gives its answer.
fn answer() -> i32 {
    world(|world| {
        let number = world.calls;
        world.calls += 1;
        if world.ended > 0 {
            world.wrong.push("a call after the end");
        }
        match (world.fails_from, world.fails_once) {
            (Some((from, code)), _) if number >= from => code,
            (_, Some((at, code))) if number == at => code,
            _ => 0,
        }
    })
}

#[repr(C)]
struct Fake {
    table: *const *const c_void,
    kind: Kind,
    /// Which GPU it is or speaks of.
    gpu: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    System,
    List,
    Gpu,
    Monitoring,
    Support,
    Metrics,
}

unsafe extern "system" fn forbidden(_: *mut Fake) -> i32 {
    world(|world| world.wrong.push("a function this app must not call"));
    3
}

/// A table of `len` functions with `used` at their positions.
fn table(len: usize, used: &[(usize, *const c_void)]) -> *const *const c_void {
    let mut table = vec![forbidden as *const c_void; len];
    for (position, function) in used {
        if let Some(entry) = table.get_mut(*position) {
            *entry = *function;
        }
    }
    Box::leak(table.into_boxed_slice()).as_ptr()
}

/// Puts a new interface into `out`, unless the call fails.
unsafe fn hand_out(kind: Kind, version: usize, gpu: usize, out: *mut *mut Fake) -> i32 {
    let (code, nothing) = (answer(), world(|world| world.gives_nothing));
    let made = if code == 0 && !nothing {
        world(|world| world.references += 1);
        Box::into_raw(Box::new(Fake { table: table_of(kind, version), kind, gpu }))
    } else {
        std::ptr::null_mut()
    };
    // SAFETY: the caller has a place for a pointer there.
    unsafe { out.write(made) };
    code
}

fn table_of(kind: Kind, version: usize) -> *const *const c_void {
    let counted = [(1, release as *const c_void), (2, query as *const c_void)];
    let with = |more: &[(usize, *const c_void)]| [&counted[..], more].concat();
    match kind {
        Kind::System => {
            table(12, &[(1, gpus as *const c_void), (9, monitoring as *const c_void)])
        }
        Kind::List => {
            table(13, &with(&[(3, size as *const c_void), (11, at_position as *const c_void)]))
        }
        Kind::Gpu if version == 2 => {
            table(35, &with(&[(5, gpu_type as *const c_void), (34, luid as *const c_void)]))
        }
        Kind::Gpu => table(19, &with(&[(5, gpu_type as *const c_void)])),
        Kind::Monitoring => {
            table(23, &with(&[(18, current as *const c_void), (21, support as *const c_void)]))
        }
        Kind::Support => {
            let len = [25, 31, 33, 35][version];
            table(
                len,
                &with(&[
                    (3, is_supported::<3> as *const c_void),
                    (4, is_supported::<4> as *const c_void),
                    (5, is_supported::<5> as *const c_void),
                    (6, is_supported::<6> as *const c_void),
                    (7, is_supported::<7> as *const c_void),
                    (8, is_supported::<8> as *const c_void),
                    (9, is_supported::<9> as *const c_void),
                    (10, is_supported::<10> as *const c_void),
                    (12, is_supported::<12> as *const c_void),
                    (25, is_supported::<25> as *const c_void),
                    (33, is_supported::<33> as *const c_void),
                ]),
            )
        }
        Kind::Metrics => {
            let len = [15, 18, 19, 20][version];
            table(
                len,
                &with(&[
                    (4, fraction::<4> as *const c_void),
                    (5, whole::<5> as *const c_void),
                    (6, whole::<6> as *const c_void),
                    (7, fraction::<7> as *const c_void),
                    (8, fraction::<8> as *const c_void),
                    (9, fraction::<9> as *const c_void),
                    (10, fraction::<10> as *const c_void),
                    (11, whole::<11> as *const c_void),
                    (13, whole::<13> as *const c_void),
                    (15, fraction::<15> as *const c_void),
                    (19, whole::<19> as *const c_void),
                ]),
            )
        }
    }
}

// SAFETY of all of these: `this` is what `hand_out` or `init` gave, and the
// places are the caller's own.

unsafe extern "system" fn release(this: *mut Fake) -> i32 {
    world(|world| {
        world.references -= 1;
        if world.ended > 0 {
            world.wrong.push("a reference given back after the end");
        }
    });
    drop(unsafe { Box::from_raw(this) });
    0
}

unsafe extern "system" fn query(this: *mut Fake, id: PCWSTR, out: *mut *mut Fake) -> i32 {
    let (kind, gpu) = unsafe { ((*this).kind, (*this).gpu) };
    let id = unsafe { id.to_string() }.unwrap();
    let (old, newest) = world(|world| (world.old, world.metrics_version));
    let version = match (kind, id.as_str()) {
        (Kind::Gpu, "IADLXGPU2") if !old => 2,
        (Kind::Support, "IADLXGPUMetricsSupport1") | (Kind::Metrics, "IADLXGPUMetrics1")
            if newest >= 1 =>
        {
            1
        }
        (Kind::Support, "IADLXGPUMetricsSupport3") | (Kind::Metrics, "IADLXGPUMetrics3")
            if newest >= 3 =>
        {
            3
        }
        _ => {
            unsafe { out.write(std::ptr::null_mut()) };
            let code = answer();
            return if code == 0 { 6 } else { code };
        }
    };
    unsafe { hand_out(kind, version, gpu, out) }
}

unsafe extern "system" fn gpus(_: *mut Fake, out: *mut *mut Fake) -> i32 {
    unsafe { hand_out(Kind::List, 0, 0, out) }
}

unsafe extern "system" fn monitoring(_: *mut Fake, out: *mut *mut Fake) -> i32 {
    unsafe { hand_out(Kind::Monitoring, 0, 0, out) }
}

unsafe extern "system" fn size(_: *mut Fake) -> u32 {
    world(|world| world.gpus.len() as u32)
}

unsafe extern "system" fn at_position(_: *mut Fake, position: u32, out: *mut *mut Fake) -> i32 {
    unsafe { hand_out(Kind::Gpu, 0, position as usize, out) }
}

unsafe extern "system" fn gpu_type(this: *mut Fake, out: *mut i32) -> i32 {
    let gpu = unsafe { (*this).gpu };
    unsafe { out.write(world(|world| world.gpus[gpu].kind)) };
    answer()
}

unsafe extern "system" fn luid(this: *mut Fake, out: *mut [u32; 2]) -> i32 {
    let gpu = unsafe { (*this).gpu };
    unsafe { out.write(world(|world| world.gpus[gpu].luid)) };
    answer()
}

unsafe extern "system" fn current(_: *mut Fake, gpu: *mut Fake, out: *mut *mut Fake) -> i32 {
    unsafe { hand_out(Kind::Metrics, 0, (*gpu).gpu, out) }
}

unsafe extern "system" fn support(_: *mut Fake, gpu: *mut Fake, out: *mut *mut Fake) -> i32 {
    unsafe { hand_out(Kind::Support, 0, (*gpu).gpu, out) }
}

unsafe extern "system" fn is_supported<const P: usize>(this: *mut Fake, out: *mut u8) -> i32 {
    let gpu = unsafe { (*this).gpu };
    unsafe { out.write(world(|world| world.gpus[gpu].supported.contains(&P)).into()) };
    answer()
}

fn value_answer(position: usize) -> i32 {
    let refused = world(|world| world.refused.iter().find(|(at, _)| *at == position).copied());
    match (answer(), refused) {
        (0, Some((_, code))) => code,
        (code, _) => code,
    }
}

/// The value at position P is 100 P and the number of the GPU, and a quarter
/// where it is no whole number.
unsafe extern "system" fn whole<const P: usize>(this: *mut Fake, out: *mut i32) -> i32 {
    unsafe { out.write((100 * P + (*this).gpu) as i32) };
    value_answer(P)
}

unsafe extern "system" fn fraction<const P: usize>(this: *mut Fake, out: *mut f64) -> i32 {
    unsafe { out.write((100 * P + (*this).gpu) as f64 + 0.25) };
    value_answer(P)
}

unsafe extern "C" fn init(version: u64, out: *mut Raw) -> i32 {
    assert_eq!(version, 0x0002_0000_0000_007D);
    let code = world(|world| world.init);
    let system = Fake { table: table_of(Kind::System, 0), kind: Kind::System, gpu: 0 };
    if code <= 2 {
        unsafe { out.write(Box::leak(Box::new(system)) as *mut Fake as Raw) };
    }
    code
}

unsafe extern "C" fn version(out: *mut *const c_char) -> i32 {
    unsafe { out.write(c"1.5".as_ptr()) };
    0
}

unsafe extern "C" fn end() -> i32 {
    world(|world| world.ended += 1);
    0
}

const FUNCTIONS: Functions = Functions { init, version, end };

const EVERYTHING: &[usize] = &[3, 4, 5, 6, 7, 8, 9, 10, 12, 25, 33];

fn set(change: impl FnOnce(&mut World)) {
    world(|world| {
        let card = Listed { luid: [7, 1], kind: 2, supported: EVERYTHING };
        let graphics = Listed { luid: [8, 0xFFFF_FFFF], kind: 1, supported: &[3, 4, 6, 8] };
        *world = World { gpus: vec![graphics, card], metrics_version: 3, ..World::default() };
        change(world);
    });
}

fn begin() -> Result<Adlx, AdlxError> {
    Adlx::begin(FUNCTIONS, None)
}

/// Nothing is left out, the library was ended `times`, and nothing was
/// called that must not be.
fn assert_clean(times: u32) {
    world(|world| {
        assert_eq!((world.references, world.ended, &world.wrong[..]), (0, times, &[][..]));
    });
}

#[test]
fn the_gpus_are_listed_and_read() {
    set(|_| {});
    let library = begin().unwrap();
    assert_eq!(library.version(), "1.5");
    let [graphics, card] = library.adapters() else { panic!("two GPUs") };
    assert_eq!((graphics.luid, graphics.card), (Luid { low: 8, high: -1 }, false));
    assert_eq!((card.luid, card.card), (Luid { low: 7, high: 1 }, true));
    assert!(PLACES.iter().all(|place| card.supported.has(place.metric)));
    let some = [Metric::Usage, Metric::Clock, Metric::Temperature, Metric::ChipPower];
    assert_eq!(graphics.supported, some.into_iter().fold(Supported::default(), Supported::with));

    // Each metric is read by its own function, as the type it has.
    let read = library.metrics(1).unwrap();
    let expected = [
        (Metric::Usage, 401.25),
        (Metric::Clock, 501.0),
        (Metric::MemoryClock, 601.0),
        (Metric::Temperature, 701.25),
        (Metric::Hotspot, 801.25),
        (Metric::ChipPower, 901.25),
        (Metric::BoardPower, 1001.25),
        (Metric::FanSpeed, 1101.0),
        (Metric::Voltage, 1301.0),
        (Metric::MemoryTemperature, 1501.25),
        (Metric::FanDuty, 1901.0),
    ];
    assert_eq!(read, expected.iter().fold(Metrics::default(), |all, (m, v)| all.with(*m, *v)));
    // What is not supported is not asked for.
    let read = library.metrics(0).unwrap();
    assert_eq!((read.get(Metric::Usage), read.get(Metric::Hotspot)), (Some(400.25), None));
    assert_eq!(library.metrics(2), Err(AdlxError::NotListed));
    drop(library);
    assert_clean(1);
}

#[test]
fn the_places_are_in_the_order_of_the_metrics() {
    for (index, place) in PLACES.iter().enumerate() {
        assert_eq!(place.metric as usize, index);
    }
}

#[test]
fn an_answer_that_stops_it_at_any_call_leaves_nothing_behind() {
    // How many calls a start and two readings take.
    let run = || begin().and_then(|library| library.metrics(1).and(library.metrics(0)));
    set(|_| {});
    run().unwrap();
    let calls = world(|world| world.calls);
    assert!(calls > 40, "{calls}");
    for number in 0..calls {
        // Everybody signs out: every call from then on says so.
        set(|world| world.fails_from = Some((number, ORPHAN_OBJECTS)));
        assert_eq!(run().unwrap_err(), AdlxError::SignedOut, "from call {number}");
        assert_clean(1);
        for code in [3, 6, 10, ORPHAN_OBJECTS] {
            set(|world| world.fails_once = Some((number, code)));
            let answer = run();
            if code == ORPHAN_OBJECTS {
                assert_eq!(answer.unwrap_err(), AdlxError::SignedOut, "at call {number}");
            }
            assert_clean(1);
        }
    }
}

#[test]
fn a_library_that_does_not_start_is_not_ended() {
    set(|world| world.init = 5);
    let refused = begin().err().unwrap();
    assert_eq!(refused.to_string(), "AMD's library answered ADLXInitialize with BAD_VER (5)");
    assert_clean(0);
    // One that somebody else in the process has started is a started one.
    set(|world| world.init = ALREADY_INITIALIZED);
    drop(begin().unwrap());
    assert_clean(1);
}

#[test]
fn a_success_without_an_interface_is_none() {
    set(|world| world.gives_nothing = true);
    assert_eq!(begin().err(), Some(AdlxError::Nothing("GetPerformanceMonitoringServices")));
    assert_clean(1);
}

#[test]
fn older_libraries_give_what_they_have() {
    // From before the LUID: no GPU of it can be told.
    set(|world| world.old = true);
    let old = begin().err().unwrap();
    assert_eq!(old, AdlxError::TooOld);
    assert!(old.is_not_offered() && old.again() == Again::Never);
    assert_clean(1);

    for (version, memory, duty) in [(0, false, false), (1, true, false), (3, true, true)] {
        set(|world| world.metrics_version = version);
        let library = begin().unwrap();
        let read = library.metrics(1).unwrap();
        for (metric, there) in [(Metric::MemoryTemperature, memory), (Metric::FanDuty, duty)] {
            assert_eq!(library.adapters()[1].supported.has(metric), there, "{version} {metric:?}");
            assert_eq!(read.get(metric).is_some(), there, "{version} {metric:?}");
        }
        assert_eq!(read.get(Metric::Clock), Some(501.0));
        drop(library);
        assert_clean(1);
    }
}

#[test]
fn a_metric_that_fails_is_absent_and_all_of_them_are_a_fault() {
    set(|world| world.refused = vec![(5, 12), (9, 3)]);
    let library = begin().unwrap();
    let read = library.metrics(0).unwrap();
    assert_eq!((read.get(Metric::Clock), read.get(Metric::ChipPower)), (None, None));
    assert_eq!(read.get(Metric::Usage), Some(400.25));
    world(|world| world.refused = (0..20).map(|position| (position, 14)).collect());
    let failed = library.metrics(0).unwrap_err();
    assert_eq!(failed, AdlxError::Code { call: "GPUMetrics", code: 14 });
    assert!(failed.to_string().ends_with("GPU_INACTIVE (14)"), "{failed}");
    assert!(!failed.is_not_offered());
    // A GPU of which nothing is supported gives an empty reading.
    set(|world| world.gpus[0].supported = &[]);
    assert_eq!(begin().unwrap().metrics(0), Ok(Metrics::default()));
}

#[test]
fn the_last_user_ends_the_library() {
    set(|_| {});
    let first = Shared::join(begin).unwrap();
    let second = Shared::join(|| panic!("it is running already")).unwrap();
    assert_eq!(first.adapters(), second.adapters());
    assert_eq!(second.version(), "1.5");
    drop(first);
    assert_eq!(world(|world| world.ended), 0);
    assert!(second.metrics(1).is_ok());
    drop(second);
    assert_clean(1);
    // It can be started again, and one that does not start leaves no user.
    set(|world| world.init = 3);
    assert!(Shared::join(begin).is_err());
    set(|_| {});
    let third = Shared::join(begin).unwrap();
    assert!(third.metrics(0).is_ok());
    drop(third);
    assert_clean(1);
}

#[test]
fn only_a_service_waits_for_somebody_to_sign_in() {
    assert!(has_to_wait(Some(0), || false));
    assert!(!has_to_wait(Some(0), || true));
    assert!(!has_to_wait(Some(1), || panic!("a user's program does not ask")));
    assert!(!has_to_wait(None, || panic!("nor one that Windows says nothing of")));
}

#[test]
fn what_is_not_offered_is_told_from_a_fault() {
    let code = |code| AdlxError::Code { call: "GetGPUs", code };
    for (error, quiet, again) in [
        (AdlxError::NotInstalled, true, Again::Never),
        (AdlxError::TooOld, true, Again::Never),
        (AdlxError::NotListed, true, Again::Later),
        (AdlxError::SignedOut, true, Again::NextPass),
        (AdlxError::NotLoaded(5), false, Again::Later),
        (AdlxError::Nothing("GetGPUs"), false, Again::Later),
        (code(3), false, Again::Later),
        (code(7), false, Again::Later),
        (AdlxError::Closed, false, Again::Never),
    ] {
        assert_eq!((error.is_not_offered(), error.again()), (quiet, again), "{error}");
    }
    assert_eq!(check("GetGPUs", 11), Err(AdlxError::SignedOut));
    assert_eq!(code(-1).to_string(), "AMD's library answered GetGPUs with -1");
    assert_eq!(RESULTS[ORPHAN_OBJECTS as usize], "ORPHAN_OBJECTS");
}

#[test]
fn a_machine_without_amds_driver_has_no_library() {
    let there = std::path::Path::new(r"C:\Windows\System32\amdadlx64.dll").exists();
    if !there {
        assert_eq!(Module::load().err(), Some(AdlxError::NotInstalled));
    }
    // A library that lacks the functions is one from before them.
    let path: Vec<u16> = "C:\\Windows\\System32\\version.dll\0".encode_utf16().collect();
    if let Ok(other) = Module::load_from(&path) {
        assert_eq!(other.functions().err(), Some(AdlxError::TooOld));
    }
}

/// Reads the library made from AMD's own header: what the positions and the
/// types above are checked by. `tests/library/fake.c` says how it is made.
#[test]
#[ignore = "needs the library made from AMD's header, named by GPUTUNER_ADLX_FAKE"]
fn the_library_made_from_amds_header_is_read() {
    let path = std::env::var("GPUTUNER_ADLX_FAKE").expect("GPUTUNER_ADLX_FAKE names it");
    let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let module = Module::load_from(&path).unwrap();
    let counter = |name| {
        let function = module.function(name).unwrap();
        // SAFETY: the library's own source has these as `int f(void)`.
        unsafe { std::mem::transmute::<RawFn, unsafe extern "C" fn() -> i32>(function) }
    };
    let (wrong, references, ended) =
        (counter(c"fake_wrong_calls"), counter(c"fake_references"), counter(c"fake_ended"));
    // SAFETY: as above; `module` is freed at the end of the test.
    let state = || unsafe { (wrong(), references(), ended()) };

    let library = Adlx::begin(module.functions().unwrap(), None).unwrap();
    assert_eq!(library.version(), "9.8");
    let everything = PLACES.iter().fold(Supported::default(), |all, place| all.with(place.metric));
    let card = Adapter { luid: Luid { low: 0x1234_5678, high: -2 }, card: true, supported: everything };
    assert_eq!(library.adapters(), [card]);
    let expected = [
        (Metric::Usage, 12.5),
        (Metric::Clock, 2505.0),
        (Metric::MemoryClock, 1250.0),
        (Metric::Temperature, 55.5),
        (Metric::Hotspot, 70.25),
        (Metric::ChipPower, 210.5),
        (Metric::BoardPower, 260.75),
        (Metric::FanSpeed, 1400.0),
        (Metric::Voltage, 1050.0),
        (Metric::MemoryTemperature, 80.5),
        (Metric::FanDuty, 37.0),
    ];
    let expected = expected.iter().fold(Metrics::default(), |all, (m, v)| all.with(*m, *v));
    for _ in 0..3 {
        assert_eq!(library.metrics(0), Ok(expected));
    }
    assert_eq!(state().0, 0);
    drop(library);
    assert_eq!(state(), (0, 0, 1));
}
