//! Settings shared by the tray app and the settings window, stored as JSON in %APPDATA%\ScreenBridge.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use windows::Win32::Foundation::{LPARAM, RECT};
#[cfg(windows)]
use windows::Win32::Graphics::Gdi::*;
#[cfg(windows)]
use windows::core::BOOL;

#[cfg(not(windows))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

pub const CONTROL_PORT: u16 = 47800;
pub const DISCOVERY_PORT: u16 = 47801;
pub const FIRST_VIDEO_PORT: u16 = 47810;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Config {
    /// Random id this PC presents to the Mac; the Mac remembers which ids the user allowed.
    pub pc_id: String,
    /// Preferred Mac by announced name. Empty = the first Mac found.
    pub mac_name: String,
    /// Sharing goes to this Linux machine (its announced id, machines.json) instead of the Mac. Empty = the Mac.
    pub linux_client: String,
    /// Linux machines (ids) whose own screens go off while they show here; back on when sharing stops.
    pub blank_screen: Vec<String>,
    /// Manual "host" or "host:port", used instead of discovery when set (other subnets, VPNs).
    pub mac_address: String,
    pub displays: Vec<DisplayCfg>,
    pub codec: Codec,
    pub mbps: u32,
    pub fps: u32,
    pub speed: bool,
    pub low_latency_rc: bool,
    pub cursor_overlay: bool,
    /// Which GitHub releases this machine installs by itself (update.rs).
    pub update_channel: Channel,
    /// Experimental switches (settings window, Experimental page): key -> value; absent = default. See `EXPERIMENTS`.
    pub experimental: BTreeMap<String, serde_json::Value>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    /// Normal releases only.
    #[default]
    Stable,
    /// Pre-releases too.
    Testing,
    /// Only when asked from the menu.
    Off,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct DisplayCfg {
    pub enabled: bool,
    /// Virtual display size on the Mac, in pixels.
    pub width: u32,
    pub height: u32,
    /// The monitor the viewer opens on: its hardware path (`Monitor::device`). Older configs hold `\\.\DISPLAYn`.
    pub monitor: String,
    pub fullscreen: bool,
    /// Turn this display on whenever the link to the Mac comes up.
    pub auto_on: bool,
    /// Stream settings for this display only; None uses the global one.
    pub fps: Option<u32>,
    pub mbps: Option<u32>,
    pub codec: Option<Codec>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    H264,
    Hevc,
    Av1,
    Vp9,
}

impl Codec {
    /// From the id in the video packet header (flags bits 1-3).
    pub fn from_id(id: u8) -> Codec {
        match id {
            1 => Codec::Hevc,
            2 => Codec::Av1,
            3 => Codec::Vp9,
            _ => Codec::H264,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Codec::H264 => "H.264",
            Codec::Hevc => "HEVC",
            Codec::Av1 => "AV1",
            Codec::Vp9 => "VP9",
        }
    }

    /// Name in the TCP `add` message.
    pub fn json(self) -> &'static str {
        match self {
            Codec::H264 => "h264",
            Codec::Hevc => "hevc",
            Codec::Av1 => "av1",
            Codec::Vp9 => "vp9",
        }
    }

    /// Message on the UDP back channel.
    pub fn wire(self) -> &'static str {
        match self {
            Codec::H264 => "C264",
            Codec::Hevc => "C265",
            Codec::Av1 => "CAV1",
            Codec::Vp9 => "CVP9",
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            pc_id: new_id(),
            mac_name: String::new(),
            linux_client: String::new(),
            blank_screen: Vec::new(),
            mac_address: String::new(),
            // One virtual display per PC monitor, at that monitor's resolution.
            displays: monitors()
                .into_iter()
                .map(|m| DisplayCfg { enabled: true, width: m.width(), height: m.height(), monitor: m.device, fullscreen: true, auto_on: false, fps: None, mbps: None, codec: None })
                .collect(),
            codec: Codec::H264,
            mbps: 30,
            fps: 60,
            speed: false,
            low_latency_rc: false, // ~7 ms vs 9.5 ms Mac encode (STATUS 2026-11-15)
            cursor_overlay: true,
            update_channel: Channel::Stable,
            experimental: BTreeMap::new(),
        }
    }
}

impl Default for DisplayCfg {
    fn default() -> Self {
        DisplayCfg { enabled: true, width: 1920, height: 1080, monitor: String::new(), fullscreen: true, auto_on: false, fps: None, mbps: None, codec: None }
    }
}

