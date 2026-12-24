//! Pictures of a monitor, made into the size and colours of the video. All of it happens on the card.

use std::mem::ManuallyDrop;
use std::sync::{Arc, Mutex};

use smc_win::capture::output_of;
use smc_win::monitor::Monitor;
use windows::core::{Interface, Result};
use windows::Win32::Foundation::{HANDLE, HMODULE, LUID, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_MODE_ROTATION_IDENTITY, DXGI_RATIONAL, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIOutput, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};

use crate::pointer::Pointer;
use crate::{clock, lock, made_one, Error, Video};

/// A GPU texture shared by the second-monitor capture stream so the primary stream can follow the mouse
/// onto the second monitor without opening a second DXGI Desktop Duplication session on the same output.
#[derive(Clone, Debug)]
pub struct SharedFrame {
    pub monitor_id: String,
    /// `IDXGIResource::GetSharedHandle` value (0 while the second stream is still opening).
    pub handle: usize,
    pub turns: i32,
}

pub type ShareSlot = Arc<Mutex<Option<SharedFrame>>>;

/// A monitor that can not be copied is asked again only so often (100 ns).
const RETRY: i64 = clock::SECOND / 4;

/// How much of the monitor is in the video.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    All,
    /// Only this window: left, top, width and height on the monitor.
    Part([i32; 4]),
    /// Black, because what should be seen is not there.
    Nothing,
}

/// A picture of the monitor on the card.
struct Sheet {
    texture: ID3D11Texture2D,
    from: ID3D11VideoProcessorInputView,
    on: ID3D11RenderTargetView,
}

/// How pictures of one size become those of the video.
struct Way {
    from: (u32, u32),
    /// Quarter turns of a monitor that stands upright; Windows gives its picture lying.
    turns: i32,
    shapes: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    /// Where they are drawn: one for each place.
    views: Vec<ID3D11VideoProcessorOutputView>,
}

pub struct Screen {
    pub device: ID3D11Device,
    context: ID3D11VideoContext,
    drawing: ID3D11DeviceContext,
    maker: ID3D11VideoDevice,
    card: LUID,
    /// Who made the card: 0x10DE NVIDIA, 0x1002 AMD, 0x8086 Intel.
    pub maker_id: u32,
    video: Video,
    monitor_id: String,
    output: IDXGIOutput,
    way: Option<Way>,
    copy: Option<IDXGIOutputDuplication>,
    /// The pictures for the encoder.
    pub places: Vec<ID3D11Texture2D>,
    /// The newest picture of the monitor, kept because nothing comes while nothing moves.
    last: Option<Sheet>,
    /// The same with the pointer on it.
    with_pointer: Option<Sheet>,
    pointer: Option<Pointer>,
    turns: i32,
    pub view: View,
    /// The one the way is set up for.
    shown: View,
    retry: i64,
    /// Published by the second-monitor stream when this `Screen` owns it.
    share_out: Option<ShareSlot>,
    /// Read by the primary stream when `follow_mouse` lands on the second monitor.
    share_in: Option<ShareSlot>,
    opened_share: Option<(usize, ID3D11Texture2D)>,
}

impl Drop for Screen {
    fn drop(&mut self) {
        if let Some(slot) = &self.share_out {
            *lock(slot) = None;
        }
    }
}

impl Screen {
    /// `pointer`: whether the mouse is in the video.
    pub fn open(m: &Monitor, v: &Video, places: usize, pointer: bool) -> std::result::Result<Screen, Error> {
        Self::open_shared(m, v, places, pointer, None, None)
    }

