//! This machine's extra monitor on another computer: whoever kvm.rs allows connects to TCP 47813 and gets H.264 for as
//! long as it keeps sending anything (at least every 3 s), first `s width height points [blank]` of its screen (blank 1:
//! this machine's own screens go off while it shows, and come back after it, or at the next start after a crash) (after `i <id>`, if it sends one). Stream: NAL units behind a 4-byte big-endian length, each
//! picture one NAL unit. share.py makes the monitor and the video, so GStreamer stays out of this build.
//! The newest viewer wins. A viewer that lost the screen to another computer and comes back within `REPLACED_FOR`
//! gets [`REPLACED`] instead of a stream, once, so it stops instead of taking the screen back (and so on, forever).

use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::os::fd::{AsRawFd, OwnedFd};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const PORT: u16 = 47813;
const KBPS: u32 = 20000;
/// In place of the first length: "another computer took this screen, don't reconnect" (never a real length: < 2^24).
pub const REPLACED: [u8; 4] = [0xFF; 4];
const REPLACED_FOR: Duration = Duration::from_secs(10);

/// The running share and the address it shows on.
static CURRENT: Mutex<Option<(Child, IpAddr)>> = Mutex::new(None);

pub fn showing() -> bool {
    CURRENT.lock().unwrap().is_some()
}

pub fn start() {
    std::thread::spawn(|| crate::kvm::keep("share", crate::kvm::AGAIN, serve));
}

fn serve() -> io::Result<()> {
    let l = TcpListener::bind(("0.0.0.0", PORT))?;
    println!("share: listening on {PORT}");
    restore();
    let current = &CURRENT;
    let mut displaced: Vec<(IpAddr, Instant)> = Vec::new();
    loop {
        let Ok((s, from)) = l.accept() else { continue };
        let mut first = crate::kvm::first_line(&s).unwrap_or_default();
        if !crate::kvm::allowed(from.ip(), &first) {
            println!("share: refused {}", from.ip());
            continue;
        }
        displaced.retain(|(_, t)| t.elapsed() < REPLACED_FOR);
        if let Some(i) = displaced.iter().position(|(ip, _)| *ip == from.ip()) {
            displaced.remove(i);
            let _ = (&s).write_all(&REPLACED);
            println!("share: told {} that another computer has the screen now", from.ip());
            continue;
        }
        if first.starts_with("i ") {
            first = crate::kvm::first_line(&s).unwrap_or_default();
        }
        let (child, id) = match stream(&s, &first) {
            Ok(c) => (c, from),
            Err(e) => {
                println!("share: {e}");
                continue;
            }
        };
        println!("share: showing on {}", id.ip());
        let pid = child.id();
        if let Some((old, ip)) = current.lock().unwrap().replace((child, id.ip())) {
            end(old); // the newest viewer wins
            if ip != id.ip() {
                displaced.push((ip, Instant::now()));
            }
        }
        std::thread::spawn(move || {
            let mut buf = [0; 64];
            let why = loop {
                match (&s).read(&mut buf) {
                    Ok(0) => break "closed".into(),
                    Ok(_) => {}
                    Err(e) => break e.to_string(),
                }
                // share.py ended by itself (refused, or stopped on this screen)
                if current.lock().unwrap().as_mut().is_none_or(|(c, _)| c.id() != pid || c.try_wait().is_ok_and(|e| e.is_some())) {
                    break "ended here".into();
                }
            };
            let _ = s.shutdown(std::net::Shutdown::Both);
            let old = current.lock().unwrap().take_if(|(c, _)| c.id() == pid);
            if let Some((c, _)) = old {
                end(c);
                restore();
            }
            println!("share: {} gone ({why})", id.ip());
        });
    }
}