/// Where settings live. Portable mode: a `portable.txt` next to the exe keeps everything in `data\` beside it
/// (so the folder can be moved or run from a USB stick); otherwise %APPDATA%\ScreenBridge
/// (Linux: ~/.config/ScreenBridge).
pub fn dir() -> PathBuf {
    let portable = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())).filter(|p| p.join("portable.txt").exists());
    let d = match portable {
        Some(p) => p.join("data"),
        None if cfg!(windows) => PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("ScreenBridge"),
        None => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config/ScreenBridge"),
    };
    let _ = std::fs::create_dir_all(&d);
    d
}

impl Config {
    /// Loads the config, creating (and saving) defaults on first run.
    pub fn load() -> Config {
        let path = dir().join("config.json");
        match read_settings::<Config>(&path) {
            Read::Good(mut c) => {
                // Older configs name monitors `\\.\DISPLAYn`; switch them to the stable path while the names still match.
                let monitors = monitors();
                let mut migrated = false;
                for d in c.displays.iter_mut().filter(|d| d.monitor.starts_with("\\\\.\\")) {
                    if let Some(m) = monitors.iter().find(|m| m.name == d.monitor && m.device != m.name) {
                        d.monitor = m.device.clone();
                        migrated = true;
                    }
                }
                if migrated {
                    let _ = c.save();
                }
                if c.pc_id.is_empty() {
                    c.pc_id = new_id();
                    let _ = c.save();
                }
                c
            }
            Read::Missing => {
                let c = Config::default();
                let _ = c.save();
                c
            }
            Read::Unreadable => Config::default(),
        }
    }

    /// (codec, Mbps, fps) for a display: its own setting, else the global one.
    pub fn stream(&self, id: usize) -> (Codec, u32, u32) {
        let d = self.displays.get(id);
        (d.and_then(|d| d.codec).unwrap_or(self.codec), d.and_then(|d| d.mbps).unwrap_or(self.mbps), d.and_then(|d| d.fps).unwrap_or(self.fps))
    }

    pub fn save(&self) -> std::io::Result<()> {
        write_atomic(&dir().join("config.json"), &serde_json::to_string_pretty(self).unwrap())
    }
}

/// One experimental switch: off (at its default) unless the user changes it on the Experimental page. Every one here
/// is a Mac setting: viewers send it as `E<key>=<value>` on the video back channel (docs/PROTOCOL.md "Experimental").
/// New ideas get a key here, at a default that keeps today's behaviour.
pub struct Experiment {
    pub key: &'static str,
    pub title: &'static str,
    pub help: &'static str,
    /// None: no fixed default (the Mac follows another setting).
    pub default: Option<i64>,
    pub min: i64,
    pub max: i64,
    /// Named choices; empty = a number with `unit`.
    pub choices: &'static [(i64, &'static str)],
    pub unit: &'static str,
}

const ON_OFF: &[(i64, &str)] = &[(0, "Off"), (1, "On")];

pub const EXPERIMENTS: [Experiment; 10] = [
    Experiment { key: "enc.ltr", title: "Long-term reference recovery", help: "After a lost packet the Mac sends a small repair picture instead of a whole new one. Turns on Apple's low-latency encoder (a bit slower). Changing it restarts the Mac's encoder.", default: Some(0), min: 0, max: 1, choices: ON_OFF, unit: "" },
    Experiment { key: "enc.sendq", title: "Encoder send queue", help: "The Mac's encoder hands each picture to a separate sender and goes straight on to the next one. Changing it restarts the Mac's encoder.", default: Some(1), min: 0, max: 1, choices: ON_OFF, unit: "" },
    Experiment { key: "enc.color", title: "Matched colour tags", help: "The Mac captures in the colours this PC expects, so its encoder has nothing to convert. Changing it restarts the Mac's capture colours and encoder.", default: Some(1), min: 0, max: 1, choices: ON_OFF, unit: "" },
    Experiment { key: "enc.refine", title: "Still-picture refinement passes", help: "After motion stops, the Mac re-sends the still picture this many times to sharpen it.", default: Some(1), min: 0, max: 2, choices: &[(0, "Off"), (1, "1 pass"), (2, "2 passes")], unit: "" },
    Experiment { key: "enc.refine.yield", title: "Refinement yields to busy displays", help: "A sharpening pass waits (up to 1 s) while another display is showing motion.", default: Some(1), min: 0, max: 1, choices: ON_OFF, unit: "" },
    Experiment { key: "cap.away", title: "Side-screen slowdown delay", help: "How long the pointer must be away from a display before it drops to the side-screen frame rate.", default: Some(500), min: 0, max: 60000, choices: &[], unit: " ms" },
    Experiment { key: "cap.inactive", title: "Side-screen frame rate", help: "Frame rate of a display the pointer has left (0 = never slow down).", default: Some(30), min: 0, max: 120, choices: &[], unit: " fps" },
    Experiment { key: "net.fec", title: "FEC parity", help: "One repair packet per this many video packets, so a single lost packet is rebuilt here (0 = none; lower = more repair data).", default: Some(20), min: 0, max: 1000, choices: &[], unit: " packets" },
    Experiment { key: "enc.llrc", title: "Low-latency rate control", help: "Forces Apple's low-latency rate control on or off, whatever the Displays page says. Changing it restarts the Mac's encoder.", default: None, min: 0, max: 1, choices: ON_OFF, unit: "" },
    Experiment { key: "display.native_off", title: "Turn off the Mac's own displays", help: "While this PC shows a Mac desktop, keep only ScreenBridge displays on. The Mac's displays come back when you stop sharing or minimize all viewers.", default: Some(0), min: 0, max: 1, choices: ON_OFF, unit: "" },
];

