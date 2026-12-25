//! The encoder of NVIDIA cards, spoken to through the driver itself. Pictures stay on the card.

use std::collections::VecDeque;
use std::ffi::{c_void, CStr};
use std::ptr::null_mut;

use windows::core::{s, w, Interface};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

use crate::encode::{Encode, Out};
use crate::nv::*;
use crate::{Codec, Error, Video};

/// The result of a picture is fetched when so many others were sent after it, so nothing waits for the card.
const BEHIND: usize = 3;

/// 12.1, which drivers since early 2023 speak.
const API: u32 = 12 | 1 << 24;
const fn version(v: u32) -> u32 {
    API | v << 16 | 7 << 28
}
/// Some parts carry this mark on top.
const fn marked(v: u32) -> u32 {
    version(v) | 1 << 31
}

const H264: GUID = guid(0x6bc82762, 0x4e63, 0x4ca4, [0xaa, 0x85, 0x1e, 0x50, 0xf3, 0x21, 0xf6, 0xbf]);
const HIGH: GUID = guid(0xe7cbc309, 0x4f7a, 0x4b89, [0xaf, 0x2a, 0xd5, 0x37, 0xc9, 0x2b, 0xe3, 0x10]);
const HEVC: GUID = guid(0x790cdc88, 0x4522, 0x4d7b, [0x94, 0x25, 0xbd, 0xa9, 0x97, 0x5f, 0x76, 0x03]);
const HEVC_MAIN: GUID = guid(0xb514c39a, 0xb55b, 0x40fa, [0x87, 0x8f, 0xf1, 0x25, 0x3b, 0x4d, 0xfd, 0xec]);
const AV1: GUID = guid(0x0a352289, 0x0aa7, 0x4759, [0x86, 0x2d, 0x5d, 0x15, 0xcd, 0x16, 0xd2, 0x54]);
const AV1_MAIN: GUID = guid(0x5f2a39f5, 0xf14e, 0x4f95, [0x9a, 0x9e, 0xb7, 0x6d, 0x56, 0x8f, 0xcf, 0x97]);
/// The fifth of seven steps from fast to good, as OBS uses it.
const P5: GUID = guid(0x21c6e6b4, 0x297a, 0x4cba, [0x99, 0x8f, 0xb6, 0xcb, 0xde, 0x72, 0xad, 0xe3]);

const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> GUID {
    GUID { Data1: a, Data2: b, Data3: c, Data4: d }
}

/// The parts of the driver come with room for later versions, all zero.
fn zero<T>() -> T {
    // SAFETY: only used for the plain C structs of the driver, for which all zero is "not set".
    unsafe { std::mem::zeroed() }
}

/// One open encoder, used by one thread. Results come in the order the pictures were sent.
pub struct Encoder {
    api: NV_ENCODE_API_FUNCTION_LIST,
    session: *mut c_void,
    size: (u32, u32),
    /// A picture on the card, and where its encoded form goes.
    places: Vec<Place>,
    on_the_way: VecDeque<usize>,
}

struct Place {
    registered: *mut c_void,
    mapped: *mut c_void,
    out: *mut c_void,
    _texture: ID3D11Texture2D,
}

macro_rules! call {
    ($self:expr, $f:ident ( $($a:expr),* )) => {{
        let f = $self.api.$f.ok_or(Error::Driver(concat!(stringify!($f), " is missing").into()))?;
        let status = f($self.session, $($a),*);
        $self.check(stringify!($f), status)
    }};
}