    pub fn open_shared(
        m: &Monitor, v: &Video, places: usize, pointer: bool, share_out: Option<ShareSlot>, share_in: Option<ShareSlot>,
    ) -> std::result::Result<Screen, Error> {
        // Claim the monitor in `share_out` immediately so the primary stream yields its DXGI duplication if needed.
        if let Some(slot) = &share_out {
            *lock(slot) = Some(SharedFrame { monitor_id: m.id.clone(), handle: 0, turns: 0 });
        }
        // SAFETY: plain COM calls; every object is released by its wrapper.
        unsafe {
            let (card, output) = output_of(m).ok_or_else(|| Error::Driver("no such monitor".into()))?;
            let (mut device, mut context) = (None, None);
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
            D3D11CreateDevice(
                &card, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), flags, None, D3D11_SDK_VERSION,
                Some(&mut device), None, Some(&mut context),
            )?;
            let (device, drawing) = (device.ok_or(Error::NoCard)?, context.ok_or(Error::NoCard)?);
            let maker: ID3D11VideoDevice = device.cast()?;
            let context: ID3D11VideoContext = drawing.cast()?;
            // While a game keeps the card busy, the video goes first: it is a small part of the work.
            if let Ok(d) = device.cast::<IDXGIDevice>() {
                let _ = d.SetGPUThreadPriority(7);
            }
            let desc = card.GetDesc1()?;
            let (card, maker_id) = (desc.AdapterLuid, desc.VendorId);
            let mut s = Screen {
                pointer: if pointer { Some(Pointer::new(&device)?) } else { None },
                device, context, drawing, maker, card, maker_id,
                monitor_id: m.id.clone(),
                output,
                video: v.clone(),
                copy: None, places: vec![], way: None, last: None, with_pointer: None, turns: 0, view: View::All, shown: View::All, retry: 0,
                share_out, share_in, opened_share: None,
            };
            for _ in 0..places {
                let t = s.texture(D3D11_TEXTURE2D_DESC {
                    Width: v.width,
                    Height: v.height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_NV12,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                    ..Default::default()
                })?;
                s.places.push(t);
            }
            Ok(s)
        }
    }

    /// Go on with another monitor. False if that is not possible because it hangs on another card.
    pub fn switch(&mut self, m: &Monitor) -> bool {
        // SAFETY: as in `open`.
        let found = unsafe { output_of(m).and_then(|(card, output)| Some((card.GetDesc1().ok()?.AdapterLuid, output))) };
        let Some((_, output)) = found.filter(|(card, _)| *card == self.card) else { return false };
        self.monitor_id = m.id.clone();
        self.output = output;
        (self.copy, self.retry, self.opened_share) = (None, 0, None);
        if let Some(p) = &mut self.pointer {
            p.leave();
        }
        true
    }

    unsafe fn way(&self, from: (u32, u32)) -> Result<Way> {
        let v = &self.video;
        let rate = DXGI_RATIONAL { Numerator: v.fps, Denominator: 1 };
        let shapes = self.maker.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: from.0,
            InputHeight: from.1,
            OutputFrameRate: rate,
            OutputWidth: v.width,
            OutputHeight: v.height,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        })?;
        let (processor, context) = (self.maker.CreateVideoProcessor(&shapes, 0)?, &self.context);
        // From the full range of a screen to the colours of a video (BT.709, 16 to 235).
        let (full, video) = (2 << 4, 1 << 2 | 1 << 4);
        context.VideoProcessorSetStreamColorSpace(&processor, 0, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: full });
        context.VideoProcessorSetOutputColorSpace(&processor, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: video });
        context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
        if self.turns > 0 {
            context.VideoProcessorSetStreamRotation(&processor, 0, true, D3D11_VIDEO_PROCESSOR_ROTATION(self.turns));
        }
        let seen = if self.turns % 2 == 1 { (from.1, from.0) } else { from };
        context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&self.middle(seen)));
        let mut views = vec![];
        for t in &self.places {
            let mut view = None;
            let kind = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, ..Default::default() };
            self.maker.CreateVideoProcessorOutputView(t, &shapes, &kind, Some(&mut view))?;
            views.extend(view);
        }
        Ok(Way { from, turns: self.turns, shapes, processor, views })
    }

    /// Where something of this shape goes in the video.
    fn middle(&self, shape: (u32, u32)) -> RECT {
        let v = &self.video;
        let (w, h) = fit(shape, (v.width, v.height));
        let (x, y) = ((v.width - w) / 2, (v.height - h) / 2);
        RECT { left: x as i32, top: y as i32, right: (x + w) as i32, bottom: (y + h) as i32 }
    }

    /// Show another part of the monitor. One that stands upright is always seen whole.
    unsafe fn turn_to(&mut self) {
        let Some(way) = self.way.as_ref().filter(|w| self.shown != self.view && w.turns == 0) else { return };
        let part = match self.view {
            View::Part(p) => inside(p, way.from),
            _ => None,
        };
        let shape = part.map_or(way.from, |r| ((r.right - r.left) as u32, (r.bottom - r.top) as u32));
        self.context.VideoProcessorSetStreamSourceRect(&way.processor, 0, part.is_some(), part.as_ref().map(std::ptr::from_ref));
        self.context.VideoProcessorSetStreamDestRect(&way.processor, 0, true, Some(&self.middle(shape)));
        self.shown = self.view;
    }

    unsafe fn texture(&self, d: D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D> {
        let mut t = None;
        self.device.CreateTexture2D(&d, None, Some(&mut t))?;
        made_one(t)
    }

    /// Take over what is new on the monitor. False if nothing is.
    fn look(&mut self) -> Result<bool> {
        // If the second-monitor stream owns this monitor's DXGI duplication, read its shared GPU texture instead.
        if let Some(slot) = &self.share_in {
            let shared = lock(slot).clone().filter(|f| !f.monitor_id.is_empty() && f.monitor_id == self.monitor_id);
            if let Some(f) = shared {
                self.copy = None;
                if f.handle == 0 {
                    return Ok(false);
                }
                self.turns = f.turns;
                // SAFETY: `f.handle` is a valid D3D11 shared handle from the same process.
                unsafe {
                    if self.opened_share.as_ref().is_none_or(|(h, _)| *h != f.handle) {
                        let mut tex: Option<ID3D11Texture2D> = None;
                        self.device.OpenSharedResource(HANDLE(f.handle as *mut _), &mut tex)?;
                        self.opened_share = Some((f.handle, made_one(tex)?));
                    }
                    if let Some((_, tex)) = self.opened_share.clone() {
                        self.keep(&tex)?;
                        return Ok(true);
                    }
                }
                return Ok(false);
            } else {
                self.opened_share = None;
            }
        }
        // SAFETY: as in `open`; the picture of the monitor is only used until ReleaseFrame.
        unsafe {
            if self.copy.is_none() {
                let now = clock::now();
                if now < self.retry {
                    return Ok(false);
                }
                self.retry = now + RETRY;
                let copy = self.output.cast::<IDXGIOutput1>()?.DuplicateOutput(&self.device)?;
                self.turns = (copy.GetDesc().Rotation.0 - DXGI_MODE_ROTATION_IDENTITY.0).clamp(0, 3);
                self.copy = Some(copy);
            }
            let Some(copy) = self.copy.clone() else { return Ok(false) };
            let (mut info, mut frame): (_, Option<IDXGIResource>) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
            match copy.AcquireNextFrame(0, &mut info, &mut frame) {
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
                Err(e) => {
                    // Another resolution, the sign-in screen, a game that took the monitor for itself: begin again.
                    self.copy = None;
                    return Err(e);
                }
                Ok(()) => {}
            }
            if let Some(p) = &mut self.pointer {
                let _ = p.follow(&info, &copy); // without it the picture is still good
            }
            let new = match frame.filter(|_| info.LastPresentTime != 0) {
                Some(f) => self.keep(&f.cast()?).map(|()| true),
                None => Ok(false), // only the mouse moved
            };
            let _ = copy.ReleaseFrame();
            new
        }
    }

    unsafe fn keep(&mut self, from: &ID3D11Texture2D) -> Result<()> {
        let (mut d, mut had) = (D3D11_TEXTURE2D_DESC::default(), D3D11_TEXTURE2D_DESC::default());
        from.GetDesc(&mut d);
        if let Some(s) = &self.last {
            s.texture.GetDesc(&mut had);
        }
        let turned = self.way.as_ref().is_some_and(|w| w.turns != self.turns);
        if turned || (had.Width, had.Height, had.Format) != (d.Width, d.Height, d.Format) {
            d.BindFlags = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
            (d.MiscFlags, d.CPUAccessFlags, d.Usage) = (0, 0, D3D11_USAGE_DEFAULT);
            let size = (d.Width, d.Height);
            if self.way.as_ref().is_none_or(|w| w.from != size || w.turns != self.turns) {
                (self.last, self.with_pointer) = (None, None); // they belong to the old way
                self.way = Some(self.way(size)?);
                self.shown = View::All;
            }
            if let Some(w) = &self.way {
                let mut d_ptr = d;
                if self.share_out.is_some() {
                    d_ptr.MiscFlags = D3D11_RESOURCE_MISC_SHARED.0 as u32;
                }
                let sheets = (self.sheet(&w.shapes, d)?, self.sheet(&w.shapes, d_ptr)?);
                if let Some(slot) = &self.share_out {
                    if let Ok(res) = sheets.1.texture.cast::<IDXGIResource>() {
                        if let Ok(h) = res.GetSharedHandle() {
                            *lock(slot) = Some(SharedFrame { monitor_id: self.monitor_id.clone(), handle: h.0 as usize, turns: self.turns });
                        }
                    }
                }
                (self.last, self.with_pointer) = (Some(sheets.0), Some(sheets.1));
            }
        }
        if let Some(s) = &self.last {
            self.drawing.CopyResource(&s.texture, from);
        }
        Ok(())
    }

    unsafe fn sheet(&self, shapes: &ID3D11VideoProcessorEnumerator, d: D3D11_TEXTURE2D_DESC) -> Result<Sheet> {
        let texture = self.texture(d)?;
        let (mut from, mut on) = (None, None);
        let kind = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() };
        self.maker.CreateVideoProcessorInputView(&texture, shapes, &kind, Some(&mut from))?;
        self.device.CreateRenderTargetView(&texture, None, Some(&mut on))?;
        Ok(Sheet { texture, from: made_one(from)?, on: made_one(on)? })
    }

    /// The newest picture, with the pointer if there is one.
    unsafe fn whole(&self) -> Option<&ID3D11VideoProcessorInputView> {
        let (last, with) = (self.last.as_ref()?, self.with_pointer.as_ref()?);
        if self.view == View::Nothing {
            self.drawing.ClearRenderTargetView(&with.on, &[0.0, 0.0, 0.0, 1.0]);
            return Some(&with.from);
        }
        // Reading from the second stream's shared texture: pointer is already drawn on it.
        if self.opened_share.is_some() {
            return Some(&last.from);
        }
        let draw_ptr = self.pointer.as_ref().filter(|p| p.is_visible() && self.turns == 0);
        if draw_ptr.is_none() && self.share_out.is_none() {
            return Some(&last.from);
        }
        self.drawing.CopyResource(&with.texture, &last.texture);
        if let Some(p) = draw_ptr {
            p.draw(&self.drawing, &with.on);
        }
        if self.share_out.is_some() {
            self.drawing.Flush();
        }
        Some(&with.from)
    }

    /// Draw the newest picture into one of the places. Gives whether it is another one than before.
    pub fn draw(&mut self, place: usize) -> Result<bool> {
        let new = self.look();
        // SAFETY: as in `open`; the view in the stream is released after the call.
        unsafe {
            self.turn_to();
            if let (Some(from), Some(way)) = (self.whole(), &self.way) {
                let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                    Enable: true.into(),
                    pInputSurface: ManuallyDrop::new(Some(from.clone())),
                    ..Default::default()
                };
                let done = self.context.VideoProcessorBlt(&way.processor, &way.views[place], 0, std::slice::from_ref(&stream));
                ManuallyDrop::drop(&mut stream.pInputSurface);
                done?;
            }
        }
        new
    }
}

