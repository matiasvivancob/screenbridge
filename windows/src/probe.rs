//! Latency probe and per-second video statistics for one viewer. Shared by windows/src/viewer.rs and
//! linux/src/viewer.rs; std only, so `rustc --test` runs its tests anywhere.
//!
//! Probe (docs/PROTOCOL.md "Latency probe"): after a frame's last chunk the Mac sends a side-channel packet (kind
//! 0x03) with its capture and encode times. Once that frame has also been presented here, the viewer answers on the
//! back channel with `T<frame_id> <t_capture_us> <t_encoded_us> <rx_us> <dec_us> <pres_us>`: PC microseconds from the
//! first chunk's arrival to the last chunk's arrival, to the decoded picture, to Present() returning. A Mac that never
//! sends 0x03 gets nothing.
//!
//! Statistics: counters always (a few integer adds per frame); timing samples only while `bench` is on.

use std::time::{Duration, Instant};

/// Frames remembered for the probe. Slot = id % SLOTS; older than MAX_AGE counts as gone.
const SLOTS: usize = 256;
const MAX_AGE: Duration = Duration::from_secs(1);
/// Gaps longer than this between frames are an unchanged screen (the Mac sends nothing), not jitter.
const IDLE: Duration = Duration::from_millis(250);

#[derive(Clone, Copy)]
struct Entry {
    id: u32,
    first: Instant,
    done: Option<Instant>,
    decoded: Option<Instant>,
    presented: Option<Instant>,
    mac: Option<(u64, u64)>,
    sent: bool,
}

#[derive(Default)]
struct Samples {
    rx: Vec<u32>,      // first chunk -> last chunk, µs
    dec: Vec<u32>,     // last chunk -> decoded
    pres: Vec<u32>,    // decoded -> Present() returned
    total: Vec<u32>,   // first chunk -> Present() returned
    arrival: Vec<u32>, // first chunk -> next frame's first chunk
    cadence: Vec<u32>, // video present -> next video present
    scan: Vec<i32>,    // Present() returned -> on screen (Windows frame statistics; may be negative with tearing)
}

#[derive(Default, Clone, Copy)]
struct Counts {
    started: u32,
    received: u32,
    decoded: u32,
    presented: u32,
    dropped: u32,
    keyframes: u32,
    key_requests: u32,
    stalls: u32,
    cursor_presents: u32,
    cursor_skipped: u32,
    replies: u32,
    bytes: u64,
    recovered: u32,
    refreshes: u32,
    refresh_requests: u32,
}

pub struct Probe {
    slots: Vec<Option<Entry>>,
    bench: bool,
    n: Counts,
    s: Samples,
    last_first: Option<Instant>,
    last_present: Option<Instant>,
    since: Instant,
}

/// Parses a kind-0x03 payload (starting at the kind byte): capture and encode times, Mac clock, µs.
pub fn parse_mac(payload: &[u8]) -> Option<(u64, u64)> {
    if payload.len() < 17 || payload[0] != 0x03 {
        return None;
    }
    let u = |i: usize| u64::from_be_bytes(payload[i..i + 8].try_into().unwrap());
    Some((u(1), u(9)))
}

fn us(from: Instant, to: Instant) -> u64 {
    to.saturating_duration_since(from).as_micros() as u64
}

impl Default for Probe {
    fn default() -> Self {
        Self::new()
    }
}

impl Probe {
    pub fn new() -> Self {
        Probe { slots: vec![None; SLOTS], bench: false, n: Counts::default(), s: Samples::default(), last_first: None, last_present: None, since: Instant::now() }
    }

    /// Timing samples are kept only while this is on (the bench.txt switch).
    pub fn set_bench(&mut self, on: bool) {
        self.bench = on;
    }

    pub fn bench(&self) -> bool {
        self.bench
    }

    fn entry(&mut self, id: u32, now: Instant) -> Option<&mut Entry> {
        self.slots[id as usize % SLOTS].as_mut().filter(|e| e.id == id && now.saturating_duration_since(e.first) < MAX_AGE)
    }

    pub fn bytes(&mut self, n: usize) {
        self.n.bytes += n as u64;
    }

    /// The first chunk of frame `id` arrived at `at`.
    pub fn first(&mut self, id: u32, at: Instant) {
        self.n.started += 1;
        if self.bench && let Some(prev) = self.last_first {
            let gap = at.saturating_duration_since(prev);
            if gap < IDLE {
                self.s.arrival.push(gap.as_micros() as u32);
            }
        }
        self.last_first = Some(at);
        self.slots[id as usize % SLOTS] = Some(Entry { id, first: at, done: None, decoded: None, presented: None, mac: None, sent: false });
    }

    /// Frame `id` is complete (its last chunk arrived at `at`).
    pub fn complete(&mut self, id: u32, at: Instant, key: bool) {
        self.n.received += 1;
        self.n.keyframes += key as u32;
        if let Some(e) = self.entry(id, at) {
            e.done = Some(at);
        }
    }

    /// A frame that was started will never be shown (incomplete, skipped while waiting for a keyframe, decode error).
    pub fn dropped(&mut self) {
        self.n.dropped += 1;
    }

