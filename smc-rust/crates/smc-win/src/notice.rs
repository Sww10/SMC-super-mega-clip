//! A small card over everything, games included ("Clip saved").
//!
//! It never takes the focus (that would minimize a fullscreen game) and is left out of recordings.
//! Clicks go through it, unless it has a button. A game in *exclusive* fullscreen draws over it;
//! borderless is fine.

use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetMonitorInfoW, MonitorFromWindow, SelectObject,
    AC_SRC_ALPHA, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, DIB_RGB_COLORS, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetForegroundWindow, GetMessageW,
    GetWindowLongPtrW, KillTimer, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW, SetCursor, SetTimer,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, UpdateLayeredWindow, GWLP_USERDATA,
    GWL_EXSTYLE, HWND_TOPMOST, IDC_ARROW, IDC_HAND, MA_NOACTIVATE, MSG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WDA_EXCLUDEFROMCAPTURE, WM_APP, WM_CLOSE, WM_DESTROY, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use paint::Painter;

const CLASS: PCWSTR = w!("SmcNotice");
const WM_NEW: u32 = WM_APP + 1;
const TICK: usize = 1;
const ENTER: Duration = Duration::from_millis(260);
const LEAVE: Duration = Duration::from_millis(200);

/// Sizes at 100 % scaling. The card has room around it for its shadow.
const ROOM: f32 = 18.0;
/// Height, and how wide it is at least and at most: it is as wide as its words need.
const CARD: (f32, f32, f32) = (66.0, 170.0, 400.0);
const CLIP_CARD: (f32, f32, f32) = (86.0, 330.0, 460.0);
/// Where the words begin, without and with the picture.
const WORDS: (f32, f32) = (62.0, 130.0);
/// The card with shortcuts: how wide it is at least and at most.
const KEYS_CARD: (f32, f32) = (330.0, 460.0);
/// Where its first shortcut begins, how high that one is, and how high each of the others.
const KEYS: (f32, f32, f32) = (70.0, 50.0, 34.0);
/// Other programs (Discord's overlay) put themselves over everything, too. So often this one goes to the front again.
const FRONT: Duration = Duration::from_millis(400);
const BUTTON: (f32, f32) = (64.0, 32.0);
/// Between the words and the button, and from there to the edge.
const GAP: f32 = 16.0;
/// The line with the time that is left.
const LINE: f32 = 4.0;
const MARGIN: f32 = 22.0;
/// How far it slides in.
const SLIDE: f32 = 46.0;

type Rgb = (u8, u8, u8);

#[derive(Clone, Debug, Default)]
pub struct Message {
    pub title: String,
    pub text: String,
    /// A third, smaller line. May be empty.
    pub hint: String,
    /// A letter of the icon font of Windows.
    pub icon: char,
    /// The button; without one the card lets clicks through. With one there is room for a picture.
    pub button: Option<String>,
    /// Shortcuts ("ALT + S"), each with what it does. The first one is the most
    /// important. Not together with a button.
    pub keys: Vec<(String, String)>,
    pub accent: Rgb,
    /// On the accent colour.
    pub ink: Rgb,
    pub background: Rgb,
    pub foreground: Rgb,
    pub muted: Rgb,
    pub millis: u32,
}

enum Order {
    Show(Box<Message>),
    Picture(PathBuf),
}

pub struct Notices {
    tx: Sender<Order>,
    hwnd: isize,
    thread: Option<JoinHandle<()>>,
}

impl Notices {
    /// `in_recordings`: whether OBS and screenshots may see the messages. `clicked`: the button was.
    pub fn start(in_recordings: bool, clicked: impl Fn() + Send + 'static) -> std::io::Result<Notices> {
        let (tx, rx) = channel();
        let (ready_tx, ready_rx) = channel();
        let thread = std::thread::Builder::new().name("smc-notice".into()).spawn(move || {
            // SAFETY: the window and its state live on this thread, inside `run`.
            unsafe { run(rx, Box::new(clicked), &ready_tx, in_recordings) }
        })?;
        let hwnd = ready_rx.recv().map_err(std::io::Error::other)?.map_err(std::io::Error::other)?;
        Ok(Notices { tx, hwnd, thread: Some(thread) })
    }

