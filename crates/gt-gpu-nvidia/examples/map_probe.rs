//! Walks a firmware image file and builds its map against the NVIDIA GPU of
//! this machine:
//!
//! ```text
//! cargo run -p gt-gpu-nvidia --example map_probe -- <firmware image file>
//! ```
//!
//! It prints what the walk found (the images, the information table and
//! its tokens, the firmware version, the Power Policy Table pointer before
//! and after it is moved, the table's four header bytes), then, for each
//! NVIDIA GPU, the values in its driver key and the map, or the reason
//! there is none.
//!
//! Read-only. The file is read and never written. The GPU's driver key is
//! opened for query alone, and the driver is only asked for its identity
//! and its power policies. Nothing is stored anywhere.

use std::path::Path;
use std::process::ExitCode;

use gt_core::backend::GpuBackend;
use gt_core::ceiling::{MapField, OverrideValue, PowerMap, FIRMWARE_IMAGE_MAX_BYTES};
use gt_gpu_nvidia::firmware::{from_image_start, Firmware, RomImage};
use gt_gpu_nvidia::NvidiaBackend;

/// Reads the file, unless it is larger than a firmware image file may be.
fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > FIRMWARE_IMAGE_MAX_BYTES as u64 {
        return Err(format!("it holds {size} bytes, more than a firmware image file may"));
    }
    std::fs::read(path).map_err(|e| e.to_string())
}

/// One image in a line.
fn image_line(image: &RomImage) -> String {
    let kind = match image.code_type {
        0 => " (PC-compatible)",
        3 => " (UEFI)",
        _ => "",
    };
    format!(
        "at {:#x}, {:#x} bytes, vendor {:04X}, device {:04X}, code type {}{kind}, {}",
        image.start,
        image.len,
        image.vendor_id,
        image.device_id,
        image.code_type,
        if image.last { "marked as the last" } else { "another follows" }
    )
}

/// Prints what the walk finds in the file, as far as it gets.
fn print_walk(file: &[u8]) {
    let firmware = match Firmware::read(file) {
        Ok(firmware) => firmware,
        Err(e) => return println!("walk: stopped ({e})"),
    };
    println!("images: {}", firmware.images.len());
    for image in &firmware.images {
        println!("  {}", image_line(image));
    }
    println!("PC-compatible image: at {:#x}, {:#x} bytes", firmware.pc.start, firmware.pc.len);
    match &firmware.following {
        Some(next) => {
            println!("image after it: code type {}, {:#x} bytes", next.code_type, next.len)
        }
        None => println!("image after it: none"),
    }
    let table = &firmware.table;
    println!(
        "information table: header at {:#x} of the PC-compatible image ({} bytes, checksum \
         holds), {} tokens of {} bytes",
        table.header_offset,
        table.header_bytes,
        table.tokens.len(),
        table.token_bytes
    );
    for token in &table.tokens {
        println!(
            "  token {:#04x}: data version {}, {} bytes at {:#x}",
            token.id, token.data_version, token.data_size, token.data_pointer
        );
    }
    println!("firmware version: {}", firmware.version);
    match firmware.table_pointer(file) {
        Ok(pointer) => println!(
            "power policy table pointer: {:#x} as stored, {:#x} after it is moved",
            pointer.stored, pointer.moved
        ),
        Err(e) => return println!("power policy table pointer: none ({e})"),
    }
    match firmware.policy_table(file) {
        Ok(table) => {
            let image = from_image_start(file, &firmware.pc);
            let start = table.offset as usize;
            let head = image.get(start..).and_then(|rest| rest.get(..4)).unwrap_or(&[]);
            let head: Vec<String> = head.iter().map(|byte| format!("{byte:02x}")).collect();
            println!(
                "power policy table: at {:#x}, header bytes {} (a header of {} bytes, {} entries \
                 of {} bytes)",
                table.offset,
                head.join(" "),
                table.header_bytes,
                table.entries,
                table.entry_bytes
            );
        }
        Err(e) => println!("power policy table: none ({e})"),
    }
}

/// Prints the values in a GPU's driver key.
fn print_values(values: &[OverrideValue]) {
    if values.is_empty() {
        return println!("values in the GPU's driver key: none");
    }
    println!("values in the GPU's driver key: {}", values.len());
    for value in values {
        match &value.record {
            Some(record) => println!(
                "  {}: {} (version {}, offset {:#x}, puts {})",
                value.name,
                value.data_hex,
                record.version_hex.as_deref().unwrap_or("any"),
                record.offset,
                record.value
            ),
            None => println!("  {}: {} (not in a form this build knows)", value.name, value.data_hex),
        }
    }
}

/// One field of the map in a few words.
fn field_words(field: &MapField) -> String {
    let mark = if field.confirmed { "" } else { " (unconfirmed)" };
    format!("{} at {:#x}{mark}", field.factory, field.offset)
}

/// Prints a map.
fn print_map(map: &PowerMap) {
    println!(
        "map: firmware {}, table at {:#x}, {} entries of {} bytes, the minimum {} bytes into an \
         entry, key effect {:?}",
        map.firmware_version,
        map.table_offset,
        map.entries,
        map.entry_bytes,
        map.field_position,
        map.key_effect
    );
    for policy in &map.policies {
        println!(
            "  policy {:>3} {:?} {:?}: minimum {}, default {}, maximum {}",
            policy.index,
            policy.role,
            policy.unit,
            field_words(&policy.min),
            field_words(&policy.default),
            field_words(&policy.max)
        );
    }
    println!("  every field confirmed and nothing in the key: {}", map.proves_factory());
}

fn main() -> ExitCode {
    let Some(path) = std::env::args_os().nth(1) else {
        eprintln!("usage: map_probe <firmware image file>");
        return ExitCode::from(2);
    };
    let path = Path::new(&path);
    let file = match read_file(path) {
        Ok(file) => file,
        Err(e) => {
            eprintln!("{} cannot be read: {e}", path.display());
            return ExitCode::FAILURE;
        }
    };
    println!("file: {} ({} bytes)", path.display(), file.len());
    print_walk(&file);

    let backends = NvidiaBackend::open_all();
    if backends.is_empty() {
        println!("no NVIDIA GPU found, so no map is built");
    }
    for backend in &backends {
        let id = backend.id().clone();
        let identity = backend.identity().value;
        println!(
            "== {id}: device {}, firmware version {}",
            identity.pci.map_or("n/a".to_owned(), |pci| format!("{:04X}", pci.device_id)),
            identity.vbios_version.as_deref().unwrap_or("n/a")
        );
        match backend.read_override_values(&id) {
            Ok(values) => print_values(&values),
            Err(e) => println!("values in the GPU's driver key: not readable ({e})"),
        }
        match backend.build_power_map(&id, &file) {
            Ok(map) => print_map(&map),
            Err(e) => {
                let image = if e.refuses_image() { "refused" } else { "kept" };
                println!("no map (the image would be {image}): {e}");
            }
        }
    }
    ExitCode::SUCCESS
}
