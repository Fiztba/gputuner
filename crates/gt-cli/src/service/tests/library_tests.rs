//! The window's libraries (`WINDOW_LIBRARY_NAMES`) in `stage`, install,
//! `status` and `uninstall`: they follow the window. A build holds no
//! window, the window alone, or the window with all of them; libraries
//! without the window, or a part of them, are refused before anything is
//! changed. Real files under the temp directory, the service and its
//! manager fake.

use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use gt_platform::hash::sha256_hex;
use gt_platform::secure_dir::{self, Security, USERS_GROUP_SID, USERS_PROGRAM_RIGHTS};
use gt_platform::{
    CLI_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, REMOVE_EXE_NAME, SERVICE_EXE_NAME, WARNING_PREFIX, WINDOW_EXE_NAME,
    WINDOW_LIBRARY_NAMES,
};
use gt_svcctl::State;
use serde_json::json;
use windows::core::HSTRING;
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_AS_IMAGE_RESOURCE};

use super::super::folders;
use super::super::install::install;
use super::super::programs::{self, build_of, Build};
use super::super::stage::{stage, to_json as stage_json, Staged};
use super::super::staging;
use super::super::status::{status, Judged};
use super::super::status_json::to_json as status_json;
use super::super::status_text::to_text;
use super::super::uninstall::uninstall;
use super::super::Progress;
use super::{failure, Machine, NEW_CLI_BYTES, NEW_SERVICE_BYTES};

/// What the window in the folder a build was unpacked to holds.
const NEW_WINDOW_BYTES: &[u8] = b"window, new build";
/// What the window an earlier install put in the program folder holds.
const OLD_WINDOW_BYTES: &[u8] = b"window, old build";

/// What the library `name` of the new build holds.
fn new_library(name: &str) -> Vec<u8> {
    format!("library {name}, new build").into_bytes()
}

/// What the library `name` of an earlier install holds.
fn old_library(name: &str) -> Vec<u8> {
    format!("library {name}, old build").into_bytes()
}

/// Puts the window into the folder the build was unpacked to.
fn with_window_in_build(machine: Machine) -> Machine {
    std::fs::write(machine.source_dir.join(WINDOW_EXE_NAME), NEW_WINDOW_BYTES).unwrap();
    machine
}

/// Puts the window and all its libraries into the folder the build was
/// unpacked to. One library's name is in another case, as .NET writes it.
fn with_libraries_in_build(machine: Machine) -> Machine {
    let machine = with_window_in_build(machine);
    for name in WINDOW_LIBRARY_NAMES {
        let on_disk = if name == WINDOW_LIBRARY_NAMES[0] {
            "D3DCompiler_47_cor3.dll".to_owned()
        } else {
            name.to_owned()
        };
        std::fs::write(machine.source_dir.join(on_disk), new_library(name)).unwrap();
    }
    machine
}

/// Puts the window of an earlier install and all its libraries into the
/// program folder, which `with_old_install` has made.
fn with_old_libraries(machine: Machine) -> Machine {
    std::fs::write(machine.program_dir.join(WINDOW_EXE_NAME), OLD_WINDOW_BYTES).unwrap();
    for name in WINDOW_LIBRARY_NAMES {
        std::fs::write(machine.program_dir.join(name), old_library(name)).unwrap();
    }
    machine
}

fn staging_of(machine: &Machine) -> PathBuf {
    let mut name = machine.program_dir.file_name().unwrap().to_os_string();
    name.push("-staged");
    machine.program_dir.with_file_name(name)
}

fn staged(machine: &Machine) -> Staged {
    match stage(&machine.env()) {
        Ok(staged) => staged,
        Err(error) => panic!("{error}"),
    }
}

fn installed(machine: &Machine, name: &str) -> Vec<u8> {
    std::fs::read(machine.program_dir.join(name)).unwrap()
}

/// The six programs (the window among them) and the five libraries, as
/// `names_in` sorts them.
fn all_sorted() -> Vec<String> {
    let mut names: Vec<String> = programs::ALL_PROGRAM_NAMES
        .into_iter()
        .chain(WINDOW_LIBRARY_NAMES)
        .map(str::to_owned)
        .collect();
    names.sort();
    names
}

/// `names` as an earlier install of these tests has them: without the load
/// and the overlay.
fn before_the_load(names: Vec<String>) -> Vec<String> {
    names.into_iter().filter(|name| name != LOAD_EXE_NAME && name != OVERLAY_EXE_NAME).collect()
}

/// The six programs, the window among them, as `names_in` sorts them.
fn programs_sorted() -> Vec<String> {
    let mut names: Vec<String> = programs::ALL_PROGRAM_NAMES.map(str::to_owned).to_vec();
    names.sort();
    names
}

