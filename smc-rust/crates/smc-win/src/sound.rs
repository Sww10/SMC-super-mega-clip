//! The short chime when a clip is saved, made in memory: no sound files to ship.

use std::sync::OnceLock;

use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

const RATE: u32 = 44_100;

/// Returns at once. Playing again cuts off the previous one.
pub fn saved() {
    static WAV: OnceLock<Vec<u8>> = OnceLock::new();
    let wav = WAV.get_or_init(|| wav(&[(1046.5, 0.055, 0.12), (1568.0, 0.095, 0.13)]));
    // SAFETY: SND_MEMORY reads a complete WAV that lives as long as the program.
    let _ = unsafe { PlaySoundW(PCWSTR(wav.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
}

/// Tones after each other: (Hz, seconds, loudness), each with a soft start and a fading end.
fn wav(tones: &[(f32, f32, f32)]) -> Vec<u8> {
    let mut data = vec![];
    for (hz, secs, loud) in tones {
        let n = (RATE as f32 * secs) as usize;
        for i in 0..n {
            let t = i as f32 / n as f32;
            let shape = (t / 0.08).min(1.0) * (-5.2 * t).exp();
            let wave = (std::f32::consts::TAU * hz * i as f32 / RATE as f32).sin();
            data.extend(((wave * shape * loud * 32767.0) as i16).to_le_bytes());
        }
    }
    let mut out = b"RIFF".to_vec();
    out.extend((36 + data.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend([1u16, 1].into_iter().flat_map(u16::to_le_bytes)); // PCM, mono
    out.extend([RATE, RATE * 2].into_iter().flat_map(u32::to_le_bytes));
    out.extend([2u16, 16].into_iter().flat_map(u16::to_le_bytes));
    out.extend(b"data");
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_wav_header_fits_the_data() {
        let w = super::wav(&[(1000.0, 0.01, 0.1)]);
        assert_eq!(w.len(), 44 + 441 * 2);
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()) as usize, w.len() - 8);
        assert_eq!(&w[36..40], b"data");
    }
}
