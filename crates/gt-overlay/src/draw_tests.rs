//! The pictures themselves. With `GPUTUNER_TEST_SHOTS` set, each is also
//! written there as a bitmap file over a bright and a dark ground, to be
//! looked at.

use super::*;
use crate::view::tests::at_work;
use crate::view::{panel, Layout};
use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Imaging::{
    GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA, WICBitmapEncoderNoCache,
};

/// The picture's pixel at a place: blue, green, red, alpha.
fn pixel(picture: &Picture, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * picture.width + x) * 4) as usize;
    picture.pixels[at..at + 4].try_into().unwrap()
}

/// Whether some pixel in the rows from `top` to `bottom` is nearly `rgb`.
fn has(picture: &Picture, top: u32, bottom: u32, rgb: [u8; 3]) -> bool {
    let near = |a: u8, b: u8| a.abs_diff(b) < 24;
    (top..bottom.min(picture.height)).any(|y| {
        (0..picture.width).any(|x| {
            let [b, g, r, a] = pixel(picture, x, y);
            a > 240 && near(r, rgb[0]) && near(g, rgb[1]) && near(b, rgb[2])
        })
    })
}

/// Writes the picture over two grounds, side by side, as an uncompressed
/// bitmap file, when it is asked for.
pub fn show(name: &str, picture: &Picture) {
    let Some(folder) = std::env::var_os("GPUTUNER_TEST_SHOTS") else { return };
    let grounds = [[200u8, 225, 214], [38, 30, 24]];
    let (width, height) = (picture.width * 2, picture.height);
    let size = width * height * 4;
    let mut file: Vec<u8> = b"BM".to_vec();
    for word in [54 + size, 0, 54, 40, width, height] {
        file.extend(word.to_le_bytes());
    }
    file.extend([1, 0, 32, 0]);
    for word in [0, size, 0, 0, 0, 0] {
        file.extend(word.to_le_bytes());
    }
    for y in (0..height).rev() {
        for ground in grounds {
            for x in 0..picture.width {
                let [b, g, r, a] = pixel(picture, x, y);
                let over = |c: u8, under: u8| {
                    c.saturating_add((u32::from(under) * u32::from(255 - a) / 255) as u8)
                };
                file.extend([over(b, ground[2]), over(g, ground[1]), over(r, ground[0]), 255]);
            }
        }
    }
    let folder = std::path::Path::new(&folder).join("overlay");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(format!("{name}.bmp")), file).unwrap();
}

#[test]
fn each_layout_is_drawn_at_the_size_of_the_design() {
    let painter = Painter::default();
    let mut now = at_work();
    for (layout, name, height) in
        [(Layout::Standard, "standard", 24 + 80 + 5 * 21), (Layout::Tuning, "tuning", 24 + 80 + 8 * 21 + 7)]
    {
        let picture = painter.draw(&panel(layout, &now), 1.0).unwrap();
        assert_eq!((picture.width, picture.height), (244, height), "{layout:?}");
        assert_eq!(picture.pixels.len(), 244 * height as usize * 4);
        assert_eq!(pixel(&picture, 0, 0), [0; 4], "the corner is round and lets the game through");
        let [_, _, _, ground] = pixel(&picture, 6, height / 2);
        assert!((182..=186).contains(&ground), "72 of 100: {ground}");
        assert!(has(&picture, 0, 48, [255, 255, 255]), "the frame rate");
        assert!(has(&picture, 54, 84, [0x6c, 0xb8, 0xff]), "the line");
        assert!(!has(&picture, 0, height, [0xff, 0xc8, 0x57]), "nothing asks for attention");
        show(name, &picture);
    }
    let strip = painter.draw(&panel(Layout::Minimal, &now), 1.0).unwrap();
    assert_eq!(strip.height, 36);
    assert!((150..230).contains(&strip.width), "{}", strip.width);
    show("minimal", &strip);

    now.trouble = Some("Profile no longer applied".into());
    let picture = painter.draw(&panel(Layout::Standard, &now), 1.0).unwrap();
    assert_eq!(picture.height, 24 + 80 + 5 * 21 + 28);
    assert!(has(&picture, 209, 237, [0xff, 0xc8, 0x57]), "the line at the foot");
    show("trouble", &picture);
}