/// The entries for the local Users group, as (rights, flags).
fn users_entries(security: &Security) -> Vec<(u32, u8)> {
    let entries = security.dacl.as_ref().unwrap();
    entries.iter().filter(|e| e.sid == USERS_GROUP_SID).map(|e| (e.mask, e.flags)).collect()
}

/// A library mapped as an image, as a running window holds it: Windows
/// lets it be renamed and not removed. A copy of a system library is
/// mapped as an image resource, so none of its code runs. Unmapped on drop.
pub(super) struct Mapped(HMODULE);

impl Mapped {
    /// Puts a copy of a system library at `path` and maps it.
    pub(super) fn at(path: &Path) -> Self {
        let root = std::env::var_os("SystemRoot").unwrap();
        let system_library = Path::new(&root).join("System32").join("version.dll");
        std::fs::write(path, std::fs::read(system_library).unwrap()).unwrap();
        // SAFETY: the path is NUL-terminated and outlives the call; mapped
        // as an image resource, nothing of the library runs.
        let module = unsafe {
            LoadLibraryExW(&HSTRING::from(path.as_os_str()), None, LOAD_LIBRARY_AS_IMAGE_RESOURCE)
        }
        .unwrap();
        Self(module)
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: the module was returned by LoadLibraryExW and is freed once.
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

#[test]
fn a_build_holds_the_window_with_all_its_libraries_the_window_alone_or_no_window() {
    let dir = Path::new(r"C:\Builds\new");
    assert_eq!(build_of(dir, false, &[], "installed"), Ok(Build::NoWindow));
    assert_eq!(build_of(dir, true, &[], "installed"), Ok(Build::WindowAlone));
    assert_eq!(build_of(dir, true, &WINDOW_LIBRARY_NAMES, "installed"), Ok(Build::WindowWithLibraries));
    // Libraries without the window.
    let refused = build_of(dir, false, &WINDOW_LIBRARY_NAMES[..2], "staged").unwrap_err();
    assert_eq!(
        refused,
        "C:\\Builds\\new holds libraries of the window (d3dcompiler_47_cor3.dll and \
         penimc_cor3.dll) but no gputuner-window.exe, so it is not staged: libraries without \
         the window are refused. A build holds the window with all five of its libraries, the \
         window alone, or no window."
    );
    // A part of them, the missing ones named.
    let some = [WINDOW_LIBRARY_NAMES[0], WINDOW_LIBRARY_NAMES[2], WINDOW_LIBRARY_NAMES[3]];
    let refused = build_of(dir, true, &some, "installed").unwrap_err();
    assert_eq!(
        refused,
        "C:\\Builds\\new holds gputuner-window.exe with only part of its libraries, so it is not \
         installed: missing penimc_cor3.dll and wpfgfx_cor3.dll. A build holds the window with \
         all five of its libraries, the window alone, or no window."
    );

    // The libraries move first, then the window, the remove program,
    // the load, the command line program, the service program; a window alone takes the
    // libraries away first.
    let libraries = WINDOW_LIBRARY_NAMES.to_vec();
    let programs = vec![WINDOW_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, CLI_EXE_NAME, SERVICE_EXE_NAME];
    let with = Build::WindowWithLibraries;
    assert_eq!(with.move_order(), [libraries.clone(), programs.clone()].concat());
    assert_eq!(with.touched(), with.move_order());
    assert!(with.takes_away().is_empty());
    assert_eq!(
        with.files(),
        [vec![SERVICE_EXE_NAME, CLI_EXE_NAME, REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, WINDOW_EXE_NAME], libraries.clone()]
            .concat()
    );
    assert_eq!(Build::WindowAlone.move_order(), programs);
    assert_eq!(Build::WindowAlone.takes_away(), WINDOW_LIBRARY_NAMES);
    assert_eq!(Build::WindowAlone.touched(), [libraries, programs].concat());
    assert_eq!(
        Build::NoWindow.touched(),
        [REMOVE_EXE_NAME, LOAD_EXE_NAME, OVERLAY_EXE_NAME, CLI_EXE_NAME, SERVICE_EXE_NAME]
    );
    // Each library gets the window's access list.
    for name in WINDOW_LIBRARY_NAMES {
        assert_eq!(programs::program_kind(name), programs::program_kind(WINDOW_EXE_NAME));
    }
}

#[test]
fn libraries_without_the_window_are_refused_by_stage_and_install_before_anything_changes() {
    let machine = Machine::new("libnowindow");
    for name in WINDOW_LIBRARY_NAMES {
        std::fs::write(machine.source_dir.join(name), new_library(name)).unwrap();
    }
    let (step, message, _) = failure(stage(&machine.env()).unwrap_err());
    assert_eq!(step, "Stage");
    assert!(message.contains("but no gputuner-window.exe, so it is not staged"), "{message}");
    assert!(message.ends_with("Nothing was changed."), "{message}");
    assert!(!staging_of(&machine).exists());

    let (step, message, aftermath) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 1 (checks)");
    assert!(message.contains("but no gputuner-window.exe, so it is not installed"), "{message}");
    assert!(message.ends_with("Nothing was changed."), "{message}");
    assert!(aftermath.is_empty());
    assert!(machine.events().is_empty(), "{:?}", machine.events());
    assert!(!machine.program_dir.exists() && !machine.data_dir.exists());
}

#[test]
fn a_part_of_the_libraries_is_refused_naming_the_missing_ones() {
    let machine = with_libraries_in_build(Machine::new("libpart"));
    // Names on disk compare without regard to case: the library written as
    // D3DCompiler_47_cor3.dll counts as there.
    for name in [WINDOW_LIBRARY_NAMES[1], WINDOW_LIBRARY_NAMES[4]] {
        std::fs::remove_file(machine.source_dir.join(name)).unwrap();
    }
    let missing = "missing penimc_cor3.dll and wpfgfx_cor3.dll.";
    let (step, message, _) = failure(stage(&machine.env()).unwrap_err());
    assert_eq!(step, "Stage");
    assert!(message.contains("with only part of its libraries, so it is not staged"), "{message}");
    assert!(message.contains(missing), "{message}");
    assert!(!staging_of(&machine).exists());

    let machine = machine.with_old_install(State::Running);
    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 1 (checks)");
    assert!(message.contains(missing) && message.ends_with("Nothing was changed."), "{message}");
    assert!(machine.events().is_empty(), "{:?}", machine.events());
    machine.old_build_is_still_installed();

    // A library that another account can change is refused as the window
    // would be.
    let machine = with_libraries_in_build(Machine::new("libwritable"));
    let library = machine.source_dir.join(WINDOW_LIBRARY_NAMES[2]);
    Machine::grant(&library, "*S-1-5-32-545:M");
    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    assert_eq!(step, "Step 1 (checks)");
    assert!(message.contains(&library.display().to_string()), "{message}");
    assert!(message.contains("can be written by"), "{message}");
    assert!(!machine.program_dir.exists());
}

#[test]
fn a_build_with_the_libraries_is_staged_hashed_installed_reported_and_uninstalled() {
    let mut machine = with_libraries_in_build(Machine::new("liball"));
    let staged = staged(&machine);
    let dir = staging_of(&machine);

    // Staged: nine files, the libraries after the window, each byte for
    // byte and passing the file check.
    assert!(staged.window && staged.libraries);
    assert_eq!(Machine::names_in(&dir), all_sorted());
    let names: Vec<&str> = staged.files.iter().map(|file| file.name).collect();
    assert_eq!(names, Build::WindowWithLibraries.files());
    let said = machine.said();
    for (index, name) in WINDOW_LIBRARY_NAMES.into_iter().enumerate() {
        let bytes = new_library(name);
        let file = &staged.files[6 + index];
        assert_eq!(file.path, dir.join(name));
        assert_eq!(file.size, bytes.len() as u64);
        assert_eq!(file.sha256, sha256_hex(&bytes).unwrap());
        assert_eq!(std::fs::read(dir.join(name)).unwrap(), bytes);
        secure_dir::check_file(&dir.join(name), &machine.trust).unwrap();
        let line = format!("  {name}: {} bytes, SHA-256 {}", bytes.len(), file.sha256);
        assert!(said.contains(&line), "{line:?} missing from:\n{said}");
    }
    for part in [
        "These eleven files are what install will put in the program folder",
        "and the window's five libraries, which the window loads",
        "compare the eleven SHA-256 values",
    ] {
        assert!(said.contains(part), "{part:?} missing from:\n{said}");
    }
    let value = stage_json(&staged);
    assert_eq!(value["window_libraries_in_build"], json!(true));
    assert_eq!(value["files"].as_array().unwrap().len(), 11);
    assert_eq!(value["files"][10]["name"], WINDOW_LIBRARY_NAMES[4]);
    assert_eq!(value["files"][10]["sha256"], sha256_hex(&new_library(WINDOW_LIBRARY_NAMES[4])).unwrap());
    assert!(value["note"].as_str().unwrap().contains("the window's libraries"));

    // Installed from the staging folder: all ten, each library with the
    // window's list (Users read and run it), the Users entry its own.
    machine.own_exe = dir.join(CLI_EXE_NAME);
    machine.hooks.said.borrow_mut().clear();
    install(&machine.env()).unwrap();
    assert_eq!(Machine::names_in(&machine.program_dir), all_sorted());
    assert_eq!(installed(&machine, WINDOW_EXE_NAME), NEW_WINDOW_BYTES);
    assert_eq!(installed(&machine, SERVICE_EXE_NAME), NEW_SERVICE_BYTES);
    assert_eq!(installed(&machine, CLI_EXE_NAME), NEW_CLI_BYTES);
    for name in WINDOW_LIBRARY_NAMES {
        assert_eq!(installed(&machine, name), new_library(name));
        let path = machine.program_dir.join(name);
        let found = secure_dir::file_security(&path).unwrap();
        assert_eq!(users_entries(&found), [(USERS_PROGRAM_RIGHTS, 0)], "{name}");
        secure_dir::check_file(&path, &machine.trust).unwrap();
    }
    let said = machine.said();
    let copied = format!(
        "Copied gputuner-service.exe, gputuner.exe, gputuner-remove.exe, gputuner-load.exe, gputuner-overlay.exe, \
         gputuner-window.exe, {} from {} to {}.",
        programs::names_in_words(&WINDOW_LIBRARY_NAMES),
        dir.display(),
        machine.program_dir.display()
    );
    assert!(said.contains(&copied), "{copied:?} missing from:\n{said}");

    // Status: one line for the five in text, a list in JSON.
    let report = status(&machine.env());
    assert_eq!(report.libraries.len(), 5);
    assert!(report.libraries.iter().all(|library| library.check == Judged::Passes));
    let text = to_text(&report);
    assert!(
        text.contains(
            "  gputuner-window.exe: passes the file check\n  the window's libraries: 5 of 5 there, \
             and they pass the file check\n"
        ),
        "{text}"
    );
    let value = status_json(&report);
    let list = value["window_libraries"].as_array().unwrap();
    assert_eq!(list.len(), 5);
    assert_eq!(list[1]["name"], WINDOW_LIBRARY_NAMES[1]);
    assert_eq!(list[1]["passes_file_check"], json!(true));
    assert_eq!(list[1]["exists"], json!(true));
    assert!(list.iter().all(|library| library["optional"] == json!(true)), "{list:#?}");
    assert_eq!(list[1]["path"], machine.program_dir.join(WINDOW_LIBRARY_NAMES[1]).display().to_string());
    // The programs' list stays the six programs.
    assert_eq!(value["programs"].as_array().unwrap().len(), 6);

    // Two of them gone: said in the same one line.
    for name in [WINDOW_LIBRARY_NAMES[0], WINDOW_LIBRARY_NAMES[3]] {
        std::fs::remove_file(machine.program_dir.join(name)).unwrap();
    }
    let report = status(&machine.env());
    let text = to_text(&report);
    assert!(
        text.contains(
            "  the window's libraries: 3 of 5 there, and they pass the file check; missing: \
             d3dcompiler_47_cor3.dll, vcruntime140_cor3.dll\n"
        ),
        "{text}"
    );
    assert_eq!(status_json(&report)["window_libraries"][0]["exists"], json!(false));

    // Uninstall removes them by name, a library's leftover too, and the
    // staging folder with its libraries.
    std::fs::write(machine.program_dir.join("wpfgfx_cor3.dll.old.5"), b"left behind").unwrap();
    machine.own_exe = machine.source_dir.join(CLI_EXE_NAME);
    machine.hooks.said.borrow_mut().clear();
    uninstall(&machine.env()).unwrap();
    let said = machine.said();
    assert!(said.contains("penimc_cor3.dll"), "{said}");
    assert!(said.contains("the installed programs are gone"), "{said}");
    assert!(!machine.program_dir.exists(), "{said}");
    assert!(!dir.exists(), "{said}");
}

#[test]
fn step_5_moves_the_libraries_before_the_window_and_writes_everything_before_it_moves() {
    // The window held after step 2 looked: the five libraries are replaced,
    // the window and the other programs are not.
    let machine = with_libraries_in_build(with_old_libraries(
        Machine::new("liborder").with_old_install(State::Stopped),
    ));
    let env = machine.env();
    let mut progress = Progress::new(env.hooks);
    let window = machine.program_dir.join(WINDOW_EXE_NAME);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0x1).open(&window).unwrap();
    let message = programs::copy_programs(
        &env,
        &machine.source_dir,
        &machine.program_dir,
        Build::WindowWithLibraries,
        &mut progress,
    )
    .unwrap_err();
    drop(held);
    // The window that stayed is said to lie beside this build's libraries.
    assert!(
        message.ends_with(&format!(
            "Already replaced: {}; not replaced: gputuner-window.exe. The installed window {} is \
             still the earlier one and now lies beside this build's libraries; it may not start \
             until install is run again.",
            WINDOW_LIBRARY_NAMES.join(", "),
            window.display()
        )),
        "{message}"
    );
    for name in WINDOW_LIBRARY_NAMES {
        assert_eq!(installed(&machine, name), new_library(name));
    }
    assert_eq!(installed(&machine, WINDOW_EXE_NAME), OLD_WINDOW_BYTES);
    assert_eq!(installed(&machine, CLI_EXE_NAME), b"command line program, old build");
    assert_eq!(installed(&machine, SERVICE_EXE_NAME), b"service program, old build");
    assert_eq!(Machine::names_in(&machine.program_dir), before_the_load(all_sorted()));

    // The last `.new` cannot be written (a folder stands under its name):
    // nothing was moved or replaced, and the `.new` files written are gone.
    let machine = with_libraries_in_build(with_old_libraries(
        Machine::new("libwritefirst").with_old_install(State::Stopped),
    ));
    let last = format!("{}.new", WINDOW_LIBRARY_NAMES[4]);
    std::fs::create_dir(machine.program_dir.join(&last)).unwrap();
    let env = machine.env();
    let mut progress = Progress::new(env.hooks);
    let message = programs::copy_programs(
        &env,
        &machine.source_dir,
        &machine.program_dir,
        Build::WindowWithLibraries,
        &mut progress,
    )
    .unwrap_err();
    assert!(message.ends_with("The installed programs were not changed."), "{message}");
    for name in WINDOW_LIBRARY_NAMES {
        assert_eq!(installed(&machine, name), old_library(name));
    }
    assert_eq!(installed(&machine, WINDOW_EXE_NAME), OLD_WINDOW_BYTES);
    let mut expected = before_the_load(all_sorted());
    expected.push(last);
    expected.sort();
    assert_eq!(Machine::names_in(&machine.program_dir), expected);
}

#[test]
fn a_library_held_open_without_sharing_stops_install_in_step_2_with_nothing_changed() {
    let machine = with_libraries_in_build(with_old_libraries(
        Machine::new("libheld").with_old_install(State::Running),
    ));
    let library = machine.program_dir.join(WINDOW_LIBRARY_NAMES[3]);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&library).unwrap();
    let (step, message, _) = failure(install(&machine.env()).unwrap_err());
    drop(held);
    assert_eq!(step, "Step 2 (program folder)");
    assert!(
        message.contains(&format!(
            "Another program has {} open in a way that keeps it from being replaced or taken \
             away.",
            library.display()
        )),
        "{message}"
    );
    assert!(message.ends_with("Nothing was changed."), "{message}");
    assert_eq!(machine.events(), ["probe"]);
    assert_eq!(machine.control.state(), Some(State::Running));
    assert_eq!(installed(&machine, WINDOW_LIBRARY_NAMES[3]), old_library(WINDOW_LIBRARY_NAMES[3]));