impl Experiment {
    /// The user's value from the `experimental` map, if set and valid (a number or bool in range).
    pub fn get(&self, map: &BTreeMap<String, serde_json::Value>) -> Option<i64> {
        let v = map.get(self.key)?;
        let n = v.as_i64().or_else(|| v.as_bool().map(i64::from))?;
        (self.min..=self.max).contains(&n).then_some(n)
    }

    /// Stores `v`; the default (or None) removes the key. On/off switches are stored as true/false.
    pub fn set(&self, map: &mut BTreeMap<String, serde_json::Value>, v: Option<i64>) {
        match v.filter(|v| Some(*v) != self.default) {
            Some(v) if self.choices == ON_OFF => map.insert(self.key.into(), (v != 0).into()),
            Some(v) => map.insert(self.key.into(), v.clamp(self.min, self.max).into()),
            None => map.remove(self.key),
        };
    }
}

/// Back-channel messages for the Mac: `E<key>=<value>` for each switch the user set, `E<key>=` for the rest (the Mac
/// drops any override it holds and uses its own pref or default). Unknown keys and bad values in the map are left out.
pub fn experimental_messages(map: &BTreeMap<String, serde_json::Value>) -> Vec<String> {
    EXPERIMENTS.iter().map(|e| format!("E{}={}", e.key, e.get(map).map_or(String::new(), |v| v.to_string()))).collect()
}

/// Macs heard on the network, written by the tray app and read by the settings window.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DiscoveredMac {
    pub name: String,
    pub address: String, // "ip:port"
    pub last_seen: u64,  // unix seconds
}

