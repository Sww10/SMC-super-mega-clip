//! Words as points, drawn by Windows: so Arabic is joined and runs from right to left.

use std::ptr::null_mut;
use std::result::Result::Ok; // GDI+ has one too

use windows::core::{w, HSTRING};
use windows::Win32::Graphics::GdiPlus::*;

use crate::capture::{gdiplus, ok};

/// 4 bytes a point, the last one says how much of it is covered.
const ARGB: i32 = 0x0026_200A;
const MOST: f32 = 4096.0;

/// True if the first letter belongs to a script that runs from right to left.
fn from_the_right(text: &str) -> bool {
    text.chars().find(|c| c.is_alphabetic()).is_some_and(|c| matches!(c as u32, 0x590..=0x8FF | 0xFB1D..=0xFEFC))
}

/// What GDI+ needs to write; given back at the end.
#[derive(Default)]
struct Tools {
    family: Option<*mut GpFontFamily>,
    font: Option<*mut GpFont>,
    how: Option<*mut GpStringFormat>,
    brush: Option<*mut GpSolidFill>,
    image: Option<*mut GpBitmap>,
    on: Option<*mut GpGraphics>,
}

impl Drop for Tools {
    fn drop(&mut self) {
        // SAFETY: each was made by GDI+ and is given back once.
        unsafe {
            self.on.map(|p| GdipDeleteGraphics(p));
            self.image.map(|p| GdipDisposeImage(p.cast()));
            self.brush.map(|p| GdipDeleteBrush(p.cast()));
            self.how.map(|p| GdipDeleteStringFormat(p));
            self.font.map(|p| GdipDeleteFont(p));
            self.family.map(|p| GdipDeleteFontFamily(p));
        }
    }
}

fn made<T>(make: impl FnOnce(&mut *mut T) -> Status) -> crate::Result<Option<*mut T>> {
    let mut p = null_mut();
    ok(make(&mut p))?;
    Ok(Some(p))
}

impl Tools {
    /// A picture to write on, over these points.
    fn paper(&mut self, wide: i32, high: i32, data: &mut [u8]) -> crate::Result<*mut GpGraphics> {
        debug_assert_eq!(data.len(), (wide * high * 4) as usize);
        // SAFETY: the points outlive the picture, which goes with `self`.
        unsafe {
            let image = made(|p| GdipCreateBitmapFromScan0(wide, high, wide * 4, ARGB, Some(data.as_mut_ptr()), p))?;
            self.image = image;
            self.on = made(|p| GdipGetImageGraphicsContext(image.unwrap_or_default().cast(), p))?;
            let on = self.on.unwrap_or_default();
            ok(GdipSetTextRenderingHint(on, TextRenderingHintAntiAlias))?;
            Ok(on)
        }
    }
}

/// Width, height, and how much of each point is covered. `size`: height of the letters in points.
pub fn draw(text: &str, size: f32) -> crate::Result<(usize, usize, Vec<u8>)> {
    gdiplus();
    let way = if from_the_right(text) { StringFormatFlagsDirectionRightToLeft.0 } else { 0 };
    let text = HSTRING::from(text);
    let long = text.len() as i32;
    let mut t = Tools::default();
    // SAFETY: GDI+ only reads what it is given here, and writes into `data`, which is declared before the
    // picture that uses it is made and is read after that picture is gone.
    unsafe {
        t.family = made(|p| GdipCreateFontFamilyFromName(w!("Segoe UI"), null_mut(), p))?;
        t.font = made(|p| GdipCreateFont(t.family.unwrap_or_default(), size, FontStyleBold.0, UnitPixel, p))?;
        t.how = made(|p| GdipCreateStringFormat(way, 0, p))?;
        t.brush = made(|p| GdipCreateSolidFill(0xFFFF_FFFF, p))?;
        let (font, how) = (t.font.unwrap_or_default(), t.how.unwrap_or_default());
        let (mut small, mut area) = ([0u8; 4], RectF::default());
        let mut measure = Tools::default();
        let on = measure.paper(1, 1, &mut small)?;
        let all = RectF { X: 0.0, Y: 0.0, Width: MOST, Height: MOST };
        ok(GdipMeasureString(on, &text, long, font, &all, how, &mut area, null_mut(), null_mut()))?;
        drop(measure);
        let (wide, high) = ((area.Width.ceil() as i32 + 1).clamp(1, 4096), (area.Height.ceil() as i32).clamp(1, 4096));
        let mut data = vec![0u8; (wide * high * 4) as usize];
        let on = t.paper(wide, high, &mut data)?;
        let room = RectF { X: 0.0, Y: 0.0, Width: wide as f32, Height: high as f32 };
        let brush = t.brush.unwrap_or_default();
        ok(GdipDrawString(on, &text, long, font, &room, how, brush.cast()))?;
        drop(t);
        Ok((wide as usize, high as usize, data.chunks_exact(4).map(|p| p[3]).collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_both_ways() {
        assert!(from_the_right("1) لقطة SMC") && !from_the_right("SMC لقطة") && !from_the_right("123"));
        let (one, two) = (draw("Cup", 40.0).unwrap(), draw("Cuphead\nلقطة رائعة", 40.0).unwrap());
        assert!(one.0 > 50 && one.1 > 40 && two.0 > one.0 && two.1 > one.1 + 30, "{} {} {} {}", one.0, one.1, two.0, two.1);
        for (w, h, cover) in [one, two] {
            assert_eq!(cover.len(), w * h);
            let full = cover.iter().filter(|c| **c > 200).count();
            assert!(full > w * h / 20 && full < w * h * 2 / 3, "{full} of {}", w * h);
        }
        assert!(draw("", 40.0).is_ok());
    }
}