    /// Show a message; it replaces the one on screen.
    pub fn show(&self, m: Message) {
        self.order(Order::Show(Box::new(m)));
    }

    /// The picture of the clip the message on screen is about.
    pub fn picture(&self, file: PathBuf) {
        self.order(Order::Picture(file));
    }

    fn order(&self, o: Order) {
        if self.tx.send(o).is_ok() {
            self.post(WM_NEW);
        }
    }

    fn post(&self, msg: u32) {
        // SAFETY: posting to a window from another thread is allowed.
        let _ = unsafe { PostMessageW(Some(HWND(self.hwnd as *mut c_void)), msg, WPARAM(0), LPARAM(0)) };
    }
}

impl Drop for Notices {
    fn drop(&mut self) {
        self.post(WM_CLOSE);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct State {
    rx: Receiver<Order>,
    clicked: Box<dyn Fn()>,
    painter: Painter,
    now: Option<Message>,
    /// When it came. Moves on while the mouse rests on the card, so it stays.
    came: Instant,
    /// When it began to leave.
    left: Option<Instant>,
    ticked: Instant,
    over_button: bool,
    fronted: Instant,
    /// Top right corner of the monitor, and its scaling.
    corner: (i32, i32),
    scale: f32,
    /// The card without its room: on the screen, and its size at 100 %.
    card: [f32; 4],
    size: (f32, f32),
}

unsafe fn run(
    rx: Receiver<Order>, clicked: Box<dyn Fn()>, ready: &Sender<windows::core::Result<isize>>, in_recordings: bool,
) {
    let hwnd = match create(in_recordings) {
        Ok(h) => h,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let now = Instant::now();
    let mut state = State {
        rx,
        clicked,
        painter: Painter::new(),
        now: None,
        came: now,
        left: None,
        ticked: now,
        over_button: false,
        fronted: now,
        corner: (0, 0),
        scale: 1.0,
        card: [0.0; 4],
        size: (0.0, 0.0),
    };
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut state as *mut State as isize);
    let _ = ready.send(Ok(hwnd.0 as isize));
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
        DispatchMessageW(&msg);
    }
}

unsafe fn create(in_recordings: bool) -> windows::core::Result<HWND> {
    let instance = HINSTANCE(GetModuleHandleW(None)?.0);
    let class =
        WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance, lpszClassName: CLASS, ..Default::default() };
    RegisterClassW(&class); // fails if registered before: then it is reused
    let ex = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
    let hwnd = CreateWindowExW(ex, CLASS, w!("SMC"), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None)?;
    if !in_recordings {
        // Old Windows 10 versions can not leave it out; then it is simply visible in clips.
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
    }
    Ok(hwnd)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
    if state.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    // No borrow of the state is alive while Windows may send this window another message:
    // only `frame` and `come` hold one, and what they call sends none that use it.
    match msg {
        WM_NEW => loop {
            let next = (*state).rx.try_recv();
            match next {
                Ok(Order::Show(m)) => come(hwnd, &mut *state, *m),
                Ok(Order::Picture(file)) if (*state).now.is_some() => (*state).painter.set_picture(&file),
                Ok(Order::Picture(_)) => {}
                Err(_) => break,
            }
        },
        WM_TIMER => {
            if !frame(hwnd, &mut *state) {
                let _ = KillTimer(Some(hwnd), TICK);
                (*state).now = None;
                (*state).painter.drop_picture();
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
        WM_LBUTTONUP => {
            (*state).left.get_or_insert(Instant::now());
            let x = f32::from(lp.0 as i16) / (*state).scale - ROOM;
            if (*state).now.as_ref().is_some_and(|m| m.button.is_some()) && x > (*state).size.0 - BUTTON.0 - GAP * 1.4 {
                ((*state).clicked)();
            }
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_SETCURSOR => {
            let shape = if (*state).over_button { IDC_HAND } else { IDC_ARROW };
            SetCursor(LoadCursorW(None, shape).ok());
            return LRESULT(1);
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

/// A new message, on the monitor the user is looking at.
unsafe fn come(hwnd: HWND, s: &mut State, m: Message) {
    let mut about = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY), &mut about);
    s.corner = (about.rcMonitor.right, about.rcMonitor.top);
    // Only a card with a button is there for the mouse.
    let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    let through = WS_EX_TRANSPARENT.0 as isize;
    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, if m.button.is_some() { style & !through } else { style | through });
    let now = Instant::now();
    // One that is on screen already does not slide in again.
    s.came = if s.now.is_some() && s.left.is_none() { now.checked_sub(ENTER).unwrap_or(now) } else { now };
    s.left = None;
    s.ticked = now;
    s.over_button = false;
    let (shape, before, after) = match &m.button {
        Some(_) => (CLIP_CARD, WORDS.1, GAP + BUTTON.0 + GAP),
        None => (CARD, WORDS.0, GAP * 1.3),
    };
    let words = s.painter.width(&m);
    s.size = if m.keys.is_empty() {
        ((before + words + after).clamp(shape.1, shape.2).ceil(), shape.0)
    } else {
        (s.painter.keys_width(&m).max(words + 84.0).clamp(KEYS_CARD.0, KEYS_CARD.1).ceil(), paint::keys_height(m.keys.len()))
    };
    s.now = Some(m);
    s.painter.drop_picture();
    // On that monitor first: its scaling is known only then.
    let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), s.corner.0 - 60, s.corner.1 + 20, 0, 0, SWP_NOACTIVATE | SWP_NOSIZE);
    s.scale = GetDpiForWindow(hwnd) as f32 / 96.0;
    frame(hwnd, s);
    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOMOVE);
    SetTimer(Some(hwnd), TICK, 15, None);
}

