//! Prints what the NVIDIA backend can read on this machine, as pretty JSON.
//! Read-only: identity, capabilities, limits, controls, the power reading
//! (power policies, platform power budget, the power limit in force),
//! modifications, the V/F curve point count, three samples one second apart,
//! the raw thermal policy limit buffer of each GPU, and a short raw section
//! of the power buffers for comparing machines, with what a write of each
//! policy's own limit would send.
//!
//! Nothing is written. None of the crate's three calls that set something
//! is made here: not the one that sets the temperature limit, and not the
//! ones that set a power policy's limit and the platform controller's
//! packet, which cannot be reached from an example at all. What a write
//! would send is built in memory and compared, and nothing is sent. Whether
//! the driver offers a set call is only looked up. The platform
//! controller's client is opened and closed, which changes nothing in the
//! driver.

use std::time::{Duration, Instant};

use gt_core::backend::GpuBackend;
use gt_gpu_nvidia::nvapi::platform::{decode_packet, packet_to_send, PlatformClient};
use gt_gpu_nvidia::nvapi::power::{
    decode_monitor_info, decode_policy_info, decode_policy_limits, policy_limits_to_send,
    PolicyInfo, PolicyMask,
};
use gt_gpu_nvidia::nvapi::tuning::policy_limit_to_send;
use gt_gpu_nvidia::nvapi::{Nvapi, PhysicalGpu};
use gt_gpu_nvidia::NvidiaBackend;
use serde_json::{json, to_string_pretty};

/// Bytes as two-digit hexadecimal numbers, sixteen to a line.
fn hex(bytes: &[u8]) -> String {
    let line = |chunk: &[u8]| chunk.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ");
    bytes.chunks(16).map(line).collect::<Vec<_>>().join("\n  ")
}

/// The first `len` bytes of `bytes`, or all of them when there are fewer.
fn head(bytes: &[u8], len: usize) -> &[u8] {
    bytes.get(..len).unwrap_or(bytes)
}

/// Mask words as hexadecimal numbers.
fn words(words: &[u32]) -> String {
    words.iter().map(|word| format!("{word:#010x}")).collect::<Vec<_>>().join(" ")
}

/// How long something took, in milliseconds.
fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

