//! Keyboard and mouse from another computer, played through a virtual device (/dev/uinput). Same line protocol as the
//! Mac's (spec: mac/Sources/KVM/KVM.swift), plus `W v h`: wheel in 1/120 notches.
//! Who may connect (here and in share.rs), kept in ~/.config/ScreenBridge/kvm.json: the seat, a computer whose first
//! line is `i <id>` and that someone at this machine allowed in a dialog (an unknown id is refused and the dialog asks;
//! allowing another computer makes it the seat instead), and any IP in "hosts", for senders without an id:
//! {"seat": "<id>", "hosts": ["192.168.1.39"]}
//! Not done: edges (x), clipboard (t), layout (c, La, g), mouse profile (P), iPad (E).

use std::collections::BTreeSet;
use std::ffi::{c_int, c_ulong};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream, UdpSocket};
use std::os::fd::AsRawFd;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const PORT: u16 = 47812;
pub const LEASE: Duration = Duration::from_secs(3); // no data for this long: everything is released

const SYN: u16 = 0;
const KEY: u16 = 1;
const REL: u16 = 2;

/// HID keyboard usage -> Linux key code, as the kernel's hid-input maps it. 0 = none.
#[rustfmt::skip]
const KEYS: [u16; 0x83] = [
    0, 0, 0, 0, 30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38,
    50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45, 21, 44, 2, 3,
    4, 5, 6, 7, 8, 9, 10, 11, 28, 1, 14, 15, 57, 12, 13, 26,
    27, 43, 43, 39, 40, 41, 51, 52, 53, 58, 59, 60, 61, 62, 63, 64,
    65, 66, 67, 68, 87, 88, 99, 70, 119, 110, 102, 104, 111, 107, 109, 106,
    105, 108, 103, 69, 98, 55, 74, 78, 96, 79, 80, 81, 75, 76, 77, 71,
    72, 73, 82, 83, 86, 127, 116, 117, 183, 184, 185, 186, 187, 188, 189, 190,
    191, 192, 193, 194, 134, 138, 130, 132, 128, 129, 131, 137, 133, 135, 136, 113,
    115, 114, 0,
];
const MODS: [u16; 8] = [29, 42, 56, 125, 97, 54, 100, 126]; // 0xE0...0xE7

fn key(usage: i32) -> Option<u16> {
    let c = match usage {
        0xE0..=0xE7 => MODS[usage as usize - 0xE0],
        _ => *KEYS.get(usage as usize)?,
    };
    (c != 0).then_some(c)
}

fn consumer(usage: i32) -> Option<u16> {
    Some(match usage {
        0xE2 => 113, // mute
        0xEA => 114, // volume down
        0xE9 => 115, // volume up
        0xB5 => 163, // next track
        0xB6 => 165, // previous track
        0xB7 => 166, // stop
        0xCD => 164, // play/pause
        _ => return None,
    })
}

/// One input line as kernel events; None = not valid input.
fn events(line: &str) -> Option<Vec<(u16, u16, i32)>> {
    let mut p = line.split(' ');
    let op = p.next()?;
    let (a, b): (i32, i32) = (p.next()?.parse().ok()?, p.next()?.parse().ok()?);
    let ok = |max: i32| (-max..=max).contains(&a) && (-max..=max).contains(&b);
    let wheel = |v: i32, h: i32| vec![(REL, 8, v / 120), (REL, 11, v), (REL, 6, h / 120), (REL, 12, h)];
    let press = |code: u16| matches!(b, 0 | 1).then(|| vec![(KEY, code, b)]);
    match op {
        "m" if ok(10000) => Some(vec![(REL, 0, a), (REL, 1, b)]),
        "w" if ok(127) => Some(wheel(a * 120, b * 120)),
        "W" if ok(127 * 120) => Some(wheel(a, b)),
        "b" if (1..=5).contains(&a) => press(0x110 + a as u16 - 1),
        "k" => press(key(a)?),
        "C" => press(consumer(a)?),
        _ => None,
    }
}

struct Device {
    f: File,
    down: BTreeSet<u16>,
}

unsafe extern "C" {
    fn ioctl(fd: c_int, req: c_ulong, ...) -> c_int;
}

impl Device {
    fn new() -> io::Result<Device> {
        let mut f = File::options().write(true).open("/dev/uinput")?;
        let fd = f.as_raw_fd();
        let set = |req: c_ulong, v: u16| match unsafe { ioctl(fd, req, v as c_int) } {
            -1 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        };
        set(0x40045564, KEY)?; // UI_SET_EVBIT
        set(0x40045564, REL)?;
        for k in KEYS.into_iter().chain(MODS).chain([163, 164, 165, 166]).filter(|&k| k != 0).chain(0x110..=0x114) {
            set(0x40045565, k)?; // UI_SET_KEYBIT
        }
        for r in [0, 1, 6, 8, 11, 12] {
            set(0x40045566, r)?; // UI_SET_RELBIT: x, y, hwheel, wheel and their 1/120 versions
        }
        // struct uinput_user_dev: name[80], bus/vendor/product/version, the rest unused
        let mut d = [0u8; 1116];
        let name = b"ScreenBridge";
        d[..name.len()].copy_from_slice(name);
        d[80] = 6; // BUS_VIRTUAL
        f.write_all(&d)?;
        set(0x5501, 0)?; // UI_DEV_CREATE
        Ok(Device { f, down: BTreeSet::new() })
    }

