//! Which encoder a PC has. The best one is found by trying: the driver of NVIDIA, then whatever Windows
//! offers on the card (AMD, Intel, NVIDIA too), and at last the processor, which every PC has.

use std::io;
use std::path::Path;

use crate::screen::Screen;
use crate::{nvenc, soft, windows_way, Error, Video};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    /// Plays everywhere.
    H264,
    /// Smaller files; not every player knows them.
    Hevc,
    Av1,
}

impl Codec {
    /// What ffmpeg calls the raw pictures.
    pub fn raw(self) -> &'static str {
        match self {
            Codec::H264 => "h264",
            Codec::Hevc => "hevc",
            Codec::Av1 => "obu",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Codec::H264 => "H.264",
            Codec::Hevc => "HEVC",
            Codec::Av1 => "AV1",
        }
    }
}

/// What may be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Through {
    /// Whatever is best.
    Best,
    /// Not the driver of NVIDIA, to try what others get.
    Windows,
    /// Nor Windows, as above.
    Ffmpeg,
    Processor,
}

/// What was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub codec: Codec,
    /// "NVIDIA NVENC", "AMD H264 Encoder MFT", "processor".
    pub by: String,
    pub on_card: bool,
}

/// Gets one encoded picture, and whether it is a key picture.
pub type Out<'a> = &'a mut dyn FnMut(&[u8], bool) -> io::Result<()>;

/// Encoded pictures come in the order they were sent, one for each.
pub trait Encode {
    /// Encode what is in this place. It is left alone until its result came.
    fn send(&mut self, place: usize, number: u64) -> Result<(), Error>;
    /// Give what is ready; waits only if too much is on its way.
    fn take(&mut self, out: Out) -> Result<(), Error>;
}

pub fn open(s: &Screen, v: &Video, ffmpeg: &Path) -> Result<(Box<dyn Encode>, Found), Error> {
    let mut first = None;
    if v.through != Through::Processor {
        let wishes = [Some(v.codec), (v.codec != Codec::H264).then_some(Codec::H264)];
        for codec in wishes.into_iter().flatten() {
            let v = Video { codec, ..v.clone() };
            if v.through == Through::Best {
                match nvenc::Encoder::open(&s.device, &v, &s.places) {
                    Ok(e) => return Ok((Box::new(e), Found { codec, by: "NVIDIA NVENC".into(), on_card: true })),
                    Err(e) => drop(first.get_or_insert(e)),
                }
            }
            if v.through != Through::Ffmpeg {
                match windows_way::open(s, &v) {
                    Ok((e, by)) => return Ok((Box::new(e), Found { codec, by, on_card: true })),
                    Err(e) => drop(first.get_or_insert(e)),
                }
            }
            let Some((name, by)) = through_ffmpeg(s.maker_id, &v).filter(|(n, _)| soft::works(ffmpeg, n)) else { continue };
            match soft::Encoder::open(s, &v, ffmpeg, &name) {
                Ok(e) => return Ok((Box::new(e), Found { codec, by: by.into(), on_card: true })),
                Err(e) => drop(first.get_or_insert(e)),
            }
        }
    }
    let v = Video { codec: Codec::H264, ..v.clone() };
    match soft::Encoder::open(s, &v, ffmpeg, "libx264") {
        Ok(e) => Ok((Box::new(e), Found { codec: Codec::H264, by: "processor".into(), on_card: false })),
        Err(e) => Err(first.unwrap_or(e)),
    }
}

/// What ffmpeg calls the encoder of this card, and what people call it.
fn through_ffmpeg(maker: u32, v: &Video) -> Option<(String, &'static str)> {
    let (what, by) = match maker {
        0x1002 => ("amf", "AMD AMF"),
        0x8086 => ("qsv", "Intel Quick Sync"),
        0x10DE if v.through == Through::Ffmpeg => ("nvenc", "NVIDIA NVENC, through ffmpeg"),
        _ => return None,
    };
    (v.codec != Codec::Av1).then(|| (format!("{}_{what}", v.codec.raw()), by))
}

/// The kinds of the parts of an H.264 or HEVC picture. Parts begin after 0 0 1.
fn parts(bytes: &[u8], codec: Codec) -> impl Iterator<Item = u8> + '_ {
    let begins = bytes.windows(4).filter(|w| w[..3] == [0, 0, 1]);
    begins.map(move |w| if codec == Codec::H264 { w[3] & 31 } else { w[3] >> 1 & 63 })
}

/// Whether a decoder can begin with this picture without having seen anything before.
pub fn has_header(bytes: &[u8], codec: Codec) -> bool {
    match codec {
        Codec::H264 => parts(bytes, codec).any(|k| k == 7),
        Codec::Hevc => parts(bytes, codec).any(|k| k == 33),
        // The first parts: perhaps a mark for the time (2), then the header (1).
        Codec::Av1 => {
            let kind = |b: Option<&u8>| b.map(|b| b >> 3 & 15);
            kind(bytes.first()) == Some(1) || (kind(bytes.first()) == Some(2) && kind(bytes.get(2)) == Some(1))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_where_a_decoder_can_begin() {
        assert!(has_header(&[0, 0, 0, 1, 0x09, 0xF0, 0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x68], Codec::H264));
        assert!(!has_header(&[0, 0, 0, 1, 0x65, 7, 7, 7], Codec::H264));
        assert!(has_header(&[0, 0, 0, 1, 0x40, 1, 0, 0, 1, 0x42, 1], Codec::Hevc));
        assert!(has_header(&[0x12, 0, 0x0A, 11], Codec::Av1) && !has_header(&[0x12, 0, 0x32, 11], Codec::Av1));
    }
}