    // A window alone takes the libraries away, so a held one stops it too.
    let machine = with_window_in_build(with_old_libraries(
        Machine::new("libheldalone").with_old_install(State::Running),
    ));
    let library = machine.program_dir.join(WINDOW_LIBRARY_NAMES[0]);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&library).unwrap();
    let (step, _, _) = failure(install(&machine.env()).unwrap_err());
    drop(held);
    assert_eq!(step, "Step 2 (program folder)");
    assert_eq!(Machine::names_in(&machine.program_dir), before_the_load(all_sorted()));
}

#[test]
fn a_window_alone_takes_the_libraries_of_an_earlier_install_away() {
    let machine = with_window_in_build(with_old_libraries(
        Machine::new("libgone").with_old_install(State::Running),
    ));
    install(&machine.env()).unwrap();
    assert_eq!(Machine::names_in(&machine.program_dir), programs_sorted());
    assert_eq!(installed(&machine, WINDOW_EXE_NAME), NEW_WINDOW_BYTES);
    let line = format!(
        "This build's window comes without its libraries (it needs the machine's own .NET \
         runtime), so the libraries an earlier install put beside it were taken away from {}: {}.",
        machine.program_dir.display(),
        programs::names_in_words(&WINDOW_LIBRARY_NAMES)
    );
    assert!(machine.hooks.said.borrow().contains(&line), "{}", machine.said());
}