    pub fn key_request(&mut self) {
        self.n.key_requests += 1;
    }

    /// Chunks rebuilt from FEC parity (docs/PROTOCOL.md "Loss recovery").
    pub fn recovered(&mut self, n: u32) {
        self.n.recovered += n;
    }

    /// An LTR refresh frame ended a wait after a loss (instead of a keyframe).
    pub fn refresh(&mut self) {
        self.n.refreshes += 1;
    }

    /// An `R` (LTR refresh) request was sent; `key_request` counts `K`.
    pub fn refresh_request(&mut self) {
        self.n.refresh_requests += 1;
    }

    pub fn stall(&mut self) {
        self.n.stalls += 1;
    }

    /// A present that only moved the pointer over the last picture; `skipped` = it would have blocked, so it waits.
    pub fn cursor_present(&mut self, skipped: bool) {
        if skipped {
            self.n.cursor_skipped += 1;
        } else {
            self.n.cursor_presents += 1;
        }
    }

    /// The decoder returned the picture of frame `id` (None: the decoder could not say which frame it is).
    pub fn decoded(&mut self, id: Option<u32>, at: Instant) {
        self.n.decoded += 1;
        if let Some(e) = id.and_then(|id| self.entry(id, at)) {
            e.decoded = Some(at);
        }
    }

    /// Present() returned for frame `id`. Returns the probe reply if the Mac's times are already here.
    pub fn presented(&mut self, id: Option<u32>, at: Instant) -> Option<String> {
        self.n.presented += 1;
        if self.bench && let Some(prev) = self.last_present {
            let gap = at.saturating_duration_since(prev);
            if gap < IDLE {
                self.s.cadence.push(gap.as_micros() as u32);
            }
        }
        self.last_present = Some(at);
        let bench = self.bench;
        let e = id.and_then(|id| self.entry(id, at))?;
        if e.presented.is_some() {
            return None;
        }
        e.presented = Some(at);
        let e = *e;
        if bench && let (Some(done), Some(decoded)) = (e.done, e.decoded) {
            self.s.rx.push(us(e.first, done) as u32);
            self.s.dec.push(us(done, decoded) as u32);
            self.s.pres.push(us(decoded, at) as u32);
            self.s.total.push(us(e.first, at) as u32);
        }
        self.reply(e.id)
    }

    /// The Mac's kind-0x03 packet for frame `id`. Returns the probe reply if that frame was already presented.
    pub fn mac(&mut self, id: u32, capture_us: u64, encoded_us: u64, now: Instant) -> Option<String> {
        self.entry(id, now)?.mac = Some((capture_us, encoded_us));
        self.reply(id)
    }

    fn reply(&mut self, id: u32) -> Option<String> {
        let e = self.slots[id as usize % SLOTS].as_mut()?;
        let (Some((cap, enc)), Some(done), Some(decoded), Some(presented)) = (e.mac, e.done, e.decoded, e.presented) else { return None };
        if e.sent {
            return None;
        }
        e.sent = true;
        self.n.replies += 1;
        Some(format!("T{} {cap} {enc} {} {} {}", e.id, us(e.first, done), us(e.first, decoded), us(e.first, presented)))
    }

