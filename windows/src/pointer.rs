//! Local predicted pointer (docs/PROTOCOL.md "Cursor state v2"). While this PC drives the Mac, the viewers draw the
//! pointer where the Mac will put it: the Mac's last reported position, plus what it had queued, plus every move this
//! PC sent after the last one the Mac has applied. Each report says how many `m` lines it includes, so the
//! prediction converges on the Mac's own position with no drift.
//! std only, so the logic tests run without Windows: `rustc --edition 2024 --test src/pointer.rs && ./pointer`.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Side-channel kind of cursor state v2.
pub const KIND: u8 = 0x05;
/// The viewer's `X` with bit 2 (cursor state v2) on top of loss.rs `CAPABILITIES` (FEC, LTR).
pub const CAPABILITIES: &str = "X7";
/// Moves kept for reconciliation: ~1 s at 1000 Hz, far more than a report's round trip.
const LOG_MAX: usize = 1024;
/// A correction smaller than this (Mac points) is blended in over ~TAU; larger ones (the Mac moved the pointer
/// itself, a warp) jump at once.
const SNAP: f64 = 24.0;
const TAU: f64 = 0.010;
/// Without a report for this long the prediction stops (the viewers stop drawing anyway after 1 s).
const STALE: Duration = Duration::from_millis(600);
/// Older Macs sometimes count a move one or two reports before the pointer moves.
const EARLY: Duration = Duration::from_millis(12);

/// u32 sequence compare across wrap-around.
pub fn newer(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

/// One Mac display in Mac global points, and the stream's pixels per point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geom {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub scale: f64,
}

impl Geom {
    pub fn contains(&self, p: (f64, f64)) -> bool {
        p.0 >= self.x && p.0 < self.x + self.w && p.1 >= self.y && p.1 < self.y + self.h
    }

    /// A global point (assumed inside) in this display's stream pixels.
    pub fn pixels(&self, p: (f64, f64)) -> (i16, i16) {
        let c = |v: f64| v.round().clamp(i16::MIN as f64, i16::MAX as f64) as i16;
        (c((p.0 - self.x) * self.scale), c((p.1 - self.y) * self.scale))
    }

    fn clamp(&self, p: (f64, f64)) -> (f64, f64) {
        (p.0.clamp(self.x, self.x + (self.w - 1.0).max(0.0)), p.1.clamp(self.y, self.y + (self.h - 1.0).max(0.0)))
    }

    fn distance2(&self, p: (f64, f64)) -> f64 {
        let q = self.clamp(p);
        (q.0 - p.0).powi(2) + (q.1 - p.1).powi(2)
    }

    /// Inside, at least `m` points away from every border.
    fn inside_by(&self, p: (f64, f64), m: f64) -> bool {
        p.0 >= self.x + m && p.0 < self.x + self.w - m && p.1 >= self.y + m && p.1 < self.y + self.h - m
    }
}

/// Parses the Mac `g x,y,w,h,id;...` line (display bounds in points) for clamping.
pub fn parse_geometry(g: &str) -> Vec<Geom> {
    g.split(';')
        .filter_map(|part| {
            let v: Vec<f64> = part.split(',').take(4).filter_map(|s| s.trim().parse().ok()).collect();
            (v.len() == 4 && v[2] > 0.0 && v[3] > 0.0).then(|| Geom { x: v[0], y: v[1], w: v[2], h: v[3], scale: 1.0 })
        })
        .collect()
}

/// Where the Mac pointer ends after moving from `prev` to `p`: macOS keeps it on its displays, so a point outside
/// all of them stays on the display it was on (sliding along its edge). No displays known: no clamping.
pub fn clamp(prev: (f64, f64), p: (f64, f64), rects: &[Geom]) -> (f64, f64) {
    if rects.is_empty() || rects.iter().any(|r| r.contains(p)) {
        return p;
    }
    let home = rects.iter().find(|r| r.contains(prev)).or_else(|| rects.iter().min_by(|a, b| a.distance2(prev).total_cmp(&b.distance2(prev))));
    home.map_or(p, |r| r.clamp(p))
}

