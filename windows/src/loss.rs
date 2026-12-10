//! Loss recovery for the UDP video link (docs/PROTOCOL.md "Loss recovery"). Shared by windows/src/viewer.rs and
//! linux/src/viewer.rs; std only, so `rustc --test` runs its tests anywhere.
//!
//! 1. FEC: after a frame's chunks the Mac sends XOR parity packets (side-channel kind 0x04). Chunk `i` of a frame of
//!    `count` chunks is in group `i % groups`; each group has one parity packet, so any one lost chunk per group is
//!    rebuilt here without a round trip. Interleaving means a burst of up to `groups` consecutive lost chunks is still
//!    one per group. Sent only to a viewer that announced `X` with bit 0.
//! 2. LTR (VideoToolbox long-term references): the Mac flags frames the encoder wants acknowledged (`ACK`); the viewer
//!    answers `A<id>` once it decoded one. After a loss the viewer asks `R<id>` instead of `K`; the Mac then encodes
//!    a small P-frame that only references acknowledged pictures, flagged `REFRESH`, which this viewer may decode
//!    after the gap. Sent only to a viewer that announced `X` with bit 1, and only with the Mac pref `enc.ltr`.

/// Side-channel kind of a parity packet.
pub const KIND: u8 = 0x04;
/// Bytes of a parity payload before the parity data, kind byte included.
pub const PARITY_HEADER: usize = 14;
/// Header flag (byte 8) bit 4: the encoder marked this frame as a long-term reference; acknowledge it with `A<id>`.
pub const ACK: u8 = 0x10;
/// Header flag bit 5: an LTR refresh, decodable after lost frames if this viewer acknowledged an earlier `ACK` frame.
pub const REFRESH: u8 = 0x20;
/// What this viewer supports, sent as `X<bits>` with its settings: bit 0 FEC parity, bit 1 LTR acks and refresh.
pub const CAPABILITIES: &str = "X3";
/// Most chunks a frame may have and the largest chunk (same limits as the viewers), so a bad parity packet can't make a
/// viewer reserve more than a real frame could need.
const MAX_CHUNKS: usize = 8192;
const MAX_CHUNK: usize = 1500;

/// One parsed kind-0x04 payload.
#[derive(Clone, Debug, PartialEq)]
pub struct Parity {
    /// The frame's header flags (keyframe, codec, ACK/REFRESH), so a frame whose every chunk was lost can still be rebuilt.
    pub flags: u8,
    pub count: usize,
    pub groups: usize,
    pub group: usize,
    /// Size of every chunk but the last.
    pub chunk: usize,
    /// Size of the whole frame.
    pub total: usize,
    pub data: Vec<u8>,
}

/// Number of interleaved groups for a frame of `count` chunks with one parity per `per_group` chunks.
#[cfg_attr(not(test), allow(dead_code))] // the sender (Swift) groups; kept as the reference
pub fn groups(count: usize, per_group: usize) -> usize {
    count.div_ceil(per_group.max(1)).clamp(1, count.max(1))
}

/// Length of chunk `idx` of a frame of `total` bytes cut into `chunk`-byte chunks.
pub fn chunk_len(idx: usize, count: usize, chunk: usize, total: usize) -> usize {
    if idx + 1 < count { chunk } else { total - (count - 1) * chunk }
}

/// Length of a group's parity: its longest member, a full chunk unless its only member is the frame's last chunk.
fn parity_len(group: usize, count: usize, chunk: usize, total: usize) -> usize {
    if group + 1 < count { chunk } else { chunk_len(count - 1, count, chunk, total) }
}

impl Parity {
    pub fn parse(p: &[u8]) -> Option<Parity> {
        if p.len() < PARITY_HEADER || p[0] != KIND {
            return None;
        }
        let u16_at = |i: usize| u16::from_be_bytes([p[i], p[i + 1]]) as usize;
        let (flags, count, groups, group, chunk) = (p[1], u16_at(2), u16_at(4), u16_at(6), u16_at(8));
        let total = u32::from_be_bytes([p[10], p[11], p[12], p[13]]) as usize;
        if count == 0 || count > MAX_CHUNKS || groups == 0 || groups > count || group >= groups || chunk == 0 || chunk > MAX_CHUNK {
            return None;
        }
        if total <= (count - 1) * chunk || total > count * chunk {
            return None;
        }
        let data = &p[PARITY_HEADER..];
        if data.len() != parity_len(group, count, chunk, total) {
            return None;
        }
        Some(Parity { flags, count, groups, group, chunk, total, data: data.to_vec() })
    }