#[test]
fn a_library_in_use_is_renamed_aside_and_removed_by_the_next_install() {
    let machine = with_window_in_build(with_old_libraries(
        Machine::new("libinuse").with_old_install(State::Stopped),
    ));
    let name = WINDOW_LIBRARY_NAMES[2];
    let mapped = Mapped::at(&machine.program_dir.join(name));
    install(&machine.env()).unwrap();
    let aside = format!("{name}.old.{}", machine.hooks.now_ms.get());
    let mut expected = programs_sorted();
    expected.push(aside.clone());
    expected.sort();
    assert_eq!(Machine::names_in(&machine.program_dir), expected);
    let said = machine.said();
    assert!(
        said.contains(&format!(
            "was renamed aside and is removed by a later install or uninstall: {aside}."
        )),
        "{said}"
    );
    assert!(said.contains("were taken away from"), "{said}");
    drop(mapped);
    machine.control.service.borrow_mut().as_mut().unwrap().1 = super::status(State::Stopped, None);
    install(&machine.env()).unwrap();
    assert_eq!(Machine::names_in(&machine.program_dir), programs_sorted());
}

#[test]
fn a_build_without_a_window_leaves_installed_libraries_where_they_are() {
    let machine = with_old_libraries(Machine::new("libkept").with_old_install(State::Running));
    install(&machine.env()).unwrap();
    assert_eq!(Machine::names_in(&machine.program_dir), all_sorted());
    for name in WINDOW_LIBRARY_NAMES {
        assert_eq!(installed(&machine, name), old_library(name));
    }
    let said = machine.said();
    let line = format!(
        "The window's libraries an earlier install put in {} were left where they are: {}.",
        machine.program_dir.display(),
        programs::names_in_words(&WINDOW_LIBRARY_NAMES)
    );
    assert!(said.contains(&line), "{said}");
}

