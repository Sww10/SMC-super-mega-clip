//! Pictures of the screen: take one, cut it, save it, make it smaller.
//!
//! The graphics card hands over what is on the monitor (Desktop Duplication); that also works where
//! the old way (GDI) sees black, such as games in exclusive fullscreen. GDI is the second choice, for
//! PCs where the first one is not possible.

use std::path::Path;
use std::ptr::null_mut;
use std::result::Result::Ok; // GDI+ has one too
use std::sync::OnceLock;

use windows::core::{Interface, GUID, HSTRING};
use windows::Win32::Foundation::{E_FAIL, HMODULE};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Texture2D, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput, IDXGIOutput1, DXGI_OUTDUPL_FRAME_INFO,
};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, CAPTUREBLT, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::GdiPlus::*;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};

use crate::monitor::Monitor;
use crate::Result;

/// How often the graphics card is asked for a picture before GDI gets its turn, and how long each time.
const TRIES: u32 = 8;
const WAIT_MS: u32 = 40;
const PNG: GUID = GUID::from_u128(0x557CF406_1A04_11D3_9A73_0000F81EF32E);
const JPG: GUID = GUID::from_u128(0x557CF401_1A04_11D3_9A73_0000F81EF32E);
/// GDI+'s name for 4 bytes a point: blue, green, red, nothing.
const BGRX: i32 = 0x0002_2009;

/// Blue, green, red, 255; from the top left.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// What is on this monitor now. The messages of SMC are not in it, and neither is the mouse.
pub fn take(m: &Monitor) -> Result<Picture> {
    duplicate(m).or_else(|_| old_way(m))
}

fn no(why: &str) -> windows::core::Error {
    windows::core::Error::new(E_FAIL, why)
}

fn duplicate(m: &Monitor) -> Result<Picture> {
    // SAFETY: plain COM calls; every object is released by its wrapper, and the mapped memory is only
    // read between Map and Unmap, within the size the description gives.
    unsafe {
        let (card, output) = output_of(m).ok_or_else(|| no("no such monitor"))?;
        let turned = output.GetDesc()?.Rotation;
        if turned != DXGI_MODE_ROTATION_IDENTITY && turned != DXGI_MODE_ROTATION_UNSPECIFIED {
            return Err(no("the monitor is turned"));
        }
        let (mut device, mut context) = (None, None);
        D3D11CreateDevice(
            &card, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION,
            Some(&mut device), None, Some(&mut context),
        )?;
        let (device, context) = (device.ok_or_else(|| no("no device"))?, context.ok_or_else(|| no("no context"))?);
        let copy = output.cast::<IDXGIOutput1>()?.DuplicateOutput(&device)?;
        for _ in 0..TRIES {
            let (mut info, mut frame) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
            if copy.AcquireNextFrame(WAIT_MS, &mut info, &mut frame).is_err() {
                continue;
            }
            // Only the mouse moved: the picture that comes with that may be empty.
            let Some(frame) = frame.filter(|_| info.LastPresentTime != 0) else {
                let _ = copy.ReleaseFrame();
                continue;
            };
            let there: ID3D11Texture2D = frame.cast()?;
            let mut d = D3D11_TEXTURE2D_DESC::default();
            there.GetDesc(&mut d);
            if d.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
                return Err(no("an unknown kind of picture"));
            }
            d.Usage = D3D11_USAGE_STAGING;
            d.BindFlags = 0;
            d.MiscFlags = 0;
            d.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut here = None;
            device.CreateTexture2D(&d, None, Some(&mut here))?;
            let here = here.ok_or_else(|| no("no memory"))?;
            context.CopyResource(&here, &there);
            let mut map = Default::default();
            context.Map(&here, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let row = d.Width as usize * 4;
            let mut data = Vec::with_capacity(row * d.Height as usize);
            for y in 0..d.Height as usize {
                let line = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
                data.extend_from_slice(std::slice::from_raw_parts(line, row));
            }
            context.Unmap(&here, 0);
            let _ = copy.ReleaseFrame();
            return Ok(Picture { width: d.Width, height: d.Height, data }.solid());
        }
        Err(no("the screen did not change"))
    }
}

/// The monitor and the graphics card it is plugged into.
///
/// # Safety
/// Plain COM calls; nothing is asked of the caller.
pub unsafe fn output_of(m: &Monitor) -> Option<(IDXGIAdapter1, IDXGIOutput)> {
    let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
    let cards = (0..).map_while(|i| factory.EnumAdapters1(i).ok());
    let mut all = cards.flat_map(|c| (0..).map_while(move |i| c.EnumOutputs(i).ok().map(|o| (c.clone(), o))));
    all.find(|(_, o)| {
        o.GetDesc().is_ok_and(|d| (d.DesktopCoordinates.left, d.DesktopCoordinates.top) == (m.x, m.y))
    })
}

