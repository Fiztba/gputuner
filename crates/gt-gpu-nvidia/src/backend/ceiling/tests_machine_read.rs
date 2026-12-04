//! The one test that asks the real driver for its firmware image. It is
//! ignored: the read wakes a sleeping GPU, so it never runs with the suite.
//! Run it on purpose, from a terminal that is not elevated:
//!
//! ```text
//! cargo test -p gt-gpu-nvidia the_driver_of_this_machine_hands_over -- --ignored --nocapture
//! ```
//!
//! It reads only: the image, and what a map is built against. Nothing is
//! written anywhere, and no byte of the image is printed or kept.

use gt_core::backend::GpuBackend;

use crate::backend::NvidiaBackend;
use crate::firmware::Firmware;
use crate::nvapi::image::BUFFER_LEN;

#[test]
#[ignore = "wakes the GPU: run on purpose, see this file's comment"]
fn the_driver_of_this_machine_hands_over_an_image_that_is_this_gpus() {
    for b in NvidiaBackend::open_all() {
        if let Err(why) = b.can_read_firmware_image(b.id()) {
            println!("{}: the driver offers no read: {why}", b.id());
            continue;
        }
        let image = b.read_firmware_image(b.id()).expect("the driver hands the image over");
        assert!(!image.is_empty() && image.len() <= BUFFER_LEN as usize);
        let firmware = Firmware::read(&image).expect("what came is a firmware image");
        println!(
            "{}: {} bytes, {} image(s), firmware version {}",
            b.id(),
            image.len(),
            firmware.images.len(),
            firmware.version
        );
        // The backend's own checks of device and firmware version: whatever
        // else a map lacks today, the image is not refused as another GPU's.
        if let Err(error) = b.build_power_map(b.id(), &image) {
            assert!(!error.refuses_image(), "{error}");
            println!("{}: no map today: {error}", b.id());
        }
    }
}