/// Draw it as it is at this moment. False once it is gone.
unsafe fn frame(hwnd: HWND, s: &mut State) -> bool {
    let Some(m) = &s.now else { return false };
    let now = Instant::now();
    let (card, k) = (s.size, s.scale);

    let mut p = POINT::default();
    let _ = GetCursorPos(&mut p);
    let [x, y, w, h] = s.card;
    let (mx, my) = ((p.x as f32 - x) / k, (p.y as f32 - y) / k);
    let over = m.button.is_some() && mx >= 0.0 && my >= 0.0 && mx < w / k && my < h / k;
    s.over_button = over && mx > card.0 - BUTTON.0 - GAP * 1.4;
    if over && s.left.is_none() && s.came.elapsed() > ENTER {
        s.came += now - s.ticked;
    }
    s.ticked = now;

    let age = now.saturating_duration_since(s.came);
    let stay = Duration::from_millis(m.millis.into());
    if age > ENTER + stay {
        s.left.get_or_insert(now);
    }
    if s.fronted.elapsed() > FRONT {
        s.fronted = now;
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOMOVE);
    }
    let (solid, away) = match s.left {
        Some(t) => {
            let part = (t.elapsed().as_secs_f32() / LEAVE.as_secs_f32()).min(1.0);
            (1.0 - part, part * part * SLIDE * 0.6)
        }
        None => {
            let part = (age.as_secs_f32() / ENTER.as_secs_f32()).min(1.0);
            (part, (1.0 - part).powi(3) * SLIDE)
        }
    };
    if s.left.is_some() && solid <= 0.0 {
        return false;
    }
    let rest = 1.0 - age.saturating_sub(ENTER).as_secs_f32() / stay.as_secs_f32().max(0.1);

    let size = SIZE { cx: ((card.0 + 2.0 * ROOM) * k).round() as i32, cy: ((card.1 + 2.0 * ROOM) * k).round() as i32 };
    let at = POINT {
        x: s.corner.0 - size.cx + ((ROOM - MARGIN + away) * k) as i32,
        y: s.corner.1 + ((MARGIN - ROOM) * k) as i32,
    };
    s.card = [at.x as f32 + ROOM * k, at.y as f32 + ROOM * k, card.0 * k, card.1 * k];

    let dc = CreateCompatibleDC(None);
    let header = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: size.cx,
        biHeight: -size.cy,
        biPlanes: 1,
        biBitCount: 32,
        ..Default::default()
    };
    let mut bits: *mut c_void = null_mut();
    let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
    if let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
        let old = SelectObject(dc, bitmap.into());
        s.painter.draw(bits.cast(), (size.cx, size.cy), k, card, m, rest.clamp(0.0, 1.0), s.over_button);
        let blend = BLENDFUNCTION {
            SourceConstantAlpha: (solid * 255.0) as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        let from = POINT::default();
        let _ = UpdateLayeredWindow(
            hwnd, None, Some(&at), Some(&size), Some(dc), Some(&from), COLORREF(0), Some(&blend), ULW_ALPHA,
        );
        SelectObject(dc, old);
        let _ = DeleteObject(bitmap.into());
    }
    let _ = DeleteDC(dc);
    true
}