fn old_way(m: &Monitor) -> Result<Picture> {
    let (w, h) = (m.width as i32, m.height as i32);
    let kind = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: -h, // from the top
        biPlanes: 1,
        biBitCount: 32,
        ..Default::default()
    };
    let head = BITMAPINFO { bmiHeader: kind, ..Default::default() };
    // SAFETY: the bitmap is w × h × 4 bytes and read before it is deleted; everything made here is given back.
    unsafe {
        let mut bits = null_mut();
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let made = CreateDIBSection(Some(dc), &head, DIB_RGB_COLORS, &mut bits, None, 0);
        let result = made.and_then(|bitmap| {
            let old = SelectObject(dc, bitmap.into());
            let done = BitBlt(dc, 0, 0, w, h, Some(screen), m.x, m.y, SRCCOPY | CAPTUREBLT);
            let data = done.map(|()| std::slice::from_raw_parts(bits.cast::<u8>(), (w * h * 4) as usize).to_vec());
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
            data
        });
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        Ok(Picture { width: m.width, height: m.height, data: result? }.solid())
    }
}

/// GDI+ stays ready until SMC ends.
pub(crate) fn gdiplus() {
    static READY: OnceLock<()> = OnceLock::new();
    READY.get_or_init(|| {
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        let mut token = 0;
        // SAFETY: both outlive the call.
        unsafe { GdiplusStartup(&mut token, &input, null_mut()) };
    });
}

pub(crate) fn ok(s: Status) -> Result<()> {
    if s.0 == 0 { Ok(()) } else { Err(no("the picture can not be read or written")) }
}

impl Picture {
    /// No point is see-through.
    fn solid(mut self) -> Picture {
        self.data.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        self
    }

    /// A part of it; what lies outside is left out.
    pub fn part(&self, x: u32, y: u32, width: u32, height: u32) -> Picture {
        let (x, y) = (x.min(self.width), y.min(self.height));
        let (width, height) = (width.min(self.width - x), height.min(self.height - y));
        let row = |r: u32| &self.data[((r * self.width + x) * 4) as usize..][..(width * 4) as usize];
        Picture { width, height, data: (y..y + height).flat_map(row).copied().collect() }
    }

    /// The same as a .bmp file: every program that takes pictures can paste it.
    pub fn bmp(&self) -> Vec<u8> {
        let row = (self.width as usize * 3).div_ceil(4) * 4;
        let size = row * self.height as usize;
        let mut out = Vec::with_capacity(54 + size);
        out.extend(b"BM");
        out.extend([54 + size as u32, 0, 54, 40, self.width, self.height].iter().flat_map(|n| n.to_le_bytes()));
        out.extend([1u16, 24].iter().flat_map(|n| n.to_le_bytes()));
        out.extend([0, size as u32, 0, 0, 0, 0u32].iter().flat_map(|n| n.to_le_bytes()));
        // These files begin with the last line.
        for line in self.data.chunks_exact(self.width.max(1) as usize * 4).rev() {
            let from = out.len();
            line.chunks_exact(4).for_each(|p| out.extend_from_slice(&p[..3]));
            out.resize(from + row, 0);
        }
        out
    }

    /// As .jpg if it is called so, otherwise as .png.
    pub fn save(&self, to: &Path) -> Result<()> {
        gdiplus();
        let kind = if to.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg")) { JPG } else { PNG };
        let mut image = null_mut();
        // SAFETY: GDI+ only reads the points, which outlive the image.
        unsafe {
            let (w, h) = (self.width as i32, self.height as i32);
            ok(GdipCreateBitmapFromScan0(w, h, w * 4, BGRX, Some(self.data.as_ptr()), &mut image))?;
            let saved = GdipSaveImageToFile(image.cast(), &HSTRING::from(to.as_os_str()), &kind, std::ptr::null());
            GdipDisposeImage(image.cast());
            ok(saved)
        }
    }