#[test]
fn the_access_lists_of_installed_libraries_are_narrowed() {
    // Installed by an earlier build: a library with a list that lets an
    // account outside the trust read and run it.
    let mut machine =
        with_old_libraries(Machine::new("libnarrow").with_old_install(State::Running));
    let name = WINDOW_LIBRARY_NAMES[1];
    let library = machine.program_dir.join(name);
    Machine::grant(&library, &format!("*{}:(RX)", super::OUTSIDER));
    // Run from the program folder: nothing is copied, the lists are narrowed.
    machine.own_exe = machine.program_dir.join(CLI_EXE_NAME);
    install(&machine.env()).unwrap();
    let said = machine.said();
    assert!(
        said.contains(&format!(
            "Narrowed the access list of {}: ordinary users may read and run it, no more.",
            library.display()
        )),
        "{said}"
    );
    let found = secure_dir::file_security(&library).unwrap();
    assert_eq!(users_entries(&found), [(USERS_PROGRAM_RIGHTS, 0)]);
}

#[test]
fn both_folders_know_the_libraries_and_their_leftovers_in_any_case() {
    use folders::Entry as Installed;
    use staging::Entry as Staging;
    for name in ["d3dcompiler_47_cor3.dll", "D3DCompiler_47_cor3.dll", "WPFGFX_COR3.DLL"] {
        assert_eq!(folders::classify(name), Installed::Library, "{name}");
        assert_eq!(staging::classify(name), Staging::Library, "{name}");
    }
    for name in ["PenImc_cor3.dll.new", "vcruntime140_cor3.dll.old.1794000000123"] {
        assert_eq!(folders::classify(name), Installed::Leftover, "{name}");
    }
    assert_eq!(staging::classify("PenImc_cor3.dll.new"), Staging::New);
    assert_eq!(staging::classify("vcruntime140_cor3.dll.OLD.17"), Staging::Aside);
    for name in ["penimc_cor3.dll.old.", "penimc_cor3.dll.bak", "penimc_cor3", "other_cor3.dll"] {
        assert_eq!(folders::classify(name), Installed::Unexpected, "{name}");
        assert_eq!(staging::classify(name), Staging::Unexpected, "{name}");
    }
    // A program's name aside is still not one stage leaves.
    assert_eq!(staging::classify("gputuner-window.exe.old.1"), Staging::Unexpected);

    // Install removes a library's leftovers at its start.
    let machine = with_libraries_in_build(with_old_libraries(
        Machine::new("libleftovers").with_old_install(State::Stopped),
    ));
    for name in ["penimc_cor3.dll.new", "PenImc_cor3.dll.old.1794000000001"] {
        std::fs::write(machine.program_dir.join(name), b"left behind").unwrap();
    }
    install(&machine.env()).unwrap();
    assert_eq!(Machine::names_in(&machine.program_dir), all_sorted());
    assert!(machine.said().contains("Removed leftovers of an earlier install"));

    // Stage removes them from the staging folder, and uses a folder that
    // holds them.
    let machine = with_libraries_in_build(Machine::new("libstageleft"));
    staged(&machine);
    let dir = staging_of(&machine);
    for name in ["penimc_cor3.dll.new", "wpfgfx_cor3.dll.old.1794000000001"] {
        std::fs::write(dir.join(name), b"left behind").unwrap();
    }
    staged(&machine);
    assert_eq!(Machine::names_in(&dir), all_sorted());
}

