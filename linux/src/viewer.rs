//! One viewer = one window on one monitor showing one Mac display. View-only: it never sends mouse or keyboard.
//! F11 fullscreen. Every window lives on the main thread (SDL requires it); each viewer's network/decode loop has its
//! own thread. The packet handling is windows/src/viewer.rs's, kept line for line where possible.

use crate::config::{Monitor, RECT};
use crate::cursor::{self, CursorImage, CursorState, CursorStore};
use crate::loss;
use crate::probe;
use crate::video;
use sdl3_sys::everything::*;
use std::collections::{BTreeMap, HashMap};
use std::ffi::{CStr, CString};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::os::fd::AsRawFd;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

const HDR: usize = 9;

/// Starting stream settings; the menu changes them live.
#[derive(Clone, Debug)]
pub struct Settings {
    pub mbps: u32,
    pub codec: crate::config::Codec,
    pub fps120: bool,
    pub speed: bool,
    pub low_latency_rc: bool,
    pub cursor_overlay: bool,
}

pub struct Spec {
    pub id: usize,
    /// The ScreenBridge display shown (0-based), kept on the window for the KVM's computer-switch hotkey.
    #[allow(dead_code)]
    pub display: usize,
    pub port: u16,
    /// Only datagrams from this address are accepted (the Mac). None accepts any source.
    pub peer: Option<IpAddr>,
    pub monitor: RECT,
    pub fullscreen: bool,
    pub title: String,
    pub settings: Settings,
    pub cursors: Arc<CursorStore>,
}

/// Lets the owner close a viewer from another thread.
pub struct Handle {
    id: usize,
}

impl Handle {
    pub fn close(&self) {
        post(Msg::Close(self.id));
    }
}

pub enum Msg {
    Open(Spec, UdpSocket, mpsc::Sender<usize>),
    Close(usize),
    Ask(String, String, Box<dyn FnOnce(bool) + Send>),
}

/// Asks the person at this machine a yes/no question in a dialog (Allow / Don't allow); `done` gets the answer, on the
/// main thread. No answer (closed, no screen) is no.
pub fn ask(title: &str, text: &str, done: Box<dyn FnOnce(bool) + Send>) {
    post(Msg::Ask(title.into(), text.into(), done));
}

fn show_question(title: &str, text: &str) -> bool {
    let (title, text) = (CString::new(title).unwrap_or_default(), CString::new(text).unwrap_or_default());
    let buttons = [
        SDL_MessageBoxButtonData { flags: SDL_MESSAGEBOX_BUTTON_RETURNKEY_DEFAULT | SDL_MESSAGEBOX_BUTTON_ESCAPEKEY_DEFAULT, buttonID: 0, text: c"Don't allow".as_ptr() },
        SDL_MessageBoxButtonData { flags: SDL_MessageBoxButtonFlags::default(), buttonID: 1, text: c"Allow".as_ptr() },
    ];
    let data = SDL_MessageBoxData {
        flags: SDL_MESSAGEBOX_WARNING,
        window: null_mut(),
        title: title.as_ptr(),
        message: text.as_ptr(),
        numbuttons: buttons.len() as _,
        buttons: buttons.as_ptr(),
        colorScheme: null(),
    };
    let mut pressed = 0;
    if !unsafe { SDL_ShowMessageBox(&data, &mut pressed) } {
        println!("dialog failed: {}", sdl_error());
        return false;
    }
    pressed == 1
}

/// The Mac's experimental settings as back-channel messages (config.json `experimental`), set by the session and sent
/// with the other settings.
static EXPERIMENTAL: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn set_experimental(map: &BTreeMap<String, serde_json::Value>) {
    *EXPERIMENTAL.lock().unwrap() = crate::config::experimental_messages(map);
}

static MAIN: OnceLock<mpsc::Sender<Msg>> = OnceLock::new();
static MONITORS: Mutex<Vec<(SDL_DisplayID, Monitor)>> = Mutex::new(Vec::new());

fn wake() {
    let mut e = SDL_Event::default();
    e.r#type = SDL_EVENT_USER.into();
    unsafe { SDL_PushEvent(&mut e) };
}

fn post(m: Msg) {
    let _ = MAIN.get().unwrap().send(m); // the main thread may be gone already when quitting
    wake();
}

/// Opens a viewer. `closed` gets the spec id when the user closes it. Fails if the UDP port is taken.
pub fn open(spec: Spec, closed: mpsc::Sender<usize>) -> std::io::Result<Handle> {
    let sock = UdpSocket::bind(("0.0.0.0", spec.port))?;
    let id = spec.id;
    post(Msg::Open(spec, sock, closed));
    Ok(Handle { id })
}

/// Starts SDL. Call first, on the main thread, and pass the result to `run`.
pub fn init() -> mpsc::Receiver<Msg> {
    unsafe {
        SDL_SetHint(SDL_HINT_APP_ID, c"screenbridge".as_ptr());
        if !SDL_Init(SDL_INIT_VIDEO) {
            panic!("SDL: {}", sdl_error());
        }
        SDL_EnableScreenSaver(); // SDL turns the screen lock off by default
    }
    scan_monitors();
    let (tx, rx) = mpsc::channel();
    MAIN.set(tx).expect("init called once");
    rx
}