/// Cursor state v2 (kind 0x05), see docs/PROTOCOL.md.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StateV2 {
    pub seq: u16,
    pub visible: bool,
    pub on_display: bool,
    /// The PC drives the Mac pointer now (KVM session, not on the iPad, no iPad trip): prediction allowed.
    pub driven: bool,
    pub x: i16,
    pub y: i16,
    pub shape: u16,
    /// `m` lines included in the position (older Macs count on read).
    pub moves: u32,
    /// Adjustment for a partly applied move (older Macs send the pacer backlog), Mac points.
    pub pend: (f64, f64),
    /// The Mac's estimate of points per PC count.
    pub gain: f64,
    pub geom: Geom,
}

impl StateV2 {
    /// The pointer in Mac global points.
    pub fn global(&self) -> (f64, f64) {
        (self.geom.x + self.x as f64 / self.geom.scale, self.geom.y + self.y as f64 / self.geom.scale)
    }
}

pub fn parse_v2(p: &[u8]) -> Option<StateV2> {
    if p.len() != 30 || p[0] != KIND {
        return None;
    }
    let u16_at = |i: usize| u16::from_be_bytes([p[i], p[i + 1]]);
    let i16_at = |i: usize| i16::from_be_bytes([p[i], p[i + 1]]);
    let geom = Geom { x: i16_at(20) as f64, y: i16_at(22) as f64, w: u16_at(24) as f64, h: u16_at(26) as f64, scale: u16_at(28) as f64 / 256.0 };
    let gain = u16_at(18) as f64 / 1024.0;
    if geom.w <= 0.0 || geom.h <= 0.0 || geom.scale <= 0.0 || gain <= 0.0 {
        return None;
    }
    Some(StateV2 {
        visible: p[1] & 1 != 0,
        on_display: p[1] & 2 != 0,
        driven: p[1] & 4 != 0,
        seq: u16_at(2),
        x: i16_at(4),
        y: i16_at(6),
        shape: u16_at(8),
        moves: u32::from_be_bytes([p[10], p[11], p[12], p[13]]),
        pend: (i16_at(14) as f64 / 16.0, i16_at(16) as f64 / 16.0),
        gain,
        geom,
    })
}

#[derive(Clone, Copy, Debug)]
pub struct Move {
    pub seq: u32,
    pub dx: i32,
    pub dy: i32,
    pub at: Instant,
}

/// The `m` lines written on the current KVM connection, numbered from 1 like the Mac counts the lines it reads.
#[derive(Debug, Default)]
pub struct MoveLog {
    /// +1 per connection, so a report about an older connection is never applied to this one.
    pub conn: u64,
    pub sent: u32,
    moves: VecDeque<Move>,
}

impl MoveLog {
    pub fn reset(&mut self) {
        self.conn += 1;
        self.sent = 0;
        self.moves.clear();
    }

    pub fn push(&mut self, dx: i32, dy: i32, at: Instant) {
        self.sent = self.sent.wrapping_add(1);
        if self.moves.len() == LOG_MAX {
            self.moves.pop_front();
        }
        self.moves.push_back(Move { seq: self.sent, dx, dy, at });
    }

    /// The moves after `ack`; None if `ack` is ahead of what was sent (another connection) or older than the log.
    pub fn after(&self, ack: u32) -> Option<impl Iterator<Item = &Move>> {
        if newer(ack, self.sent) {
            return None;
        }
        match self.moves.front() {
            Some(f) if newer(f.seq.wrapping_sub(1), ack) => None,
            None if ack != self.sent => None,
            _ => Some(self.moves.iter().skip_while(move |m| !newer(m.seq, ack))),
        }
    }
}

impl Move {
    fn speed(&self) -> f64 {
        (self.dx as f64).hypot(self.dy as f64)
    }
}

/// One running average per rounded move length. Speeds above 63 counts share the last slot.
#[derive(Clone, Copy, Debug, Default)]
struct Sample {
    speed: f64,
    correction: f64,
    weight: f64,
}

#[derive(Clone, Copy, Debug)]
struct Auth {
    conn: u64,
    s: StateV2,
    at: Instant,
}

/// Per-second numbers for bench.csv `cursor,` rows.
#[derive(Debug, Default)]
pub struct Stats {
    /// Move sent → first report that includes it (the old path's pointer lag), ms.
    pub lags: Vec<f64>,
    /// Prediction error found by each report (Mac points).
    pub jumps: Vec<f64>,
}

