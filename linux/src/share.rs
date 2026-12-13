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
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PORT: u16 = 47813;
const KBPS: u32 = 20000;
/// In place of the first length: "another computer took this screen, don't reconnect" (never a real length: < 2^24).
pub const REPLACED: [u8; 4] = [0xFF; 4];
const REPLACED_FOR: Duration = Duration::from_secs(10);

pub fn start() {
    std::thread::spawn(|| {
        if let Err(e) = serve() {
            println!("share: stopped: {e}");
        }
    });
}

fn serve() -> io::Result<()> {
    let l = TcpListener::bind(("0.0.0.0", PORT))?;
    println!("share: listening on {PORT}");
    restore();
    // The running share and the address it shows on.
    let current: Arc<Mutex<Option<(Child, IpAddr)>>> = Arc::default();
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
        let current = current.clone();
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

/// Turns this machine's screens back on if a share turned them off (share.py keeps the list in blanked.json).
fn restore() {
    let token = crate::config::dir().join("share-token");
    if crate::config::dir().join("blanked.json").exists() {
        let r = Command::new("python3").args(["-c", include_str!("share.py"), "restore"]).arg(token).stdin(Stdio::null()).status();
        println!("share: own screens restore: {r:?}");
    }
}

fn end(mut c: Child) {
    let _ = c.kill();
    let _ = c.wait();
}