    /// If exactly one member of this group is missing (`have(i)` is None), rebuilds it: (chunk index, bytes).
    /// None if nothing or more than one is missing, or a present chunk has the wrong size (not this frame's layout).
    pub fn recover<'a>(&self, have: impl Fn(usize) -> Option<&'a [u8]>) -> Option<(usize, Vec<u8>)> {
        let mut missing = None;
        for i in (self.group..self.count).step_by(self.groups) {
            if have(i).is_none() {
                if missing.is_some() {
                    return None;
                }
                missing = Some(i);
            }
        }
        let m = missing?;
        let mut out = self.data.clone();
        for i in (self.group..self.count).step_by(self.groups) {
            if i == m {
                continue;
            }
            let c = have(i)?;
            if c.len() != chunk_len(i, self.count, self.chunk, self.total) {
                return None;
            }
            for (o, b) in out.iter_mut().zip(c) {
                *o ^= b;
            }
        }
        out.truncate(chunk_len(m, self.count, self.chunk, self.total));
        Some((m, out))
    }
}

/// The parity payloads (kind byte first) for one frame, in group order: the sender's side, here as the reference for
/// the Swift implementation (mac/Sources/Display/Screen.swift `FEC`) and for tests.
#[cfg_attr(not(test), allow(dead_code))]
pub fn encode(frame: &[u8], chunk: usize, per_group: usize, flags: u8) -> Vec<Vec<u8>> {
    let count = frame.len().div_ceil(chunk);
    if count == 0 {
        return Vec::new();
    }
    let g = groups(count, per_group);
    (0..g)
        .map(|group| {
            let mut p = vec![KIND, flags];
            p.extend_from_slice(&(count as u16).to_be_bytes());
            p.extend_from_slice(&(g as u16).to_be_bytes());
            p.extend_from_slice(&(group as u16).to_be_bytes());
            p.extend_from_slice(&(chunk as u16).to_be_bytes());
            p.extend_from_slice(&(frame.len() as u32).to_be_bytes());
            p.resize(PARITY_HEADER + parity_len(group, count, chunk, frame.len()), 0);
            for i in (group..count).step_by(g) {
                let c = &frame[i * chunk..(i * chunk + chunk).min(frame.len())];
                for (o, b) in p[PARITY_HEADER..].iter_mut().zip(c) {
                    *o ^= b;
                }
            }
            p
        })
        .collect()
}

/// The viewer's side of LTR: which frames to acknowledge, what to ask for after a loss, which frame may end the wait.
#[derive(Default)]
pub struct Ltr {
    /// Newest `ACK` frame the current decoder decoded; None after the decoder was (re)created or failed.
    acked: Option<u32>,
}

impl Ltr {
    /// The decoder was replaced or reported an error: its references can't be trusted, so the next request is `K`.
    pub fn reset(&mut self) {
        self.acked = None;
    }

    /// Frame `id` (header flags `flags`) went into the decoder without error. Returns the `A<id>` to send, if any.
    pub fn decoded(&mut self, id: u32, flags: u8) -> Option<String> {
        if flags & ACK == 0 {
            return None;
        }
        self.acked = Some(id);
        Some(format!("A{id}"))
    }

    /// While waiting after a loss: may this complete non-key frame be decoded?
    pub fn accepts(&self, flags: u8) -> bool {
        self.acked.is_some() && flags & REFRESH != 0
    }