pub fn load_discovered() -> Vec<DiscoveredMac> {
    std::fs::read_to_string(dir().join("discovered.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn save_discovered(macs: &[DiscoveredMac]) {
    let _ = write_atomic(&dir().join("discovered.json"), &serde_json::to_string_pretty(macs).unwrap());
}

/// Linux machines (Steam Deck, ...) heard on the network ("target" announcements, docs/PROTOCOL.md), written by the
/// tray app and read by the KVM and the settings window.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct Machine {
    pub id: String,
    pub name: String,
    pub ip: String,
    /// KVM port (keyboard and mouse); 0 = not offered.
    pub input: u16,
    /// Extra-monitor stream port; 0 = not offered.
    pub screen: u16,
    pub last_seen: u64, // unix seconds
}

pub fn load_machines() -> Vec<Machine> {
    std::fs::read_to_string(dir().join("machines.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn save_machines(m: &[Machine]) {
    let _ = write_atomic(&dir().join("machines.json"), &serde_json::to_string_pretty(m).unwrap());
}

/// Drops entries an announcement under a newer id with the same name replaced (an older version's id), so lists don't
/// show the machine twice. Settings that named the old id (client, screen off, kvm.json Machines) are NOT moved to the
/// new one: a name or IP can belong to a different machine (DHCP reuse), and only the id says which machine it is.
/// kvm.json still gets names and addresses refreshed by id. True if any entry went.
pub fn merge_machines(m: &mut Vec<Machine>) -> bool {
    let gone = replaced(m);
    m.retain(|x| !gone.iter().any(|(old, _)| *old == x.id));
    let path = dir().join("kvm.json");
    if let Some(mut k) = std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        && let Some(list) = k["machines"].as_array_mut()
        && fix_targets(list, m, &[])
    {
        let _ = write_atomic(&path, &serde_json::to_string_pretty(&k).unwrap());
    }
    !gone.is_empty()
}

/// kvm.json `machines`: follow renamed ids, give an id-less entry (an old `deck` setting, kept by IP) the id of the
/// machine heard at that IP, refresh names, and keep one entry per id (an empty hotkey takes the other entry's).
/// True if the list changed.
pub fn fix_targets(list: &mut Vec<serde_json::Value>, m: &[Machine], renames: &[(String, String)]) -> bool {
    let before = list.clone();
    for t in list.iter_mut() {
        let id = t["id"].as_str().unwrap_or("").to_string();
        let new = if let Some((_, new)) = renames.iter().find(|(old, _)| *old == id) {
            Some(new.clone())
        } else if id.is_empty() {
            let addr = t["address"].as_str().unwrap_or("");
            m.iter().filter(|x| !addr.is_empty() && x.ip == addr).max_by_key(|x| x.last_seen).map(|x| x.id.clone())
        } else {
            None
        };
        if let Some(new) = new {
            t["id"] = new.into();
        }
        let id = t["id"].as_str().unwrap_or("").to_string();
        if let Some(x) = m.iter().find(|x| !id.is_empty() && x.id == id) {
            t["name"] = x.name.clone().into();
            t["address"] = x.ip.clone().into();
        }
    }
    let mut out: Vec<serde_json::Value> = Vec::new();
    for t in list.drain(..) {
        let id = t["id"].as_str().unwrap_or("").to_string();
        match out.iter_mut().find(|o| !id.is_empty() && o["id"] == id.as_str()) {
            Some(o) => {
                if o["hotkey"].as_str().unwrap_or("").is_empty() && !t["hotkey"].as_str().unwrap_or("").is_empty() {
                    o["hotkey"] = t["hotkey"].clone();
                }
            }
            None => out.push(t),
        }
    }
    *list = out;
    *list != before
}

/// machines.json without the entries a newer id under the same name replaced (for lists; the tray merges the file).
pub fn current_machines() -> Vec<Machine> {
    let mut m = load_machines();
    let gone = replaced(&m);
    m.retain(|x| !gone.iter().any(|(old, _)| *old == x.id));
    m
}

/// (old id, the id that replaced it), for `merge_machines`.
fn replaced(m: &[Machine]) -> Vec<(String, String)> {
    m.iter()
        .filter_map(|x| {
            let newer = m.iter().filter(|y| y.id != x.id && y.name == x.name && y.last_seen >= x.last_seen + 30);
            newer.max_by_key(|y| y.last_seen).map(|y| (x.id.clone(), y.id.clone()))
        })
        .collect()
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[derive(Clone, Debug)]
pub struct Monitor {
    /// Stable hardware path; `\\.\DISPLAYn` names get renumbered by Windows after sleep or reconnects.
    pub device: String,
    pub name: String,
    /// Model name from the monitor's EDID (e.g. "LG ULTRAGEAR"); the device path's model code if it has none.
    pub friendly: String,
    pub rect: RECT,
    pub primary: bool,
}

impl Monitor {
    pub fn width(&self) -> u32 {
        (self.rect.right - self.rect.left) as u32
    }
    pub fn height(&self) -> u32 {
        (self.rect.bottom - self.rect.top) as u32
    }
    pub fn label(&self, index: usize) -> String {
        format!("{}: {}x{}{}", index + 1, self.width(), self.height(), if self.primary { " (primary)" } else { "" })
    }
}

/// Model name from the monitor's EDID (display descriptor 0xFC), read from the registry via the device-interface path.
#[cfg(windows)]
fn edid_name(device: &str) -> Option<String> {
    use windows::Win32::System::Registry::*;
    let mut p = device.split('#');
    let (_, model, inst) = (p.next()?, p.next()?, p.next()?);
    let sub = windows::core::HSTRING::from(format!("SYSTEM\\CurrentControlSet\\Enum\\DISPLAY\\{model}\\{inst}\\Device Parameters"));
    let mut buf = [0u8; 512];
    let mut n = buf.len() as u32;
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, &sub, windows::core::w!("EDID"), RRF_RT_REG_BINARY, None, Some(buf.as_mut_ptr().cast()), Some(&mut n)) };
    let e = buf.get(..n as usize).filter(|_| r.0 == 0)?;
    let name = (54..=108).step_by(18).find_map(|i| {
        let d = e.get(i..i + 18)?;
        (d[..4] == [0, 0, 0, 0xFC]).then(|| String::from_utf8_lossy(&d[5..]).split('\n').next().unwrap_or("").trim().to_string())
    });
    name.filter(|s| !s.is_empty()).or_else(|| Some(model.to_string()))
}

/// PC monitors in physical pixels (call after the process is per-monitor DPI aware).
#[cfg(windows)]
pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(m, &mut mi as *mut _ as *mut MONITORINFO) }.as_bool() {
            let v = unsafe { &mut *(out.0 as *mut Vec<Monitor>) };
            let n = mi.szDevice.iter().position(|&c| c == 0).unwrap_or(mi.szDevice.len());
            let name = String::from_utf16_lossy(&mi.szDevice[..n]);
            let mut dd = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
            let ok = unsafe { EnumDisplayDevicesW(windows::core::PCWSTR(mi.szDevice.as_ptr()), 0, &mut dd, windows::Win32::UI::WindowsAndMessaging::EDD_GET_DEVICE_INTERFACE_NAME) }.as_bool();
            let id = String::from_utf16_lossy(&dd.DeviceID[..dd.DeviceID.iter().position(|&c| c == 0).unwrap_or(0)]);
            let device = if ok && !id.is_empty() { id } else { name.clone() };
            let friendly = edid_name(&device).unwrap_or_default();
            v.push(Monitor { device, name, friendly, rect: mi.monitorInfo.rcMonitor, primary: mi.monitorInfo.dwFlags & 1 != 0 });
        }
        true.into()
    }
    let mut v: Vec<Monitor> = Vec::new();
    unsafe { _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut v as *mut _ as isize)) };
    v.sort_by_key(|m| (m.rect.left, m.rect.top)); // left-to-right, like the physical desk
    v
}