/// Drawing with GDI+: smooth edges, and it knows how solid every point is.
mod paint {
    use std::path::Path;

    use windows::Win32::Graphics::GdiPlus::*;
    use windows::Win32::UI::Shell::SHCreateMemStream;

    use super::{w, null_mut, Message, Rgb, BUTTON, GAP, HSTRING, KEYS, LINE, PCWSTR, ROOM, WORDS};

    /// 32 bits, colours already multiplied with the alpha.
    const PREMULTIPLIED: i32 = 0x000E_200B;
    const NO_WRAP: i32 = 0x1000;

    pub struct Painter {
        token: usize,
        logo: *mut GpImage,
        /// The picture, and its size.
        picture: Option<(*mut GpImage, f32, f32)>,
    }

    fn color((r, g, b): Rgb, alpha: f32) -> u32 {
        u32::from_be_bytes([(alpha * 255.0) as u8, r, g, b])
    }

    /// Between two colours.
    fn mix(a: Rgb, b: Rgb, part: f32) -> Rgb {
        let m = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * part) as u8;
        (m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
    }

    unsafe fn round(x: f32, y: f32, w: f32, h: f32, r: f32) -> *mut GpPath {
        let mut path = null_mut();
        GdipCreatePath(FillModeAlternate, &mut path);
        let d = (2.0 * r).min(w).min(h);
        GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
        GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
        GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
        GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
        GdipClosePathFigure(path);
        path
    }

    unsafe fn fill(g: *mut GpGraphics, [x, y, w, h]: [f32; 4], r: f32, c: u32) {
        let path = round(x, y, w, h, r);
        let mut brush: *mut GpSolidFill = null_mut();
        GdipCreateSolidFill(c, &mut brush);
        GdipFillPath(g, brush.cast(), path);
        GdipDeleteBrush(brush.cast());
        GdipDeletePath(path);
    }

    enum Align {
        Left,
        Middle,
    }

    unsafe fn text(g: *mut GpGraphics, t: &str, fonts: &[PCWSTR], size: f32, [x, y, w, h]: [f32; 4], align: Align, c: u32) {
        let mut family = null_mut();
        for f in fonts {
            if GdipCreateFontFamilyFromName(*f, null_mut(), &mut family) == Ok {
                break;
            }
        }
        let (mut font, mut format, mut brush) = (null_mut(), null_mut(), null_mut());
        GdipCreateFont(family, size, FontStyleRegular.0, UnitPixel, &mut font);
        GdipCreateStringFormat(NO_WRAP, 0, &mut format);
        GdipSetStringFormatTrimming(format, StringTrimmingEllipsisCharacter);
        GdipSetStringFormatAlign(format, if matches!(align, Align::Middle) { StringAlignmentCenter } else { StringAlignmentNear });
        GdipSetStringFormatLineAlign(format, StringAlignmentCenter);
        GdipCreateSolidFill(c, &mut brush);
        let place = RectF { X: x, Y: y, Width: w, Height: h };
        GdipDrawString(g, &HSTRING::from(t), -1, font, &place, format, brush.cast());
        GdipDeleteBrush(brush.cast());
        GdipDeleteStringFormat(format);
        GdipDeleteFont(font);
        GdipDeleteFontFamily(family);
    }

    const PLAIN: [PCWSTR; 1] = [w!("Segoe UI")];
    const STRONG: [PCWSTR; 2] = [w!("Segoe UI Semibold"), w!("Segoe UI")];
    const ICONS: [PCWSTR; 2] = [w!("Segoe Fluent Icons"), w!("Segoe MDL2 Assets")];

    /// Text, size of its letters, height of the line.
    fn lines(m: &Message) -> [(&str, f32, f32); 3] {
        [(&m.title, 14.5, 20.0), (&m.text, 12.0, 17.0), (&m.hint, 10.5, 16.0)]
    }

