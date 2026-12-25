use super::*;
use crate::follow::{Ask, Refusal};
use crate::view::Readings;
use gt_ipc::Method;
use serde_json::{json, Value};
use std::time::Instant;
use windows::core::w;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, CAPTUREBLT, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, WindowFromPoint};

use crate::draw::Picture;
use crate::window::Handler;

#[test]
fn what_the_service_does_not_give_has_a_few_words() {
    let mut found = Found::of(7, Readings::default());
    assert_eq!(trouble(&found), None);
    found.no_frames = Some("a long reason".into());
    assert_eq!(trouble(&found).as_deref(), Some("No frame rate"));
    found.connected = false;
    assert_eq!(trouble(&found).as_deref(), Some("Service not answering"));
}

/// A service with a game at 60 frames a second.
struct Service;
impl Ask for Service {
    fn ask(&mut self, method: Method, _: Value) -> Result<Value, Refusal> {
        match method {
            Method::GetFrames => Ok(json!({
                "series": 1, "next": 1, "frames_us": vec![16_667; 15], "lost": 0,
            })),
            _ => Err(Refusal::Said(gt_ipc::ErrorCode::Starting, "not yet".into())),
        }
    }
}

/// What the screen shows there.
pub fn screen(at: (i32, i32), width: u32, height: u32) -> Picture {
    let (w, h) = (width as i32, height as i32);
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: every handle is made and released here; `pixels` has room for
    // the rows `info` describes.
    unsafe {
        let from = GetDC(None);
        let to = CreateCompatibleDC(Some(from));
        let bitmap = CreateCompatibleBitmap(from, w, h);
        let before = SelectObject(to, bitmap.into());
        BitBlt(to, 0, 0, w, h, Some(from), at.0, at.1, SRCCOPY | CAPTUREBLT).unwrap();
        SelectObject(to, before);
        let bits = pixels.as_mut_ptr().cast();
        assert_eq!(GetDIBits(to, bitmap, 0, height, Some(bits), &mut info, DIB_RGB_COLORS), h);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(to);
        ReleaseDC(None, from);
    }
    for pixel in pixels.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    Picture { width, height, pixels }
}

/// The overlay, for two seconds; then looks at the screen and ends.
struct Seen {
    files: Files,
    overlay: Overlay,
    began: Instant,
    front: isize,
    seen: std::sync::mpsc::Sender<bool>,
}

impl Handler for Seen {
    fn begin(&mut self, _: &Home) {}
    fn look(&mut self, _: &Home) -> Option<u32> {
        let next = self.overlay.look(&self.files);
        if self.began.elapsed().as_secs() < 2 {
            return Some(next);
        }
        let front = front::front().unwrap();
        let scale = when::scale(&front.screen, 1.0);
        let at = when::place(&front, self.overlay.settings.corner, (0, 0), scale);
        let under = POINT { x: at.0 + 40, y: at.1 + 40 };
        // SAFETY: plain questions about the desktop.
        let (now, hit) = unsafe { (GetForegroundWindow().0 as isize, WindowFromPoint(under)) };
        crate::draw::tests::show("on-screen", &screen(at, 420, 260));
        assert_ne!(Some(hit), self.overlay.window.handle(), "the mouse goes through");
        self.seen.send(self.overlay.shown && now == self.front).unwrap();
        None
    }
}

/// Puts the real window over whatever is in front, for two seconds. Run by
/// hand, on a desktop that is not locked.
#[test]
#[ignore = "shows a window"]
fn a_real_window_is_seen_and_takes_nothing_from_the_one_in_front() {
    crate::see_every_pixel();
    let in_front = front::front().expect("a program is in front");
    let program = front::program_of(in_front.pid).unwrap().to_string_lossy().to_lowercase();
    let folder = std::env::temp_dir().join(format!("gt-overlay-real-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let write = |name: &str, value: Value| {
        std::fs::write(folder.join(name), value.to_string()).unwrap();
    };
    write("overlay.json", json!({ "enabled": true, "shortcut": "none" }));
    write("overlay-state.json", json!({ "programs": [{ "program": program, "shown": true }] }));
    let mut files = Files::new(folder.clone(), true);
    let (settings, state) = (files.changed().unwrap(), files.state());
    let worker = Worker::start(|| Some(Service));
    let (seen, was) = std::sync::mpsc::channel();
    // SAFETY: a plain question.
    let front = unsafe { GetForegroundWindow() }.0 as isize;
    crate::window::run(|_| {
        let window = Window::new(w!("GPUTuner overlay"))?;
        let overlay = Overlay::new(settings, state, window, worker);
        Ok(Box::new(Seen { files, overlay, began: Instant::now(), front, seen }))
    })
    .unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    assert!(was.recv().unwrap(), "shown, and the same window is still in front");
}