/// The part of a window that is on the monitor, in even numbers; nothing if that is too small to see.
fn inside([x, y, w, h]: [i32; 4], (mw, mh): (u32, u32)) -> Option<RECT> {
    let (right, bottom) = ((x + w).min(mw as i32) & !1, (y + h).min(mh as i32) & !1);
    let (left, top) = ((x.max(0) + 1) & !1, (y.max(0) + 1) & !1);
    (right - left >= 64 && bottom - top >= 64).then_some(RECT { left, top, right, bottom })
}

/// The biggest size of the same shape inside another, in even numbers.
fn fit(from: (u32, u32), to: (u32, u32)) -> (u32, u32) {
    let (w, h) = (to.1 * from.0 / from.1, to.0 * from.1 / from.0);
    if w <= to.0 { (w & !1, to.1) } else { (to.0, h & !1) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shape_stays() {
        assert_eq!(fit((2560, 1440), (1920, 1080)), (1920, 1080));
        assert_eq!(fit((3440, 1440), (1920, 1080)), (1920, 802));
        assert_eq!(fit((1366, 768), (1920, 1080)), (1920, 1080));
        assert_eq!(fit((1080, 1920), (1920, 1080)), (606, 1080));
        let r = inside([-8, 31, 1001, 700], (2560, 1440)).unwrap();
        assert_eq!((r.left, r.top, r.right, r.bottom), (0, 32, 992, 730));
        assert!(inside([2559, 0, 900, 900], (2560, 1440)).is_none());
    }
}
