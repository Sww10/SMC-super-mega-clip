//! The picture: decoded and drawn by the graphics card, following the clock of the sound.

use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::time::Duration;

use windows::core::{Error, Interface, Result, BOOL};
use windows::Win32::Foundation::{HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D, ID3D11VideoContext,
    ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator, D3D11_BIND_DECODER,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA,
    D3D11_TEX2D_VPIV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_VIDEO_COLOR,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_COLOR_SPACE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
    D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_FORMAT_UNKNOWN, DXGI_RATIONAL,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIFactory2, IDXGISwapChain1, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT, DXGI_SCALING_NONE,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFDXGIBuffer, IMFDXGIDeviceManager, IMFMediaType, IMFSample, IMFSourceReader, MFCreateAttributes,
    MFCreateDXGIDeviceManager, MFCreateMediaType, MFMediaType_Video, MFVideoArea, MFVideoFormat_NV12, MF_E_INVALID_FORMAT, MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_SUBTYPE,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_D3D_MANAGER,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM,
};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};

use smc_media::Tools;

use crate::pipe::Pipe;
use crate::reader::{self, Session};
use crate::{Shared, View};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
/// Jumps this short go forward picture by picture instead of through the last key frame.
const NEAR: f64 = 0.5;

#[derive(PartialEq)]
struct Format {
    /// With the padding the decoder needs.
    whole: (u32, u32),
    /// What is meant to be seen.
    seen: RECT,
    rate: (u32, u32),
}

/// One decoded picture: from Windows, or plain NV12 from FFmpeg.
enum Picture {
    Windows(IMFSample),
    Plain(Vec<u8>),
}

enum Decoder {
    Windows(IMFSourceReader, #[allow(dead_code)] IMFDXGIDeviceManager),
    Pipe(Box<Pipe>),
}

struct Source {
    decoder: Decoder,
    /// What can take over while Windows has not shown that it can read this clip.
    spare: Option<(Tools, PathBuf)>,
    /// The last jump.
    to: f64,
}

struct Screen {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    video: ID3D11VideoDevice,
    draw: ID3D11VideoContext,
    chain: IDXGISwapChain1,
    tool: Option<(ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor)>,
    size: (u32, u32),
}

fn pair(t: &IMFMediaType, id: &windows::core::GUID) -> Option<(u32, u32)> {
    // SAFETY: plain query.
    unsafe { t.GetUINT64(id) }.ok().map(|v| ((v >> 32) as u32, v as u32))
}

/// Where the picture lands in a window, with its shape kept; and the part of it that is visible.
fn areas(seen: RECT, window: (u32, u32), view: View) -> (RECT, RECT) {
    let (pw, ph) = (f64::from(seen.right - seen.left), f64::from(seen.bottom - seen.top));
    let (ww, wh) = (f64::from(window.0), f64::from(window.1));
    let k = (ww / pw).min(wh / ph);
    let (w, h) = ((pw * k).round(), (ph * k).round());
    let (x, y) = (((ww - w) / 2.0).round(), ((wh - h) / 2.0).round());
    let to = RECT { left: x as i32, top: y as i32, right: (x + w) as i32, bottom: (y + h) as i32 };
    let zoom = view.zoom.max(1.0);
    let (cw, ch) = (pw / zoom, ph / zoom);
    let (cx, cy) = ((pw - cw) * view.x.clamp(0.0, 1.0), (ph - ch) * view.y.clamp(0.0, 1.0));
    let (cx, cy) = (f64::from(seen.left) + cx, f64::from(seen.top) + cy);
    let from =
        RECT { left: cx as i32, top: cy as i32, right: (cx + cw).round() as i32, bottom: (cy + ch).round() as i32 };
    (from, to)
}

impl Screen {
    fn new(window: HWND) -> Result<Screen> {
        let (mut device, mut context) = (None, None);
        // SAFETY: plain creation calls; all results are checked before use.
        unsafe {
            D3D11CreateDevice(
                None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION,
                Some(&mut device), None, Some(&mut context),
            )?;
            let (device, context) = (device.unwrap(), context.unwrap());
            // The decoder works on its own threads with the same device.
            let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let factory: IDXGIFactory2 = device.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()?;
            let chain = factory.CreateSwapChainForHwnd(
                &device,
                window,
                &DXGI_SWAP_CHAIN_DESC1 {
                    Width: 16,
                    Height: 16,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 2,
                    // The window may show less than the whole picture; nothing is squeezed then.
                    Scaling: DXGI_SCALING_NONE,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                    AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                    ..Default::default()
                },
                None,
                None,
            )?;
            factory.MakeWindowAssociation(window, DXGI_MWA_NO_ALT_ENTER)?;
            Ok(Screen {
                video: device.cast()?,
                draw: context.cast()?,
                device,
                context,
                chain,
                tool: None,
                size: (16, 16),
            })
        }
    }