    /// What to send after a loss: `R<id>` for the first two tries if the decoder holds an acknowledged picture,
    /// otherwise (or when the user asked for a refresh) `K`.
    pub fn request(&self, tries: u32, user: bool) -> String {
        match self.acked {
            Some(id) if !user && tries < 2 => format!("R{id}"),
            _ => "K".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 31 + 7) as u8).collect()
    }

    fn fnv(b: &[u8]) -> u32 {
        b.iter().fold(2166136261u32, |h, &x| (h ^ x as u32).wrapping_mul(16777619))
    }

    /// Rebuilds `f` from its chunks minus `lost`, using parity. None if it can't.
    fn roundtrip(f: &[u8], chunk: usize, per_group: usize, lost: &[usize]) -> Option<Vec<u8>> {
        let count = f.len().div_ceil(chunk);
        let mut chunks: Vec<Option<Vec<u8>>> = (0..count).map(|i| Some(f[i * chunk..(i * chunk + chunk).min(f.len())].to_vec())).collect();
        for &l in lost {
            chunks[l] = None;
        }
        for p in encode(f, chunk, per_group, 0x03) {
            let p = Parity::parse(&p).expect("own parity parses");
            let rebuilt = p.recover(|i| chunks[i].as_deref());
            if let Some((m, c)) = rebuilt {
                chunks[m] = Some(c);
            }
        }
        chunks.into_iter().collect::<Option<Vec<_>>>().map(|v| v.concat())
    }

    #[test]
    fn rebuilds_one_lost_chunk_per_group() {
        let f = frame(1400 * 45 + 321);
        for lost in [vec![], vec![0], vec![45], vec![44], vec![3, 4, 5], vec![0, 1, 2]] {
            assert_eq!(roundtrip(&f, 1400, 20, &lost).as_deref(), Some(&f[..]), "lost {lost:?}");
        }
        // 46 chunks, 3 groups: chunks 0 and 3 are both in group 0.
        assert_eq!(roundtrip(&f, 1400, 20, &[0, 3]), None);
        // A burst as long as the group count is still one loss per group.
        let g = groups(46, 20);
        assert_eq!(g, 3);
        assert!(roundtrip(&f, 1400, 20, &(10..10 + g).collect::<Vec<_>>()).is_some());
    }

    #[test]
    fn small_and_edge_frames() {
        for n in [1, 5, 1399, 1400, 1401, 2800, 2801] {
            let f = frame(n);
            let count = n.div_ceil(1400);
            for l in 0..count {
                assert_eq!(roundtrip(&f, 1400, 20, &[l]).as_deref(), Some(&f[..]), "n {n} lost {l}");
            }
            // One group per chunk (per_group 1): every chunk can go, as with plain duplication.
            assert_eq!(roundtrip(&f, 1400, 1, &(0..count).collect::<Vec<_>>()).as_deref(), Some(&f[..]), "n {n}");
        }
    }

    #[test]
    fn rejects_malformed_parity() {
        let f = frame(5000);
        let p = encode(&f, 1400, 2, 0)[0].clone();
        assert!(Parity::parse(&p).is_some());
        assert_eq!(Parity::parse(&p[..p.len() - 1]), None, "short data");
        let mut bad = p.clone();
        bad[0] = 0x03;
        assert_eq!(Parity::parse(&bad), None, "kind");
        let mut bad = p.clone();
        bad[4..6].copy_from_slice(&9u16.to_be_bytes());
        assert_eq!(Parity::parse(&bad), None, "more groups than chunks");
        let mut bad = p.clone();
        bad[10..14].copy_from_slice(&9000u32.to_be_bytes());
        assert_eq!(Parity::parse(&bad), None, "total doesn't fit count x chunk");
        let mut bad = p.clone();
        bad[8..10].copy_from_slice(&60000u16.to_be_bytes());
        assert_eq!(Parity::parse(&bad), None, "chunk larger than a datagram");
        // A present chunk of the wrong size (another frame's layout) is not trusted.
        let q = Parity::parse(&p).unwrap();
        let wrong = vec![0u8; 100];
        assert_eq!(q.recover(|i| if i == 0 { None } else { Some(&wrong[..]) }), None);
    }

    /// The shared test vector (docs/PROTOCOL.md "Loss recovery", tools/fec_vector.py): frame byte i = (i*31+7) & 0xff,
    /// 5000 bytes, chunk 1400, one parity per 2 chunks, flags 0x03 -> 4 chunks, 2 groups.
    #[test]
    fn test_vector() {
        let p = encode(&frame(5000), 1400, 2, 0x03);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0][..PARITY_HEADER], [0x04, 0x03, 0, 4, 0, 2, 0, 0, 0x05, 0x78, 0, 0, 0x13, 0x88]);
        assert_eq!(p[0].len(), PARITY_HEADER + 1400);
        assert_eq!(p[1].len(), PARITY_HEADER + 1400);
        assert_eq!((fnv(&p[0]), fnv(&p[1])), (VECTOR_FNV[0], VECTOR_FNV[1]));
    }
    const VECTOR_FNV: [u32; 2] = [0xd7309f94, 0x7e511493];

    #[test]
    fn ltr_requests() {
        let mut l = Ltr::default();
        assert_eq!(l.request(0, false), "K", "nothing acknowledged yet");
        assert_eq!(l.decoded(5, 0x02), None, "not an LTR frame");
        assert!(!l.accepts(REFRESH));
        assert_eq!(l.decoded(6, 0x02 | ACK).as_deref(), Some("A6"));
        assert!(l.accepts(0x02 | REFRESH));
        assert!(!l.accepts(0x02), "a plain P-frame after a gap is never decodable");
        assert_eq!(l.request(0, false), "R6");
        assert_eq!(l.request(1, false), "R6");
        assert_eq!(l.request(2, false), "K", "refresh didn't come: fall back to a keyframe");
        assert_eq!(l.request(0, true), "K", "the user's Refresh is always a keyframe");
        l.reset();
        assert_eq!(l.request(0, false), "K");
        assert!(!l.accepts(REFRESH));
    }
}
