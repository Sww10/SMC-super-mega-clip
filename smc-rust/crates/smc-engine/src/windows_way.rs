//! Encoders that come with the driver of any card and are offered by Windows (Media Foundation). Pictures
//! stay on the card.

use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};

use windows::core::{Interface, GUID, PWSTR};
use windows::Win32::Graphics::Direct3D11::{ID3D11Multithread, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};
use windows::Win32::System::Variant::VARIANT;

use crate::encode::{has_header, Encode, Out};
use crate::screen::Screen;
use crate::{clock, made_one, Codec, Error, Video};

/// Pictures on their way at once; there are more places than this.
const MOST: usize = crate::PLACES - 2;
/// No answer for so long means that it does not work.
const PATIENCE: Duration = Duration::from_secs(2);
/// So many pictures show whether it works at all.
const TRY: u64 = 12;

pub struct Encoder {
    it: IMFTransform,
    events: IMFMediaEventGenerator,
    codec: Codec,
    fps: i64,
    places: Vec<ID3D11Texture2D>,
    _manager: IMFDXGIDeviceManager,
    /// Pictures it asks for, and results that wait.
    wants: usize,
    has: usize,
    on_the_way: usize,
    done: VecDeque<(Vec<u8>, bool)>,
    /// What has to stand before a key picture if it does not bring it along.
    header: Vec<u8>,
}

fn kind(c: Codec) -> GUID {
    match c {
        Codec::H264 => MFVideoFormat_H264,
        Codec::Hevc => MFVideoFormat_HEVC,
        Codec::Av1 => MFVideoFormat_AV1,
    }
}

fn pair(a: u32, b: u32) -> u64 {
    u64::from(a) << 32 | u64::from(b)
}

/// The first one that really encodes, and its name.
pub fn open(s: &Screen, v: &Video) -> Result<(Encoder, String), Error> {
    // SAFETY: plain calls for this thread; the list belongs to us and is given back as Windows asks.
    let found = unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        let from = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 };
        let to = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: kind(v.codec) };
        let (mut list, mut count) = (std::ptr::null_mut(), 0);
        let which = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER;
        MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, which, Some(&from), Some(&to), &mut list, &mut count)?;
        let found: Vec<_> = (0..count as usize).filter_map(|i| std::ptr::read(list.add(i))).collect();
        CoTaskMemFree(Some(list.cast()));
        found
    };
    let mut why = Error::NoCard;
    for one in found {
        // One of another card says no to our device; some say yes and then give nothing.
        let tried = Encoder::new(&one, s, v).and_then(|mut e| e.works());
        // SAFETY: plain call; nothing made by it is used any more.
        let _ = unsafe { one.ShutdownObject() };
        match tried.and_then(|()| Encoder::new(&one, s, v)) {
            Ok(e) => return Ok((e, name(&one))),
            Err(e) => why = e,
        }
    }
    Err(why)
}

fn name(a: &IMFActivate) -> String {
    let (mut text, mut n) = (PWSTR::null(), 0);
    // SAFETY: Windows makes the text, and we give it back.
    unsafe {
        if a.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut text, &mut n).is_err() {
            return "graphics card".into();
        }
        let s = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0.cast()));
        s
    }
}