#[cfg(not(windows))]
pub use crate::viewer::monitors;

/// Frame rate for a display: `fps` 0 = auto, 120 on a monitor refreshing at 119 Hz or more (the Mac streams 60 or 120).
pub fn resolve_fps(fps: u32, monitor_name: &str) -> u32 {
    match fps {
        0 if refresh_hz(monitor_name) >= 119 => 120,
        0 => 60,
        f => f,
    }
}

/// Current refresh rate of a monitor by its GDI name (`Monitor::name`, `\\.\DISPLAYn`); 0 if unknown.
#[cfg(windows)]
pub fn refresh_hz(name: &str) -> u32 {
    use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
    let mut dm = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    let ok = unsafe { EnumDisplaySettingsW(&windows::core::HSTRING::from(name), ENUM_CURRENT_SETTINGS, &mut dm) }.as_bool();
    if ok { dm.dmDisplayFrequency } else { 0 }
}

#[cfg(not(windows))]
pub fn refresh_hz(_: &str) -> u32 {
    0
}

/// Linux: from /etc/machine-id (a distrobox sees the host's), so the machine keeps one id even if its config.json is
/// replaced or never saved (the server announced a new id at every start and the PC listed it 7 times).
#[cfg(not(windows))]
fn new_id() -> String {
    let Ok(m) = std::fs::read_to_string("/etc/machine-id") else { return random_id() };
    // FNV-1a, twice with different seeds: stable across builds, and the machine-id itself isn't sent anywhere.
    let fnv = |seed: u64| ("screenbridge:".bytes().chain(m.trim().bytes())).fold(seed, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    format!("{:016x}{:016x}", fnv(0xcbf29ce484222325), fnv(0x84222325cbf29ce4))
}

#[cfg(windows)]
fn new_id() -> String {
    random_id()
}

fn random_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    // RandomState is seeded from the OS RNG; two draws give 128 random bits.
    let a = std::collections::hash_map::RandomState::new().build_hasher().finish();
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(a);
    format!("{:016x}{:016x}", a, h.finish())
}

/// What a settings file held.
pub enum Read<T> {
    Good(T),
    /// No file, or nothing usable in it (then it is kept as `*.bad`): write the defaults.
    Missing,
    /// It is there but can't be opened now (locked by a backup or an antivirus): never replace it with defaults.
    Unreadable,
}