    /// A texture with a picture from normal memory.
    fn upload(&self, data: *const u8, pitch: u32, size: (u32, u32)) -> Result<ID3D11Texture2D> {
        let mut t = None;
        // SAFETY: the caller has `size.1` lines of brightness and half as many of colour at `data`.
        unsafe {
            self.device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: size.0,
                    Height: size.1,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_NV12,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_DECODER.0 as u32,
                    ..Default::default()
                },
                Some(&D3D11_SUBRESOURCE_DATA { pSysMem: data.cast(), SysMemPitch: pitch, SysMemSlicePitch: 0 }),
                Some(&mut t),
            )?;
        }
        Ok(t.unwrap())
    }

    /// The picture of a sample as a texture, and which one of an array it is.
    fn texture(&self, sample: &IMFSample, f: &Format) -> Result<(ID3D11Texture2D, u32)> {
        // SAFETY: the pointers stay valid until `Unlock2D`, after the copy.
        unsafe {
            let buffer = sample.GetBufferByIndex(0)?;
            if let Ok(b) = buffer.cast::<IMFDXGIBuffer>() {
                let mut t: Option<ID3D11Texture2D> = None;
                b.GetResource(&ID3D11Texture2D::IID, (&raw mut t).cast())?;
                if let Some(t) = t {
                    return Ok((t, b.GetSubresourceIndex()?));
                }
            }
            // Decoded by the processor: the picture is still in normal memory.
            let b: IMF2DBuffer = buffer.cast()?;
            let (mut data, mut pitch) = (std::ptr::null_mut(), 0);
            b.Lock2D(&mut data, &mut pitch)?;
            let made = self.upload(data, pitch.unsigned_abs(), f.whole);
            b.Unlock2D()?;
            Ok((made?, 0))
        }
    }

    fn resize(&mut self, size: (u32, u32)) -> Result<()> {
        if size != self.size {
            // SAFETY: no reference to the old buffers is kept.
            unsafe {
                self.context.ClearState();
                self.chain.ResizeBuffers(2, size.0, size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
            }
            self.size = size;
            self.tool = None;
        }
        Ok(())
    }

    fn show(&mut self, picture: &Picture, f: &Format, view: View) -> Result<()> {
        let (picture, index) = match picture {
            Picture::Windows(sample) => self.texture(sample, f)?,
            Picture::Plain(data) => (self.upload(data.as_ptr(), f.whole.0, f.whole)?, 0),
        };
        // SAFETY: every view is made from a live texture and outlives the drawing call.
        unsafe {
            if self.tool.is_none() {
                let rate = DXGI_RATIONAL { Numerator: f.rate.0, Denominator: f.rate.1 };
                let kinds = self.video.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                    InputFrameRate: rate,
                    InputWidth: f.whole.0,
                    InputHeight: f.whole.1,
                    OutputFrameRate: rate,
                    OutputWidth: self.size.0,
                    OutputHeight: self.size.1,
                    Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
                })?;
                let tool = self.video.CreateVideoProcessor(&kinds, 0)?;
                let d = &self.draw;
                // HD colours (BT.709, 16-235) in, full range out.
                d.VideoProcessorSetStreamColorSpace(&tool, 0, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0x14 });
                d.VideoProcessorSetOutputColorSpace(&tool, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0x20 });
                d.VideoProcessorSetStreamFrameFormat(&tool, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
                // Drivers may "improve" the picture unless told not to.
                d.VideoProcessorSetStreamAutoProcessingMode(&tool, 0, false);
                let mut black = D3D11_VIDEO_COLOR::default();
                black.Anonymous.RGBA.A = 1.0;
                d.VideoProcessorSetOutputBackgroundColor(&tool, false, &black);
                self.tool = Some((kinds, tool));
            }
            let (kinds, tool) = self.tool.as_ref().unwrap();
            let (from, to) = areas(f.seen, self.size, view);
            self.draw.VideoProcessorSetStreamSourceRect(tool, 0, true, Some(&from));
            self.draw.VideoProcessorSetStreamDestRect(tool, 0, true, Some(&to));

            let mut input = None;
            let what = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: index },
                },
            };
            self.video.CreateVideoProcessorInputView(&picture, kinds, &what, Some(&mut input))?;
            let mut output = None;
            let back: ID3D11Texture2D = self.chain.GetBuffer(0)?;
            let what = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            self.video.CreateVideoProcessorOutputView(&back, kinds, &what, Some(&mut output))?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: BOOL(1),
                pInputSurface: ManuallyDrop::new(input),
                ..Default::default()
            };
            let drawn =
                self.draw.VideoProcessorBlt(tool, output.as_ref().unwrap(), 0, std::slice::from_ref(&stream));
            ManuallyDrop::drop(&mut stream.pInputSurface);
            drawn?;
            self.chain.Present(0, DXGI_PRESENT(0)).ok()
        }
    }
}