fn sdl_error() -> String {
    unsafe { CStr::from_ptr(SDL_GetError()).to_string_lossy().into_owned() }
}

pub fn monitors() -> Vec<Monitor> {
    MONITORS.lock().unwrap().iter().map(|(_, m)| m.clone()).collect()
}

fn scan_monitors() {
    let mut v = Vec::new();
    unsafe {
        let mut n = 0;
        let ids = SDL_GetDisplays(&mut n);
        let primary = SDL_GetPrimaryDisplay();
        for i in 0..n as usize {
            let id = *ids.add(i);
            let (mode, mut b) = (SDL_GetDesktopDisplayMode(id), SDL_Rect::default());
            if mode.is_null() || !SDL_GetDisplayBounds(id, &mut b) {
                continue;
            }
            let px = |n: i32| (n as f32 * (*mode).pixel_density).round() as i32;
            let name = SDL_GetDisplayName(id);
            let friendly = if name.is_null() { String::new() } else { CStr::from_ptr(name).to_string_lossy().into_owned() };
            let rect = RECT { left: b.x, top: b.y, right: b.x + px((*mode).w), bottom: b.y + px((*mode).h) };
            // ponytail: SDL only gives a model name; two identical monitors need KDE's output names to be told apart.
            v.push((id, Monitor { device: friendly.clone(), name: friendly.clone(), friendly, rect, primary: id == primary }));
        }
        SDL_free(ids.cast());
    }
    v.sort_by_key(|(_, m)| (m.rect.left, m.rect.top));
    *MONITORS.lock().unwrap() = v;
}

/// What a viewer's network thread hands to the main thread.
#[derive(Default)]
struct Shared {
    next: Mutex<Next>,
    present_us: AtomicU64,
    /// (frame id, when SDL_RenderPresent returned) for the latency probe; drained by the network thread.
    presented: Mutex<Vec<(u32, Instant)>>,
}

#[derive(Default)]
struct Next {
    pic: Option<video::Picture>, // newest only: a picture the window hasn't taken yet is replaced
    tag: Option<u32>,            // frame id of `pic`
    sprite: Option<Sprite>,
    title: Option<String>,
    dirty: bool,
}

impl Shared {
    fn show(&self, pic: Option<(video::Picture, u32)>, sprite: Option<Sprite>) {
        let mut n = self.next.lock().unwrap();
        if let Some((pic, tag)) = pic {
            n.pic = Some(pic);
            n.tag = Some(tag);
        }
        n.sprite = sprite;
        n.dirty = true;
        drop(n);
        wake();
    }
}

/// The Mac's pointer, in picture pixels.
struct Sprite {
    image: Arc<CursorImage>,
    #[allow(dead_code)] // the tests read it
    shape: u16,
    x: i16,
    y: i16,
}

struct View {
    id: usize,
    win: *mut SDL_Window,
    ren: *mut SDL_Renderer,
    tex: *mut SDL_Texture,
    size: (i32, i32), // of tex
    cursor_tex: *mut SDL_Texture,
    cursor_of: Option<Arc<CursorImage>>,
    sprite: Option<Sprite>,
    hidden: bool,
    shared: Arc<Shared>,
    cmd: mpsc::Sender<Vec<u8>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    closed: mpsc::Sender<usize>,
}

impl View {
    fn new(spec: Spec, sock: UdpSocket, closed: mpsc::Sender<usize>) -> Result<View, String> {
        let (mw, mh) = (spec.monitor.right - spec.monitor.left, spec.monitor.bottom - spec.monitor.top);
        let display = MONITORS.lock().unwrap().iter().find(|(_, m)| m.rect == spec.monitor).map(|(id, _)| *id);
        let title = CString::new(spec.title.clone()).unwrap_or_default();
        let (win, ren) = unsafe {
            let win = SDL_CreateWindow(title.as_ptr(), mw * 3 / 5, mh * 3 / 5, SDL_WINDOW_RESIZABLE | SDL_WINDOW_HIGH_PIXEL_DENSITY | SDL_WINDOW_HIDDEN);
            if win.is_null() {
                return Err(sdl_error());
            }
            if let Some(d) = display {
                let c = SDL_WINDOWPOS_CENTERED_DISPLAY(d) as i32;
                SDL_SetWindowPosition(win, c, c); // picks the monitor for fullscreen
            }
            SDL_SetWindowFullscreen(win, spec.fullscreen);
            let ren = SDL_CreateRenderer(win, null());
            if ren.is_null() {
                let e = sdl_error();
                SDL_DestroyWindow(win);
                return Err(e);
            }
            SDL_ShowWindow(win);
            (win, ren)
        };
        let (cmd, cmd_rx) = mpsc::channel();
        let s = &spec.settings;
        for c in [
            format!("B{}", s.mbps),
            s.codec.wire().into(),
            if s.fps120 { "F120" } else { "F60" }.into(),
            if s.speed { "S1" } else { "S0" }.into(),
            if s.low_latency_rc { "L1" } else { "L0" }.into(),
            if s.cursor_overlay { "P1" } else { "P0" }.into(),
        ] {
            let _ = cmd.send(c.into_bytes());
        }
        let (shared, stop) = (Arc::new(Shared::default()), Arc::new(AtomicBool::new(false)));
        let (sh, st, id) = (shared.clone(), stop.clone(), spec.id);
        let thread = std::thread::spawn(move || receive(sock, sh, spec.title, cmd_rx, st, spec.peer, spec.cursors, spec.settings.cursor_overlay));
        Ok(View { id, win, ren, tex: null_mut(), size: (0, 0), cursor_tex: null_mut(), cursor_of: None, sprite: None, hidden: false, shared, cmd, stop, thread: Some(thread), closed })
    }

