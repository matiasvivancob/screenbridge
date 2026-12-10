//! Self-update from GitHub releases, for the PC and Linux apps (the Mac's twin is mac/Sources/Updater.swift).
//! At start and every hour: find the newest release on the channel in config.json (`update_channel`: "stable" =
//! normal releases, "testing" = pre-releases too, "off" = only when asked). If it is newer than this build, download
//! that tag's source, build it with cargo at low priority, put the new binary in place of the running one (the old
//! one stays next to it as `*.old`) and restart. Built here rather than downloaded: Linux links the distrobox's own
//! ffmpeg/SDL, and a locally built exe carries no "downloaded" mark for Defender. Steps go to update.log.
//! Never downgrades. A build made by hand says "-dev" and is replaced only by a higher version number.

use crate::config::{self, Channel};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

/// From the release tag when the updater built this binary, else VERSION + "-dev" (see build.rs).
pub const VERSION: &str = env!("SB_VERSION");
const REPO: &str = "matiasvivancob/screenbridge";
const EVERY: Duration = Duration::from_secs(3600);
const AGENT: &str = "ScreenBridge-updater";

static STATUS: Mutex<String> = Mutex::new(String::new());
static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());
static EXE: OnceLock<PathBuf> = OnceLock::new();

/// The binary this process started from. Kept from the start: once the updater renames it, the OS may report `*.old`.
pub fn exe() -> PathBuf {
    EXE.get_or_init(|| std::env::current_exe().unwrap_or_default()).clone()
}

/// The installed copy (%LOCALAPPDATA%\Programs\ScreenBridge) gets a Start menu entry if it has none. Never a
/// Startup/Run entry: Defender flagged autostart as persistence.
#[cfg(windows)]
pub fn start_menu_entry() {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{HSTRING, Interface};
    let exe = exe();
    let (Some(local), Some(roaming)) = (std::env::var_os("LOCALAPPDATA"), std::env::var_os("APPDATA")) else { return };
    let lnk = PathBuf::from(roaming).join(r"Microsoft\Windows\Start Menu\Programs\ScreenBridge.lnk");
    if !exe.starts_with(PathBuf::from(local).join(r"Programs\ScreenBridge")) || lnk.exists() {
        return;
    }
    std::thread::spawn(move || unsafe {
        _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let made = (|| -> windows::core::Result<()> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(exe.as_path()))?;
            link.SetWorkingDirectory(&HSTRING::from(exe.parent().unwrap_or(&exe)))?;
            link.cast::<IPersistFile>()?.Save(&HSTRING::from(lnk.as_path()), true)
        })();
        log(&format!("Start menu entry: {}", made.map_or_else(|e| e.to_string(), |_| "added".into())));
    });
}

/// One line for the menu: "Up to date", "Building v0.3.1…", "Update failed: …".
pub fn status_text() -> String {
    STATUS.lock().unwrap().clone()
}

/// Check now instead of waiting for the hour (menu item, channel change). Works with the channel off too.
pub fn check_now() {
    *WAKE.0.lock().unwrap() = true;
    WAKE.1.notify_one();
}

/// Starts the hourly check. `restart` runs once the new binary is in place; it must start it (or exec it).
pub fn start(restart: impl FnOnce() + Send + 'static) {
    exe();
    std::thread::spawn(move || {
        let mut failed: Option<String> = None; // a tag that failed is retried only from the menu
        let mut manual = false;
        loop {
            let channel = channel();
            if channel != Channel::Off || manual {
                match once(channel == Channel::Testing, manual, &mut failed) {
                    Ok(true) => return restart(),
                    Ok(false) => {}
                    Err(e) => set(format!("Update failed: {e}")),
                }
            }
            let g = WAKE.0.lock().unwrap();
            let (mut g, _) = WAKE.1.wait_timeout_while(g, EVERY, |now| !*now).unwrap();
            manual = std::mem::replace(&mut *g, false);
        }
    });
}

/// Read straight from config.json: Config::load() also lists monitors, which Linux may only do on the main thread.
fn channel() -> Channel {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct C {
        update_channel: Channel,
    }
    let s = std::fs::read_to_string(config::dir().join("config.json")).unwrap_or_default();
    serde_json::from_str::<C>(s.trim_start_matches('\u{feff}')).unwrap_or_default().update_channel
}