fn open(screen: &Screen, file: &Path) -> Result<(IMFSourceReader, IMFDXGIDeviceManager)> {
    // SAFETY: plain creation calls.
    unsafe {
        let (mut token, mut manager) = (0, None);
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.unwrap();
        manager.ResetDevice(&screen.device, token)?;
        let mut a = None;
        MFCreateAttributes(&mut a, 2)?;
        let a = a.unwrap();
        a.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &manager)?;
        a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        let r = reader::open(file, Some(&a))?;
        r.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        r.SetStreamSelection(VIDEO, true)?;
        let want = MFCreateMediaType()?;
        want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        want.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        r.SetCurrentMediaType(VIDEO, None, &want)?;
        Ok((r, manager))
    }
}

fn format(r: &IMFSourceReader) -> Result<Format> {
    // SAFETY: the blob has the size of the struct it is read into.
    unsafe {
        let t = r.GetCurrentMediaType(VIDEO)?;
        let whole = pair(&t, &MF_MT_FRAME_SIZE).unwrap_or((1920, 1080));
        let rate = pair(&t, &MF_MT_FRAME_RATE).filter(|r| r.0 > 0 && r.1 > 0).unwrap_or((60, 1));
        let mut seen = RECT { left: 0, top: 0, right: whole.0 as i32, bottom: whole.1 as i32 };
        let mut a = MFVideoArea::default();
        let room = std::slice::from_raw_parts_mut((&raw mut a).cast::<u8>(), size_of::<MFVideoArea>());
        if t.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, room, None).is_ok() && a.Area.cx > 0 && a.Area.cy > 0 {
            let (x, y) = (i32::from(a.OffsetX.value), i32::from(a.OffsetY.value));
            seen = RECT { left: x, top: y, right: x + a.Area.cx, bottom: y + a.Area.cy };
        }
        Ok(Format { whole, seen, rate })
    }
}

