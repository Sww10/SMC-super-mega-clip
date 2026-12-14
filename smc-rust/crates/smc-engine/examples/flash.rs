//! Something to record whose sound and picture surely come together: a white square and a quiet beep, once a
//! second. `cargo run --release -p smc-engine --example flash -- 30`
//!
//! Players are no good for this, because each guesses in its own way how late the speakers are.

use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateSolidBrush, FillRect, GdiFlush, GetDC};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::*;

unsafe extern "system" fn window(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(h, m, w, l)
}

fn main() -> windows::core::Result<()> {
    let seconds = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(30);
    // SAFETY: plain calls of one thread; the sound is written inside the room Windows gives.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let class = WNDCLASSW { lpfnWndProc: Some(window), lpszClassName: w!("flash"), ..Default::default() };
        RegisterClassW(&class);
        let how = WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let h = CreateWindowExW(how, w!("flash"), w!("flash"), WS_POPUP | WS_VISIBLE, 100, 100, 640, 360, None, None, None, None)?;
        let (dc, all) = (GetDC(Some(h)), RECT { left: 0, top: 0, right: 640, bottom: 360 });
        let (black, white) = (CreateSolidBrush(COLORREF(0)), CreateSolidBrush(COLORREF(0xFF_FFFF)));

        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let client: IAudioClient = devices.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
        let shape = WAVEFORMATEX {
            wFormatTag: 3, // float
            nChannels: 2,
            nSamplesPerSec: 48_000,
            nAvgBytesPerSec: 384_000,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, 400_000, 0, &shape, None)?;
        let (room, out): (u32, IAudioRenderClient) = (client.GetBufferSize()?, client.GetService()?);
        client.Start()?;
        let (start, mut written, mut lit) = (Instant::now(), 0u64, false);
        while start.elapsed() < Duration::from_secs(seconds) {
            let waits = client.GetCurrentPadding()?;
            let n = room - waits;
            let to = std::slice::from_raw_parts_mut(out.GetBuffer(n)?.cast::<f32>(), n as usize * 2);
            for (i, two) in to.chunks_exact_mut(2).enumerate() {
                let t = (written + i as u64) as f32 / 48_000.0;
                two.fill(if t % 1.0 < 0.1 { (t * 6283.0).sin() * 0.02 } else { 0.0 });
            }
            out.ReleaseBuffer(n, 0)?;
            written += u64::from(n);
            // What Windows mixes at this moment.
            let on = (written - u64::from(room)) % 48_000 < 4_800;
            if on != lit {
                lit = on;
                FillRect(dc, &all, if on { white } else { black });
                let _ = GdiFlush();
            }
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    Ok(())
}