#[derive(Debug)]
pub struct Predictor {
    auth: Option<Auth>,
    early: Option<Auth>,
    curve: [Sample; 64],
    accelerated: bool,
    /// Gain correction at 2, 6, 15 and 30 counts, for bench.csv.
    pub corr: [f64; 4],
    offset: (f64, f64),
    offset_at: Option<Instant>,
    /// All Mac displays (the `g` line), Mac points.
    pub rects: Vec<Geom>,
    pub stats: Stats,
}

impl Default for Predictor {
    fn default() -> Self {
        Predictor {
            auth: None, early: None, curve: [Sample::default(); 64], accelerated: false, corr: [1.0; 4],
            offset: (0.0, 0.0), offset_at: None, rects: Vec::new(), stats: Stats::default(),
        }
    }
}

impl Predictor {
    /// A cursor report from any display.
    pub fn observe(&mut self, s: &StateV2, log: &MoveLog, now: Instant) {
        if !s.driven {
            self.auth = None;
            self.early = None;
            self.offset_at = None;
            self.accelerated = false;
            self.corr = [1.0; 4];
            return;
        }
        if log.after(s.moves).is_none() {
            return; // about another connection, or too old to reconcile
        }
        let prev = self.auth.filter(|a| a.conn == log.conn);
        if prev.is_some_and(|a| newer(a.s.moves, s.moves)) {
            return; // reordered: an older report
        }
        if prev.is_none_or(|a| a.s.gain != s.gain) {
            self.curve.fill(Sample::default());
            self.accelerated = false;
            self.corr = [1.0; 4];
            self.early = None;
        }
        // A beta.10 Mac may have read the line but its HID report hasn't landed. Keep replaying
        // the move until the position catches up. Don't wait at a screen edge or on zero moves.
        if let Some(a) = prev
            && newer(s.moves, a.s.moves)
            && s.global() == a.s.global() && s.pend == (0.0, 0.0) && s.pend == a.s.pend
            && self.rects.iter().any(|r| r.inside_by(s.global(), 2.0))
            && log.after(a.s.moves).and_then(|mut ms| ms.next()).is_some_and(|m| m.dx != 0 || m.dy != 0)
        {
            let first = self.early.get_or_insert(Auth { conn: log.conn, s: *s, at: now });
            if now.saturating_duration_since(first.at) < EARLY {
                return;
            }
        }
        let before = self.predict(log, now);
        self.early = None;
        if let Some(a) = prev
            && newer(s.moves, a.s.moves)
        {
            let span = || log.after(a.s.moves).into_iter().flatten().take_while(|m| !newer(m.seq, s.moves));
            for m in span() {
                if self.stats.lags.len() < 10_000 {
                    self.stats.lags.push(now.saturating_duration_since(m.at).as_secs_f64() * 1000.0);
                }
            }
            self.learn(&a.s, s, span());
            self.corr = [2.0, 6.0, 15.0, 30.0].map(|v| self.correction(v));
        }
        self.auth = Some(Auth { conn: log.conn, s: *s, at: now });
        let Some(after) = self.raw(log, s) else { return };
        match before {
            Some(b) if (b.0 - after.0).hypot(b.1 - after.1) < SNAP => {
                self.offset = (b.0 - after.0, b.1 - after.1);
                self.offset_at = Some(now);
            }
            _ => self.offset_at = None,
        }
        // Repeats (the same sample on every display, idle heartbeats) say nothing new.
        let fresh = prev.is_none_or(|a| a.s.moves != s.moves || a.s.global() != s.global() || a.s.pend != s.pend);
        if let Some(b) = before
            && fresh
            && self.stats.jumps.len() < 10_000
        {
            self.stats.jumps.push((b.0 - after.0).hypot(b.1 - after.1));
        }
    }