impl Source {
    fn open(screen: &Screen, file: &Path, tools: Option<Tools>) -> Result<Source> {
        let spare = tools.map(|t| (t, file.to_path_buf()));
        // To try the other way on a PC where Windows can decode everything.
        let without = cfg!(debug_assertions) && std::env::var_os("SMC_PLAY_WITH_FFMPEG").is_some();
        let opened = if without { Err(MF_E_INVALID_FORMAT.into()) } else { open(screen, file) };
        match opened {
            Ok((r, m)) => Ok(Source { decoder: Decoder::Windows(r, m), spare, to: 0.0 }),
            Err(e) => {
                let pipe = spare.and_then(|(t, f)| Pipe::open(&t, &f)).ok_or(e)?;
                Ok(Source { decoder: Decoder::Pipe(Box::new(pipe)), spare: None, to: 0.0 })
            }
        }
    }

    fn duration(&self) -> f64 {
        match &self.decoder {
            Decoder::Windows(r, _) => reader::duration(r),
            Decoder::Pipe(p) => p.duration,
        }
    }

    fn format(&self) -> Result<Format> {
        match &self.decoder {
            Decoder::Windows(r, _) => format(r),
            Decoder::Pipe(p) => Ok(Format {
                whole: p.size,
                seen: RECT { left: 0, top: 0, right: p.size.0 as i32, bottom: p.size.1 as i32 },
                rate: (p.fps as u32, 1),
            }),
        }
    }

    fn jump(&mut self, to: f64) -> Result<()> {
        self.to = to;
        match &mut self.decoder {
            Decoder::Windows(r, _) => reader::jump(r, to),
            Decoder::Pipe(p) => match p.jump(to) {
                true => Ok(()),
                false => Err(Error::new(MF_E_INVALID_FORMAT, "The file is damaged or of an unknown kind.")),
            },
        }
    }

    fn read(&mut self) -> Result<(Option<(Picture, f64)>, bool)> {
        let problem = match &mut self.decoder {
            Decoder::Pipe(p) => return Ok((p.read().map(|(d, at)| (Picture::Plain(d), at)), false)),
            Decoder::Windows(r, _) => match reader::read_sample(r, VIDEO) {
                Ok(Some((s, at, changed))) => {
                    self.spare = None;
                    return Ok((Some((Picture::Windows(s), at)), changed));
                }
                Ok(None) => {
                    self.spare = None;
                    return Ok((None, false));
                }
                Err(e) => e,
            },
        };
        // Some decoders say only now that they can not do it.
        let pipe = self.spare.take().and_then(|(t, f)| Pipe::open(&t, &f)).ok_or(problem)?;
        self.decoder = Decoder::Pipe(Box::new(pipe));
        self.jump(self.to)?;
        let (pic, _) = self.read()?;
        Ok((pic, true))
    }
}

/// Windows normally wakes threads up only every 16 ms; too coarse for 60 pictures per second.
struct Punctual;

impl Punctual {
    fn new() -> Punctual {
        // SAFETY: undone in `drop`.
        unsafe { timeBeginPeriod(1) };
        Punctual
    }
}

impl Drop for Punctual {
    fn drop(&mut self) {
        // SAFETY: see `new`.
        unsafe { timeEndPeriod(1) };
    }
}