#[test]
fn a_restage_without_the_libraries_takes_the_earlier_ones_away() {
    let machine = with_libraries_in_build(Machine::new("librestage"));
    staged(&machine);
    let dir = staging_of(&machine);
    assert_eq!(Machine::names_in(&dir), all_sorted());
    // The window alone now: the staging folder holds one build.
    for name in WINDOW_LIBRARY_NAMES {
        let _ = std::fs::remove_file(machine.source_dir.join(name));
    }
    std::fs::remove_file(machine.source_dir.join("D3DCompiler_47_cor3.dll")).ok();
    machine.hooks.said.borrow_mut().clear();
    let staged = staged(&machine);
    assert!(staged.window && !staged.libraries && staged.replaced);
    assert_eq!(staged.files.len(), 6);
    assert_eq!(Machine::names_in(&dir), programs_sorted());
    let line = format!(
        "This build holds none of the window's libraries, so those an earlier stage put in {} \
         were taken away: {}.",
        dir.display(),
        programs::names_in_words(&WINDOW_LIBRARY_NAMES)
    );
    assert!(staged.report.lines.contains(&line), "{:#?}", staged.report.lines);
    assert!(machine.said().contains("These six files are what install will put"));
    assert_eq!(stage_json(&staged)["window_libraries_in_build"], json!(false));
}