    /// Fit a line near this speed. Nearby observations matter most, and large moves are less
    /// affected by rounding. A little extra variance keeps a pair of almost equal speeds from
    /// giving a huge slope. Extrapolate by at most two counts beyond what we've seen.
    fn correction(&self, speed: f64) -> f64 {
        if !self.accelerated {
            return 1.0;
        }
        let (mut n, mut x, mut y, mut xx, mut xy) = (0.0, 0.0, 0.0, 0.0, 0.0);
        let (mut lo, mut hi) = (f64::MAX, 0.0_f64);
        for a in self.curve.iter().filter(|a| a.weight > 0.0) {
            let d = a.speed - speed;
            let w = a.weight * (a.speed / (4.0 + d * d)).powi(2);
            n += w;
            x += w * a.speed;
            y += w * a.correction;
            xx += w * a.speed * a.speed;
            xy += w * a.speed * a.correction;
            lo = lo.min(a.speed);
            hi = hi.max(a.speed);
        }
        let slope = (xy - x * y / n) / (xx - x * x / n + n * 0.15);
        (y / n + slope * (speed.clamp(lo - 2.0, hi + 2.0) - x / n)).clamp(0.5, 2.0)
    }

    /// Compare travel along the direction of the moves between reports, away from edges.
    fn learn<'a>(&mut self, a: &StateV2, b: &StateV2, moves: impl Iterator<Item = &'a Move>) {
        let (start, end) = (a.global(), b.global());
        let (p0, p1) = (add(start, a.pend), add(end, b.pend));
        // Subtracting a partly applied move can put a pinned pointer back inside the display.
        if a.gain != b.gain || !self.rects.iter().any(|r| [start, end, p0, p1].iter().all(|&p| r.inside_by(p, 2.0))) {
            return;
        }
        let (mut dx, mut dy, mut travel) = (0.0, 0.0, 0.0);
        for m in moves {
            dx += m.dx as f64;
            dy += m.dy as f64;
            travel += m.speed();
        }
        let len = dx.hypot(dy);
        if len == 0.0 || len < 0.9 * travel {
            return; // reversed direction
        }
        let (x, y) = (p1.0 - p0.0, p1.1 - p0.1);
        let speed = travel / b.moves.wrapping_sub(a.moves) as f64;
        let ratio = (x * dx + y * dy) / (len * len * b.gain);
        // Allow one HID count even when the viewer has several pixels per Mac point.
        let rounding = std::f64::consts::SQRT_2 / a.geom.scale.min(b.geom.scale).min(1.0);
        if !(0.3..3.0).contains(&ratio) || (x * dy - y * dx).abs() > len * (rounding + 1.0) {
            return; // warp, another mouse or clamping
        }
        // Trust the advertised linear gain if the difference can be explained by rounding.
        // Keep the old curve in case another app switches acceleration on again.
        if (x - dx * b.gain).hypot(y - dy * b.gain) <= rounding
            && (!self.accelerated || (self.correction(speed) - ratio).abs() * len * b.gain > rounding)
        {
            self.accelerated = false;
            return;
        }
        self.accelerated = true;
        let i = (speed.round() as usize).min(self.curve.len() - 1);
        let a = &mut self.curve[i];
        a.weight = (a.weight + 1.0).min(12.0); // keep adapting even at a familiar speed
        a.speed += (speed - a.speed) / a.weight;
        a.correction += (ratio - a.correction) / a.weight;
    }

    /// The Mac's position plus everything sent after it, each move clamped like macOS does. No blending.
    fn raw(&self, log: &MoveLog, s: &StateV2) -> Option<(f64, f64)> {
        let start = s.global();
        let mut p = clamp(start, add(start, s.pend), &self.rects);
        for m in log.after(s.moves)? {
            let k = s.gain * self.correction(m.speed());
            p = clamp(p, add(p, (m.dx as f64 * k, m.dy as f64 * k)), &self.rects);
        }
        Some(p)
    }

    /// Where the pointer is now, in Mac global points; None when not predicting.
    pub fn predict(&self, log: &MoveLog, now: Instant) -> Option<(f64, f64)> {
        let a = self.auth.filter(|a| a.conn == log.conn)?;
        if now.saturating_duration_since(a.at) > STALE {
            return None;
        }
        if let Some(e) = self.early && now.saturating_duration_since(e.at) >= EARLY {
            return self.raw(log, &e.s);
        }
        let p = self.raw(log, &a.s)?;
        let Some(t) = self.offset_at else { return Some(p) };
        let f = (-now.saturating_duration_since(t).as_secs_f64() / TAU).exp();
        Some(clamp(p, add(p, (self.offset.0 * f, self.offset.1 * f)), &self.rects))
    }
}

fn add(a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    (a.0 + b.0, a.1 + b.1)
}