#[test]
fn a_larger_screen_gets_a_larger_picture_of_the_same() {
    let painter = Painter::default();
    let now = panel(Layout::Standard, &at_work());
    let picture = painter.draw(&now, 2.0).unwrap();
    assert_eq!((picture.width, picture.height), (488, 418));
    show("standard-4k", &picture);
    let picture = painter.draw(&now, 0.85).unwrap();
    assert_eq!((picture.width, picture.height), (208, 178));
    show("standard-small", &picture);
}

#[test]
fn long_words_and_wild_numbers_stay_inside() {
    let painter = Painter::default();
    let mut now = at_work();
    now.profile = Some("A profile with a name that nobody would ever give one".into());
    (now.fps, now.low_fps) = (Some(8_888.0), Some(7_777.0));
    now.line = vec![Some(u32::MAX), Some(0), None, Some(7_000)];
    let picture = painter.draw(&panel(Layout::Tuning, &now), 1.0).unwrap();
    // Nothing is written on the margins.
    for y in 0..picture.height {
        for x in (0..12).chain(233..244) {
            let [b, g, r, _] = pixel(&picture, x, y);
            assert!(b.max(g).max(r) < 24, "{x}, {y}");
        }
    }
    show("long", &picture);
    // Without a frame there are the rows alone.
    now.fps = None;
    let picture = painter.draw(&panel(Layout::Tuning, &now), 1.0).unwrap();
    assert_eq!(picture.height, 24 + 8 * 21 + 7);
    show("no-frames", &picture);
}

/// Writes the picture as a PNG file with its transparency.
fn write_png(painter: &Painter, picture: &Picture, file: &std::path::Path) {
    // A PNG file's colours are not multiplied by their alpha.
    let mut pixels = picture.pixels.clone();
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]).max(1);
        for colour in &mut pixel[..3] {
            *colour = ((u32::from(*colour) * 255 + alpha / 2) / alpha).min(255) as u8;
        }
    }
    let wic = &painter.0.get().expect("it drew the picture").wic;
    // SAFETY: plain calls on objects of this function; `pixels` holds the
    // rows it is said to.
    unsafe {
        let stream = wic.CreateStream().unwrap();
        let name = HSTRING::from(file.as_os_str());
        stream.InitializeFromFilename(&name, GENERIC_WRITE.0).unwrap();
        let null = std::ptr::null();
        let encoder = wic.CreateEncoder(&GUID_ContainerFormatPng, null).unwrap();
        encoder.Initialize(&stream, WICBitmapEncoderNoCache).unwrap();
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut()).unwrap();
        let frame = frame.unwrap();
        frame.Initialize(None).unwrap();
        frame.SetSize(picture.width, picture.height).unwrap();
        let mut format = GUID_WICPixelFormat32bppBGRA;
        frame.SetPixelFormat(&mut format).unwrap();
        assert_eq!(format, GUID_WICPixelFormat32bppBGRA);
        frame.WritePixels(picture.height, picture.width * 4, &pixels).unwrap();
        frame.Commit().unwrap();
        encoder.Commit().unwrap();
    }
}

/// Makes the pictures of the layouts that the window's Overlay page shows,
/// at twice their size. Run it by hand after a change of the drawing.
#[test]
#[ignore = "writes into the window's sources"]
fn the_pictures_of_the_window() {
    let painter = Painter::default();
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../app/GpuTuner.App/Assets");
    for (layout, name) in
        [(Layout::Minimal, "minimal"), (Layout::Standard, "standard"), (Layout::Tuning, "tuning")]
    {
        let picture = painter.draw(&panel(layout, &at_work()), 2.0).unwrap();
        let file = std::path::Path::new(folder).join(format!("overlay-{name}.png"));
        write_png(&painter, &picture, &file);
    }
}

#[test]
fn a_note_is_as_wide_as_its_words() {
    let painter = Painter::default();
    let note = |text: &str, refused| {
        painter.draw(&Panel::Note { text: text.into(), refused }, 1.0).unwrap()
    };
    let (short, long) = (note("Quiet", None), note("A name of some length", None));
    assert_eq!((short.height, long.height), (44, 44));
    assert!(short.width > 60 && short.width < long.width && long.width < 260);
    assert!(has(&short, 10, 36, [255, 255, 255]) && !has(&short, 0, 44, [255, 200, 87]));
    let refused = note("Quiet", Some("not applied"));
    assert!(has(&refused, 10, 36, [255, 200, 87]) && refused.width > short.width);
    show("note", &short);
    show("note-refused", &refused);
}