#[test]
fn a_restage_that_cannot_take_a_library_away_leaves_the_staged_window_as_it_was() {
    let machine = with_libraries_in_build(Machine::new("librestageheld"));
    staged(&machine);
    let dir = staging_of(&machine);
    // The window alone now, and a new one; a staged library is held open
    // without sharing, so it cannot be taken away.
    for name in WINDOW_LIBRARY_NAMES {
        let _ = std::fs::remove_file(machine.source_dir.join(name));
    }
    std::fs::remove_file(machine.source_dir.join("D3DCompiler_47_cor3.dll")).ok();
    std::fs::write(machine.source_dir.join(WINDOW_EXE_NAME), b"window, newer build").unwrap();
    let library = dir.join(WINDOW_LIBRARY_NAMES[2]);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&library).unwrap();
    let result = stage(&machine.env());
    drop(held);
    let (step, message, _) = failure(result.unwrap_err());
    assert_eq!(step, "Stage");
    assert!(message.contains(&library.display().to_string()), "{message}");
    // The libraries go before any move: the staged window is still the one
    // that came with them, and no `.new` file is left. The two taken away
    // before the held one are named.
    assert_eq!(std::fs::read(dir.join(WINDOW_EXE_NAME)).unwrap(), NEW_WINDOW_BYTES);
    let mut left: Vec<String> = all_sorted();
    left.retain(|name| !WINDOW_LIBRARY_NAMES[..2].contains(&name.as_str()));
    assert_eq!(Machine::names_in(&dir), left);
    assert!(
        message.contains(&format!("Already taken away: {}.", WINDOW_LIBRARY_NAMES[..2].join(", "))),
        "{message}"
    );
    assert!(message.contains("which install refuses; run stage again"), "{message}");
}