    /// Present-to-screen time of one video present, µs (Windows frame statistics).
    pub fn scan(&mut self, us: i64) {
        if self.bench {
            self.s.scan.push(us.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
        }
    }

    pub const HEADER: &'static str = "video,display,unix_ms,secs,started,received,decoded,presented,dropped,keyframes,key_requests,stalls,cursor_presents,cursor_skipped,probe_replies,mbps,\
rx_p50,rx_p95,rx_max,dec_p50,dec_p95,dec_max,pres_p50,pres_p95,pres_max,total_p50,total_p95,total_max,\
arrival_p50,arrival_p95,arrival_max,cadence_p50,cadence_p95,cadence_max,scan_p50,scan_p95,scan_max,mode,\
fec_recovered,ltr_refreshes,ltr_requests";

    /// Ends a statistics period: the bench.csv line (when bench is on) and fresh counters. Times are in ms.
    /// `mode` is a platform note (Windows: DXGI composition mode), empty if unknown.
    pub fn second(&mut self, display: &str, mode: &str) -> Option<String> {
        let secs = self.since.elapsed().as_secs_f64().max(1e-3);
        self.since = Instant::now();
        let (n, mut s) = (std::mem::take(&mut self.n), std::mem::take(&mut self.s));
        if !self.bench || n.started == 0 && n.presented == 0 && n.cursor_presents == 0 {
            return None;
        }
        let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        let mut line = format!(
            "video,{},{unix},{secs:.3},{},{},{},{},{},{},{},{},{},{},{},{:.2}",
            display.replace([',', '\n', '\r'], ";"),
            n.started,
            n.received,
            n.decoded,
            n.presented,
            n.dropped,
            n.keyframes,
            n.key_requests,
            n.stalls,
            n.cursor_presents,
            n.cursor_skipped,
            n.replies,
            n.bytes as f64 * 8.0 / secs / 1e6
        );
        for v in [&mut s.rx, &mut s.dec, &mut s.pres, &mut s.total, &mut s.arrival, &mut s.cadence] {
            let [a, b, c] = pct(v);
            line += &format!(",{a},{b},{c}");
        }
        let mut scan: Vec<i64> = s.scan.iter().map(|&v| v as i64).collect();
        let [a, b, c] = pct(&mut scan);
        line += &format!(",{a},{b},{c},{}", mode.replace(',', ";"));
        line += &format!(",{},{},{}", n.recovered, n.refreshes, n.refresh_requests);
        Some(line)
    }
}

/// p50, p95 and max in ms, or empty strings with no samples.
fn pct<T: Ord + Copy + Into<i64>>(v: &mut [T]) -> [String; 3] {
    if v.is_empty() {
        return Default::default();
    }
    v.sort_unstable();
    let at = |p: usize| v[((v.len() - 1) * p) / 100];
    let ms = |x: T| format!("{:.2}", x.into() as f64 / 1000.0);
    [ms(at(50)), ms(at(95)), ms(v[v.len() - 1])]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mac_packet(cap: u64, enc: u64) -> Vec<u8> {
        let mut p = vec![0x03];
        p.extend_from_slice(&cap.to_be_bytes());
        p.extend_from_slice(&enc.to_be_bytes());
        p
    }

    #[test]
    fn parses_mac_times() {
        assert_eq!(parse_mac(&mac_packet(1, u64::MAX)), Some((1, u64::MAX)));
        assert_eq!(parse_mac(&mac_packet(1, 2)[..16]), None);
        assert_eq!(parse_mac(&[0x02; 17]), None);
    }

    #[test]
    fn reply_after_present_or_after_mac_packet() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut p = Probe::new();
        // Mac packet after the present.
        p.first(7, t0);
        p.complete(7, ms(2), false);
        p.decoded(Some(7), ms(5));
        assert_eq!(p.presented(Some(7), ms(6)), None);
        assert_eq!(p.mac(7, 100, 200, ms(7)).as_deref(), Some("T7 100 200 2000 5000 6000"));
        assert_eq!(p.mac(7, 100, 200, ms(8)), None, "sent once");
        // Mac packet before the decode.
        p.first(8, ms(16));
        p.complete(8, ms(17), true);
        assert_eq!(p.mac(8, 300, 400, ms(17)), None);
        p.decoded(Some(8), ms(19));
        assert_eq!(p.presented(Some(8), ms(20)).as_deref(), Some("T8 300 400 1000 3000 4000"));
    }

    #[test]
    fn old_mac_unknown_frames_and_expiry() {
        let t0 = Instant::now();
        let mut p = Probe::new();
        p.first(1, t0);
        p.complete(1, t0, false);
        p.decoded(Some(1), t0);
        assert_eq!(p.presented(Some(1), t0), None, "no 0x03: never a reply");
        assert_eq!(p.mac(99, 1, 2, t0), None, "frame never seen");
        p.first(2, t0);
        p.complete(2, t0, false);
        p.decoded(Some(2), t0);
        assert_eq!(p.mac(2, 1, 2, t0 + Duration::from_secs(2)), None, "too old");
        // A slot reused by a later frame id does not answer for the old id.
        p.first(3 + SLOTS as u32, t0);
        assert_eq!(p.mac(3, 1, 2, t0), None);
        // Untagged decoder output still counts, but cannot answer.
        assert_eq!(p.presented(None, t0), None);
    }

    #[test]
    fn statistics_line() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut p = Probe::new();
        assert_eq!(p.second("x", ""), None, "bench off");
        p.set_bench(true);
        for i in 0..10u32 {
            let base = i as u64 * 16;
            p.bytes(60_000);
            p.first(i, ms(base));
            p.complete(i, ms(base + 1), i == 0);
            p.decoded(Some(i), ms(base + 3));
            p.presented(Some(i), ms(base + 4));
        }
        p.first(10, ms(1000)); // after an idle gap: not an arrival sample
        p.dropped();
        p.scan(-500);
        p.recovered(3);
        p.refresh();
        p.refresh_request();
        p.refresh_request();
        let line = p.second("Display 1, left", "1").unwrap();
        let f: Vec<&str> = line.split(',').collect();
        assert_eq!(f.len(), Probe::HEADER.split(',').count());
        assert_eq!(f[1], "Display 1; left");
        assert_eq!(&f[4..9], ["11", "10", "10", "10", "1"]);
        assert_eq!(f[9], "1");
        assert_eq!(&f[16..19], ["1.00", "1.00", "1.00"]); // rx
        assert_eq!(&f[19..22], ["2.00", "2.00", "2.00"]); // dec
        assert_eq!(&f[28..31], ["16.00", "16.00", "16.00"]); // arrival
        assert_eq!(&f[34..37], ["-0.50", "-0.50", "-0.50"]); // scan
        assert_eq!(f[37], "1");
        assert_eq!(&f[38..41], ["3", "1", "2"]); // fec_recovered, ltr_refreshes, ltr_requests
        assert_eq!(p.second("x", ""), None, "nothing new");
    }
}