    fn hide(&mut self, hidden: bool) {
        if std::mem::replace(&mut self.hidden, hidden) != hidden {
            // The Mac stops encoding this display while it can't be seen.
            let _ = self.cmd.send(if hidden { b"V0" } else { b"V1" }.to_vec());
            if !hidden {
                let _ = self.cmd.send(b"K".to_vec());
            }
        }
    }

    fn draw(&mut self, force: bool) {
        let (pic, title) = {
            let mut n = self.shared.next.lock().unwrap();
            let dirty = std::mem::take(&mut n.dirty);
            if !dirty && !force && n.title.is_none() {
                return;
            }
            if dirty {
                self.sprite = n.sprite.take(); // otherwise keep drawing the pointer already shown
            }
            (n.pic.take().zip(n.tag.take()), n.title.take())
        };
        let (pic, tag) = pic.unzip();
        let t = Instant::now();
        unsafe {
            if let Some(title) = title {
                SDL_SetWindowTitle(self.win, CString::new(title).unwrap_or_default().as_ptr());
            }
            if let Some(p) = pic {
                if self.size != (p.w, p.h) {
                    SDL_DestroyTexture(self.tex);
                    let props = SDL_CreateProperties();
                    SDL_SetNumberProperty(props, SDL_PROP_TEXTURE_CREATE_COLORSPACE_NUMBER, SDL_COLORSPACE_BT709_LIMITED.0 as i64);
                    SDL_SetNumberProperty(props, SDL_PROP_TEXTURE_CREATE_FORMAT_NUMBER, SDL_PIXELFORMAT_NV12.0 as i64);
                    SDL_SetNumberProperty(props, SDL_PROP_TEXTURE_CREATE_ACCESS_NUMBER, SDL_TEXTUREACCESS_STREAMING.0 as i64);
                    SDL_SetNumberProperty(props, SDL_PROP_TEXTURE_CREATE_WIDTH_NUMBER, p.w as i64);
                    SDL_SetNumberProperty(props, SDL_PROP_TEXTURE_CREATE_HEIGHT_NUMBER, p.h as i64);
                    self.tex = SDL_CreateTextureWithProperties(self.ren, props);
                    SDL_DestroyProperties(props);
                    self.size = (p.w, p.h);
                }
                SDL_UpdateNVTexture(self.tex, null(), p.y, p.ypitch, p.uv, p.uvpitch);
            }
            SDL_SetRenderDrawColor(self.ren, 0, 0, 0, 255);
            SDL_RenderClear(self.ren);
            if !self.tex.is_null() {
                // Letterbox: keep the stream's aspect ratio inside the window.
                let (mut w, mut h) = (0, 0);
                SDL_GetCurrentRenderOutputSize(self.ren, &mut w, &mut h);
                let s = (w as f32 / self.size.0 as f32).min(h as f32 / self.size.1 as f32);
                let (dw, dh) = ((self.size.0 as f32 * s).round(), (self.size.1 as f32 * s).round());
                let dest = SDL_FRect { x: ((w as f32 - dw) / 2.).floor(), y: ((h as f32 - dh) / 2.).floor(), w: dw, h: dh };
                SDL_RenderTexture(self.ren, self.tex, null(), &dest);
                if let Some(c) = &self.sprite {
                    let i = &c.image;
                    if self.cursor_of.as_ref().is_none_or(|o| !Arc::ptr_eq(o, i)) {
                        SDL_DestroyTexture(self.cursor_tex);
                        self.cursor_tex = SDL_CreateTexture(self.ren, SDL_PIXELFORMAT_ARGB8888, SDL_TEXTUREACCESS_STATIC, i.w as i32, i.h as i32);
                        SDL_UpdateTexture(self.cursor_tex, null(), i.bgra.as_ptr().cast(), i.w as i32 * 4);
                        SDL_SetTextureBlendMode(self.cursor_tex, SDL_BLENDMODE_BLEND_PREMULTIPLIED);
                        self.cursor_of = Some(i.clone());
                    }
                    let d = SDL_FRect { x: dest.x + (c.x as f32 - i.hx as f32) * s, y: dest.y + (c.y as f32 - i.hy as f32) * s, w: i.w as f32 * s, h: i.h as f32 * s };
                    SDL_SetRenderClipRect(self.ren, &SDL_Rect { x: dest.x as i32, y: dest.y as i32, w: dw as i32, h: dh as i32 });
                    SDL_RenderTexture(self.ren, self.cursor_tex, null(), &d);
                    SDL_SetRenderClipRect(self.ren, null());
                }
            }
            SDL_RenderPresent(self.ren);
        }
        if let Some(tag) = tag {
            let mut p = self.shared.presented.lock().unwrap();
            if p.len() < 64 {
                p.push((tag, Instant::now()));
            }
        }
        self.shared.present_us.store(t.elapsed().as_micros() as u64, Ordering::Relaxed);
    }
}