    fn play(&mut self, ev: &[(u16, u16, i32)]) -> io::Result<()> {
        let mut buf = Vec::with_capacity(24 * (ev.len() + 1));
        for &(t, c, v) in ev.iter().filter(|e| e.0 == KEY || e.2 != 0).chain(&[(SYN, 0, 0)]) {
            if t == KEY && v == 1 {
                self.down.insert(c);
            } else if t == KEY {
                self.down.remove(&c);
            }
            buf.extend([0u8; 16]); // time: the kernel fills it in
            buf.extend(t.to_ne_bytes());
            buf.extend(c.to_ne_bytes());
            buf.extend(v.to_ne_bytes());
        }
        self.f.write_all(&buf)
    }

    fn release(&mut self) -> io::Result<()> {
        let up: Vec<_> = self.down.iter().map(|&c| (KEY, c, 0)).collect();
        self.play(&up)
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Trust {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    seat: String,
    #[serde(default)]
    hosts: Vec<IpAddr>,
}

static TRUST: Mutex<Option<Trust>> = Mutex::new(None);
/// Ids the dialog asked about, and when: an id isn't asked about again for `ASK_AGAIN` (its computer keeps retrying).
static ASKED: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
/// Another computer's keyboard and mouse are on this machine right now (an update waits for it).
pub static IN_USE: AtomicBool = AtomicBool::new(false);
const ASK_AGAIN: Duration = Duration::from_secs(300);

/// Whether a connection from `ip` whose first line is `first` may drive or watch this machine. An id that isn't the
/// seat is refused, and the person at this machine is asked whether to allow it (the computer's next try gets in).
pub fn allowed(ip: IpAddr, first: &str) -> bool {
    let mut t = TRUST.lock().unwrap();
    let Some(t) = t.as_mut() else { return false };
    let id = first.strip_prefix("i ").filter(|id| (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    if id.is_some_and(|id| id == t.seat) || t.hosts.contains(&ip) {
        return true;
    }
    if let Some(id) = id {
        ask(ip, id);
    }
    false
}

/// Shows "allow this computer?" on this machine's screen, at most once per id every `ASK_AGAIN`.
fn ask(ip: IpAddr, id: &str) {
    {
        let mut asked = ASKED.lock().unwrap();
        let asked = asked.get_or_insert_default();
        asked.retain(|_, t| t.elapsed() < ASK_AGAIN);
        if asked.contains_key(id) {
            return;
        }
        asked.insert(id.to_string(), Instant::now());
    }
    println!("kvm: {ip} ({id}) isn't allowed yet: asking on this screen");
    let replaces = TRUST.lock().unwrap().as_ref().is_some_and(|t| !t.seat.is_empty());
    let text = format!(
        "The computer at {ip} wants to use this machine's keyboard and mouse and see its screen through ScreenBridge.\n\nAllow it only if it is yours.{}",
        if replaces { " It replaces the computer allowed before." } else { "" }
    );
    let id = id.to_string();
    crate::viewer::ask("Allow a computer to control this machine?", &text, Box::new(move |yes| {
        if !yes {
            return println!("kvm: {ip} ({id}) not allowed");
        }
        let mut t = TRUST.lock().unwrap();
        let Some(t) = t.as_mut() else { return };
        t.seat = id.clone();
        match std::fs::write(crate::config::dir().join("kvm.json"), serde_json::to_string_pretty(t).unwrap()) {
            Ok(()) => println!("kvm: {ip} ({id}) allowed here; it is the seat now"),
            Err(e) => println!("kvm: kvm.json: {e}"),
        }
        ASKED.lock().unwrap().get_or_insert_default().remove(&id);
    }));
}

/// A connection's first line, without the newline. Reads byte by byte so nothing after it is taken from the socket.
/// `LEASE` is for the whole line: the callers accept no one else meanwhile.
pub fn first_line(mut s: &TcpStream) -> io::Result<String> {
    let end = Instant::now() + LEASE;
    let mut line = Vec::new();
    let mut b = [0];
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        s.set_read_timeout(Some(left))?;
        if s.read(&mut b)? != 1 || b[0] == b'\n' || line.len() >= 256 {
            break;
        }
        line.push(b[0]);
    }
    s.set_read_timeout(Some(LEASE))?;
    Ok(String::from_utf8_lossy(&line).trim_end().to_string())
}

/// Runs `f` again whenever it ends: a port still in use or a missing /dev/uinput at login is a retry, not the end.
pub fn keep(name: &str, every: Duration, mut f: impl FnMut() -> io::Result<()>) {
    let mut said = String::new();
    loop {
        let why = f().map_or_else(|e| e.to_string(), |_| "ended".into());
        if why != said {
            println!("{name}: {why}; trying again every {} s", every.as_secs());
            said = why;
        }
        std::thread::sleep(every);
    }
}
pub const AGAIN: Duration = Duration::from_secs(5);

/// Starts listening, here and in share.rs, and announcing this machine.
pub fn start() {
    let path = crate::config::dir().join("kvm.json");
    let t = match std::fs::read_to_string(&path) {
        Err(_) => Trust::default(),
        Ok(text) => match serde_json::from_str::<Trust>(&text) {
            Ok(t) => t,
            Err(e) => return println!("kvm: kvm.json: {e}"), // never overwrite a file the user is editing
        },
    };
    *TRUST.lock().unwrap() = Some(t);
    crate::share::start();
    std::thread::spawn(|| keep("kvm", AGAIN, serve));
    std::thread::spawn(|| keep("announce", AGAIN, announce));
}

/// Every 2 s, to 255.255.255.255:47801, so the PC can list this machine by name (docs/PROTOCOL.md, Discovery).
fn announce() -> io::Result<()> {
    let id = crate::config::Config::load().pc_id;
    let name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Linux".into());
    let msg = serde_json::json!({"type": "target", "id": id, "name": name, "offers": ["input", "screen"], "input": PORT, "screen": crate::share::PORT, "version": 1}).to_string();
    let sock = UdpSocket::bind(("0.0.0.0", 0))?;
    sock.set_broadcast(true)?;
    let mut failing = false;
    loop {
        let r = sock.send_to(msg.as_bytes(), ("255.255.255.255", crate::config::DISCOVERY_PORT));
        if r.is_err() != failing {
            failing = r.is_err();
            println!("announce: {}", r.map_or_else(|e| e.to_string(), |_| "working".into()));
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn serve() -> io::Result<()> {
    let mut dev = Device::new()?;
    let l = TcpListener::bind(("0.0.0.0", PORT))?;
    println!("kvm: listening on {PORT}");
    loop {
        let Ok((s, from)) = l.accept() else { continue };
        let first = first_line(&s).unwrap_or_default();
        if !allowed(from.ip(), &first) {
            println!("kvm: refused {}", from.ip());
            continue;
        }
        println!("kvm: {} connected", from.ip());
        let end = session(&s, &mut dev, first);
        IN_USE.store(false, Ordering::Relaxed);
        dev.release()?;
        println!("kvm: {} gone ({end:?})", from.ip());
    }
}

fn session(s: &TcpStream, dev: &mut Device, first: String) -> io::Result<()> {
    s.set_nodelay(true)?;
    s.set_read_timeout(Some(LEASE))?;
    s.set_write_timeout(Some(LEASE))?;
    let mut on = false; // between e and l
    let mut r = BufReader::new(s);
    let mut line = first + "\n";
    loop {
        let cmd = line.trim_end();
        match cmd.split(' ').next() {
            Some("h") => (&*s).write_all(b"h\n")?,
            Some("e") => {
                dev.release()?;
                on = true;
                IN_USE.store(true, Ordering::Relaxed);
            }
            Some("l") => {
                dev.release()?;
                on = false;
                IN_USE.store(false, Ordering::Relaxed);
            }
            Some("r") => dev.release()?,
            _ if on => {
                if let Some(ev) = events(cmd) {
                    dev.play(&ev)?;
                }
            }
            _ => {}
        }
        line.clear();
        if r.read_line(&mut line)? == 0 {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_line_gives_up_on_a_trickle() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        std::thread::spawn(move || while c.write_all(b"x").is_ok() { std::thread::sleep(Duration::from_millis(500)) });
        let (s, t) = (l.accept().unwrap().0, Instant::now());
        assert!(first_line(&s).is_err());
        assert!(t.elapsed() < LEASE + Duration::from_secs(1), "{:?}", t.elapsed());
    }

    #[test]
    fn keep_restarts_what_ends() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || keep("test", Duration::from_millis(1), || tx.send(()).map_err(|_| io::Error::other("again")).and(Err(io::Error::other("again")))));
        for _ in 0..3 {
            rx.recv_timeout(Duration::from_secs(5)).unwrap();
        }
    }

    #[test]
    fn lines_to_events() {
        assert_eq!(events("m 3 -4"), Some(vec![(REL, 0, 3), (REL, 1, -4)]));
        assert_eq!(events("b 3 1"), Some(vec![(KEY, 0x112, 1)])); // middle
        assert_eq!(events("k 4 1"), Some(vec![(KEY, 30, 1)])); // A
        assert_eq!(events("k 40 0"), Some(vec![(KEY, 28, 0)])); // Return
        assert_eq!(events("k 227 1"), Some(vec![(KEY, 125, 1)])); // left Cmd = Super
        assert_eq!(events("k 100 1"), Some(vec![(KEY, 86, 1)])); // the ISO key
        assert_eq!(events("W 30 0"), Some(vec![(REL, 8, 0), (REL, 11, 30), (REL, 6, 0), (REL, 12, 0)]));
        for bad in ["", "m", "m 1", "m 99999 0", "b 6 1", "b 1 2", "k -1 1", "k 200 1", "k 231000 1", "C 1 1", "z 1 1"] {
            assert_eq!(events(bad), None, "{bad}");
        }
    }
}