    /// How wide one line is.
    unsafe fn measure(g: *mut GpGraphics, t: &str, fonts: &[PCWSTR], size: f32) -> f32 {
        let mut family = null_mut();
        for f in fonts {
            if GdipCreateFontFamilyFromName(*f, null_mut(), &mut family) == Ok {
                break;
            }
        }
        let (mut font, mut format) = (null_mut(), null_mut());
        GdipCreateFont(family, size, FontStyleRegular.0, UnitPixel, &mut font);
        GdipCreateStringFormat(NO_WRAP, 0, &mut format);
        let (all, mut needs) = (RectF { X: 0.0, Y: 0.0, Width: 4000.0, Height: 100.0 }, RectF::default());
        let (mut letters, mut rows) = (0, 0);
        GdipMeasureString(g, &HSTRING::from(t), -1, font, &all, format, &mut needs, &mut letters, &mut rows);
        GdipDeleteStringFormat(format);
        GdipDeleteFont(font);
        GdipDeleteFontFamily(family);
        needs.Width
    }

    /// A surface to measure on.
    unsafe fn on_nothing<T>(f: impl FnOnce(*mut GpGraphics) -> T) -> T {
        let (mut bitmap, mut g) = (null_mut(), null_mut());
        GdipCreateBitmapFromScan0(8, 8, 0, PREMULTIPLIED, None, &mut bitmap);
        GdipGetImageGraphicsContext(bitmap.cast(), &mut g);
        GdipSetTextRenderingHint(g, TextRenderingHintAntiAlias);
        let out = f(g);
        GdipDeleteGraphics(g);
        GdipDisposeImage(bitmap.cast());
        out
    }

    const PLUS: f32 = 13.0;

    /// The keys of one shortcut, each with its width. `high`: how high they are drawn.
    unsafe fn caps(g: *mut GpGraphics, keys: &str, high: f32) -> Vec<(&str, f32)> {
        keys.split(" + ").map(|k| (k, (measure(g, k, &STRONG, high * 0.5) + high * 0.36).max(high + 2.0).ceil())).collect()
    }

    fn together(caps: &[(&str, f32)]) -> f32 {
        caps.iter().map(|c| c.1 + PLUS).sum::<f32>() - PLUS
    }

    /// How high the keys are and how big the words: the first shortcut matters most.
    fn sizes(i: usize) -> (f32, f32) {
        if i == 0 { (32.0, 15.0) } else { (25.0, 13.0) }
    }

    pub fn keys_height(rows: usize) -> f32 {
        KEYS.0 + KEYS.1 + 6.0 + (rows.max(1) - 1) as f32 * KEYS.2 + 18.0
    }

    /// The sign of SMC, the game, and below them what each shortcut does, with its keys like those on the keyboard.
    unsafe fn draw_keys(g: *mut GpGraphics, logo: *mut GpImage, m: &Message, w: f32) {
        if !logo.is_null() {
            GdipDrawImageRect(g, logo, 16.0, 15.0, 42.0, 42.0);
        }
        text(g, &m.title, &STRONG, 17.0, [66.0, 14.0, w - 78.0, 24.0], Align::Left, color(m.foreground, 1.0));
        text(g, &m.text, &PLAIN, 12.5, [66.0, 37.0, w - 78.0, 18.0], Align::Left, color(m.muted, 1.0));
        let mut y = KEYS.0;
        for (i, (keys, what)) in m.keys.iter().enumerate() {
            let (high, letters) = sizes(i);
            let row = if i == 0 { KEYS.1 } else { KEYS.2 };
            if i == 0 {
                fill(g, [12.0, y, w - 24.0, row], 11.0, color(mix(m.background, m.accent, 0.17), 1.0));
            }
            let (fonts, ink) = if i == 0 { (&STRONG[..], m.foreground) } else { (&PLAIN[..], mix(m.muted, m.foreground, 0.55)) };
            let caps = caps(g, keys, high);
            let mut x = w - 22.0 - together(&caps);
            text(g, what, fonts, letters, [22.0, y, x - 26.0, row], Align::Left, color(ink, 1.0));
            let top = y + (row - high) / 2.0;
            for (n, (word, width)) in caps.iter().enumerate() {
                let (face, side, ink) = if i == 0 {
                    (m.accent, mix(m.accent, (0, 0, 0), 0.42), m.ink)
                } else {
                    (mix(m.background, m.foreground, 0.14), mix(m.background, m.foreground, 0.3), m.foreground)
                };
                fill(g, [x, top, *width, high], 7.0, color(side, 1.0));
                fill(g, [x, top, *width, high - 3.0], 7.0, color(face, 1.0));
                text(g, word, &STRONG, high * 0.5, [x - 4.0, top, width + 8.0, high - 3.0], Align::Middle, color(ink, 1.0));
                x += width;
                if n + 1 < caps.len() {
                    text(g, "+", &PLAIN, 12.0, [x - 4.0, top, PLUS + 8.0, high - 3.0], Align::Middle, color(m.muted, 1.0));
                    x += PLUS;
                }
            }
            y += if i == 0 { row + 6.0 } else { row };
        }
    }