/// Ok(true): a new version is installed and the app must restart.
fn once(testing: bool, manual: bool, failed: &mut Option<String>) -> Result<bool, String> {
    set("Checking for updates…");
    let tag = match newest(testing)? {
        Some(t) if newer(&t, VERSION) => t,
        _ => {
            set(format!("Up to date ({VERSION})"));
            return Ok(false);
        }
    };
    if !manual && failed.as_deref() == Some(&tag) {
        set(format!("{tag} failed to install; Check for updates tries again"));
        return Ok(false);
    }
    *failed = Some(tag.clone());
    install(&tag)?;
    set(format!("Installed {tag}, restarting"));
    Ok(true)
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
}

/// Highest version among the latest 30 releases (by version, not by date).
fn newest(testing: bool) -> Result<Option<String>, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=30");
    let body = run(tool("curl").args(["-fsSL", "-A", AGENT, "-H", "Accept: application/vnd.github+json", &url]))?;
    let list: Vec<Release> = serde_json::from_slice(&body).map_err(|e| format!("GitHub answer: {e}"))?;
    Ok(list
        .into_iter()
        .filter(|r| !r.draft && (testing || !r.prerelease))
        .filter_map(|r| Some((parse(&r.tag_name)?, r.tag_name)))
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, t)| t))
}

/// Download, build, swap. The source goes to `<settings>/update/src`, the cargo cache to `update/target`.
fn install(tag: &str) -> Result<(), String> {
    let dir = config::dir().join("update");
    let src = dir.join("src");
    let _ = std::fs::remove_dir_all(&src);
    std::fs::create_dir_all(&src).map_err(|e| format!("{}: {e}", src.display()))?;

    set(format!("Downloading {tag}…"));
    let tgz = dir.join("src.tar.gz");
    let url = format!("https://codeload.github.com/{REPO}/tar.gz/refs/tags/{tag}");
    run(tool("curl").args(["-fsSL", "-A", AGENT, "-o"]).arg(&tgz).arg(&url))?;
    run(tool("tar").arg("-xzf").arg(&tgz).arg("--strip-components=1").arg("-C").arg(&src))?;

    set(format!("Building {tag}…"));
    let target = dir.join("target");
    let krate = src.join(if cfg!(windows) { "windows" } else { "linux" });
    if !krate.join("Cargo.toml").exists() {
        return Err(format!("{tag} has no {} app", krate.file_name().unwrap().to_string_lossy()));
    }
    run(cargo().current_dir(&krate).args(["build", "--release", "--locked"]).env("CARGO_TARGET_DIR", &target).env("SB_RELEASE_VERSION", tag.trim_start_matches('v')))?;

    let out = target.join("release");
    let exe = exe();
    replace(&out.join(if cfg!(windows) { "screenbridge.exe" } else { "screenbridge" }), &exe)?;
    #[cfg(not(windows))]
    replace(&out.join("libSDL3.so.0"), &exe.with_file_name("libSDL3.so.0"))?; // see linux/build.rs
    Ok(())
}

/// Running files can be renamed but not overwritten (Windows), so: dst -> dst.old, then copy the new one in.
fn replace(new: &Path, dst: &Path) -> Result<(), String> {
    let mut old = dst.as_os_str().to_owned();
    old.push(".old");
    let old = PathBuf::from(old);
    let _ = std::fs::remove_file(&old);
    if dst.exists() {
        std::fs::rename(dst, &old).map_err(|e| format!("can't move {} aside: {e}", dst.display()))?;
    }
    if let Err(e) = std::fs::copy(new, dst) {
        let _ = std::fs::rename(&old, dst);
        return Err(format!("can't write {}: {e}", dst.display()));
    }
    log(&format!("replaced {} (previous: {})", dst.display(), old.display()));
    Ok(())
}

/// Linux: become the new binary, same pid (systemd keeps tracking it), same arguments.
#[cfg(unix)]
pub fn reexec() {
    use std::os::unix::process::CommandExt;
    let e = Command::new(exe()).args(std::env::args_os().skip(1)).exec();
    log(&format!("restart failed: {e}"));
    std::process::exit(1); // systemd (Restart=) or the user starts it again
}

/// Windows' own curl/tar: a Git-for-Windows GNU tar earlier in PATH reads "C:\…" as a remote host.
fn tool(name: &str) -> Command {
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
        hidden(Command::new(root.join("System32").join(format!("{name}.exe"))))
    } else {
        Command::new(name)
    }
}