#[test]
fn a_take_away_that_fails_partway_says_the_window_lacks_its_libraries_and_names_what_was_set_aside(
) {
    // The second library is in use (renamed aside), the fourth is held
    // without sharing (cannot be taken away at all).
    let machine = with_window_in_build(with_old_libraries(
        Machine::new("libawayfails").with_old_install(State::Stopped),
    ));
    let mapped = Mapped::at(&machine.program_dir.join(WINDOW_LIBRARY_NAMES[1]));
    let fourth = machine.program_dir.join(WINDOW_LIBRARY_NAMES[3]);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&fourth).unwrap();
    let env = machine.env();
    let mut progress = Progress::new(env.hooks);
    let result = programs::copy_programs(
        &env,
        &machine.source_dir,
        &machine.program_dir,
        Build::WindowAlone,
        &mut progress,
    );
    drop(held);
    let names = Machine::names_in(&machine.program_dir);
    drop(mapped);
    let message = result.unwrap_err();
    let aside_prefix = format!("{}.old.", WINDOW_LIBRARY_NAMES[1]);
    let aside: Vec<&String> = names.iter().filter(|name| name.starts_with(&aside_prefix)).collect();
    assert_eq!(aside.len(), 1, "{names:?}");
    let window = machine.program_dir.join(WINDOW_EXE_NAME);
    assert!(
        message.ends_with(&format!(
            "Already taken away: {}; not taken away: {}. Renamed aside before the failure, and \
             removed by a later install or uninstall: {}. The installed window {} now lacks its \
             libraries and will not start until install is run again.",
            WINDOW_LIBRARY_NAMES[..3].join(", "),
            WINDOW_LIBRARY_NAMES[3],
            aside[0],
            window.display()
        )),
        "{message}"
    );
    assert_eq!(installed(&machine, WINDOW_EXE_NAME), OLD_WINDOW_BYTES);
    assert!(!names.iter().any(|name| name.ends_with(".new")), "{names:?}");

    // All five taken away, then the window cannot be moved: said the same.
    let machine = with_window_in_build(with_old_libraries(
        Machine::new("libwindowstays").with_old_install(State::Stopped),
    ));
    let window = machine.program_dir.join(WINDOW_EXE_NAME);
    let held = std::fs::OpenOptions::new().read(true).share_mode(0x1).open(&window).unwrap();
    let env = machine.env();
    let mut progress = Progress::new(env.hooks);
    let message = programs::copy_programs(
        &env,
        &machine.source_dir,
        &machine.program_dir,
        Build::WindowAlone,
        &mut progress,
    )
    .unwrap_err();
    drop(held);
    assert!(
        message.ends_with(&format!(
            "Already taken away: {}; not replaced: gputuner-window.exe. The installed window {} \
             now lacks its libraries and will not start until install is run again.",
            WINDOW_LIBRARY_NAMES.join(", "),
            window.display()
        )),
        "{message}"
    );
    assert_eq!(installed(&machine, WINDOW_EXE_NAME), OLD_WINDOW_BYTES);
    assert_eq!(Machine::names_in(&machine.program_dir), before_the_load(programs_sorted()));
}

#[test]
fn install_from_the_program_folder_says_what_is_not_whole_and_writes_no_shortcut_to_it() {
    // A window with only part of its libraries.
    let mut machine =
        with_old_libraries(Machine::new("libpartinstalled").with_old_install(State::Running));
    for name in [WINDOW_LIBRARY_NAMES[1], WINDOW_LIBRARY_NAMES[4]] {
        std::fs::remove_file(machine.program_dir.join(name)).unwrap();
    }
    machine.own_exe = machine.program_dir.join(CLI_EXE_NAME);
    let report = install(&machine.env()).unwrap();
    let problem = format!(
        "{} holds gputuner-window.exe with only part of its libraries, so it is not a whole \
         install: missing penimc_cor3.dll and wpfgfx_cor3.dll. A build holds the window with all \
         five of its libraries, the window alone, or no window.",
        machine.program_dir.display()
    );
    let line = format!(
        "{WARNING_PREFIX}{problem} Install goes on, so that the service can be put right; to \
         put the window right, install a whole build from the folder it was unpacked to."
    );
    assert!(report.lines.contains(&line), "{:#?}", report.lines);
    let no_shortcut = format!("{WARNING_PREFIX}No Start menu shortcut was written: {problem}");
    assert!(report.lines.contains(&no_shortcut), "{:#?}", report.lines);
    assert!(machine.start_menu.written.borrow().is_empty());
    assert_eq!(machine.control.state(), Some(State::Running));

    // Libraries without a window: said, and no shortcut, as there is no
    // window for one.
    let mut machine = Machine::new("libnowindowinstalled").with_old_install(State::Running);
    let _ = std::fs::remove_file(machine.program_dir.join(WINDOW_EXE_NAME));
    for name in WINDOW_LIBRARY_NAMES {
        std::fs::write(machine.program_dir.join(name), old_library(name)).unwrap();
    }
    machine.own_exe = machine.program_dir.join(CLI_EXE_NAME);
    let report = install(&machine.env()).unwrap();
    let said = report.lines.join("\n");
    assert!(
        said.contains(&format!(
            "{} holds libraries of the window (",
            machine.program_dir.display()
        )),
        "{said}"
    );
    assert!(said.contains("but no gputuner-window.exe, so it is not a whole install"), "{said}");
    assert!(said.contains("Install goes on, so that the service can be put right"), "{said}");
    assert!(machine.start_menu.written.borrow().is_empty());
    assert_eq!(Machine::names_in(&machine.program_dir).len(), 8, "{said}");
}