    impl Painter {
        pub unsafe fn keys_width(&self, m: &Message) -> f32 {
            on_nothing(|g| {
                let row = |(i, (k, what)): (usize, &(String, String))| {
                    let (high, letters) = sizes(i);
                    measure(g, what, if i == 0 { &STRONG } else { &PLAIN }, letters) + together(&caps(g, k, high)) + 22.0 * 2.0 + 30.0
                };
                m.keys.iter().enumerate().map(row).fold(0.0, f32::max)
            })
        }

        /// Of the longest line.
        pub unsafe fn width(&self, m: &Message) -> f32 {
            let used = lines(m);
            let wide = used.iter().enumerate().filter(|(_, l)| !l.0.is_empty());
            on_nothing(|g| wide.map(|(i, l)| measure(g, l.0, if i == 0 { &STRONG } else { &PLAIN }, l.1)).fold(0.0, f32::max))
        }

        pub unsafe fn new() -> Painter {
            let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
            let mut token = 0;
            GdiplusStartup(&mut token, &input, null_mut());
            let mut logo = null_mut();
            if let Some(s) = SHCreateMemStream(Some(include_bytes!("../../../../assets/smc-small.png"))) {
                GdipLoadImageFromStream(&s, &mut logo); // it stays null if that fails
            }
            Painter { token, logo, picture: None }
        }

        pub unsafe fn set_picture(&mut self, file: &Path) {
            self.drop_picture();
            let (mut image, mut w, mut h) = (null_mut(), 0.0, 0.0);
            if GdipLoadImageFromFile(&HSTRING::from(file.as_os_str()), &mut image) == Ok {
                GdipGetImageDimension(image, &mut w, &mut h);
                self.picture = Some((image, w.max(1.0), h.max(1.0)));
            }
        }

        pub unsafe fn drop_picture(&mut self) {
            if let Some((image, ..)) = self.picture.take() {
                GdipDisposeImage(image);
            }
        }

        /// `rest` is how much of its time is left, 1 to 0.
        #[allow(clippy::too_many_arguments)]
        pub unsafe fn draw(
            &self, bits: *mut u8, size: (i32, i32), scale: f32, card: (f32, f32), m: &Message, rest: f32, over_button: bool,
        ) {
            let (mut bitmap, mut g) = (null_mut(), null_mut());
            GdipCreateBitmapFromScan0(size.0, size.1, size.0 * 4, PREMULTIPLIED, Some(bits), &mut bitmap);
            GdipGetImageGraphicsContext(bitmap.cast(), &mut g);
            GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            GdipSetTextRenderingHint(g, TextRenderingHintAntiAlias);
            GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
            GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
            GdipScaleWorldTransform(g, scale, scale, MatrixOrderPrepend);
            GdipTranslateWorldTransform(g, ROOM, ROOM, MatrixOrderPrepend);

            let (w, whole) = card;
            // What is in it is in the middle of the part above the line.
            let h = whole - LINE;
            for i in 1..=8 {
                let more = i as f32 * 1.9;
                fill(g, [-more, 5.0 - more, w + 2.0 * more, whole + 2.0 * more], 16.0 + more, color((0, 0, 0), 0.042));
            }
            fill(g, [0.0, 0.0, w, whole], 16.0, color(mix(m.background, m.foreground, 0.16), 1.0)); // the edge
            fill(g, [1.0, 1.0, w - 2.0, whole - 2.0], 15.0, color(m.background, 1.0));

            if m.keys.is_empty() {
                self.draw_words(g, (w, h), m, over_button);
            } else {
                draw_keys(g, self.logo, m, w);
            }

            // The time that is left.
            fill(g, [16.0, whole - 5.5, (w - 32.0) * rest, 2.5], 1.25, color(m.accent, if rest > 0.01 { 0.85 } else { 0.0 }));
            GdipDeleteGraphics(g);
            GdipDisposeImage(bitmap.cast());
        }