/// rustup's cargo, also when started from a service or a shortcut whose PATH lacks ~/.cargo/bin. Low priority.
fn cargo() -> Command {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_default();
    let path = home.join(".cargo").join("bin").join(if cfg!(windows) { "cargo.exe" } else { "cargo" });
    let cargo = if path.exists() { path.into_os_string() } else { "cargo".into() };
    if cfg!(windows) {
        hidden(Command::new(cargo))
    } else {
        let mut c = Command::new("nice");
        c.args(["-n", "10"]).arg(cargo);
        c
    }
}

/// No console window flashing up, and below-normal priority so the viewer and the KVM keep up during a build.
#[cfg_attr(not(windows), allow(unused_mut))]
fn hidden(mut c: Command) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        c.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }
    c
}

/// Runs to the end; stdout on success. On failure the whole stderr goes to update.log, its last line to the menu.
fn run(c: &mut Command) -> Result<Vec<u8>, String> {
    let name = Path::new(c.get_program()).file_name().unwrap_or_default().to_string_lossy().into_owned();
    let name = if name == "nice" { "cargo".into() } else { name };
    let o = c.stdin(std::process::Stdio::null()).output().map_err(|e| format!("{name}: {e}"))?;
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr);
        log(&format!("{name} failed ({}):\n{}", o.status, err.trim_end()));
        let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
        return Err(format!("{name}: {last}"));
    }
    Ok(o.stdout)
}

fn set(s: impl Into<String>) {
    let s = s.into();
    log(&s);
    *STATUS.lock().unwrap() = s;
}

/// update.log next to the settings (UTC time), kept under ~1 MB.
fn log(msg: &str) {
    use std::io::Write;
    let s = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let line = format!("{:02}:{:02}:{:02}Z {VERSION} {msg}\n", s / 3600 % 24, s / 60 % 60, s % 60);
    let p = config::dir().join("update.log");
    if std::fs::metadata(&p).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let _ = std::fs::rename(&p, config::dir().join("update.log.old"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Semver order: numbers, then a pre-release ("-beta.2") below the release, then its parts (numbers below words).
#[derive(PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Version {
    nums: [u64; 3],
    release: bool,
    pre: Vec<Part>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Part {
    Num(u64),
    Word(String),
}

/// "v1.2.3", "1.2.3-beta.2". A trailing "-dev" (built by hand) counts as the version it was built from.
fn parse(s: &str) -> Option<Version> {
    let s = s.trim().trim_start_matches('v');
    let s = s.strip_suffix("-dev").unwrap_or(s);
    let (core, pre) = s.split_once('-').map_or((s, None), |(c, p)| (c, Some(p)));
    let mut it = core.split('.');
    let mut nums = [0; 3];
    for n in &mut nums {
        *n = it.next()?.parse().ok()?;
    }
    if it.next().is_some() {
        return None;
    }
    let pre: Vec<Part> = pre.map(|p| p.split('.').map(|x| x.parse().map_or_else(|_| Part::Word(x.into()), Part::Num)).collect()).unwrap_or_default();
    Some(Version { nums, release: pre.is_empty(), pre })
}

/// Is `tag` newer than `current`? An unreadable current version counts as oldest.
fn newer(tag: &str, current: &str) -> bool {
    match (parse(tag), parse(current)) {
        (Some(t), Some(c)) => t > c,
        (Some(_), None) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order() {
        assert!(newer("v0.3.0", "0.2.0"));
        assert!(!newer("v0.2.0", "0.2.0"));
        assert!(!newer("v0.2.0", "0.3.0-dev"));
        assert!(!newer("v0.3.0", "0.3.0-dev")); // a hand build is not replaced by the same version
        assert!(newer("v0.3.1", "0.3.0-dev"));
        assert!(newer("v0.4.0-beta.1", "0.3.9"));
        assert!(newer("v0.4.0", "0.4.0-beta.3"));
        assert!(newer("v0.4.0-beta.10", "0.4.0-beta.9"));
        assert!(newer("v0.4.0-rc.1", "0.4.0-beta.9"));
        assert!(newer("v1.0.0", "garbage"));
        assert!(!newer("latest", "0.1.0"));
    }
}
