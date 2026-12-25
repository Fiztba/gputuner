//! Puts a [`Panel`] on a picture, with the processor alone: Direct2D and
//! DirectWrite on a bitmap in memory. No graphics device is opened, so
//! drawing never wakes a GPU.
//!
//! References (Microsoft Learn): `ID2D1Factory::CreateWicBitmapRenderTarget`
//! and "Supported Pixel Formats and Alpha Modes",
//! `IDWriteFactory::CreateTextLayout`, `DWRITE_LINE_METRICS`,
//! `IDWriteFactory::CreateEllipsisTrimmingSign`,
//! `IWICImagingFactory::CreateBitmap`, `IWICBitmapSource::CopyPixels`.

use std::cell::OnceCell;

use windows::core::{w, Result, HSTRING};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1RenderTarget, ID2D1SolidColorBrush,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextLayout, DWRITE_FACTORY_TYPE_ISOLATED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_LINE_METRICS, DWRITE_TEXT_METRICS, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapCacheOnLoad,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows_numerics::Vector2;

use crate::view::{Head, Panel, Row};

/// A finished picture: four bytes a pixel, blue first, each colour already
/// multiplied by its alpha, rows from the top without gaps between them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    /// In pixels.
    pub width: u32,
    /// In pixels.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub pixels: Vec<u8>,
}

const fn colour(rgb: u32, a: f32) -> D2D1_COLOR_F {
    const fn part(byte: u32) -> f32 {
        (byte & 0xff) as f32 / 255.0
    }
    D2D1_COLOR_F { r: part(rgb >> 16), g: part(rgb >> 8), b: part(rgb), a }
}

const GROUND: D2D1_COLOR_F = colour(0x0e1115, 0.72);
const WHITE: D2D1_COLOR_F = colour(0xffffff, 1.0);
const GREY: D2D1_COLOR_F = colour(0xc3c9d1, 1.0);
const LINE: D2D1_COLOR_F = colour(0x6cb8ff, 1.0);
const ATTENTION: D2D1_COLOR_F = colour(0xffc857, 1.0);

// The measures of the design, in pixels of a screen 1080 pixels high.
const RADIUS: f32 = 8.0;
const CARD_WIDTH: f32 = 244.0;
const CARD_SIDE: f32 = 14.0;
const CARD_TOP: f32 = 12.0;
const HEAD_HEIGHT: f32 = 36.0;
const LINE_ABOVE: f32 = 6.0;
const LINE_HEIGHT: f32 = 30.0;
const LINE_BELOW: f32 = 8.0;
/// Room for "100.0 ms" at the right of the line.
const LINE_WORDS: f32 = 52.0;
const ROW_HEIGHT: f32 = 21.0;
const NAME_WIDTH: f32 = 78.0;
const APART: f32 = 7.0;
const FOOT_ABOVE: f32 = 8.0;
const FOOT_HEIGHT: f32 = 20.0;
const STRIP_SIDE: f32 = 12.0;
const STRIP_HEIGHT: f32 = 36.0;
const STRIP_GAP: f32 = 16.0;

/// A size in the design's pixels, and whether it is bold.
type Font = (f32, bool);

/// Where along a line its text stands.
#[derive(Clone, Copy)]
enum At {
    Left(f32),
    Right(f32),
}

/// Draws panels. Lives on one thread, and opens Windows' drawing with the
/// first picture: a program that only has an icon never does.
#[derive(Default)]
pub struct Painter(OnceCell<Open>);

/// Windows' drawing, opened.
struct Open {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    wic: IWICImagingFactory,
}

/// What one picture is drawn with.
struct Pen<'a> {
    painter: &'a Open,
    target: ID2D1RenderTarget,
}

impl Painter {
    /// Draws `panel`, `scale` pixels for each of the design's.
    pub fn draw(&self, panel: &Panel, scale: f32) -> Result<Picture> {
        if self.0.get().is_none() {
            let _ = self.0.set(Open::new()?);
        }
        self.0.get().map_or_else(|| Err(E_FAIL.into()), |open| open.draw(panel, scale))
    }
}

