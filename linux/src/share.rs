//! This machine's extra monitor on another computer: whoever kvm.rs allows connects to TCP 47813 and gets H.264 for as
//! long as it keeps sending anything (at least every 3 s), first `s width height points` of its screen (after `i <id>`, if it sends one). Stream: NAL units behind a 4-byte big-endian length, each
//! picture one NAL unit. share.py makes the monitor and the video, so GStreamer stays out of this build.

use std::io::{self, Read};
use std::net::{TcpListener, TcpStream};
use std::os::fd::OwnedFd;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

pub const PORT: u16 = 47813;
const KBPS: u32 = 20000;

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
    let current: Arc<Mutex<Option<Child>>> = Arc::default();
    loop {
        let Ok((s, from)) = l.accept() else { continue };
        let mut first = crate::kvm::first_line(&s).unwrap_or_default();
        if !crate::kvm::allowed(from.ip(), &first) {
            println!("share: refused {}", from.ip());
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
        if let Some(old) = current.lock().unwrap().replace(child) {
            end(old); // the newest viewer wins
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
                if current.lock().unwrap().as_mut().is_none_or(|c| c.id() != pid || c.try_wait().is_ok_and(|e| e.is_some())) {
                    break "ended here".into();
                }
            };
            let _ = s.shutdown(std::net::Shutdown::Both);
            let old = current.lock().unwrap().take_if(|c| c.id() == pid);
            if let Some(c) = old {
                end(c);
            }
            println!("share: {} gone ({why})", id.ip());
        });
    }
}

fn stream(s: &TcpStream, first: &str) -> io::Result<Child> {
    s.set_nodelay(true)?;
    Command::new("python3")
        .args(["-c", include_str!("share.py"), &KBPS.to_string()])
        .arg(crate::config::dir().join("share-token"))
        .args(screen(first.as_bytes()).iter().flatten().map(u32::to_string))
        .stdin(Stdio::null())
        .stdout(OwnedFd::from(s.try_clone()?))
        .spawn()
}

fn screen(line: &[u8]) -> Option<[u32; 3]> {
    let line = std::str::from_utf8(line).ok()?.lines().next()?.strip_prefix("s ")?;
    let v: Vec<u32> = line.split(' ').map(|n| n.parse().ok()).collect::<Option<_>>()?;
    let [w, h, points] = v.try_into().ok()?;
    ((640..=4096).contains(&w) && (480..=4096).contains(&h) && (w / 3..=w).contains(&points)).then_some([w, h, points])
}

#[test]
fn viewer_screen() {
    assert_eq!(screen(b"s 3024 1900 1935\nh\n"), Some([3024, 1900, 1935]));
    for bad in ["h\n", "", "s 3024 1900\n", "s 99999 1900 1935\n", "s 3024 1900 0\n", "s 3024 1900 -1\n"] {
        assert_eq!(screen(bad.as_bytes()), None);
    }
}

fn end(mut c: Child) {
    let _ = c.kill();
    let _ = c.wait();
}