pub fn run(shared: &Shared, file: &Path, window: isize, tools: Option<Tools>) -> Result<()> {
    let _session = Session::start()?;
    let mut screen = Screen::new(HWND(window as _))?;
    let mut source = Source::open(&screen, file, tools)?;
    let mut f = source.format()?;
    let frame = f64::from(f.rate.1) / f64::from(f.rate.0);
    shared.change(|s| {
        s.duration = source.duration();
        s.frame = frame;
        s.picture = ((f.seen.right - f.seen.left) as u32, (f.seen.bottom - f.seen.top) as u32);
    });
    let _punctual = Punctual::new();

    let mut now: Option<(Picture, f64)> = None;
    let mut next: Option<(Picture, f64)> = None;
    let (mut over, mut jump) = (false, 0);
    let (mut size, mut view) = ((0, 0), View::default());
    loop {
        let s = shared.lock();
        if s.quit {
            return Ok(());
        }
        let redraw = (s.size, s.view) != (size, view);
        (size, view) = (s.size, s.view);
        if s.jump != jump {
            let (id, to) = (s.jump, s.target);
            drop(s);
            let near = now.as_ref().is_some_and(|n| (n.1..n.1 + NEAR).contains(&to)) && !over;
            if !near {
                source.jump(to)?;
                (next, over) = (None, false);
            }
            // Read on until the picture that is visible at that moment.
            loop {
                if next.is_none() && !over {
                    let (pic, _) = source.read()?;
                    next = pic;
                    over = next.is_none();
                    let nf = source.format()?; // known for sure only once something was decoded
                    if nf != f {
                        f = nf;
                        screen.tool = None;
                        shared.change(|s| {
                            s.picture = ((f.seen.right - f.seen.left) as u32, (f.seen.bottom - f.seen.top) as u32);
                        });
                    }
                }
                let due = next.as_ref().is_some_and(|n| n.1 <= to + 0.0005);
                if due || (now.is_none() && next.is_some()) || (!near && next.is_some() && jump != id) {
                    now = next.take();
                    jump = id; // from here on `now` belongs to this jump
                } else {
                    break;
                }
                let s = shared.lock();
                if s.quit || s.jump != id {
                    break; // the user is already somewhere else
                }
            }
            jump = id;
            if let Some((picture, at)) = &now {
                if size.0 > 0 && size.1 > 0 {
                    screen.resize(size)?;
                    screen.show(picture, &f, view)?;
                }
                let at = *at;
                shared.change(|s| (s.shown, s.jump_shown) = (at, id));
            } else {
                shared.change(|s| s.jump_shown = id);
            }
            continue;
        }
        let (running, position, speed) = (s.running, s.position(), s.speed);
        if !running && !redraw {
            shared.wait(s, Duration::from_millis(500));
            continue;
        }
        drop(s);

        let mut fresh = false;
        if running {
            // Late pictures are skipped, so the picture never falls behind the sound.
            loop {
                if next.is_none() && !over {
                    let (pic, changed) = source.read()?;
                    next = pic;
                    over = next.is_none();
                    if changed {
                        let nf = source.format()?;
                        if nf != f {
                            f = nf;
                            screen.tool = None;
                            shared.change(|s| {
                                s.picture = ((f.seen.right - f.seen.left) as u32, (f.seen.bottom - f.seen.top) as u32);
                            });
                        }
                    }
                }
                if next.as_ref().is_some_and(|n| n.1 <= position + 0.001) {
                    now = next.take();
                    fresh = true;
                } else {
                    break;
                }
            }
        }
        if let Some((picture, at)) = now.as_ref().filter(|_| (fresh || redraw) && size.0 > 0 && size.1 > 0) {
            screen.resize(size)?;
            screen.show(picture, &f, view)?;
            let at = *at;
            shared.lock().shown = at;
        }
        if running {
            let s = shared.lock();
            if s.jump == jump && !s.quit {
                let wait = next.as_ref().map_or(0.05, |n| (n.1 - s.position()) / speed);
                if wait > 0.0005 {
                    shared.wait(s, Duration::from_secs_f64(wait.min(0.05)));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_keeps_its_shape() {
        let hd = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let t = |r: RECT| (r.left, r.top, r.right, r.bottom);
        let (from, to) = areas(hd, (900, 900), View::default());
        assert_eq!((t(from), t(to)), ((0, 0, 1920, 1080), (0, 197, 900, 703)));
        let (from, to) = areas(hd, (960, 540), View { zoom: 2.0, x: 1.0, y: 0.0 });
        assert_eq!((t(from), t(to)), ((960, 0, 1920, 540), (0, 0, 960, 540)));
    }
}