impl Encoder {
    /// `textures`: NV12 pictures of the size of the video, which are used in turns.
    pub fn open(device: &ID3D11Device, v: &Video, textures: &[ID3D11Texture2D]) -> Result<Encoder, Error> {
        // SAFETY: calls as nvEncodeAPI.h describes them; every struct carries its version and outlives its
        // call. The library is never unloaded, so the functions stay valid.
        unsafe {
            let lib = LoadLibraryExW(w!("nvEncodeAPI64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(|_| Error::NoCard)?;
            type Create = unsafe extern "C" fn(*mut NV_ENCODE_API_FUNCTION_LIST) -> NVENCSTATUS;
            let create = GetProcAddress(lib, s!("NvEncodeAPICreateInstance")).ok_or(Error::NoCard)?;
            let create: Create = std::mem::transmute(create);
            let mut api = NV_ENCODE_API_FUNCTION_LIST { version: version(2), ..zero() };
            if create(&mut api) != 0 {
                return Err(Error::Driver("the graphics driver is too old".into()));
            }
            let mut e = Encoder { api, session: null_mut(), size: (v.width, v.height), places: vec![], on_the_way: VecDeque::new() };
            let mut open = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS {
                version: version(1),
                deviceType: _NV_ENC_DEVICE_TYPE_NV_ENC_DEVICE_TYPE_DIRECTX,
                device: device.as_raw(),
                apiVersion: API,
                ..zero()
            };
            let start = e.api.nvEncOpenEncodeSessionEx.ok_or(Error::NoCard)?;
            let status = start(&mut open, &mut e.session);
            e.check("nvEncOpenEncodeSessionEx", status)?;

            let (codec, profile) = match v.codec {
                Codec::H264 => (H264, HIGH),
                Codec::Hevc => (HEVC, HEVC_MAIN),
                Codec::Av1 => (AV1, AV1_MAIN),
            };
            let tuning = NV_ENC_TUNING_INFO_NV_ENC_TUNING_INFO_HIGH_QUALITY;
            let mut preset: Box<NV_ENC_PRESET_CONFIG> = Box::new(zero());
            preset.version = marked(4);
            preset.presetCfg.version = marked(8);
            call!(e, nvEncGetEncodePresetConfigEx(codec, P5, tuning, &mut *preset))?;
            let c = &mut preset.presetCfg;
            c.profileGUID = profile;
            c.gopLength = v.key_every;
            c.frameIntervalP = 1; // the order of showing is the order of encoding
            c.rcParams.rateControlMode = _NV_ENC_PARAMS_RC_MODE_NV_ENC_PARAMS_RC_CBR;
            c.rcParams.averageBitRate = v.bits;
            c.rcParams.maxBitRate = v.bits;
            c.rcParams.vbvBufferSize = v.bits;
            c.rcParams.vbvInitialDelay = v.bits;
            // Every key picture can begin a file; the colours are BT.709.
            let colours = |vui: &mut NV_ENC_CONFIG_H264_VUI_PARAMETERS| {
                (vui.videoSignalTypePresentFlag, vui.videoFormat, vui.colourDescriptionPresentFlag) = (1, 5, 1);
                (vui.colourPrimaries, vui.transferCharacteristics, vui.colourMatrix) = (1, 1, 1);
            };
            match v.codec {
                Codec::H264 => {
                    let h = &mut c.encodeCodecConfig.h264Config;
                    h.idrPeriod = v.key_every;
                    h.set_repeatSPSPPS(1);
                    colours(&mut h.h264VUIParameters);
                }
                Codec::Hevc => {
                    let h = &mut c.encodeCodecConfig.hevcConfig;
                    h.idrPeriod = v.key_every;
                    h.set_repeatSPSPPS(1);
                    h.set_chromaFormatIDC(1);
                    colours(&mut h.hevcVUIParameters);
                }
                Codec::Av1 => {
                    let h = &mut c.encodeCodecConfig.av1Config;
                    h.idrPeriod = v.key_every;
                    h.set_repeatSeqHdr(1);
                    h.set_chromaFormatIDC(1);
                    (h.colorPrimaries, h.transferCharacteristics, h.matrixCoefficients, h.colorRange) = (1, 1, 1, 0);
                }
            }
            let mut init: Box<NV_ENC_INITIALIZE_PARAMS> = Box::new(zero());
            init.version = marked(6);
            (init.encodeGUID, init.presetGUID, init.tuningInfo) = (codec, P5, tuning);
            (init.encodeWidth, init.encodeHeight, init.darWidth, init.darHeight) = (v.width, v.height, v.width, v.height);
            (init.frameRateNum, init.frameRateDen, init.enablePTD) = (v.fps, 1, 1);
            init.encodeConfig = c;
            call!(e, nvEncInitializeEncoder(&mut *init))?;

            for t in textures {
                let mut r = NV_ENC_REGISTER_RESOURCE {
                    version: version(4),
                    resourceType: _NV_ENC_INPUT_RESOURCE_TYPE_NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX,
                    width: v.width,
                    height: v.height,
                    resourceToRegister: t.as_raw(),
                    bufferFormat: _NV_ENC_BUFFER_FORMAT_NV_ENC_BUFFER_FORMAT_NV12,
                    ..zero()
                };
                call!(e, nvEncRegisterResource(&mut r))?;
                e.places.push(Place { registered: r.registeredResource, mapped: null_mut(), out: null_mut(), _texture: t.clone() });
                let mut out = NV_ENC_CREATE_BITSTREAM_BUFFER { version: version(1), ..zero() };
                call!(e, nvEncCreateBitstreamBuffer(&mut out))?;
                if let Some(p) = e.places.last_mut() {
                    p.out = out.bitstreamBuffer;
                }
            }
            Ok(e)
        }
    }

    /// Start to encode what is in this texture. It must not change until `fetch` gave its result.
    fn start(&mut self, place: usize, number: u64) -> Result<(), Error> {
        let (registered, out) = (self.places[place].registered, self.places[place].out);
        // SAFETY: as in `open`; the texture is mapped until `fetch` is done with it.
        unsafe {
            let mut m = NV_ENC_MAP_INPUT_RESOURCE { version: version(4), registeredResource: registered, ..zero() };
            call!(self, nvEncMapInputResource(&mut m))?;
            self.places[place].mapped = m.mappedResource;
            let mut p: NV_ENC_PIC_PARAMS = zero();
            p.version = marked(6);
            (p.inputWidth, p.inputHeight) = self.size;
            p.inputBuffer = m.mappedResource;
            p.bufferFmt = m.mappedBufferFmt;
            p.outputBitstream = out;
            p.pictureStruct = _NV_ENC_PIC_STRUCT_NV_ENC_PIC_STRUCT_FRAME;
            p.inputTimeStamp = number;
            let encoded = call!(self, nvEncEncodePicture(&mut p));
            if encoded.is_err() {
                let _ = call!(self, nvEncUnmapInputResource(m.mappedResource));
                self.places[place].mapped = null_mut();
            }
            encoded
        }
    }

    /// Wait for the result.
    fn fetch(&mut self, place: usize, to: Out) -> Result<(), Error> {
        let (out, mapped) = (self.places[place].out, self.places[place].mapped);
        // SAFETY: as in `open`; the driver keeps the bytes until they are unlocked.
        unsafe {
            let mut l = NV_ENC_LOCK_BITSTREAM { version: marked(1), outputBitstream: out, ..zero() };
            call!(self, nvEncLockBitstream(&mut l))?;
            let bytes = std::slice::from_raw_parts(l.bitstreamBufferPtr.cast::<u8>(), l.bitstreamSizeInBytes as usize);
            let taken = to(bytes, l.pictureType == _NV_ENC_PIC_TYPE_NV_ENC_PIC_TYPE_IDR);
            call!(self, nvEncUnlockBitstream(out))?;
            call!(self, nvEncUnmapInputResource(mapped))?;
            Ok(taken?)
        }
    }

    fn check(&self, what: &str, status: NVENCSTATUS) -> Result<(), Error> {
        if status == 0 {
            return Ok(());
        }
        let mut why = String::new();
        if let (Some(f), false) = (self.api.nvEncGetLastErrorString, self.session.is_null()) {
            // SAFETY: the driver gives a text that ends with zero, or nothing.
            unsafe {
                let t = f(self.session);
                if !t.is_null() {
                    why = CStr::from_ptr(t).to_string_lossy().into_owned();
                }
            }
        }
        Err(Error::Driver(format!("{what}: {status} {why}")))
    }
}

impl Encode for Encoder {
    fn send(&mut self, place: usize, number: u64) -> Result<(), Error> {
        self.start(place, number)?;
        self.on_the_way.push_back(place);
        Ok(())
    }

    fn take(&mut self, out: Out) -> Result<(), Error> {
        while self.on_the_way.len() > BEHIND {
            if let Some(p) = self.on_the_way.pop_front() {
                self.fetch(p, out)?;
            }
        }
        Ok(())
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        while let Some(p) = self.on_the_way.pop_front() {
            let _ = self.fetch(p, &mut |_, _| Ok(()));
        }
        // SAFETY: what was made in `open` is given back, in the opposite order.
        unsafe {
            for p in &self.places {
                if let (Some(f), false) = (self.api.nvEncDestroyBitstreamBuffer, p.out.is_null()) {
                    f(self.session, p.out);
                }
                if let Some(f) = self.api.nvEncUnregisterResource {
                    f(self.session, p.registered);
                }
            }
            if let (Some(f), false) = (self.api.nvEncDestroyEncoder, self.session.is_null()) {
                f(self.session);
            }
        }
    }
}