impl Encoder {
    fn new(a: &IMFActivate, s: &Screen, v: &Video) -> Result<Encoder, Error> {
        // SAFETY: plain COM calls; every object is released by its wrapper.
        unsafe {
            let it: IMFTransform = a.ActivateObject()?;
            it.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            // The encoder uses the device on threads of its own.
            let _ = s.device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let (mut manager, mut token) = (None, 0);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = made_one(manager)?;
            manager.ResetDevice(&s.device, token)?;
            it.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;

            // Not every driver knows every wish, and it still works without.
            if let Ok(c) = it.cast::<ICodecAPI>() {
                let number = |n: u32| VARIANT::from(n);
                let _ = c.SetValue(&CODECAPI_AVEncCommonRateControlMode, &number(eAVEncCommonRateControlMode_CBR.0 as u32));
                let _ = c.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &number(v.bits));
                let _ = c.SetValue(&CODECAPI_AVEncCommonBufferSize, &number(v.bits));
                let _ = c.SetValue(&CODECAPI_AVEncMPVGOPSize, &number(v.key_every));
                let _ = c.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &number(0));
                let _ = c.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true));
            }
            let shape = |t: &IMFMediaType, kind: &GUID| {
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(&MF_MT_SUBTYPE, kind)?;
                t.SetUINT64(&MF_MT_FRAME_SIZE, pair(v.width, v.height))?;
                t.SetUINT64(&MF_MT_FRAME_RATE, pair(v.fps, 1))?;
                t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
                t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
                t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
                t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
                t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)
            };
            let to = MFCreateMediaType()?;
            shape(&to, &kind(v.codec))?;
            to.SetUINT32(&MF_MT_AVG_BITRATE, v.bits)?;
            if v.codec == Codec::H264 {
                to.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            }
            it.SetOutputType(0, &to, 0)?;
            let from = MFCreateMediaType()?;
            shape(&from, &MFVideoFormat_NV12)?;
            it.SetInputType(0, &from, 0)?;
            it.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            it.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Encoder {
                events: it.cast()?,
                it,
                codec: v.codec,
                fps: v.fps.into(),
                places: s.places.clone(),
                _manager: manager,
                wants: 0,
                has: 0,
                on_the_way: 0,
                done: VecDeque::new(),
                header: vec![],
            })
        }
    }

    /// Encode a few pictures for nothing.
    fn works(&mut self) -> Result<(), Error> {
        let mut key = false;
        for n in 0..TRY {
            self.send(n as usize % self.places.len(), n)?;
            self.take(&mut |bytes, k| {
                key |= k && !bytes.is_empty();
                Ok(())
            })?;
        }
        if key { Ok(()) } else { Err(Error::Driver("the encoder gives no picture to begin with".into())) }
    }

    /// Hear what it says until `enough`.
    fn listen(&mut self, enough: impl Fn(&Encoder) -> bool) -> Result<(), Error> {
        let began = Instant::now();
        loop {
            // SAFETY: plain calls.
            match unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(e) => match unsafe { e.GetType()? } {
                    k if k == METransformNeedInput.0 as u32 => self.wants += 1,
                    k if k == METransformHaveOutput.0 as u32 => self.has += 1,
                    k if k == MEError.0 as u32 => return Err(Error::Windows(unsafe { e.GetStatus()? }.into())),
                    _ => {}
                },
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => {
                    if enough(self) {
                        return Ok(());
                    }
                    if began.elapsed() > PATIENCE {
                        return Err(Error::Driver("the encoder does not answer".into()));
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn fetch(&mut self) -> Result<(), Error> {
        self.has -= 1;
        if let Some(p) = self.one()? {
            self.on_the_way = self.on_the_way.saturating_sub(1);
            self.done.push_back(p);
        }
        Ok(())
    }

    fn one(&mut self) -> Result<Option<(Vec<u8>, bool)>, Error> {
        // SAFETY: the sample in the struct is taken out again and released by its wrapper.
        unsafe {
            for _ in 0..4 {
                let info = self.it.GetOutputStreamInfo(0)?;
                let own = info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32 != 0;
                let place = if own {
                    None
                } else {
                    let s = MFCreateSample()?;
                    s.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(1 << 22))?)?;
                    Some(s)
                };
                let mut o = [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(place), ..Default::default() }];
                let mut status = 0;
                let done = self.it.ProcessOutput(0, &mut o, &mut status);
                let sample = ManuallyDrop::take(&mut o[0].pSample);
                ManuallyDrop::drop(&mut o[0].pEvents);
                match done {
                    // It wants to say again how its result looks — update output type and immediately retry ProcessOutput.
                    Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                        let t = self.it.GetOutputAvailableType(0, 0)?;
                        self.it.SetOutputType(0, &t, 0)?;
                        continue;
                    }
                    r => r?,
                }
                let sample = made_one(sample)?;
                let key = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut data, mut n) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut data, None, Some(&mut n))?;
                let bytes = std::slice::from_raw_parts(data, n as usize).to_vec();
                buffer.Unlock()?;
                return Ok(Some((bytes, key)));
            }
            Ok(None)
        }
    }

    /// What some drivers say only once.
    fn find_header(&mut self) {
        // SAFETY: the buffer has the size Windows says.
        unsafe {
            let Ok(t) = self.it.GetOutputCurrentType(0) else { return };
            let Ok(n) = t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) else { return };
            let mut h = vec![0; n as usize];
            if t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut h, None).is_ok() {
                self.header = h;
            }
        }
    }
}

impl Encode for Encoder {
    fn send(&mut self, place: usize, number: u64) -> Result<(), Error> {
        // Some want their result taken before they ask for more.
        loop {
            self.listen(|e| e.wants > 0 || e.has > 0)?;
            if self.wants > 0 {
                break;
            }
            self.fetch()?;
        }
        self.wants -= 1;
        // SAFETY: plain calls; the picture is left alone until its result came.
        unsafe {
            let b = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &self.places[place], 0, false)?;
            b.SetCurrentLength(b.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
            let s = MFCreateSample()?;
            s.AddBuffer(&b)?;
            s.SetSampleTime(number as i64 * clock::SECOND / self.fps)?;
            s.SetSampleDuration(clock::SECOND / self.fps)?;
            self.it.ProcessInput(0, &s, 0)?;
        }
        self.on_the_way += 1;
        Ok(())
    }

    fn take(&mut self, out: Out) -> Result<(), Error> {
        loop {
            self.listen(|e| e.has > 0 || e.on_the_way <= MOST)?;
            if self.has == 0 {
                break;
            }
            self.fetch()?;
        }
        while let Some((bytes, key)) = self.done.pop_front() {
            if key && !has_header(&bytes, self.codec) {
                if self.header.is_empty() {
                    self.find_header();
                }
                out(&[&self.header[..], &bytes[..]].concat(), true)?;
            } else {
                out(&bytes, key)?;
            }
        }
        Ok(())
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: plain calls; some encoders keep their place on the card until they hear this.
        unsafe {
            let _ = self.it.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self.it.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            if let Ok(s) = self.it.cast::<IMFShutdown>() {
                let _ = s.Shutdown();
            }
        }
    }
}