fn stream(s: &TcpStream, first: &str) -> io::Result<Child> {
    s.set_nodelay(true)?;
    // Keep at most ~128 KB of not-yet-sent video in the kernel. Without it the send buffer grows to megabytes when the
    // link is slower than the encoder (Wi-Fi), and the viewer sees the past; with it the writer blocks and share.py's
    // leaky queue drops frames at the source instead.
    unsafe extern "C" {
        fn setsockopt(fd: i32, level: i32, name: i32, val: *const i32, len: u32) -> i32;
    }
    unsafe { setsockopt(s.as_raw_fd(), 6 /* IPPROTO_TCP */, 25 /* TCP_NOTSENT_LOWAT */, &(128 << 10), 4) };
    Command::new("python3")
        .args(["-c", include_str!("share.py"), &KBPS.to_string()])
        .arg(crate::config::dir().join("share-token"))
        .args(screen(first.as_bytes()).iter().flatten().map(u32::to_string))
        .stdin(Stdio::null())
        .stdout(OwnedFd::from(s.try_clone()?))
        .spawn()
}

fn screen(line: &[u8]) -> Option<[u32; 4]> {
    let line = std::str::from_utf8(line).ok()?.lines().next()?.strip_prefix("s ")?;
    let mut v: Vec<u32> = line.split(' ').map(|n| n.parse().ok()).collect::<Option<_>>()?;
    if v.len() == 3 {
        v.push(0);
    }
    let [w, h, points, blank] = v.try_into().ok()?;
    ((640..=4096).contains(&w) && (480..=4096).contains(&h) && (w / 3..=w).contains(&points) && blank <= 1).then_some([w, h, points, blank])
}

#[test]
fn viewer_screen() {
    assert_eq!(screen(b"s 3024 1900 1935\nh\n"), Some([3024, 1900, 1935, 0]));
    assert_eq!(screen(b"s 3024 1900 1935 1\n"), Some([3024, 1900, 1935, 1]));
    for bad in ["h\n", "", "s 3024 1900\n", "s 99999 1900 1935\n", "s 3024 1900 0\n", "s 3024 1900 -1\n", "s 3024 1900 1935 2\n"] {
        assert_eq!(screen(bad.as_bytes()), None);
    }
}

#[test]
fn own_screens() {
    // Load just the functions: no desktop, GStreamer or portal required.
    let test = r#"
import ast, json, sys
tree = ast.parse(sys.argv[1])
tree.body = [n for n in tree.body if isinstance(n, ast.FunctionDef)]
exec(compile(tree, 'share.py', 'exec'))

class GLib:
    Variant = lambda signature, args: args

def mutter(method, args=None):
    if method == 'GetCurrentState':
        mode = ('native', 1920, 1080, 60, 1.0, [], {'is-preferred': True})
        return 1, [(('eDP-1',), [mode])], [], {}
    calls.append(args[2])

calls = []
turn('gnome', ['eDP-1'], True)
assert calls.pop() == [(0, 0, 1.0, 0, True, [('eDP-1', 'native', {})])]

outputs = [{'name': 'eDP-1', 'enabled': True}, {'name': 'Virtual.ScreenBridge', 'enabled': False}]
def kscreen(*args):
    if args == ('-j',):
        return json.dumps({'outputs': outputs})
    calls.append(args)

for desk in ['gnome', 'kde']:
    try:
        turn(desk, ['eDP-1'], False)
    except RuntimeError:
        continue
    raise AssertionError(desk + ' would turn off the last display')
assert not calls
outputs[1]['enabled'] = True
turn('kde', ['eDP-1'], False)
assert calls == [('output.eDP-1.disable',)]
"#;
    assert!(Command::new("python3").args(["-c", test, include_str!("share.py")]).status().unwrap().success());
}

/// Turns this machine's screens back on if a share turned them off (share.py keeps the list in blanked.json).
fn restore() {
    let token = crate::config::dir().join("share-token");
    let blanked = crate::config::dir().join("blanked.json");
    // Mutter can reject a layout while the virtual monitor is disappearing. Read the new layout on each try.
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(500));
        }
        if showing() || !blanked.exists() {
            return;
        }
        let r = Command::new("python3").args(["-c", include_str!("share.py"), "restore"]).arg(&token).stdin(Stdio::null()).status();
        println!("share: own screens restore: {r:?}");
        if r.is_ok_and(|s| s.success()) {
            return;
        }
    }
}

fn end(mut c: Child) {
    let _ = c.kill();
    let _ = c.wait();
}