        /// The sign or the picture, the words, and the button.
        unsafe fn draw_words(&self, g: *mut GpGraphics, (w, h): (f32, f32), m: &Message, over_button: bool) {
            let mut x = WORDS.0;
            if m.button.is_some() {
                let spot = [11.0, (h - 60.0) / 2.0, 106.0, 60.0];
                fill(g, spot, 9.0, color(mix(m.background, m.accent, 0.16), 1.0));
                match self.picture {
                    Some((image, pw, ph)) => {
                        let mut brush: *mut GpTexture = null_mut();
                        GdipCreateTexture(image, WrapModeTileFlipXY, &mut brush);
                        let zoom = (spot[2] / pw).max(spot[3] / ph); // fills the spot, whatever its shape
                        GdipTranslateTextureTransform(
                            brush,
                            spot[0] + (spot[2] - pw * zoom) / 2.0,
                            spot[1] + (spot[3] - ph * zoom) / 2.0,
                            MatrixOrderPrepend,
                        );
                        GdipScaleTextureTransform(brush, zoom, zoom, MatrixOrderPrepend);
                        let path = round(spot[0], spot[1], spot[2], spot[3], 9.0);
                        GdipFillPath(g, brush.cast(), path);
                        GdipDeletePath(path);
                        GdipDeleteBrush(brush.cast());
                        fill(g, [spot[0] + 5.0, spot[1] + spot[3] - 25.0, 20.0, 20.0], 10.0, color(m.accent, 1.0));
                        let at = [spot[0] + 5.0, spot[1] + spot[3] - 24.5, 20.0, 20.0];
                        text(g, &m.icon.to_string(), &ICONS, 10.0, at, Align::Middle, color(m.ink, 1.0));
                    }
                    None => text(g, &m.icon.to_string(), &ICONS, 24.0, spot, Align::Middle, color(m.accent, 1.0)),
                }
                x = WORDS.1;
            } else {
                let spot = [12.0, (h - 38.0) / 2.0, 38.0, 38.0];
                fill(g, spot, 19.0, color(mix(m.background, m.accent, 0.2), 1.0));
                text(g, &m.icon.to_string(), &ICONS, 18.0, [spot[0], spot[1] + 1.0, 38.0, 38.0], Align::Middle, color(m.accent, 1.0));
            }

            let mut right = 8.0; // a little less than there is, for the last letter
            if let Some(word) = &m.button {
                let b = [w - BUTTON.0 - GAP, (h - BUTTON.1) / 2.0, BUTTON.0, BUTTON.1];
                let c = if over_button { mix(m.accent, (255, 255, 255), 0.25) } else { m.accent };
                fill(g, b, BUTTON.1 / 2.0, color(c, 1.0));
                text(g, word, &STRONG, 13.0, b, Align::Middle, color(m.ink, 1.0));
                right = GAP + BUTTON.0 + 6.0;
            }

            let wide = w - x - right;
            let used = lines(m);
            let used = used.iter().filter(|l| !l.0.is_empty());
            let mut y = (h - used.clone().map(|l| l.2).sum::<f32>()) / 2.0;
            for (i, (line, size, high)) in used.enumerate() {
                let (fonts, c) = if i == 0 { (&STRONG[..], m.foreground) } else { (&PLAIN[..], m.muted) };
                text(g, line, fonts, *size, [x, y, wide, *high], Align::Left, color(c, 1.0));
                y += high;
            }
        }
    }

    impl Drop for Painter {
        fn drop(&mut self) {
            // SAFETY: nothing of GDI+ is in use any more but the picture.
            unsafe {
                self.drop_picture();
                if !self.logo.is_null() {
                    GdipDisposeImage(self.logo);
                }
                GdiplusShutdown(self.token);
            }
        }
    }
}