impl Open {
    /// Opens Windows' drawing on this thread.
    fn new() -> Result<Self> {
        // SAFETY: plain calls that give an object or an error. COM stays
        // open for as long as the thread lives.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            Ok(Self {
                d2d: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                dwrite: DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED)?,
                wic: CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?,
            })
        }
    }

    /// One line of text, cut with an ellipsis where it is wider than `most`.
    fn text(&self, text: &str, (size, bold): Font, most: f32) -> Result<IDWriteTextLayout> {
        let weight = if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
        // SAFETY: plain calls on objects this value owns; every pointer is
        // to a local that outlives its call.
        unsafe {
            let format = self.dwrite.CreateTextFormat(
                w!("Segoe UI"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("en-us"),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let dots = self.dwrite.CreateEllipsisTrimmingSign(&format)?;
            let cut = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                ..Default::default()
            };
            format.SetTrimming(&cut, &dots)?;
            self.dwrite.CreateTextLayout(&HSTRING::from(text), &format, most.max(1.0), 1000.0)
        }
    }

    fn width(&self, text: &str, font: Font) -> Result<f32> {
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: `metrics` is writable and outlives the call.
        unsafe { self.text(text, font, 10_000.0)?.GetMetrics(&mut metrics)? };
        Ok(metrics.width)
    }

    /// The size of `panel` in the design's pixels.
    fn size(&self, panel: &Panel) -> Result<(f32, f32)> {
        match panel {
            Panel::Line(values) => {
                let mut width = 2.0 * STRIP_SIDE;
                for (index, (value, unit)) in values.iter().enumerate() {
                    width += if index > 0 { STRIP_GAP } else { 0.0 };
                    width += self.width(value, STRIP_VALUE)? + UNIT_GAP;
                    width += self.width(unit, STRIP_UNIT)?;
                }
                Ok((width, STRIP_HEIGHT))
            }
            Panel::Note { text, refused } => {
                let more = refused.map_or(Ok(0.0), |why| self.width(why, NOTE_MORE))?;
                let gap = if refused.is_some() { NOTE_GAP } else { 0.0 };
                Ok((2.0 * NOTE_SIDE + self.width(text, NOTE_TEXT)? + gap + more, NOTE_HEIGHT))
            }
            Panel::Card { head, rows, foot } => {
                let mut height = 2.0 * CARD_TOP;
                if head.is_some() {
                    height += HEAD_HEIGHT + LINE_ABOVE + LINE_HEIGHT + LINE_BELOW;
                }
                height += rows.len() as f32 * ROW_HEIGHT;
                height += rows.iter().filter(|row| row.apart).count() as f32 * APART;
                height += foot.as_ref().map_or(0.0, |_| FOOT_ABOVE + FOOT_HEIGHT);
                Ok((CARD_WIDTH, height))
            }
        }
    }

    fn draw(&self, panel: &Panel, scale: f32) -> Result<Picture> {
        let (across, down) = self.size(panel)?;
        // A panel is a few hundred pixels at any scale there is.
        let (width, height) = ((across * scale).ceil() as u32, (down * scale).ceil() as u32);
        let properties = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            // Everything below is in the design's pixels.
            dpiX: 96.0 * scale,
            dpiY: 96.0 * scale,
            ..Default::default()
        };
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        // SAFETY: plain calls on objects this value owns; the bitmap is
        // read only after the drawing to it has ended, into memory of the
        // size its rows need.
        unsafe {
            let format = &GUID_WICPixelFormat32bppPBGRA;
            let bitmap = self.wic.CreateBitmap(width, height, format, WICBitmapCacheOnLoad)?;
            let target = self.d2d.CreateWicBitmapRenderTarget(&bitmap, &properties)?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let pen = Pen { painter: self, target };
            pen.target.BeginDraw();
            pen.target.Clear(None);
            let drawn = pen.panel(panel, across, down);
            pen.target.EndDraw(None, None)?;
            drawn?;
            bitmap.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
        }
        Ok(Picture { width, height, pixels })
    }
}

const STRIP_VALUE: Font = (18.0, true);
const STRIP_UNIT: Font = (12.0, false);
const UNIT_GAP: f32 = 3.0;

const NOTE_TEXT: Font = (17.0, true);
const NOTE_MORE: Font = (15.0, false);
const NOTE_SIDE: f32 = 20.0;
const NOTE_HEIGHT: f32 = 44.0;
const NOTE_GAP: f32 = 10.0;