impl Drop for View {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join(); // releases the UDP port
        }
        unsafe {
            SDL_DestroyRenderer(self.ren); // and its textures
            SDL_DestroyWindow(self.win);
        }
        let _ = self.closed.send(self.id);
    }
}

/// The main thread's loop: every window, until Ctrl+C (or, with `until_closed`, until the last window closes).
pub fn run(msgs: mpsc::Receiver<Msg>, until_closed: bool) {
    let mut views: HashMap<SDL_WindowID, View> = HashMap::new();
    loop {
        let mut e = SDL_Event::default();
        if !unsafe { SDL_WaitEvent(&mut e) } {
            return;
        }
        let mut force = false;
        loop {
            let kind = SDL_EventType(unsafe { e.r#type } as _);
            let id = unsafe { e.window.windowID };
            match kind {
                SDL_EVENT_QUIT => return,
                SDL_EVENT_DISPLAY_ADDED | SDL_EVENT_DISPLAY_REMOVED | SDL_EVENT_DISPLAY_MOVED | SDL_EVENT_DISPLAY_DESKTOP_MODE_CHANGED => scan_monitors(),
                SDL_EVENT_WINDOW_CLOSE_REQUESTED => {
                    views.remove(&id);
                    if until_closed && views.is_empty() {
                        return;
                    }
                }
                SDL_EVENT_WINDOW_MINIMIZED | SDL_EVENT_WINDOW_OCCLUDED => {
                    if let Some(v) = views.get_mut(&id) {
                        v.hide(true);
                    }
                }
                SDL_EVENT_WINDOW_RESTORED | SDL_EVENT_WINDOW_EXPOSED | SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED => {
                    if let Some(v) = views.get_mut(&id) {
                        v.hide(false);
                    }
                    force = true;
                }
                SDL_EVENT_KEY_DOWN if unsafe { e.key.key == SDLK_F11 && !e.key.repeat } => unsafe {
                    let w = SDL_GetWindowFromID(e.key.windowID);
                    SDL_SetWindowFullscreen(w, SDL_GetWindowFlags(w) & SDL_WINDOW_FULLSCREEN == 0);
                },
                _ => {}
            }
            if !unsafe { SDL_PollEvent(&mut e) } {
                break;
            }
        }
        for m in msgs.try_iter() {
            match m {
                Msg::Open(spec, sock, closed) => {
                    let (token, c) = (spec.id, closed.clone());
                    match View::new(spec, sock, closed) {
                        Ok(v) => _ = views.insert(unsafe { SDL_GetWindowID(v.win) }, v),
                        Err(e) => {
                            eprintln!("viewer window failed: {e}");
                            let _ = c.send(token);
                        }
                    }
                }
                Msg::Close(id) => views.retain(|_, v| v.id != id),
                Msg::Ask(title, text, done) => done(show_question(&title, &text)),
            }
        }
        for v in views.values_mut() {
            v.draw(force);
        }
    }
}

struct Frame {
    id: u32,
    flags: u8,
    chunks: Vec<Vec<u8>>, // empty = not received yet (payloads are never empty)
    got: usize,
    started: Instant,
    /// FEC parity received for this frame, by group (docs/PROTOCOL.md "Loss recovery").
    parity: Vec<Option<loss::Parity>>,
}

impl Frame {
    fn new(id: u32, flags: u8, count: usize, at: Instant) -> Frame {
        Frame { id, flags, chunks: vec![Vec::new(); count], got: 0, started: at, parity: Vec::new() }
    }

    /// Rebuilds the one missing chunk of group `g` if its parity is here. Returns the chunks rebuilt (0 or 1).
    fn recover(&mut self, g: usize) -> u32 {
        let Some(p) = self.parity.get(g).and_then(|p| p.as_ref()) else { return 0 };
        let Some((idx, bytes)) = p.recover(|i| self.chunks.get(i).filter(|c| !c.is_empty()).map(|c| c.as_slice())) else { return 0 };
        self.chunks[idx] = bytes;
        self.got += 1;
        1
    }

    fn add_parity(&mut self, p: loss::Parity) -> u32 {
        if p.count != self.chunks.len() || !self.parity.is_empty() && self.parity.len() != p.groups {
            return 0;
        }
        if self.parity.is_empty() {
            self.parity.resize(p.groups, None);
        }
        let g = p.group;
        self.parity[g] = Some(p);
        self.recover(g)
    }
}

fn newer(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

#[derive(Default)]
struct CursorView {
    seq: Option<u16>,
    x: i16,
    y: i16,
    visible: bool,
    on_display: bool,
    shape: u16,
    last_heard: Option<Instant>,
    image: Option<(u16, Arc<CursorImage>)>,
}

impl CursorView {
    fn update(&mut self, state: CursorState, now: Instant) -> bool {
        // After a silent second any sequence number is accepted: a sender that restarted counts from zero again.
        let recent = self.last_heard.is_some_and(|t| now.duration_since(t) < Duration::from_secs(1));
        if recent && self.seq.is_some_and(|seq| !cursor::seq_newer(state.seq, seq)) {
            return false;
        }
        let changed = (self.x, self.y, self.visible, self.on_display, self.shape) != (state.x, state.y, state.visible, state.on_display, state.shape);
        self.seq = Some(state.seq);
        (self.x, self.y, self.visible, self.on_display, self.shape) = (state.x, state.y, state.visible, state.on_display, state.shape);
        self.last_heard = Some(now);
        changed
    }

    fn resolve(&mut self, store: &CursorStore) -> bool {
        if self.last_heard.is_some() && let Some(image) = store.get(self.shape) {
            if self.image.as_ref().is_none_or(|(id, old)| *id != self.shape || !Arc::ptr_eq(old, &image)) {
                self.image = Some((self.shape, image));
                return true;
            }
        }
        false
    }

    fn drawing(&self, overlay: bool, now: Instant) -> Option<Sprite> {
        if !overlay || !self.visible || !self.on_display || self.last_heard.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(1)) {
            return None;
        }
        self.image.as_ref().map(|(shape, image)| Sprite { image: image.clone(), shape: *shape, x: self.x, y: self.y })
    }
}

/// Network + decode + present loop for one viewer. No queues: each frame is shown as soon as it decodes.
/// Largest datagram we accept: our 9-byte header plus a chunk (the sender uses 1200). Bigger is not our protocol.
const MAX_DATAGRAM: usize = HDR + 1500;
/// Most chunks one frame may have (~9.8 MB): far above any real keyframe, far below memory exhaustion.
const MAX_CHUNKS: usize = 8192;
/// A frame that has not completed this long after its first chunk is abandoned.
const FRAME_DEADLINE: Duration = Duration::from_millis(100);
/// If handling one datagram takes longer than this, the socket buffer holds stale video: drop it and resync.
const STALL: Duration = Duration::from_millis(80);

fn receive(sock: UdpSocket, shared: Arc<Shared>, title: String, cmds: mpsc::Receiver<Vec<u8>>, stop: Arc<AtomicBool>, peer_ip: Option<IpAddr>, cursors: Arc<CursorStore>, mut cursor_overlay: bool) {
    let set_title = |s: &str| {
        shared.next.lock().unwrap().title = Some(format!("{title} — {s}   [F11 fullscreen]"));
        wake();
    };
    let mut dec: Option<video::Decoder> = None;
    let mut cursor = CursorView::default();
    let mut cursor_dirty = false;
    let mut cursor_drawn = false;
    let mut last_present = Instant::now();

    sock.set_read_timeout(Some(Duration::from_millis(10))).unwrap();
    let mut read_timeout = Duration::from_millis(10);
    // Keyframe bursts are hundreds of packets back to back; the default 208 KB buffer drops them.
    // Linux caps this at net.core.rmem_max.
    unsafe extern "C" {
        fn setsockopt(fd: i32, level: i32, name: i32, val: *const i32, len: u32) -> i32;
    }
    unsafe { setsockopt(sock.as_raw_fd(), 1 /* SOL_SOCKET */, 8 /* SO_RCVBUF */, &(16 << 20), 4) };
    let mut buf = [0u8; 65536];
    let mut cur: Option<Frame> = None;
    let mut last_done: Option<u32> = None;
    let mut need_key = true;
    let mut peer: Option<SocketAddr> = None;
    let mut settings: BTreeMap<u8, Vec<u8>> = BTreeMap::new(); // menu choices, replayed if the sender restarts
    let mut settings_sent: Option<Instant> = None; // settings ride on UDP with no ack, so they are repeated every 2 s
    let mut last_req = Instant::now() - Duration::from_secs(1);
    let mut key_tries = 0u32;
    let mut user_key = false; // the user asked for a refresh: a keyframe, never an LTR refresh
    let mut ltr = loss::Ltr::default();
    // Tell the Mac we take FEC parity and LTR refresh (docs/PROTOCOL.md "Loss recovery"); older Macs ignore it.
    settings.insert(b'X', loss::CAPABILITIES.as_bytes().to_vec());
    let (mut frames, mut bytes, mut dec_time, mut stat_t) = (0u32, 0usize, Duration::ZERO, Instant::now());
    let (mut lost, mut repaired, mut refreshes) = (0u32, 0u32, 0u32);
    let mut probe = probe::Probe::new();
    let mut status = String::from("waiting for the Mac…");
    let mut mac = String::new();
    set_title(&status);

    while !stop.load(Ordering::Relaxed) {
        for c in cmds.try_iter() {
            if c == b"K" {
                need_key = true;
                user_key = true;
                key_tries = 0;
                last_req = Instant::now() - Duration::from_secs(1);
            } else if let Some(&key) = c.first() {
                if key == b'P' {
                    cursor_overlay = c == b"P1";
                    cursor_dirty = true;
                }
                settings.insert(key, c);
                settings_sent = None;
            }
        }
        let mut worked = Instant::now();
        // Side channels and rejected packets must still run the timers and settings below.
        'packet: {
            match sock.recv_from(&mut buf) {
                Ok((n, from)) if n > HDR && n <= MAX_DATAGRAM && peer_ip.is_none_or(|ip| ip == from.ip()) => {
                    worked = Instant::now();
                    let at = worked;
                    if peer != Some(from) {
                        settings_sent = None; // new sender (or restarted): send our settings right away
                    }
                    peer = Some(from);
                    bytes += n;
                    let id = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
                    let idx = u16::from_be_bytes([buf[4], buf[5]]) as usize;
                    let count = u16::from_be_bytes([buf[6], buf[7]]) as usize;
                    if count == 0 {
                        match buf[HDR] {
                            0x01 => {
                                if let Ok(text) = std::str::from_utf8(&buf[HDR + 1..n]) {
                                    mac = text.into();
                                }
                            }
                            0x02 => {
                                if let Some(state) = cursor::parse_state(&buf[HDR..n]) {
                                    cursor_dirty |= cursor.update(state, Instant::now());
                                }
                            }
                            0x03 => {
                                if let Some((cap, enc)) = probe::parse_mac(&buf[HDR..n])
                                    && let Some(t) = probe.mac(id, cap, enc, at)
                                {
                                    let _ = sock.send_to(t.as_bytes(), from);
                                }
                            }
                            loss::KIND => {
                                // FEC parity (after the frame's chunks): may complete the current frame.
                                let Some(p) = loss::Parity::parse(&buf[HDR..n]) else { break 'packet };
                                if last_done.is_some_and(|l| !newer(id, l)) || cur.as_ref().is_some_and(|f| newer(f.id, id)) {
                                    break 'packet;
                                }
                                if cur.as_ref().is_none_or(|f| f.id != id) {
                                    if cur.is_some() {
                                        need_key = true; // previous frame never completed
                                        lost += 1;
                                    }
                                    cur = Some(Frame::new(id, p.flags, p.count, at));
                                    probe.first(id, at);
                                }
                                let r = cur.as_mut().unwrap().add_parity(p);
                                repaired += r;
                            }
                            _ => {}
                        }
                        if buf[HDR] != loss::KIND {
                            break 'packet;
                        }
                    } else {
                        if idx >= count || count > MAX_CHUNKS {
                            break 'packet;
                        }
                        if let Some(l) = last_done {
                            if !newer(id, l) {
                                if l.wrapping_sub(id) > 64 {
                                    // far in the past: the sender restarted, resync on its next keyframe
                                    last_done = None;
                                    cur = None;
                                    need_key = true;
                                } else {
                                    break 'packet; // late packet of a frame we already finished or dropped
                                }
                            }
                        }
                        if cur.as_ref().is_some_and(|f| newer(f.id, id)) {
                            break 'packet;
                        }
                        if cur.as_ref().is_none_or(|f| f.id != id) {
                            if cur.is_some() {
                                need_key = true; // previous frame never completed
                                lost += 1;
                            }
                            cur = Some(Frame::new(id, buf[8], count, at));
                            probe.first(id, at);
                        }
                        let f = cur.as_mut().unwrap();
                        if f.chunks.len() != count || !f.chunks[idx].is_empty() {
                            break 'packet;
                        }
                        f.chunks[idx] = buf[HDR..n].to_vec();
                        f.got += 1;
                        if !f.parity.is_empty() {
                            repaired += f.recover(idx % f.parity.len());
                        }
                    }
                    if cur.as_ref().is_some_and(|f| f.got == f.chunks.len()) {
                        let f = cur.take().unwrap();
                        if last_done.is_some_and(|l| f.id != l.wrapping_add(1)) {
                            need_key = true; // whole frames went missing
                            lost += 1;
                        }
                        last_done = Some(f.id);
                        let (key, codec) = (f.flags & 1 != 0, (f.flags >> 1) & 7);
                        probe.complete(f.id, at, key);
                        if key {
                            need_key = false;
                            key_tries = 0;
                            user_key = false;
                            ltr.reset(); // an IDR empties the decoder's references
                            if dec.as_ref().is_none_or(|d| d.codec != codec) {
                                dec = match video::Decoder::new(codec) {
                                    Ok(d) => Some(d),
                                    Err(e) => {
                                        status = format!("decoder error: {e}");
                                        None
                                    }
                                };
                            }
                        }
                        if need_key && !key && !user_key && dec.is_some() && ltr.accepts(f.flags) {
                            // LTR refresh: references only pictures this decoder acknowledged, so it ends the wait.
                            need_key = false;
                            key_tries = 0;
                            refreshes += 1;
                        }
                        if let (false, Some(d)) = (need_key, dec.as_mut()) {
                            let t = Instant::now();
                            let ok = match d.decode(&f.chunks.concat()) {
                                Ok(Some(pic)) => {
                                    dec_time += t.elapsed();
                                    // decode.c is low-delay and single-threaded: the picture is this access unit's.
                                    probe.decoded(Some(f.id), Instant::now());
                                    cursor.resolve(&cursors);
                                    let sprite = cursor.drawing(cursor_overlay, Instant::now());
                                    cursor_drawn = sprite.is_some();
                                    shared.show(Some((pic, f.id)), sprite);
                                    cursor_dirty = false;
                                    last_present = Instant::now();
                                    frames += 1;
                                    true
                                }
                                Ok(None) => true,
                                Err(e) => {
                                    need_key = true;
                                    ltr.reset();
                                    // Kept in the title (the "decoder error" prefix survives the once-a-second refresh).
                                    status = format!("decoder error: {e}");
                                    false
                                }
                            };
                            if ok && let Some(a) = ltr.decoded(f.id, f.flags) {
                                let _ = sock.send_to(a.as_bytes(), from);
                            }
                        }
                    }
                }
                Ok(_) => {} // wrong size or not from the Mac
                Err(_) => {} // timeout, or e.g. ICMP-induced WSAECONNRESET after the sender went away
            }
        }
        // Checked on every pass, not only when idle: a stream of unrelated packets must not keep a stale frame alive.
        if cur.as_ref().is_some_and(|f| f.started.elapsed() > FRAME_DEADLINE) {
            cur = None;
            need_key = true;
            lost += 1;
        }
        // A stall (GPU hiccup, window drag) leaves seconds of old video in the socket buffer; decoding it all would
        // show the past. Throw it away and resync on the next keyframe.
        if worked.elapsed() > STALL {
            let _ = sock.set_nonblocking(true);
            while sock.recv_from(&mut buf).is_ok() {}
            let _ = sock.set_nonblocking(false);
            cur = None;
            need_key = true;
            lost += 1;
        }
        cursor_dirty |= cursor.resolve(&cursors);
        cursor_dirty |= cursor.drawing(cursor_overlay, Instant::now()).is_some() != cursor_drawn;
        // Cursor-only updates reuse the decoded picture; coalesce until the next allowed present.
        if cursor_dirty && last_present.elapsed() >= Duration::from_millis(3) {
            let sprite = cursor.drawing(cursor_overlay, Instant::now());
            cursor_drawn = sprite.is_some();
            shared.show(None, sprite);
            cursor_dirty = false;
            last_present = Instant::now();
        }
        let timeout = if cursor_dirty {
            Duration::from_millis(3).saturating_sub(last_present.elapsed()).max(Duration::from_millis(1))
        } else {
            Duration::from_millis(10)
        };
        if timeout != read_timeout {
            // one setsockopt per change, not per datagram (thousands per second at 30 Mbps)
            let _ = sock.set_read_timeout(Some(timeout));
            read_timeout = timeout;
        }
        if let Some(p) = peer {
            for (id, at) in std::mem::take(&mut *shared.presented.lock().unwrap()) {
                if let Some(t) = probe.presented(Some(id), at) {
                    let _ = sock.send_to(t.as_bytes(), p);
                }
            }
            if settings_sent.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
                for s in settings.values() {
                    let _ = sock.send_to(s, p);
                }
                for e in EXPERIMENTAL.lock().unwrap().iter() {
                    let _ = sock.send_to(e.as_bytes(), p);
                }
                settings_sent = Some(Instant::now());
            }
            // With LTR the first two requests are `R` (a small refresh frame), then `K`.
            if need_key && last_req.elapsed() > Duration::from_millis(200) {
                let _ = sock.send_to(ltr.request(key_tries, user_key).as_bytes(), p);
                last_req = Instant::now();
                key_tries += 1;
            }
        }
        if stat_t.elapsed() >= Duration::from_secs(1) {
            let secs = stat_t.elapsed().as_secs_f64();
            if frames > 0 {
                let codec = dec.as_ref().map_or("H.264", |d| crate::config::Codec::from_id(d.codec).label());
                status = format!(
                    "{:.0} fps · {mac} · decode {:.1} ms · present {:.1} ms · {:.1} Mbps · {codec}{}{}",
                    frames as f64 / secs,
                    dec_time.as_secs_f64() * 1000.0 / frames as f64,
                    shared.present_us.load(Ordering::Relaxed) as f64 / 1000.0,
                    bytes as f64 * 8.0 / secs / 1e6,
                    if lost > 0 { format!(" · {lost} lost") } else { String::new() },
                    if repaired + refreshes > 0 { format!(" · {repaired} repaired, {refreshes} refreshed") } else { String::new() }
                );
            } else if peer.is_some() && !status.starts_with("decoder error") {
                status = "idle (screen unchanged)".into();
            }
            if std::env::var_os("SB_VERBOSE").is_some() {
                println!("{title}: {status}");
            }
            set_title(&status);
            (frames, bytes, dec_time, lost, repaired, refreshes, stat_t) = (0, 0, Duration::ZERO, 0, 0, 0, Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> CursorImage {
        CursorImage { w: 1, h: 1, hx: 0, hy: 0, bgra: vec![255; 4] }
    }

    /// One lost chunk per group is rebuilt whether the parity comes after the chunks (normal) or before them.
    #[test]
    fn frame_fec() {
        let f: Vec<u8> = (0..41_234).map(|i| (i * 13 + 1) as u8).collect();
        let count = f.len().div_ceil(1400);
        let parity: Vec<_> = loss::encode(&f, 1400, 20, 3).iter().map(|p| loss::Parity::parse(p).unwrap()).collect();
        for lost in 0..count {
            for parity_first in [false, true] {
                let mut fr = Frame::new(1, 3, count, Instant::now());
                if parity_first {
                    parity.iter().for_each(|p| _ = fr.add_parity(p.clone()));
                }
                for i in (0..count).filter(|&i| i != lost) {
                    if !fr.chunks[i].is_empty() {
                        continue; // rebuilt before it arrived: the viewer drops the duplicate the same way
                    }
                    fr.chunks[i] = f[i * 1400..(i * 1400 + 1400).min(f.len())].to_vec();
                    fr.got += 1;
                    if !fr.parity.is_empty() {
                        fr.recover(i % fr.parity.len());
                    }
                }
                if !parity_first {
                    parity.iter().for_each(|p| _ = fr.add_parity(p.clone()));
                }
                assert_eq!(fr.got, count, "lost {lost}");
                assert_eq!(fr.chunks.concat(), f);
            }
        }
    }

    #[test]
    fn cursor_fallback_and_shape_replacement() {
        let store = CursorStore::default();
        let mut view = CursorView::default();
        let now = Instant::now();
        let mut state = CursorState { seq: 65535, visible: true, on_display: true, x: 20, y: 30, shape: 7 };
        view.update(state, now);
        assert!(!view.resolve(&store));
        assert!(view.drawing(true, now).is_none());
        store.insert(7, image());
        assert!(view.resolve(&store));
        assert_eq!(view.drawing(true, now).unwrap().shape, 7);
        state.seq = 0;
        state.shape = 8;
        state.x = 40;
        assert!(view.update(state, now));
        assert!(!view.resolve(&store));
        let sprite = view.drawing(true, now).unwrap();
        assert_eq!((sprite.shape, sprite.x, sprite.y), (7, 40, 30));
        store.insert(8, image());
        assert!(view.resolve(&store));
        let first = view.image.as_ref().unwrap().1.clone();
        store.insert(8, image());
        assert!(view.resolve(&store));
        assert!(!Arc::ptr_eq(&first, &view.image.as_ref().unwrap().1));
        assert!(!view.resolve(&store));
    }

    #[test]
    fn stale_state_visibility_and_timeout() {
        let store = CursorStore::default();
        store.insert(7, image());
        let mut view = CursorView::default();
        let now = Instant::now();
        let state = CursorState { seq: 4, visible: true, on_display: true, x: 20, y: 30, shape: 7 };
        view.update(state, now);
        view.resolve(&store);
        assert!(view.drawing(true, now).is_some());
        assert!(view.drawing(false, now).is_none());
        assert!(!view.update(CursorState { seq: 3, x: 99, ..state }, now + Duration::from_millis(500)));
        assert!(!view.update(state, now + Duration::from_millis(500)));
        assert_eq!(view.x, 20);
        assert!(view.drawing(true, now + Duration::from_millis(999)).is_some());
        assert!(view.drawing(true, now + Duration::from_secs(1)).is_none());
        // An unchanged heartbeat brings the pointer back after a timeout.
        view.update(CursorState { seq: 5, ..state }, now + Duration::from_secs(1));
        assert!(view.drawing(true, now + Duration::from_secs(1)).is_some());
        view.update(CursorState { seq: 6, visible: false, ..state }, now);
        assert!(view.drawing(true, now).is_none());
        view.update(CursorState { seq: 7, on_display: false, ..state }, now);
        assert!(view.drawing(true, now).is_none());
    }
}