/// p50, p95, max of `v` (sorted in place); zeros when empty.
pub fn percentiles(v: &mut [f64]) -> (f64, f64, f64) {
    if v.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    v.sort_by(f64::total_cmp);
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    (at(0.5), at(0.95), v[v.len() - 1])
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: Geom = Geom { x: 0.0, y: 0.0, w: 1000.0, h: 800.0, scale: 2.0 };

    fn packet(flags: u8, x: i16, y: i16, moves: u32, pend: (i16, i16), gain: u16, g: (i16, i16, u16, u16, u16)) -> Vec<u8> {
        let mut p = vec![KIND, flags, 0, 9];
        p.extend(x.to_be_bytes());
        p.extend(y.to_be_bytes());
        p.extend(7u16.to_be_bytes());
        p.extend(moves.to_be_bytes());
        p.extend(pend.0.to_be_bytes());
        p.extend(pend.1.to_be_bytes());
        p.extend(gain.to_be_bytes());
        p.extend(g.0.to_be_bytes());
        p.extend(g.1.to_be_bytes());
        p.extend(g.2.to_be_bytes());
        p.extend(g.3.to_be_bytes());
        p.extend(g.4.to_be_bytes());
        p
    }

    fn state(x: f64, y: f64, moves: u32) -> StateV2 {
        StateV2 { seq: 1, visible: true, on_display: true, driven: true, x: (x * 2.0) as i16, y: (y * 2.0) as i16, shape: 7, moves, pend: (0.0, 0.0), gain: 2.0, geom: G }
    }

    #[test]
    fn parses_v2() {
        let p = packet(7, -4, 100, 0x0102_0304, (32, -8), 2048, (-1000, 50, 1000, 800, 512));
        let s = parse_v2(&p).unwrap();
        assert!(s.visible && s.on_display && s.driven);
        assert_eq!((s.seq, s.x, s.y, s.shape, s.moves), (9, -4, 100, 7, 0x0102_0304));
        assert_eq!((s.pend, s.gain), ((2.0, -0.5), 2.0));
        assert_eq!(s.geom, Geom { x: -1000.0, y: 50.0, w: 1000.0, h: 800.0, scale: 2.0 });
        assert_eq!(s.global(), (-1002.0, 100.0));
        assert!(parse_v2(&p[..29]).is_none());
        let mut bad = p.clone();
        bad[0] = 2;
        assert!(parse_v2(&bad).is_none());
        let zero_scale = packet(7, 0, 0, 0, (0, 0), 2048, (0, 0, 1000, 800, 0));
        assert!(parse_v2(&zero_scale).is_none());
    }

    #[test]
    fn sequence_compare_wraps() {
        assert!(newer(1, 0) && newer(0, u32::MAX) && !newer(5, 5) && !newer(u32::MAX, 0));
    }

    #[test]
    fn log_window() {
        let t = Instant::now();
        let mut log = MoveLog::default();
        assert!(log.after(0).is_some_and(|mut i| i.next().is_none()));
        assert!(log.after(1).is_none());
        for i in 0..5 {
            log.push(i, 0, t);
        }
        assert_eq!(log.after(2).unwrap().map(|m| m.seq).collect::<Vec<_>>(), [3, 4, 5]);
        assert_eq!(log.after(0).unwrap().count(), 5);
        assert!(log.after(6).is_none());
        for _ in 0..LOG_MAX {
            log.push(0, 0, t);
        }
        assert!(log.after(0).is_none()); // fell out of the log
        assert!(log.after(log.sent).is_some());
        let conn = log.conn;
        log.reset();
        assert_eq!((log.conn, log.sent), (conn + 1, 0));
    }

    #[test]
    fn clamps_like_macos() {
        let a = Geom { x: 0.0, y: 0.0, w: 100.0, h: 100.0, scale: 1.0 };
        let b = Geom { x: 100.0, y: 0.0, w: 100.0, h: 50.0, scale: 1.0 };
        let r = [a, b];
        assert_eq!(clamp((50.0, 50.0), (150.0, 20.0), &r), (150.0, 20.0)); // onto the next display
        assert_eq!(clamp((50.0, 50.0), (150.0, 80.0), &r), (99.0, 80.0)); // no display there: stays on its own
        assert_eq!(clamp((150.0, 20.0), (150.0, -5.0), &r), (150.0, 0.0));
        assert_eq!(clamp((0.0, 0.0), (-5.0, -5.0), &[]), (-5.0, -5.0));
        assert_eq!(parse_geometry("0,0,1512,982,1;1512,-200,2560,1440,3"), vec![
            Geom { x: 0.0, y: 0.0, w: 1512.0, h: 982.0, scale: 1.0 },
            Geom { x: 1512.0, y: -200.0, w: 2560.0, h: 1440.0, scale: 1.0 }
        ]);
    }

    #[test]
    fn predicts_and_converges_exactly() {
        let t = Instant::now();
        let mut log = MoveLog::default();
        let mut p = Predictor { rects: vec![G], ..Predictor::default() };
        log.push(5, 0, t); // seq 1
        p.observe(&state(100.0, 100.0, 1), &log, t);
        assert_eq!(p.predict(&log, t), Some((100.0, 100.0)));
        log.push(10, -5, t); // seq 2, gain 2
        log.push(10, 0, t); // seq 3
        assert_eq!(p.predict(&log, t), Some((140.0, 90.0)));
        // The Mac read seq 2 and has 4 points of it queued: same place, no jump.
        let mut s = state(116.0, 90.0, 2);
        s.pend = (4.0, 0.0);
        p.observe(&s, &log, t + Duration::from_millis(5));
        assert_eq!(p.predict(&log, t + Duration::from_millis(5)), Some((140.0, 90.0)));
        assert_eq!(p.stats.jumps, [0.0]);
        assert_eq!(p.stats.lags, [5.0]);
        // Not driven (iPad, session over): no prediction.
        p.observe(&StateV2 { driven: false, ..s }, &log, t);
        assert_eq!(p.predict(&log, t), None);
    }

    #[test]
    fn small_corrections_blend_and_big_ones_snap() {
        let t = Instant::now();
        let mut log = MoveLog::default();
        let mut p = Predictor { rects: vec![G], ..Predictor::default() };
        p.observe(&state(100.0, 100.0, 0), &log, t);
        log.push(10, 0, t);
        assert_eq!(p.predict(&log, t), Some((120.0, 100.0)));
        // The Mac only moved 16: shown position stays, then slides to 116 within a few TAU.
        p.observe(&state(116.0, 100.0, 1), &log, t);
        assert_eq!(p.predict(&log, t), Some((120.0, 100.0)));
        let later = p.predict(&log, t + Duration::from_millis(60)).unwrap();
        assert!((later.0 - 116.0).abs() < 0.1, "{later:?}");
        // A warp far away: at once.
        p.observe(&state(500.0, 500.0, 1), &log, t + Duration::from_millis(60));
        assert_eq!(p.predict(&log, t + Duration::from_millis(60)), Some((500.0, 500.0)));
    }

    #[test]
    fn rejects_stale_and_foreign_reports() {
        let t = Instant::now();
        let mut log = MoveLog::default();
        let mut p = Predictor::default();
        log.push(1, 0, t);
        log.push(1, 0, t);
        p.observe(&state(10.0, 10.0, 2), &log, t);
        p.observe(&state(99.0, 99.0, 1), &log, t); // older report arriving late
        assert_eq!(p.predict(&log, t), Some((10.0, 10.0)));
        p.observe(&state(99.0, 99.0, 50), &log, t); // ahead of what we sent
        assert_eq!(p.predict(&log, t), Some((10.0, 10.0)));
        assert_eq!(p.predict(&log, t + Duration::from_secs(1)), None); // no reports: stop
        log.reset(); // new connection: the old report no longer applies
        assert_eq!(p.predict(&log, t), None);
    }

    #[test]
    fn clamped_motion_slides_along_the_edge() {
        let t = Instant::now();
        let mut log = MoveLog::default();
        let mut p = Predictor { rects: vec![G], ..Predictor::default() };
        p.observe(&state(990.0, 100.0, 0), &log, t);
        log.push(50, 0, t); // into the right edge
        log.push(-10, 10, t);
        assert_eq!(p.predict(&log, t), Some((979.0, 120.0)));
    }

    #[test]
    fn partial_motion_cannot_hide_an_edge_from_gain_learning() {
        let t = Instant::now();
        let edge = StateV2 { pend: (11.0, -15.0), ..state(0.0, 115.0, 0) };
        let inside = state(3.0, 110.0, 0);
        // Both corrected positions look interior, with half the advertised travel.
        for (a, b, dx, dy) in [(edge, inside, -8, 10), (inside, edge, 8, -10)] {
            let mut log = MoveLog::default();
            let mut p = Predictor { rects: vec![G], ..Predictor::default() };
            p.observe(&a, &log, t);
            log.push(dx, dy, t);
            p.observe(&StateV2 { moves: 1, ..b }, &log, t);
            assert_eq!(p.corr, [1.0; 4]);
        }
    }

    #[test]
    fn learns_a_wrong_gain() {
        let t = Instant::now();
        let mut log = MoveLog::default();
        let mut p = Predictor { rects: vec![G], ..Predictor::default() };
        // The Mac says 2 points per count but really moves 2.5 (all moves in one speed bucket).
        let (mut x, mut ack) = (100.0, 0);
        p.observe(&state(x, 400.0, ack), &log, t);
        for _ in 0..200 {
            for _ in 0..4 {
                log.push(4, 0, t);
            }
            ack += 4;
            x += 4.0 * 4.0 * 2.5;
            if x > 900.0 {
                x = 100.0; // a warp back: not learned (ratio out of range)
            }
            p.observe(&state(x, 400.0, ack), &log, t);
        }
        assert!((p.correction(4.0) - 1.25).abs() < 0.05, "{:?}", p.corr);
    }

    #[test]
    fn interpolates_by_length_and_trusts_linear_again() {
        let t = Instant::now();
        let mut log = MoveLog::default();
        let mut p = Predictor { rects: vec![G], ..Predictor::default() };
        p.observe(&state(100.0, 100.0, 0), &log, t);
        log.push(3, 4, t); // 5 counts at 1.5 points/count
        p.observe(&state(104.5, 106.0, 1), &log, t);
        assert!((p.correction(5.0) - 0.75).abs() < 0.01);
        log.push(15, 0, t); // 15 counts at 2.5 points/count
        p.observe(&state(142.0, 106.0, 2), &log, t);
        assert!((p.correction(10.0) - 1.0).abs() < 0.03);
        log.push(0, -15, t); // acceleration switched off
        p.observe(&state(142.0, 76.0, 3), &log, t);
        assert_eq!(p.corr, [1.0; 4]);
    }

    #[test]
    fn part_of_a_move_is_never_replayed_twice() {
        let t = Instant::now();
        let mut log = MoveLog::default();
        let mut p = Predictor { rects: vec![G], ..Predictor::default() };
        p.observe(&state(100.0, 100.0, 0), &log, t);
        log.push(20, 0, t);
        let partial = StateV2 { pend: (-10.0, 0.0), ..state(110.0, 100.0, 0) };
        p.observe(&partial, &log, t);
        assert_eq!(p.predict(&log, t), Some((140.0, 100.0)));
        p.observe(&state(140.0, 100.0, 1), &log, t);
        assert_eq!(p.stats.jumps, [0.0, 0.0]);
        assert_eq!(p.corr, [1.0; 4]);
    }

    #[test]
    fn early_count_waits_for_motion_but_times_out_even_without_reports() {
        let t = Instant::now();
        let mut log = MoveLog::default();
        let mut p = Predictor { rects: vec![G], ..Predictor::default() };
        p.observe(&state(100.0, 100.0, 0), &log, t);
        log.push(20, 0, t);
        p.observe(&state(100.0, 100.0, 1), &log, t);
        assert_eq!(p.predict(&log, t), Some((140.0, 100.0)));
        assert_eq!(p.predict(&log, t + EARLY), Some((100.0, 100.0)));
        p.observe(&state(140.0, 100.0, 1), &log, t + EARLY);
        assert_eq!(p.predict(&log, t + EARLY), Some((140.0, 100.0)));
        assert_eq!(p.corr, [1.0; 4]);
    }

    #[test]
    fn pixels_and_percentiles() {
        assert_eq!(G.pixels((10.25, 20.0)), (21, 40));
        assert_eq!(percentiles(&mut []), (0.0, 0.0, 0.0));
        assert_eq!(percentiles(&mut [3.0, 1.0, 2.0]), (2.0, 3.0, 3.0));
    }
}