impl Pen<'_> {
    fn brush(&self, colour: &D2D1_COLOR_F) -> Result<ID2D1SolidColorBrush> {
        // SAFETY: the colour is a constant; the brush belongs to the target.
        unsafe { self.target.CreateSolidColorBrush(colour, None) }
    }

    /// Writes one line of text on the baseline `base`, at most `most` wide.
    /// Returns its width.
    fn write(
        &self,
        text: &str,
        font: Font,
        colour: &D2D1_COLOR_F,
        at: At,
        base: f32,
        most: f32,
    ) -> Result<f32> {
        let layout = self.painter.text(text, font, most)?;
        let mut size = DWRITE_TEXT_METRICS::default();
        let mut lines = [DWRITE_LINE_METRICS::default()];
        let mut count = 0;
        let brush = self.brush(colour)?;
        // SAFETY: the out pointers are to locals that outlive the calls;
        // text without a break has one line, for which there is room.
        unsafe {
            layout.GetMetrics(&mut size)?;
            layout.GetLineMetrics(Some(&mut lines), &mut count)?;
            let x = match at {
                At::Left(x) => x,
                At::Right(x) => x - size.width,
            };
            let from = Vector2 { X: x, Y: base - lines[0].baseline };
            self.target.DrawTextLayout(from, &layout, &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP);
        }
        Ok(size.width)
    }

    fn panel(&self, panel: &Panel, across: f32, down: f32) -> Result<()> {
        let ground = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F { left: 0.0, top: 0.0, right: across, bottom: down },
            radiusX: RADIUS,
            radiusY: RADIUS,
        };
        let brush = self.brush(&GROUND)?;
        // SAFETY: the shape is a local that outlives the call.
        unsafe { self.target.FillRoundedRectangle(&ground, &brush) };
        match panel {
            Panel::Line(values) => self.strip(values),
            Panel::Note { text, refused } => {
                let (x, base) = (NOTE_SIDE, 28.0);
                let wide = self.write(text, NOTE_TEXT, &WHITE, At::Left(x), base, 1_000.0)?;
                if let Some(refused) = refused {
                    let at = At::Left(x + wide + NOTE_GAP);
                    self.write(refused, NOTE_MORE, &ATTENTION, at, base, 1_000.0)?;
                }
                Ok(())
            }
            Panel::Card { head, rows, foot } => self.card(head.as_ref(), rows, foot.as_deref()),
        }
    }

    fn strip(&self, values: &[(String, &'static str)]) -> Result<()> {
        let (mut x, base) = (STRIP_SIDE, 24.5);
        for (value, unit) in values {
            x += self.write(value, STRIP_VALUE, &WHITE, At::Left(x), base, 1_000.0)? + UNIT_GAP;
            x += self.write(unit, STRIP_UNIT, &GREY, At::Left(x), base, 1_000.0)? + STRIP_GAP;
        }
        Ok(())
    }

    fn card(&self, head: Option<&Head>, rows: &[Row], foot: Option<&str>) -> Result<()> {
        let (left, right) = (CARD_SIDE, CARD_WIDTH - CARD_SIDE);
        let mut y = CARD_TOP;
        if let Some(head) = head {
            y = self.head(head, y)?;
        }
        for row in rows {
            y += if row.apart { APART } else { 0.0 };
            let base = y + 15.5;
            self.write(row.name, (14.0, false), &GREY, At::Left(left), base, NAME_WIDTH)?;
            let from = left + NAME_WIDTH;
            let side = if row.side.is_empty() {
                0.0
            } else {
                let most = right - from;
                self.write(&row.side, (13.0, false), &GREY, At::Right(right), base, most)? + 6.0
            };
            let most = right - from - side;
            self.write(&row.value, (14.0, true), &WHITE, At::Left(from), base, most)?;
            y += ROW_HEIGHT;
        }
        if let Some(foot) = foot {
            let base = y + FOOT_ABOVE + 14.5;
            let words = format!("\u{26a0} {foot}");
            self.write(&words, (13.0, false), &ATTENTION, At::Left(left), base, right - left)?;
        }
        Ok(())
    }

    /// The frame rate and the line below it; returns where the rows begin.
    fn head(&self, head: &Head, top: f32) -> Result<f32> {
        let (left, right) = (CARD_SIDE, CARD_WIDTH - CARD_SIDE);
        let base = top + 28.0;
        let wide = self.write(&head.fps, (34.0, true), &WHITE, At::Left(left), base, 120.0)?;
        self.write("FPS", (13.0, false), &GREY, At::Left(left + wide + 6.0), base, 60.0)?;
        if let Some(low) = &head.low {
            let wide = self.write(low, (15.0, true), &WHITE, At::Right(right), base, 60.0)?;
            let at = At::Right(right - wide - 4.0);
            self.write("1% low", (13.0, false), &GREY, at, base, 60.0)?;
        }
        let top = top + HEAD_HEIGHT + LINE_ABOVE;
        let base = top + LINE_HEIGHT / 2.0 + 4.0;
        self.write(&head.frame_time, (12.0, false), &GREY, At::Right(right), base, LINE_WORDS)?;
        self.line(head, left, right - LINE_WORDS, top)?;
        Ok(top + LINE_HEIGHT + LINE_BELOW)
    }

    /// The frame times as a line. The mean stands a quarter up; the top is
    /// two and a half times the mean, where longer frames are cut off.
    fn line(&self, head: &Head, left: f32, right: f32, top: f32) -> Result<()> {
        let brush = self.brush(&LINE)?;
        let step = (right - left) / head.line.len().saturating_sub(1).max(1) as f32;
        let place = |index: usize, us: u32| {
            let share = (f64::from(us) / head.mean_us.max(1.0) - 0.5) / 2.0;
            let up = share.clamp(0.0, 1.0) as f32 * (LINE_HEIGHT - 2.0);
            Vector2 { X: left + index as f32 * step, Y: top + LINE_HEIGHT - 1.0 - up }
        };
        for (index, pair) in head.line.windows(2).enumerate() {
            if let [Some(from), Some(to)] = pair {
                let (from, to) = (place(index, *from), place(index + 1, *to));
                // SAFETY: plain values; the brush belongs to the target.
                unsafe { self.target.DrawLine(from, to, &brush, 1.5, None) };
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "draw_tests.rs"]
pub mod tests;