/// Reads a JSON settings file. A value this version doesn't understand (an edit by hand, a newer version's file) goes
/// back to its default by itself; the others stay, and the original is kept as `<name>.bad`.
pub fn read_settings<T: Default + Serialize + serde::de::DeserializeOwned>(p: &Path) -> Read<T> {
    let mut tries = 0;
    let s = loop {
        match std::fs::read_to_string(p) {
            Ok(s) => break s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Read::Missing,
            Err(_) if tries < 5 => tries += 1,
            Err(_) => return Read::Unreadable,
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let s = s.trim_start_matches('\u{feff}'); // older Notepad and some scripts write a UTF-8 BOM
    if let Ok(t) = serde_json::from_str(s) {
        return Read::Good(t);
    }
    let _ = std::fs::copy(p, with_suffix(p, ".bad"));
    let Ok(serde_json::Value::Object(old)) = serde_json::from_str(s) else { return Read::Missing };
    let mut good = serde_json::to_value(T::default()).unwrap();
    for (k, v) in old {
        let mut with = good.clone();
        with[&k] = v;
        if T::deserialize(&with).is_ok() {
            good = with;
        }
    }
    serde_json::from_value(good).map_or(Read::Missing, Read::Good)
}

fn with_suffix(p: &Path, s: &str) -> PathBuf {
    let mut n = p.as_os_str().to_owned();
    n.push(s);
    n.into()
}

/// Whole file or nothing, for readers in other processes too. The temporary name is per process: the tray and the
/// settings window write the same files.
pub fn write_atomic(p: &Path, s: &str) -> std::io::Result<()> {
    let tmp = with_suffix(p, &format!(".{}.tmp", std::process::id()));
    std::fs::write(&tmp, s)?;
    std::fs::rename(&tmp, p).inspect_err(|_| _ = std::fs::remove_file(&tmp))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize, Deserialize, Default, PartialEq, Debug)]
    #[serde(default)]
    struct Two {
        id: String,
        codec: Codec2,
    }
    #[derive(Serialize, Deserialize, Default, PartialEq, Debug)]
    enum Codec2 {
        #[default]
        H264,
        Hevc,
    }

    #[test]
    fn settings_survive_bad_files() {
        let d = std::env::temp_dir().join(format!("sb-config-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("c.json");
        assert!(matches!(read_settings::<Two>(&p), Read::Missing));
        write_atomic(&p, "\u{feff}{\"id\":\"a\",\"codec\":\"Hevc\"}").unwrap();
        assert!(matches!(read_settings::<Two>(&p), Read::Good(Two { id, codec: Codec2::Hevc }) if id == "a"));
        // One value this version doesn't know: only that one goes back to its default, and the file is kept aside.
        write_atomic(&p, r#"{"id":"a","codec":"New"}"#).unwrap();
        assert!(matches!(read_settings::<Two>(&p), Read::Good(Two { id, codec: Codec2::H264 }) if id == "a"));
        assert_eq!(std::fs::read_to_string(d.join("c.json.bad")).unwrap(), r#"{"id":"a","codec":"New"}"#);
        // Not JSON at all: kept aside too.
        write_atomic(&p, "{\"id\":").unwrap();
        assert!(matches!(read_settings::<Two>(&p), Read::Missing));
        assert_eq!(std::fs::read_to_string(d.join("c.json.bad")).unwrap(), "{\"id\":");
        // There but unreadable: never replaced with defaults.
        std::fs::remove_file(&p).unwrap();
        std::fs::create_dir(&p).unwrap();
        assert!(matches!(read_settings::<Two>(&p), Read::Unreadable));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn fix_targets_folds_old_deck_and_renames() {
        let m = |id: &str, name: &str, ip: &str, last_seen| Machine { id: id.into(), name: name.into(), ip: ip.into(), input: 1, screen: 1, last_seen };
        let machines = vec![m("deck1", "Steam Deck", "192.168.1.110", 100), m("srv-new", "Brellias-Server", "192.168.1.104", 200)];
        let mut list: Vec<serde_json::Value> = serde_json::from_str(
            r#"[{"id":"","name":"Steam Deck","address":"192.168.1.110","hotkey":"Ctrl+Shift+Alt+End"},
                {"id":"deck1","name":"bazzite","address":"192.168.1.110","hotkey":""},
                {"id":"srv-old","name":"Brellias-Server","address":"192.168.1.104","hotkey":""}]"#,
        )
        .unwrap();
        assert!(fix_targets(&mut list, &machines, &[("srv-old".into(), "srv-new".into())]));
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["id"], "deck1");
        assert_eq!(list[0]["name"], "Steam Deck");
        assert_eq!(list[0]["hotkey"], "Ctrl+Shift+Alt+End");
        assert_eq!(list[1]["id"], "srv-new");
        assert!(!fix_targets(&mut list, &machines, &[]));
    }

    #[test]
    fn a_reused_ip_is_not_the_same_machine() {
        let m = |id: &str, name: &str, ip: &str, last_seen| Machine { id: id.into(), name: name.into(), ip: ip.into(), input: 1, screen: 1, last_seen };
        // The Deck went away and the server got its address: both stay, as two machines.
        let list = vec![m("deck1", "Steam Deck", "192.168.1.110", 100), m("srv", "brellias-server", "192.168.1.110", 500)];
        assert!(replaced(&list).is_empty());
        // Same name, newer id (an older version's id): the old entry is hidden from lists.
        let list = vec![m("old", "Steam Deck", "192.168.1.110", 100), m("new", "Steam Deck", "192.168.1.111", 500)];
        assert_eq!(replaced(&list), vec![("old".to_string(), "new".to_string())]);
    }

    #[test]
    fn experimental_map() {
        let old: Config = serde_json::from_str("{}").unwrap();
        assert!(old.experimental.is_empty());
        let msgs = experimental_messages(&old.experimental);
        assert_eq!(msgs.len(), EXPERIMENTS.len());
        assert!(msgs.iter().all(|m| m.ends_with('=') && m.len() < 64));
        let c: Config = serde_json::from_str(r#"{"experimental":{"enc.ltr":true,"enc.refine":2,"cap.away":99999,"net.fec":"x","bogus":1}}"#).unwrap();
        let msgs = experimental_messages(&c.experimental);
        assert!(msgs.contains(&"Eenc.ltr=1".to_string()));
        assert!(msgs.contains(&"Eenc.refine=2".to_string()));
        assert!(msgs.contains(&"Ecap.away=".to_string())); // out of range
        assert!(msgs.contains(&"Enet.fec=".to_string())); // not a number
        assert!(!msgs.iter().any(|m| m.contains("bogus")));
        let mut map = BTreeMap::new();
        let ltr = &EXPERIMENTS[0];
        ltr.set(&mut map, Some(1));
        assert_eq!(map["enc.ltr"], serde_json::Value::Bool(true));
        ltr.set(&mut map, Some(0)); // back to the default: removed
        assert!(map.is_empty());
        let llrc = EXPERIMENTS.iter().find(|e| e.key == "enc.llrc").unwrap();
        llrc.set(&mut map, Some(0)); // no fixed default: "off" is kept
        assert_eq!(llrc.get(&map), Some(0));
        llrc.set(&mut map, None);
        assert!(map.is_empty());
    }

    #[test]
    fn cursor_overlay_defaults_on_in_existing_configs() {
        let old: Config = serde_json::from_str("{}").unwrap();
        assert!(old.cursor_overlay);
        let off: Config = serde_json::from_str(r#"{"cursor_overlay":false}"#).unwrap();
        assert!(!off.cursor_overlay);
    }

    #[test]
    fn one_machine_per_name() {
        let m = |id: &str, name: &str, ip: &str, last_seen| Machine { id: id.into(), name: name.into(), ip: ip.into(), input: 1, screen: 1, last_seen };
        let list = [
            m("old1", "Brellias-Server", "192.168.1.95", 100),
            m("deck", "Steam Deck", "192.168.1.110", 1000),
            m("old2", "Brellias-Server", "192.168.1.104", 500),
            m("new", "Brellias-Server", "192.168.1.104", 1000),
            m("byip", "bazzite", "192.168.1.110", 900), // same IP, other name: another machine (DHCP reuse)
            m("twin", "Brellias-Server", "192.168.1.120", 990), // both on now: two machines with one name stay
        ];
        let r = replaced(&list);
        let to = |old: &str| r.iter().find(|(o, _)| o == old).map(|(_, n)| n.as_str());
        assert_eq!((to("old1"), to("old2"), to("byip")), (Some("new"), Some("new"), None));
        assert_eq!((to("new"), to("deck"), to("twin")), (None, None, None));
    }
}
