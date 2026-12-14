//! Encoding through ffmpeg, which gets plain pictures: with the processor, or with the card if neither the
//! driver nor Windows let us use it directly. Costs a little more, because the pictures leave the card.

use std::io::{BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};
use std::thread::JoinHandle;
use std::time::Duration;

use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::*;

use crate::encode::{has_header, Encode, Out};
use crate::screen::Screen;
use crate::write::NO_WINDOW;
use crate::{made_one, Codec, Error, Video};

/// Pictures between the card and the memory of the PC, so that nothing waits for the card.
const COPIES: usize = 3;
/// Pictures that wait for ffmpeg.
const QUEUE: usize = 4;
/// What begins every picture: a mark that ffmpeg is told to write.
const fn mark(c: Codec) -> [u8; 5] {
    [0, 0, 0, 1, if matches!(c, Codec::Hevc) { 0x46 } else { 9 }]
}
const BELOW_NORMAL: u32 = 0x0000_4000;

/// Whether this encoder of ffmpeg does anything on this PC.
pub fn works(ffmpeg: &Path, name: &str) -> bool {
    let mut c = Command::new(ffmpeg);
    c.creation_flags(NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    c.args(["-v", "error", "-f", "lavfi", "-i", "color=s=1280x720:r=60", "-frames:v", "10", "-pix_fmt", "nv12"]);
    c.args(["-c:v", name, "-f", "null", "-"]);
    c.status().is_ok_and(|s| s.success())
}

pub struct Encoder {
    context: ID3D11DeviceContext,
    from: Vec<ID3D11Texture2D>,
    copies: Vec<ID3D11Texture2D>,
    size: (usize, usize),
    /// Pictures sent so far.
    sent: usize,
    child: Child,
    feed: Option<SyncSender<Vec<u8>>>,
    ready: Receiver<(Vec<u8>, bool)>,
    /// Memory to use again.
    empty: Receiver<Vec<u8>>,
    threads: Vec<JoinHandle<()>>,
}

impl Encoder {
    /// `name`: what ffmpeg calls the encoder.
    pub fn open(s: &Screen, v: &Video, ffmpeg: &Path, name: &str) -> Result<Encoder, Error> {
        let mut copies = vec![];
        // SAFETY: plain calls; every object is released by its wrapper.
        let context = unsafe {
            for _ in 0..COPIES {
                let (mut d, mut t) = (D3D11_TEXTURE2D_DESC::default(), None);
                s.places[0].GetDesc(&mut d);
                (d.Usage, d.BindFlags, d.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
                s.device.CreateTexture2D(&d, None, Some(&mut t))?;
                copies.push(made_one(t)?);
            }
            s.device.GetImmediateContext()?
        };
        let rate = format!("{}k", v.bits / 1000);
        // Half of the processor at most: the game needs the rest.
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get() / 2).clamp(1, 8);
        let mut c = Command::new(ffmpeg);
        c.creation_flags(NO_WINDOW | BELOW_NORMAL).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        c.args(["-v", "error", "-f", "rawvideo", "-pix_fmt", "nv12", "-s", &format!("{}x{}", v.width, v.height)]);
        c.args(["-r", &v.fps.to_string(), "-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"]);
        c.args(["-i", "pipe:0", "-c:v", name, "-bf", "0", "-g", &v.key_every.to_string()]);
        c.args(["-b:v", &rate, "-maxrate", &rate, "-bufsize", &rate]);
        if name == "libx264" {
            c.args(["-preset", "superfast", "-profile:v", "high", "-pix_fmt", "yuv420p", "-sc_threshold", "0"]);
            c.args(["-rc-lookahead", "5", "-threads", &threads.to_string()]);
        }
        // Every key picture brings the headers, and every picture begins with the mark.
        let meta = if v.codec == Codec::Hevc { "hevc_metadata" } else { "h264_metadata" };
        c.args(["-bsf:v", &format!("dump_extra=freq=keyframe,{meta}=aud=insert")]);
        c.args(["-flush_packets", "1", "-f", v.codec.raw(), "pipe:1"]);
        let mut child = c.spawn()?;
        let (mut line, said) = (child.stdin.take(), child.stdout.take());
        let (feed, pictures) = sync_channel::<Vec<u8>>(QUEUE);
        let (used, empty) = sync_channel(QUEUE + 2);
        let (give, ready) = sync_channel(64);
        let feeder = std::thread::spawn(move || {
            for p in pictures {
                if line.as_mut().is_none_or(|l| l.write_all(&p).is_err()) {
                    return;
                }
                let _ = used.try_send(p);
            }
        });
        let codec = v.codec;
        let reader = std::thread::spawn(move || {
            if let Some(s) = said {
                split(BufReader::with_capacity(1 << 18, s), codec, |p, key| give.send((p, key)).is_ok());
            }
        });
        Ok(Encoder {
            context,
            from: s.places.clone(),
            copies,
            size: (v.width as usize, v.height as usize),
            sent: 0,
            child,
            feed: Some(feed),
            ready,
            empty,
            threads: vec![feeder, reader],
        })
    }

    /// Both planes of a copy, without the gaps at the ends of the lines.
    fn read(&self, copy: usize) -> Result<Vec<u8>, Error> {
        let (w, h) = self.size;
        let mut to = self.empty.try_recv().unwrap_or_default();
        to.clear();
        // SAFETY: Windows gives h lines of light and h / 2 of colour, each `RowPitch` long and at least w.
        unsafe {
            let (t, mut m) = (self.copies[copy].cast::<ID3D11Resource>()?, D3D11_MAPPED_SUBRESOURCE::default());
            self.context.Map(&t, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            for y in 0..h * 3 / 2 {
                to.extend_from_slice(std::slice::from_raw_parts(m.pData.cast::<u8>().add(y * m.RowPitch as usize), w));
            }
            self.context.Unmap(&t, 0);
        }
        Ok(to)
    }
}

impl Encode for Encoder {
    fn send(&mut self, place: usize, _: u64) -> Result<(), Error> {
        let at = self.sent % COPIES;
        if self.sent >= COPIES {
            let p = self.read(at)?; // sent COPIES pictures ago
            let gone = || Error::Driver("ffmpeg ended".into());
            self.feed.as_ref().ok_or_else(gone)?.send(p).map_err(|_| gone())?;
        }
        // SAFETY: both are NV12 pictures of the same size.
        unsafe { self.context.CopyResource(&self.copies[at], &self.from[place]) };
        self.sent += 1;
        Ok(())
    }

    fn take(&mut self, out: Out) -> Result<(), Error> {
        loop {
            match self.ready.try_recv() {
                Ok((p, key)) => out(&p, key)?,
                Err(TryRecvError::Empty) => return Ok(()),
                Err(TryRecvError::Disconnected) => return Err(Error::Driver("ffmpeg could not encode".into())),
            }
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        self.feed = None;
        // It must be able to give the rest, or it waits for ever.
        while self.ready.recv_timeout(Duration::from_secs(2)).is_ok() {}
        let _ = self.child.kill();
        let _ = self.child.wait();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// Cut a stream into pictures at every mark. `then` says false to stop.
fn split(mut from: impl Read, codec: Codec, mut then: impl FnMut(Vec<u8>, bool) -> bool) {
    let mark = mark(codec);
    let (mut all, mut looked, mut more) = (Vec::<u8>::new(), 1, vec![0; 1 << 17]);
    loop {
        let n = match from.read(&mut more) {
            Ok(n) if n > 0 => n,
            _ => break,
        };
        all.extend_from_slice(&more[..n]);
        while let Some(i) = all.get(looked..).and_then(|a| a.windows(mark.len()).position(|w| w == mark)) {
            let rest = all.split_off(looked + i);
            let p = std::mem::replace(&mut all, rest);
            looked = 1;
            let key = has_header(&p, codec);
            if !then(p, key) {
                return;
            }
        }
        looked = all.len().saturating_sub(mark.len() - 1).max(1);
    }
    if !all.is_empty() {
        let key = has_header(&all, codec);
        then(all, key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_is_cut_into_its_pictures() {
        struct Slow<'a>(&'a [u8]);
        impl Read for Slow<'_> {
            fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
                let n = self.0.len().min(3); // marks come in pieces
                to[..n].copy_from_slice(&self.0[..n]);
                self.0 = &self.0[n..];
                Ok(n)
            }
        }
        let mark = mark(Codec::H264);
        let one = [&mark[..], &[0xF0, 0, 0, 0, 1, 0x67, 1, 2, 3]].concat();
        let two = [&mark[..], &[0xF0, 0, 0, 1, 0x41, 9]].concat();
        let mut got = vec![];
        split(Slow(&[&one[..], &two[..], &two[..]].concat()), Codec::H264, |p, key| {
            got.push((p, key));
            true
        });
        assert_eq!(got, [(one, true), (two.clone(), false), (two, false)]);
    }
}