/// Prints each GPU's thermal policy limit buffer exactly as the driver
/// returns it, and checks, without calling anything, that a write of the
/// limit that is already there would send those same bytes back.
fn print_limit_buffers(gpus: &[PhysicalGpu<'_>]) {
    for (index, gpu) in gpus.iter().enumerate() {
        let read = match gpu.thermal_policy_limit_buffer() {
            Ok(read) => read,
            Err(e) => {
                println!("thermal policy limit buffer of NVAPI GPU {index}: not readable ({e})");
                continue;
            }
        };
        println!("thermal policy limit buffer of NVAPI GPU {index} (as read):\n  {}", hex(&read));
        match gpu.thermal_policy_limit_mc().and_then(|now| policy_limit_to_send(&read, now)) {
            Ok(send) => println!(
                "  a write of the limit that is there would send {} (nothing was sent)",
                if send == read { "these bytes unchanged" } else { "DIFFERENT bytes" }
            ),
            Err(e) => println!("  the buffer to send cannot be built ({e}); nothing was sent"),
        }
        println!("  the driver offers the set call: {}", gpu.can_set_thermal_policy_limit());
    }
}

/// Prints the raw side of each GPU's power policies, for comparing
/// machines: the mask words, how many policies and channels were found,
/// and the start of the policy info and monitor info buffers. Get calls only.
fn print_policy_buffers(gpus: &[PhysicalGpu<'_>]) {
    for (index, gpu) in gpus.iter().enumerate() {
        println!("power policies of NVAPI GPU {index} (raw):");
        let started = Instant::now();
        match gpu.power_policy_info_buffer() {
            Ok(buffer) => {
                let took = ms(started);
                match decode_policy_info(&buffer) {
                    Ok(info) => {
                        println!(
                            "  policy info: {} policies, read in {took:.2} ms; index 255 named: {}",
                            info.policies.len(),
                            info.last_place_named
                        );
                        println!("  policy mask words: {}", words(&info.mask.words()));
                        let started = Instant::now();
                        match gpu.power_policy_limits(&info.mask) {
                            Ok(limits) => println!(
                                "  policy limits: {} read in {:.2} ms; mask words after the call: {}",
                                limits.limits.len(),
                                ms(started),
                                words(&limits.mask.words())
                            ),
                            Err(e) => println!("  policy limits: not readable ({e})"),
                        }
                        print_unchanged_policy_writes(gpu, &info);
                    }
                    Err(e) => println!("  policy info: not decodable ({e})"),
                }
                println!("  policy info, first 0x100 bytes:\n  {}", hex(head(&buffer, 0x100)));
            }
            Err(e) => println!("  policy info: not readable ({e})"),
        }
        let started = Instant::now();
        match gpu.power_monitor_info_buffer() {
            Ok(buffer) => {
                let took = ms(started);
                match decode_monitor_info(&buffer) {
                    Ok(info) => println!(
                        "  monitor info: {} channels, read in {took:.2} ms; channel mask: {:#010x}",
                        info.channels.len(),
                        info.mask
                    ),
                    Err(e) => println!("  monitor info: not decodable ({e})"),
                }
                println!("  monitor info, first 0x34 bytes:\n  {}", hex(head(&buffer, 0x34)));
            }
            Err(e) => println!("  monitor info: not readable ({e})"),
        }
        // Only looked up; nothing is called.
        let offered = gpu.can_set_power_policy_limit();
        println!("  the driver offers the policy limit set call: {offered}");
    }
}

/// For every policy that holds a limit of its own, reads the limits buffer
/// for that one policy, as a write would, and builds in memory what a write
/// of the limit that is there would send. Says whether that is the buffer
/// as it was read. Get calls only; nothing is sent.
fn print_unchanged_policy_writes(gpu: &PhysicalGpu<'_>, info: &PolicyInfo) {
    for policy in &info.policies {
        let one = PolicyMask::naming([policy.index]);
        let read = match gpu.power_policy_limits_buffer(&one) {
            Ok(read) => read,
            Err(e) => {
                println!("  policy {}: limits for it alone not readable ({e})", policy.index);
                continue;
            }
        };
        let decoded = decode_policy_limits(&read).ok();
        let limit = decoded.and_then(|l| l.limit_of(policy.index).copied());
        let Some(limit) = limit.and_then(|l| l.limit) else {
            println!("  policy {}: holds no limit of its own; no write is built", policy.index);
            continue;
        };
        let sent = match policy_limits_to_send(&read, policy.index, policy.policy_type, limit) {
            Ok(send) if send == read => "these bytes unchanged".to_owned(),
            Ok(_) => "DIFFERENT bytes".to_owned(),
            Err(e) => format!("nothing, because it is refused ({e})"),
        };
        println!(
            "  policy {}: a write of its limit {limit} would send {sent} (nothing was sent)",
            policy.index
        );
    }
}

/// Opens the platform controller's client beside the backend's own, prints
/// the start of the packet as the library fills it, and closes the client
/// again. It also checks, without calling anything, that a write of the
/// values that are already there would send the packet back unchanged. The
/// calls take no GPU handle, so this is done only on a machine with exactly
/// one NVIDIA GPU.
fn print_platform_packet(api: &Nvapi, gpu_count: usize) {
    if gpu_count != 1 {
        println!("platform controller packet: not read, because NVAPI lists {gpu_count} GPUs");
        return;
    }
    let client = match PlatformClient::open(api) {
        Ok(client) => client,
        Err(e) => return println!("platform controller: not opened ({e})"),
    };
    let started = Instant::now();
    match client.read_buffer() {
        Ok(packet) => {
            let took = ms(started);
            let bytes = packet.as_bytes();
            println!("platform controller packet, read in {took:.3} ms, first 0x60 bytes:");
            println!("  {}", hex(head(bytes, 0x60)));
            match decode_packet(bytes) {
                Ok(values) => {
                    println!("  decoded: {values:?}");
                    print_unchanged_write(bytes, values.envelope_mw);
                }
                Err(e) => println!("  not decodable ({e})"),
            }
        }
        Err(e) => println!("platform controller packet: not readable ({e})"),
    }
    println!("  the driver offers the set call: {}", client.can_write());
}

/// Builds, in memory, what a write of the envelope the packet already holds
/// would send, and says whether that is the packet as it was read. Nothing
/// is called and nothing is sent.
fn print_unchanged_write(read: &[u8], envelope_mw: Option<u32>) {
    let Some(envelope_mw) = envelope_mw else {
        return println!("  the packet holds no envelope, so no write of it is built");
    };
    match packet_to_send(read, envelope_mw) {
        Ok(send) => {
            let same = send.as_bytes() == read;
            let sent = if same { "this packet unchanged" } else { "DIFFERENT bytes" };
            println!("  a write of the envelope that is there would send {sent} (nothing was sent)");
        }
        Err(e) => println!("  the packet to send cannot be built ({e}); nothing was sent"),
    }
}

/// The raw buffers: the thermal policy limit, the power policies and the
/// platform controller's packet.
fn print_raw_buffers() {
    let api = match Nvapi::load() {
        Ok(api) => api,
        Err(e) => return println!("raw buffers: NVAPI did not load ({e})"),
    };
    let gpus = match api.physical_gpus() {
        Ok(gpus) => gpus,
        Err(e) => return println!("raw buffers: no GPU handles ({e})"),
    };
    print_limit_buffers(&gpus);
    print_policy_buffers(&gpus);
    print_platform_packet(&api, gpus.len());
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let backends = NvidiaBackend::open_all();
    if backends.is_empty() {
        println!("no NVIDIA GPU found");
        return Ok(());
    }
    for b in &backends {
        let id = b.id().clone();
        println!("== {id}");
        println!("backend: {}", to_string_pretty(&b.describe())?);
        println!("health: {:?}", b.health());
        println!("identity: {}", to_string_pretty(&b.identity())?);
        println!("capabilities: {}", to_string_pretty(&b.capabilities(&id))?);
        println!("limits: {}", to_string_pretty(&b.read_limits(&id))?);
        println!("controls: {}", to_string_pretty(&b.read_controls(&id))?);
        let started = Instant::now();
        let power = b.read_power(&id);
        println!("power (read in {:.2} ms): {}", ms(started), to_string_pretty(&power)?);
        let mods = b.detect_modifications(&id);
        println!("modifications: {}", to_string_pretty(&mods)?);
        let curve = b.read_curve(&id);
        let summary = json!({
            "points": curve.value.as_ref().map(|c| c.len()),
            "editable_points": curve.value.as_ref().map(|c| c.editable_count()),
            "errors": curve.errors,
        });
        println!("curve: {}", to_string_pretty(&summary)?);
        let start = Instant::now();
        for n in 0..3 {
            if n > 0 {
                std::thread::sleep(Duration::from_secs(1));
            }
            let started = Instant::now();
            let sample = b.sample(&id, start.elapsed().as_millis() as u64);
            println!("sample {} (read in {:.2} ms): {}", n + 1, ms(started), to_string_pretty(&sample)?);
        }
        println!("modification count: {}", mods.value.len());
    }
    print_raw_buffers();
    // The raw section opened a second platform controller client and closed
    // it again. The backend's own client must still answer.
    for b in &backends {
        let budget = b.sample(b.id(), 0).value.platform_power_budget;
        println!("platform power budget of {} after the raw section: {budget:?}", b.id());
    }
    Ok(())
}