    /// Kinds that are newer than GDI+, such as .webp.
    fn decode(file: &Path, most: (u32, u32)) -> Result<Picture> {
        // SAFETY: plain COM calls on this thread; the points are written into a block of exactly that size.
        unsafe {
            // Whether COM runs already, and how, does not matter here.
            let began = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            let read = || -> Result<Picture> {
                let make: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
                let from = make.CreateDecoderFromFilename(&HSTRING::from(file.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
                let frame = from.GetFrame(0)?;
                let (mut w, mut h) = (0, 0);
                frame.GetSize(&mut w, &mut h)?;
                let scale = (most.0 as f32 / w.max(1) as f32).min(most.1 as f32 / h.max(1) as f32).min(1.0);
                let (width, height) = (((w as f32 * scale).round() as u32).max(1), ((h as f32 * scale).round() as u32).max(1));
                let small = make.CreateBitmapScaler()?;
                small.Initialize(&frame, width, height, WICBitmapInterpolationModeFant)?;
                let points = make.CreateFormatConverter()?;
                points.Initialize(&small, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
                let mut data = vec![0u8; width as usize * height as usize * 4];
                points.CopyPixels(std::ptr::null(), width * 4, &mut data)?;
                Ok(Picture { width, height, data }.solid())
            };
            let done = read();
            if began {
                CoUninitialize();
            }
            done
        }
    }

    /// Read a picture, made smaller if it is bigger than this.
    pub fn open(file: &Path, most: (u32, u32)) -> Result<Picture> {
        gdiplus();
        // SAFETY: the points belong to us and outlive the image that is drawn on; all images are given back.
        unsafe {
            let (mut image, mut w, mut h) = (null_mut(), 0.0f32, 0.0f32);
            if ok(GdipLoadImageFromFile(&HSTRING::from(file.as_os_str()), &mut image)).is_err() {
                return Picture::decode(file, most);
            }
            if let Some(how) = turned(image) {
                GdipImageRotateFlip(image, RotateFlipType(how));
            }
            GdipGetImageDimension(image, &mut w, &mut h);
            let scale = (most.0 as f32 / w.max(1.0)).min(most.1 as f32 / h.max(1.0)).min(1.0);
            let (width, height) = (((w * scale).round() as u32).max(1), ((h * scale).round() as u32).max(1));
            let mut data = vec![0u8; (width * height * 4) as usize];
            let (mut to, mut g, mut how) = (null_mut(), null_mut(), null_mut());
            let (iw, ih) = (width as i32, height as i32);
            let mut done = ok(GdipCreateBitmapFromScan0(iw, ih, iw * 4, BGRX, Some(data.as_mut_ptr()), &mut to));
            if done.is_ok() {
                GdipGetImageGraphicsContext(to.cast(), &mut g);
                GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
                GdipSetPixelOffsetMode(g, PixelOffsetModeHighQuality);
                // Otherwise the edges are mixed with the empty space beside the picture.
                GdipCreateImageAttributes(&mut how);
                GdipSetImageAttributesWrapMode(how, WrapModeTileFlipXY, 0, false);
                done = ok(GdipDrawImageRectRectI(
                    g, image, 0, 0, iw, ih, 0, 0, w as i32, h as i32, UnitPixel, how, 0, null_mut(),
                ));
                GdipDisposeImageAttributes(how);
                GdipDeleteGraphics(g);
                GdipDisposeImage(to.cast());
            }
            GdipDisposeImage(image);
            done.map(|()| Picture { width, height, data }.solid())
        }
    }
}

/// How a camera says it was held, in the words of GDI+. None: upright.
unsafe fn turned(image: *mut GpImage) -> Option<i32> {
    const HELD: u32 = 0x0112;
    let mut size = 0;
    // SAFETY: the caller owns the image; the block is as big as GDI+ asks for, and aligned for its first part.
    unsafe {
        ok(GdipGetPropertyItemSize(image, HELD, &mut size)).ok()?;
        let mut room = vec![0u64; (size as usize).div_ceil(8).max(8)];
        let item = room.as_mut_ptr().cast::<PropertyItem>();
        ok(GdipGetPropertyItem(image, HELD, size, item)).ok()?;
        if (*item).length < 2 || (*item).value.is_null() {
            return None;
        }
        match (*item).value.cast::<u16>().read_unaligned() {
            2 => Some(4),
            3 => Some(2),
            4 => Some(6),
            5 => Some(5),
            6 => Some(1),
            7 => Some(7),
            8 => Some(3),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Picture {
        let data = (0..50 * 30u32).flat_map(|i| [(i % 50 * 5) as u8, (i / 50 * 8) as u8, 40, 255]).collect();
        Picture { width: 50, height: 30, data }
    }

    #[test]
    fn a_part_of_a_picture() {
        let p = sample();
        let part = p.part(10, 5, 3, 2);
        assert_eq!((part.width, part.height, part.data.len()), (3, 2, 24));
        assert_eq!(part.data[..4], [50, 40, 40, 255]);
        assert_eq!(p.part(45, 28, 100, 100).data.len(), 5 * 2 * 4, "cut at the edge");
        assert_eq!(p.part(0, 0, 50, 30), p);
    }

    #[test]
    fn files_keep_every_point() {
        let p = sample();
        let to = std::env::temp_dir().join(format!("smc صورة {}.png", std::process::id()));
        p.save(&to).unwrap();
        assert_eq!(Picture::open(&to, (9999, 9999)).unwrap(), p, "png");
        std::fs::write(&to, p.bmp()).unwrap();
        assert_eq!(Picture::open(&to, (9999, 9999)).unwrap(), p, "bmp, as it goes to the clipboard");
        let small = Picture::open(&to, (25, 25)).unwrap();
        assert_eq!((small.width, small.height), (25, 15));
        std::fs::remove_file(&to).unwrap();
        assert!(Picture::open(&to, (25, 25)).is_err());
    }

    #[test]
    fn takes_a_picture_of_every_monitor() {
        for m in crate::monitor::all() {
            // fails while the PC is locked
            let Ok(p) = take(&m) else { continue };
            assert_eq!((p.width, p.height, p.data.len()), (m.width, m.height, (m.width * m.height * 4) as usize));
        }
    }
}
