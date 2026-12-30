// One virtual display: creates it, captures it, encodes it and streams it to the PC over UDP.
// Wire format: docs/PROTOCOL.md. Packet:
// [frame_id u32 BE][chunk_idx u16 BE][chunk_count u16 BE][flags u8: bit0=keyframe bits1-3=codec][payload]
// chunk_count 0 = typed side-channel packet (status text, cursor state, latency probe, FEC parity).
// flags bit4 = LTR frame (viewer acknowledges `A<id>`), bit5 = LTR refresh (decodable after a loss).
// The viewer sends control messages back on the same socket (see Screen.handle).

import CoreMedia
import Foundation
import ScreenCaptureKit
import VideoToolbox

let HDR = 9
/// Video payload per datagram. 1400 + 9 + 28 (UDP/IP) = 1437 bytes fits a 1500-byte Ethernet MTU; receivers accept up to 1509.
let CHUNK = 1400

/// Mac monotonic clock in microseconds (the latency probe's time base; same clock as mach_absolute_time).
@inline(__always) func nowUs() -> UInt64 { clock_gettime_nsec_np(CLOCK_UPTIME_RAW) / 1000 }

private let logFile = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Logs/ScreenBridge.log")
private let logQueue = DispatchQueue(label: "log", qos: .utility)
private var logHandle: FileHandle?

/// NSLog plus a file (~/Library/Logs/ScreenBridge.log) that survives restarts. Past 5 MB it becomes
/// ScreenBridge.log.old: the per-second latency lines add up to tens of MB a day.
func log(_ s: String) {
    NSLog("%@", s)
    logQueue.async {
        let data = Data("\(Date().formatted(.iso8601)) \(s)\n".utf8)
        for _ in 0..<2 { // a second try with a fresh handle if the first one went bad
            if logHandle == nil {
                if !FileManager.default.fileExists(atPath: logFile.path) {
                    FileManager.default.createFile(atPath: logFile.path, contents: nil)
                }
                logHandle = try? FileHandle(forWritingTo: logFile)
                _ = try? logHandle?.seekToEnd()
            }
            guard let h = logHandle else { return }
            do {
                try h.write(contentsOf: data)
                if try h.offset() > 5_000_000 {
                    try? h.close()
                    logHandle = nil
                    rotate(logFile)
                }
                return
            } catch {
                try? h.close()
                logHandle = nil
            }
        }
    }
}

/// `x.log` -> `x.log.old`, replacing the previous one.
func rotate(_ file: URL) {
    let old = file.appendingPathExtension("old")
    try? FileManager.default.removeItem(at: old)
    try? FileManager.default.moveItem(at: file, to: old)
}

/// Gates ProcessInfo.beginActivity on any visible display or active KVM so idle overhead stays low.
enum Activity {
    private static let lock = NSLock()
    private static var visibleDisplays = Set<Int>()
    private static var kvmActive = false
    private static var token: NSObjectProtocol?

    static func setDisplayVisible(index: Int, visible: Bool) {
        lock.withLock {
            if visible { visibleDisplays.insert(index) } else { visibleDisplays.remove(index) }
            updateLocked()
        }
    }

    static func setKvmActive(_ active: Bool) {
        lock.withLock {
            kvmActive = active
            updateLocked()
        }
    }

    private static func updateLocked() {
        let active = !visibleDisplays.isEmpty || kvmActive
        if active && token == nil {
            token = ProcessInfo.processInfo.beginActivity(options: [.userInitiatedAllowingIdleSystemSleep, .latencyCritical], reason: "ScreenBridge active")
        } else if !active, let t = token {
            ProcessInfo.processInfo.endActivity(t)
            token = nil
        }
    }
}

/// UDP socket "connected" to one viewer port on the PC.
final class Link {
    private let fd: Int32
    private let lock = NSLock()
    private var closed = false // guarded by lock

    init?(host: String, port: UInt16) {
        fd = socket(AF_INET, SOCK_DGRAM, 0)
        Net.bind(fd)
        var size: Int32 = 4 << 20
        setsockopt(fd, SOL_SOCKET, SO_SNDBUF, &size, socklen_t(MemoryLayout<Int32>.size))
        var one: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
        // Mark video as interactive video: DSCP AF41 for Wi-Fi/switches, and macOS's own service class (0x1116 =
        // SO_NET_SERVICE_TYPE, 3 = NET_SERVICE_TYPE_VI), so the Mac's adapter queue sends it ahead of bulk traffic
        // such as a Google Drive upload.
        var tos: Int32 = 0x88
        setsockopt(fd, IPPROTO_IP, IP_TOS, &tos, socklen_t(MemoryLayout<Int32>.size))
        var service: Int32 = 3
        if setsockopt(fd, SOL_SOCKET, 0x1116, &service, socklen_t(MemoryLayout<Int32>.size)) != 0 { log("video: service class not set (errno \(errno))") }
        // The reader wakes up every 200 ms to notice close(); it is the only place the descriptor is closed.
        var tv = timeval(tv_sec: 0, tv_usec: 200_000)
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
        var a = sockaddr_in()
        a.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        a.sin_family = sa_family_t(AF_INET)
        a.sin_port = port.bigEndian
        let fd = self.fd
        let ok = inet_pton(AF_INET, host, &a.sin_addr) == 1 && withUnsafePointer(to: &a) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) }
        } == 0
        if !ok {
            Darwin.close(fd)
            return nil
        }
        Pacer.configure(adapterBitsPerSecond: Net.linkSpeed(of: fd))
    }

    private var drops = 0 // guarded by lock: datagrams given up on (adapter queue stayed full)

    /// Datagrams dropped on the Mac since the last call.
    func takeDrops() -> Int {
        lock.lock()
        defer { lock.unlock() }
        let n = drops
        drops = 0
        return n
    }

    func send(_ p: [UInt8], nonblocking: Bool = false) {
        p.withUnsafeBytes { buf in
            if let base = buf.baseAddress { send(base, count: buf.count, nonblocking: nonblocking) }
        }
    }

    func send(_ ptr: UnsafeRawPointer, count: Int, nonblocking: Bool = false) {
        if nonblocking {
            // Cursor updates must not wait behind a video burst or retry a full socket buffer.
            guard lock.try() else { return }
            defer { lock.unlock() }
            if !closed { _ = Darwin.send(fd, ptr, count, MSG_DONTWAIT) }
            return
        }
        Pacer.wait(bytes: count)
        for _ in 0..<200 {
            lock.lock()
            if closed { lock.unlock(); return }
            let r = Darwin.send(fd, ptr, count, 0)
            let err = errno
            lock.unlock()
            if r >= 0 || err != ENOBUFS { return }
            usleep(50) // socket buffer full during a keyframe burst
        }
        lock.lock()
        drops += 1
        lock.unlock()
    }

    /// After this returns nothing sends on the socket again; the reader thread closes the descriptor.
    func close() {
        lock.lock()
        closed = true
        lock.unlock()
    }

    private var isClosed: Bool {
        lock.lock()
        defer { lock.unlock() }
        return closed
    }

    /// Control messages from the viewer (see Screen.handle).
    func onMessage(_ f: @escaping (String) -> Void) {
        let fd = self.fd
        Thread.detachNewThread {
            var b = [UInt8](repeating: 0, count: 512) // the longest message, a latency reply `T...`, is about 70 bytes
            while !self.isClosed {
                let n = recv(fd, &b, b.count, 0)
                if n > 0, let m = String(bytes: b[0..<n], encoding: .utf8) { f(m) }
                else if n < 0 && errno != EAGAIN { usleep(100_000) } // ECONNREFUSED while the viewer isn't running
            }
            Darwin.close(fd)
        }
    }
}

/// Spreads video datagrams (all displays together) at the speed of the Mac's network adapter. A keyframe burst then
/// waits here instead of overflowing the adapter's queue, where macOS drops packets (lost chunk -> keyframe request ->
/// another burst). Up to `slack` of data may sit in the adapter's queue, so ordinary small frames never wait.
/// Pref `net.pace` (Mbit/s): absent = 95% of the adapter's link speed, 0 = off, N = N Mbit/s.
enum Pacer {
    private static let lock = NSLock()
    private static var nsPerByte = 0.0 // 0 = off
    private static var rateMbps = -1
    private static var wireFree: UInt64 = 0 // uptime ns when the data already handed to the adapter will be on the wire
    private static let slack: UInt64 = 2_000_000
    /// Per datagram on Ethernet besides our bytes: UDP 8, IPv4 20, Ethernet header + FCS 18, preamble + gap 20.
    private static let overhead = 66

    static func configure(adapterBitsPerSecond baud: UInt64) {
        let pref = UserDefaults.standard.object(forKey: "net.pace") as? Int
        let mbps = pref ?? Int(Double(baud) * 0.95 / 1e6)
        lock.lock()
        let changed = mbps != rateMbps
        rateMbps = mbps
        nsPerByte = mbps > 0 ? 8_000.0 / Double(mbps) : 0
        lock.unlock()
        if changed { log("video: adapter \(baud / 1_000_000) Mbit/s, pacing \(mbps > 0 ? "at \(mbps) Mbit/s" : "off")") }
    }

    static func wait(bytes: Int) {
        lock.lock()
        guard nsPerByte > 0 else { lock.unlock(); return }
        let now = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        let start = max(now, wireFree)
        wireFree = start + UInt64(Double(bytes + overhead) * nsPerByte)
        lock.unlock()
        if start > now + slack { usleep(UInt32((start - now - slack) / 1000)) }
    }
}

/// Wire ids (header flags bits 1-3): see docs/PROTOCOL.md.
enum VideoCodec: Int {
    case h264 = 0, hevc = 1, av1 = 2, vp9 = 3

    var label: String {
        switch self {
        case .h264: return "H.264"
        case .hevc: return "HEVC"
        case .av1: return "AV1"
        case .vp9: return "VP9"
        }
    }

    /// Encoded on the CPU with SVT-AV1 / libvpx instead of the media engine.
    var isSoftware: Bool { self == .av1 || self == .vp9 }
}

struct EncoderSettings: Equatable {
    var codec: VideoCodec = .h264
    var fps = 60
    var speed = false // PrioritizeEncodingSpeedOverQuality
    var mbps = 30
    var lowLatencyRC = true // Apple's low-latency rate control
    var ltr = false // long-term references: pref `enc.ltr` and a viewer that acknowledges frames (`X` bit 1)
}

/// XOR parity for one frame (docs/PROTOCOL.md "Loss recovery"; reference: windows/src/loss.rs `encode`).
/// Chunk i goes into group i % groups; one parity packet per group, sent after the frame's chunks, lets the viewer
/// rebuild one lost chunk per group without asking for anything.
struct FECEncoder {
    let count: Int, groups: Int, total: Int, chunk: Int
    private var acc: [[UInt8]]

    init(total: Int, chunk: Int, perGroup: Int) {
        count = (total + chunk - 1) / chunk
        groups = min(max(1, (count + perGroup - 1) / perGroup), max(count, 1))
        self.total = total
        self.chunk = chunk
        let lastLen = total - (count - 1) * chunk
        // A group's parity is as long as its longest member: a full chunk unless its only member is the last chunk.
        let n = count, c = chunk
        acc = (0..<groups).map { g in [UInt8](repeating: 0, count: g + 1 < n ? c : lastLen) }
    }

    /// XORs chunk `index` (`n` bytes at `src`) into its group.
    mutating func add(_ index: Int, _ src: UnsafeRawPointer, _ n: Int) {
        acc[index % groups].withUnsafeMutableBytes { dst in
            let d = dst.bindMemory(to: UInt8.self)
            let s = src.assumingMemoryBound(to: UInt8.self)
            for i in 0..<min(n, d.count) { d[i] ^= s[i] }
        }
    }

    /// Side-channel payloads (kind 0x04 first), one per group.
    func packets(flags: UInt8) -> [[UInt8]] {
        func be16(_ v: Int) -> [UInt8] { [UInt8((v >> 8) & 0xff), UInt8(v & 0xff)] }
        let head: [UInt8] = [0x04, flags] + be16(count) + be16(groups)
        let tail: [UInt8] = be16(chunk) + be16(total >> 16) + be16(total & 0xffff)
        return (0..<groups).map { g in head + be16(g) + tail + acc[g] }
    }

    /// The shared test vector (windows/src/loss.rs `test_vector`, tools/fec/vector.py). Run once before parity is
    /// first sent; parity stays off if this Swift code disagrees with the viewers.
    static let selfTestPassed: Bool = {
        let frame = (0..<5000).map { UInt8(truncatingIfNeeded: $0 * 31 + 7) }
        var e = FECEncoder(total: frame.count, chunk: 1400, perGroup: 2)
        frame.withUnsafeBytes { b in
            for c in 0..<e.count { e.add(c, b.baseAddress! + c * 1400, min(1400, frame.count - c * 1400)) }
        }
        let fnv = e.packets(flags: 0x03).map { p in p.reduce(UInt32(2166136261)) { ($0 ^ UInt32($1)) &* 16777619 } }
        let ok = fnv == [0xd730_9f94, 0x7e51_1493]
        log(ok ? "video: FEC self-test passed" : "video: FEC self-test FAILED (\(fnv)), parity stays off")
        return ok
    }()
}

/// Per-display numbers behind the once-a-second `latency display N` log line (docs/PROTOCOL.md, "Latency probe").
/// Fed from the capture queue, the encoder's output thread and the back-channel reader, so it has its own lock.
final class LatencyStats {
    private let lock = NSLock()
    private var since = nowUs()
    private var frames = 0, keys = 0, refines = 0, same = 0, bytes = 0
    private var refreshes = 0, keyRequests = 0, refreshRequests = 0, parityBytes = 0
    private var cap: [Double] = [], area: [Double] = [], enc: [Double] = [], snd: [Double] = []
    private var net: [Double] = [], back: [Double] = [], rx: [Double] = [], dec: [Double] = [], pres: [Double] = [], e2e: [Double] = []

    /// A captured frame: capture lag (ms, compositor frame time -> our callback) and changed area (% of the screen).
    func captured(lagMs: Double?, areaPct: Double?, unchanged: Bool) {
        lock.withLock {
            if let lagMs { cap.append(lagMs) }
            if let areaPct { area.append(areaPct) }
            if unchanged { same += 1 }
        }
    }

    /// An encoded frame went out: `bytes` on the wire (headers included; `parity` of them FEC), encode = capture
    /// callback -> encoder output; send = encoder output -> the frame's last datagram handed to the socket (send queue
    /// wait, Annex-B copy, FEC, pacer). `refresh`: an LTR refresh (a P-frame sent instead of a keyframe after a loss).
    func sent(bytes n: Int, parity: Int, key: Bool, refresh: Bool, refine: Bool, encodeMs: Double, sendMs: Double) {
        lock.withLock {
            frames += 1
            bytes += n
            parityBytes += parity
            if key { keys += 1 }
            if refresh { refreshes += 1 }
            if refine { refines += 1 }
            enc.append(encodeMs)
            snd.append(sendMs)
        }
    }

    /// The viewer lost something and asked for a keyframe (`K`) or an LTR refresh (`R`).
    func requested(key: Bool) {
        lock.withLock { if key { keyRequests += 1 } else { refreshRequests += 1 } }
    }

    /// A `T` reply from the viewer, all in ms. `backMs` = both network legs (and the two sockets' wake-ups).
    func reply(backMs: Double, rxMs: Double, decMs: Double, presMs: Double, e2eMs: Double) {
        lock.withLock {
            back.append(backMs)
            net.append(backMs / 2)
            rx.append(rxMs)
            dec.append(decMs)
            pres.append(presMs)
            e2e.append(e2eMs)
        }
    }

    /// Once a second while frames flow: the log line and the viewer's title text; nil otherwise.
    func flush(display: Int, drops: () -> Int) -> (line: String, title: String)? {
        lock.lock()
        let now = nowUs()
        guard frames > 0, now - since >= 1_000_000 else { lock.unlock(); return nil }
        let secs = Double(now - since) / 1e6
        func f(_ name: String, _ v: inout [Double]) -> String {
            guard !v.isEmpty else { return "" }
            v.sort()
            let p95 = v[min(v.count - 1, Int(Double(v.count) * 0.95))]
            let t = String(format: " | %@ %d %.1f/%.1f/%.1f", name, v.count, v[v.count / 2], p95, v.last!)
            v.removeAll(keepingCapacity: true)
            return t
        }
        let encP50 = enc.sorted()[enc.count / 2], encMax = enc.max() ?? 0
        let e2eP50 = e2e.isEmpty ? nil : e2e.sorted()[e2e.count / 2]
        var line = String(format: "latency display %d: %.1f fps %.0f KB/s (%.1f Mbit/s) key %d refine %d same %d drop %d ltr %d req K%d/R%d fec %.1f%%",
                          display + 1, Double(frames) / secs, Double(bytes) / secs / 1000, Double(bytes) * 8 / secs / 1e6,
                          keys, refines, same, drops(), refreshes, keyRequests, refreshRequests,
                          bytes > 0 ? Double(parityBytes) / Double(bytes) * 100 : 0)
        line += f("cap", &cap) + f("enc", &enc) + f("send", &snd) + f("net", &net) + f("back", &back) + f("rx", &rx)
        line += f("dec", &dec) + f("pres", &pres) + f("e2e", &e2e) + f("area%", &area)
        line += " (n p50/p95/max ms)"
        var title = String(format: "Mac encode %.1f ms (max %.1f)", encP50, encMax)
        if let e2eP50 { title += String(format: " · capture to screen %.1f ms", e2eP50) }
        frames = 0; keys = 0; refines = 0; same = 0; bytes = 0
        refreshes = 0; keyRequests = 0; refreshRequests = 0; parityBytes = 0
        since = now
        lock.unlock()
        return (line, title)
    }
}

/// When each display last handed a captured frame to the encoder. All displays share one media engine, so a
/// refinement re-encode (a whole extra frame of engine time) waits while another display is busy (pref `enc.refine.yield`).
enum EngineBusy {
    private static let lock = NSLock()
    private static var last: [Int: UInt64] = [:] // display index -> uptime ns of its last captured frame sent to the encoder

    static func mark(_ index: Int, _ now: UInt64) { lock.withLock { last[index] = now } }
    static func clear(_ index: Int) { lock.withLock { _ = last.removeValue(forKey: index) } }
    /// Another display encoded a captured frame within the last 100 ms (one tick).
    static func othersBusy(_ index: Int, _ now: UInt64) -> Bool {
        lock.withLock { last.contains { $0.key != index && now &- $0.value < 100_000_000 } }
    }
}

final class Screen: NSObject, SCStreamOutput, SCStreamDelegate {
    static let vendor: UInt32 = 0x5342
    let index: Int, w: Int, h: Int
    let display: CGVirtualDisplay
    let link: Link
    let q: DispatchQueue
    var stream: SCStream?
    let cfg = SCStreamConfiguration()
    /// Called on the main queue if capture fails or stops on its own.
    var onError: ((String) -> Void)?
    /// Called on the main queue when the viewer changes cursor overlay mode.
    var onCursorOverlayChange: (() -> Void)?
    private let stateLock = NSLock()
    private var stopped = false // guarded by stateLock: stop() cancels any startup still in flight
    private var cursorOverlay = false // guarded by stateLock
    private var visibleSince = nowUs() // guarded by stateLock, .max while minimized
    private var presented = false // T reply for a frame shown since the viewer opened or came back
    private var nativeUntil = Date.distantPast // viewer repeats its request every 2 s, even on a static desktop
    var showingOnPC: Bool {
        stateLock.withLock { !stopped && stream != nil && presented && nativeUntil > Date() }
    }
    private var encodeFailures = 0
    private var encoderReady = false
    // Only touched on q (or in init, before capture starts):
    var session: VTCompressionSession?
    var soft: OpaquePointer? // SBSoftEncoder*, used instead of `session` for AV1 / VP9
    let softQ = DispatchQueue(label: "softenc", qos: .userInteractive) // serial: conversion + encode
    var softBusy = false // on q
    var softPending: (CVPixelBuffer, UInt64)? // newest frame (and its capture time) that arrived while the encoder was busy (on q)
    var enc = EncoderSettings()
    var last: CVPixelBuffer?
    var forceKey = true
    var forceRefresh = false // on q: next frame is an LTR refresh (the viewer asked `R`)
    var ltrOn = false // on q: this session encodes long-term references
    var hidden = false // on q: the PC viewer is minimized, so capture idles and nothing is encoded
    var cursorV2 = false // on q: the viewer announced `X` bit 2
    var lastForced: UInt64 = 0
    var pts: CMTimeValue = 0
    // Pointer-based frame-rate cap and post-motion refinement (tick(), every 100 ms on q):
    // These four are read on every tick, so a value from the PC (Exp) applies within 100 ms.
    /// Pref `cap.inactive`: fps for a display the pointer has left (0 = never cap). Only the capture rate changes.
    private var inactiveFps: Int { Exp.int("cap.inactive", default: 30) }
    /// Pref `cap.away` (ms, default 500; was a fixed 3000): how long the pointer must be away before `cap.inactive` applies.
    private var awayNs: UInt64 { UInt64(Exp.int("cap.away", default: 500)) * 1_000_000 }
    /// Pref `enc.refine`: how many times the still picture is re-encoded after motion stops, so the encoder can sharpen
    /// it (default 1, was 2; 0 = off; an old bool true reads as 1).
    private var refineCount: Int { Exp.int("enc.refine", default: 1) }
    /// Pref `enc.refine.yield` (default true): a refinement waits (up to 1 s) while another display is encoding motion.
    private var refineYield: Bool { Exp.bool("enc.refine.yield", default: true) }
    private var refineWaits = 0 // on q: ticks the pending refinement has waited for other displays
    /// Pref `enc.sendq` (default true): the encoder's output callback only hands the frame to `sendQ` and returns, so
    /// packetizing, FEC, the pacer and the sockets never hold up this session's (or another's) next encoded frame.
    /// On q; a change from the PC rebuilds the encoder (applyExperimental).
    private var sendQOn = Exp.bool("enc.sendq", default: true)
    /// Serial per display: frames leave in encode order. Only used when `enc.sendq` is on.
    let sendQ: DispatchQueue
    /// Pref `enc.color` (default true): capture in sRGB with the BT.709 matrix (what the PC viewer assumes) and tag the
    /// encoder with the colour of capture's buffers, so VideoToolbox has nothing to convert. On q, as `sendQOn`.
    private var colorOn = Exp.bool("enc.color", default: true)
    private var expGen = Exp.generation // on q: the Exp change last applied
    private var colorTags: [CFString: String] = [:] // on q: session colour keys -> capture's buffer values
    private var colorCheckIn = 0 // on q: frames until capture's colour tags are looked at again
    private var ticker: DispatchSourceTimer?
    var inactive = false // on q
    private var awaySince: UInt64 = 0 // on q: uptime ns when the pointer left this display; 0 = it is here
    private var burst = 0 // on q: frames captured since the screen was last quiet for 300 ms
    private var lastCapture: UInt64 = 0 // on q
    private var refinesLeft = 0 // on q
    let stats = LatencyStats()
    /// Pref `enc.ltr` (default off): long-term references, so a lost packet costs a small refresh frame instead of a
    /// keyframe (docs/PROTOCOL.md "Loss recovery"). Needs Apple's low-latency encoder, which it turns on.
    /// Read at each `X` (every 2 s), so a value from the PC applies then.
    static var ltrPref: Bool { Exp.bool("enc.ltr", default: false) }
    /// Pref `net.fec`: one parity packet per this many chunks (0 = no FEC), for viewers that announce `X` bit 0.
    static var fecPref: Int { Exp.int("net.fec", default: 20) }
    // Guarded by lossLock (back-channel reader, encoder output thread, q):
    private let lossLock = NSLock()
    private var fecPerGroup = 0 // 0 = the viewer did not ask for parity
    private var ltrTokens: [UInt32: NSNumber] = [:] // frame id -> the encoder's LTR token, until acknowledged
    private var ltrAcked: [NSNumber] = [] // acknowledged tokens not yet handed to the encoder
    // Only touched under sendLock:
    var frameID = UInt32.random(in: .min ... .max)
    var sendBuf = [UInt8](repeating: 0, count: HDR + CHUNK)
    let sendLock = NSLock()

    /// Must be called on the main thread (the display's dispatch queue).
    /// `label`/`key` identify the PC monitor behind this display; macOS remembers its arrangement by them.
    init?(index: Int, w: Int, h: Int, link: Link, settings: EncoderSettings, label: String? = nil, key: String? = nil) {
        self.index = index
        self.w = w
        self.h = h
        self.link = link
        q = DispatchQueue(label: "screen\(index)", qos: .userInteractive)
        sendQ = DispatchQueue(label: "send\(index)", qos: .userInteractive)
        let d = CGVirtualDisplayDescriptor()
        d.queue = DispatchQueue.main
        d.name = label.map { "\($0) (ScreenBridge)" } ?? "ScreenBridge \(index + 1)"
        d.maxPixelsWide = UInt32(w * 2) // room for Retina modes
        d.maxPixelsHigh = UInt32(h * 2)
        d.sizeInMillimeters = CGSize(width: Double(w) / 110 * 25.4, height: Double(h) / 110 * 25.4)
        // Sonoma+ needs a nonzero vendor and distinct serials; fixed values let macOS remember the arrangement.
        d.vendorID = Self.vendor
        if let key {
            // FNV-1a of the monitor's stable key: the same PC monitor always gets the same serial, whatever slot it is in.
            var h: UInt32 = 2166136261
            for b in key.utf8 { h = (h ^ UInt32(b)) &* 16777619 }
            d.productID = 0x1000
            d.serialNum = h == 0 ? 1 : h
        } else {
            d.productID = 0x1000 + UInt32(index)
            d.serialNum = UInt32(index + 1)
        }
        guard let vd = CGVirtualDisplay(descriptor: d) else {
            log("display \(index + 1): macOS refused to create the virtual display")
            return nil
        }
        display = vd
        enc = settings
        Activity.setDisplayVisible(index: index, visible: true)
        super.init()
        setMode(fps: enc.fps)
        encoderReady = makeSession()
        link.onMessage { [weak self] m in self?.handle(m) }
    }

    static func retina(_ index: Int) -> Bool { UserDefaults.standard.bool(forKey: "retina.\(index)") }

    /// Retina draws at 2x the "looks like" size (picked in System Settings > Displays); capture still scales to w×h,
    /// so the stream and the PC side don't change.
    func setMode(fps: Int) {
        let s = CGVirtualDisplaySettings()
        let retina = Self.retina(index)
        s.hiDPI = retina ? 1 : 0
        let looks = retina ? [1, 0.875, 0.75, 2.0 / 3] : [1.0]
        s.modes = looks.map {
            let k = retina ? 2.0 : 1.0
            return CGVirtualDisplayMode(width: UInt32(Int(Double(w) * $0) & ~1) * UInt32(k), height: UInt32(Int(Double(h) * $0) & ~1) * UInt32(k),
                                        refreshRate: CGFloat(fps))
        }
        if !display.apply(s) { log("display \(index + 1): \(fps) Hz mode rejected") }
        // What macOS actually runs (a 120 Hz request that silently stays at 60 shows here).
        DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in
            guard let self, let m = CGDisplayCopyDisplayMode(self.display.displayID) else { return }
            log("display \(self.index + 1): mode \(m.pixelWidth)x\(m.pixelHeight) at \(Int(m.refreshRate.rounded())) Hz (asked \(fps))")
        }
    }

    /// (Re)creates the encoder from `enc`. False if it couldn't be set up.
    @discardableResult
    func makeSession() -> Bool {
        // Pref `enc.llrc` (bool) overrides the viewer's "L" message. Off = ~7 ms encode instead of ~9.5 ms (measured 2026-11-15).
        if let o = Exp.optionalBool("enc.llrc") { enc.lowLatencyRC = o }
        // Pref `enc.speed` (bool, default true) overrides the viewer's "S". Measured 2026-12-10 (tools/vtbench, M1 Pro):
        // speed priority cuts HEVC encode p50 ~3.5 ms and p95 4-10 ms for ~50% more bytes; it is refused with LLRC on.
        enc.speed = UserDefaults.standard.object(forKey: "enc.speed") as? Bool ?? true
        if let s = session { VTCompressionSessionInvalidate(s) }
        session = nil
        // Destroyed on its own queue so an encode in flight finishes first (softQ never waits on q).
        softQ.sync {
            if let e = self.soft { sb_soft_destroy(e) }
            self.soft = nil
        }
        softBusy = false
        softPending = nil
        if enc.codec.isSoftware {
            if sb_soft_available(Int32(enc.codec.rawValue)) == 0 {
                log("display \(index + 1): \(enc.codec.label) isn't available in this build, using H.264")
                enc.codec = .h264
            } else {
                var err = [CChar](repeating: 0, count: 160)
                soft = sb_soft_create(Int32(enc.codec.rawValue), Int32(w), Int32(h), Int32(enc.fps), Int32(enc.mbps * 1000), &err, err.count)
                guard soft != nil else {
                    log("display \(index + 1): \(enc.codec.label) encoder failed: \(String(cString: err))")
                    return false
                }
                forceKey = true
                pts = 0
                log("display \(index + 1): \(enc.codec.label) (software), \(enc.fps) fps, \(enc.mbps) Mbps")
                return true
            }
        }
        lossLock.withLock {
            ltrTokens.removeAll()
            ltrAcked.removeAll()
        }
        ltrOn = false
        forceRefresh = false
        var spec: [String: Any] = [kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder as String: true]
        // Long-term references exist only in Apple's low-latency encoder (WWDC21 10158), so enc.ltr turns it on.
        if enc.lowLatencyRC || enc.ltr { spec[kVTVideoEncoderSpecification_EnableLowLatencyRateControl as String] = true }
        func create() -> OSStatus {
            VTCompressionSessionCreate(
                allocator: nil, width: Int32(w), height: Int32(h),
                codecType: enc.codec == .hevc ? kCMVideoCodecType_HEVC : kCMVideoCodecType_H264,
                encoderSpecification: spec as CFDictionary, imageBufferAttributes: nil, compressedDataAllocator: nil,
                outputCallback: nil, refcon: nil, compressionSessionOut: &session)
        }
        var st = create()
        if st != noErr && spec[kVTVideoEncoderSpecification_EnableLowLatencyRateControl as String] != nil {
            log("display \(index + 1): low-latency rate control unavailable (\(st)), using normal rate control")
            spec.removeValue(forKey: kVTVideoEncoderSpecification_EnableLowLatencyRateControl as String)
            st = create()
        }
        guard st == noErr, let s = session else { log("display \(index + 1): encoder failed (\(st))"); return false }
        var props: [CFString: CFTypeRef] = [
            kVTCompressionPropertyKey_RealTime: kCFBooleanTrue,
            kVTCompressionPropertyKey_ProfileLevel: enc.codec == .hevc ? kVTProfileLevel_HEVC_Main_AutoLevel : kVTProfileLevel_H264_ConstrainedHigh_AutoLevel,
            kVTCompressionPropertyKey_AllowFrameReordering: kCFBooleanFalse,
            kVTCompressionPropertyKey_AverageBitRate: NSNumber(value: enc.mbps * 1_000_000),
            kVTCompressionPropertyKey_ExpectedFrameRate: NSNumber(value: enc.fps),
            // Keyframes only when the viewer asks ("K"): a periodic one would be a burst on an otherwise quiet link.
            kVTCompressionPropertyKey_MaxKeyFrameInterval: NSNumber(value: 1_000_000),
            kVTCompressionPropertyKey_MaximizePowerEfficiency: kCFBooleanFalse,
        ]
        // Hand each frame back before taking the next (no look-ahead buffering). Pref `enc.delay0` = false to A/B it.
        if UserDefaults.standard.object(forKey: "enc.delay0") as? Bool ?? true {
            props[kVTCompressionPropertyKey_MaxFrameDelayCount] = NSNumber(value: 0)
        }
        if enc.speed { props[kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality] = kCFBooleanTrue }
        for (k, v) in colorTags { props[k] = v as CFString } // capture's colour, learnt from its first frame (matchColor)
        for (k, v) in props {
            let r = VTSessionSetProperty(s, key: k, value: v)
            if r != noErr { log("display \(index + 1): \(k) rejected (\(r))") }
        }
        if enc.ltr && spec[kVTVideoEncoderSpecification_EnableLowLatencyRateControl as String] != nil {
            let r = VTSessionSetProperty(s, key: kVTCompressionPropertyKey_EnableLTR, value: kCFBooleanTrue)
            ltrOn = r == noErr
            log("display \(index + 1): long-term references \(ltrOn ? "on" : "rejected (\(r))")")
        }
        let prep = VTCompressionSessionPrepareToEncodeFrames(s)
        if prep != noErr { log("display \(index + 1): encoder prepare failed (\(prep))") }
        forceKey = true
        pts = 0
        log("display \(index + 1): \(enc.codec.label), \(enc.fps) fps, \(enc.mbps) Mbps\(enc.speed ? ", speed priority" : "")\(enc.lowLatencyRC ? "" : ", standard rate control")")
        return prep == noErr
    }

    /// Control messages from the viewer: "K", "B<mbps>", "C264"/"C265"/"CAV1"/"CVP9", "F60"/"F120", "S0"/"S1", "L0"/"L1", "P0"/"P1".
    /// Loss recovery (docs/PROTOCOL.md): "X<bits>" what the viewer supports, "A<id>" it decoded LTR frame id,
    /// "R<id>" it lost something and holds acknowledged references (answered with an LTR refresh, else a keyframe).
    /// "E<key>=<value>": an experimental setting from the PC (Exp).
    func handle(_ m: String) {
        if m == "K" {
            stats.requested(key: true)
            return requestKey()
        }
        if m.first == "T" { return probeReply(m) }
        if m.first == "E" {
            stateLock.withLock {
                guard !stopped else { return } // a late datagram must not outlive Exp.clear()
                Exp.receive(m)
                if m == "Edisplay.native_off=1" { nativeUntil = Date().addingTimeInterval(6) }
            }
            return
        }
        if m.first == "A" {
            if let id = UInt32(m.dropFirst()) { lossLock.withLock { if let t = ltrTokens.removeValue(forKey: id) { ltrAcked.append(t) } } }
            return
        }
        if m.first == "R" {
            stats.requested(key: false)
            return requestRefresh()
        }
        q.async {
            var e = self.enc
            let v = Int(m.dropFirst())
            switch m.first {
            case "B": if let v, (1...200).contains(v) { e.mbps = v }
            case "C":
                switch m {
                case "C265": e.codec = .hevc
                case "CAV1": e.codec = .av1
                case "CVP9": e.codec = .vp9
                default: e.codec = .h264
                }
            case "F": if let v, v == 60 || v == 120 { e.fps = v }
            case "S": e.speed = UserDefaults.standard.object(forKey: "enc.speed") as? Bool ?? true
            // Pref `enc.llrc` wins over the viewer (which repeats "L" every 2 s), as in makeSession().
            case "L": e.lowLatencyRC = Exp.optionalBool("enc.llrc") ?? (m == "L1")
            case "X":
                guard let v else { return }
                let fec = v & 1 != 0 && Self.fecPref > 0 && FECEncoder.selfTestPassed ? Self.fecPref : 0
                let changed = self.lossLock.withLock { () -> Bool in
                    defer { self.fecPerGroup = fec }
                    return self.fecPerGroup != fec
                }
                if changed { log("display \(self.index + 1): FEC \(fec > 0 ? "1 parity per \(fec) chunks" : "off")") }
                e.ltr = v & 2 != 0 && Self.ltrPref && !e.codec.isSoftware
                let v2 = v & 4 != 0  // cursor state v2 for the PC's predicted pointer
                if self.cursorV2 != v2 {
                    self.cursorV2 = v2
                    CursorFeed.shared.setV2(self, v2)
                    log("display \(self.index + 1): cursor state \(v2 ? "v2 (PC predicts the pointer)" : "v1")")
                }
            case "V":
                guard m == "V0" || m == "V1", self.hidden != (m == "V0") else { return }
                self.hidden = m == "V0"
                self.stateLock.withLock {
                    self.visibleSince = self.hidden ? .max : nowUs()
                    self.presented = false
                }
                Activity.setDisplayVisible(index: self.index, visible: !self.hidden)
                self.applyFrameInterval()
                if !self.hidden { self.requestKey() } // the screen may have changed while hidden
                return
            case "P":
                guard m == "P0" || m == "P1" else { return }
                let overlay = m == "P1"
                self.stateLock.lock()
                guard !self.stopped, self.cursorOverlay != overlay else { self.stateLock.unlock(); return }
                self.cursorOverlay = overlay
                let st = self.stream
                // Submit under the same lock as stop(), so a late P1 cannot re-register a stopped screen.
                if overlay { CursorFeed.shared.register(self) } else { CursorFeed.shared.unregister(self) }
                self.stateLock.unlock()
                self.cfg.showsCursor = !overlay
                st?.updateConfiguration(self.cfg) { err in if let err { log("cursor overlay change: \(err)") } }
                DispatchQueue.main.async { self.onCursorOverlayChange?() }
                return
            default: return
            }
            let old = self.enc
            guard e != old else { return }
            self.enc = e
            if e.fps != old.fps {
                DispatchQueue.main.async { self.setMode(fps: e.fps) }
                self.applyFrameInterval()
            }
            let sameEncoder = (e.codec, e.fps, e.speed) == (old.codec, old.fps, old.speed)
                && (e.codec.isSoftware || (e.lowLatencyRC, e.ltr) == (old.lowLatencyRC, old.ltr))  // LLRC/LTR are VideoToolbox-only
            if sameEncoder, let s = self.session {
                VTSessionSetProperty(s, key: kVTCompressionPropertyKey_AverageBitRate, value: NSNumber(value: e.mbps * 1_000_000))
                log("display \(self.index + 1): bitrate \(e.mbps) Mbps")
            } else if sameEncoder, let sw = self.soft, sb_soft_set_bitrate(sw, Int32(e.mbps * 1000)) == 0 {
                log("display \(self.index + 1): bitrate \(e.mbps) Mbps")
            } else if self.makeSession() {
                if let pb = self.last { self.encode(pb, captured: nowUs()) } // show the change even on a static screen
            } else {
                self.encoderReady = false
                DispatchQueue.main.async { self.onError?("The Mac's video encoder couldn't switch to those settings.") }
            }
        }
    }

    /// Latency probe reply `T<frame_id> <t_capture_us> <t_encoded_us> <rx_us> <dec_us> <pres_us>` (docs/PROTOCOL.md).
    /// The first two are our own clock, echoed; the last three are the PC's, counted from that frame's first chunk.
    private func probeReply(_ m: String) {
        let now = nowUs()
        let f = m.dropFirst().split(whereSeparator: { $0 == " " || $0 == "\n" || $0 == "\r" })
        guard f.count >= 6, UInt32(f[0]) != nil, let tc = UInt64(f[1]), let te = UInt64(f[2]),
              let rx = UInt64(f[3]), let dec = UInt64(f[4]), let pres = UInt64(f[5]),
              tc <= te, te <= now, now - te < 10_000_000, rx <= dec, dec <= pres else { return }
        stateLock.withLock { if tc >= visibleSince { presented = true } }
        // Round trip minus the PC's own time: both network legs, plus send/receive wake-ups on each side.
        let back = max(0, Double(Int64(now - te) - Int64(pres)))
        let e2e = Double(te - tc) + back / 2 + Double(pres)
        stats.reply(backMs: back / 1000, rxMs: Double(rx) / 1000, decMs: Double(dec - rx) / 1000,
                    presMs: Double(pres - dec) / 1000, e2eMs: e2e / 1000)
        report()
    }

    /// Logs the per-second line (and updates the viewer's title) while frames flow.
    private func report() {
        guard let r = stats.flush(display: index, drops: link.takeDrops) else { return }
        link.send([UInt8](repeating: 0, count: HDR) + [0x01] + Array(r.title.utf8))
        log(r.line)
    }

    /// On q: pushes the current capture rate (normal, inactive cap, or 1 fps while the viewer is minimized) to the stream.
    private func applyFrameInterval() {
        cfg.minimumFrameInterval = frameInterval
        stream?.updateConfiguration(cfg) { err in if let err { log("display \(self.index + 1): frame interval change: \(err)") } }
    }

    /// On q every 100 ms.
    /// 1. A display the pointer left `cap.away` ago (default 0.5 s) captures at `cap.inactive` fps; it gets its full rate back within 100 ms of
    ///    the pointer returning. Same encoder, no keyframe: only SCStream's minimum frame interval changes. This halves what
    ///    a busy side screen (a video, a build log) costs the shared media engine and the 100 Mbit link.
    /// 2. After a burst of motion (4+ frames) and 300 ms of stillness, the still picture is encoded `enc.refine` more times: frames
    ///    during motion are coarse, and a static screen otherwise never gets another frame to sharpen it.
    private func tick() {
        let now = DispatchTime.now().uptimeNanoseconds
        let g = Exp.generation
        if g != expGen {
            expGen = g
            applyExperimental()
        }
        if inactiveFps > 0 && inactiveFps < enc.fps {
            let here = CGEvent(source: nil).map { CGDisplayBounds(display.displayID).contains($0.location) } ?? true
            if here { awaySince = 0 } else if awaySince == 0 { awaySince = now }
            let want = !here && now - awaySince >= awayNs
            if want != inactive {
                inactive = want
                applyFrameInterval()
            }
        } else if inactive {
            inactive = false
            applyFrameInterval()
        }
        if burst > 0 && now - lastCapture >= 300_000_000 {
            if burst >= 4 && refineCount > 0 && !hidden { refinesLeft = refineCount; refineWaits = 0 }
            burst = 0
        }
        if refinesLeft > 0 {
            if refineYield && refineWaits < 10 && EngineBusy.othersBusy(index, now) {
                refineWaits += 1 // another display is in motion: don't take the engine from it
            } else {
                refinesLeft -= 1
                if !hidden, let pb = last { encode(pb, captured: nowUs(), refine: true) }
            }
        }
    }

    /// On q: the PC changed an experimental setting (Exp). Those read once per encoder or capture take effect here;
    /// the rest are read live (tick, `X`, `L`).
    private func applyExperimental() {
        var rebuild = false
        let wasQueued = sendQOn
        let sq = Exp.bool("enc.sendq", default: true)
        if sq != sendQOn {
            sendQOn = sq
            rebuild = true
        }
        let co = Exp.bool("enc.color", default: true)
        if co != colorOn {
            colorOn = co
            if co {
                cfg.colorSpaceName = CGColorSpace.sRGB
                cfg.colorMatrix = CGDisplayStream.yCbCrMatrix_ITU_R_709_2
            } else {
                let plain = SCStreamConfiguration() // capture's own defaults
                cfg.colorSpaceName = plain.colorSpaceName
                cfg.colorMatrix = plain.colorMatrix
            }
            stream?.updateConfiguration(cfg) { err in if let err { log("display \(self.index + 1): colour change: \(err)") } }
            colorTags = [:] // learnt again from the next frame (on), or none (off)
            colorCheckIn = 0
            rebuild = true
        }
        if inactive { applyFrameInterval() } // `cap.inactive` may have changed
        guard rebuild, !enc.codec.isSoftware else { return }
        if makeSession() {
            if wasQueued && !sendQOn { sendQ.sync {} } // frames already queued leave before the next ones go out directly
            if !hidden, let pb = last { encode(pb, captured: nowUs()) }
        } else {
            encoderReady = false
            DispatchQueue.main.async { self.onError?("The Mac's video encoder couldn't restart with the PC's experimental settings.") }
        }
    }

    private var isStopped: Bool {
        stateLock.lock()
        defer { stateLock.unlock() }
        return stopped
    }

    var hasCursorOverlay: Bool {
        stateLock.lock()
        defer { stateLock.unlock() }
        return cursorOverlay && !stopped
    }

    func start() {
        guard encoderReady else {
            DispatchQueue.main.async { self.onError?("The Mac's hardware video encoder couldn't start for this display.") }
            return
        }
        SCShareableContent.getExcludingDesktopWindows(false, onScreenWindowsOnly: false) { content, err in
            if self.isStopped { return }
            if let err {
                DispatchQueue.main.async { self.onError?("Screen capture unavailable: \(err.localizedDescription)") }
                return
            }
            guard let scd = content?.displays.first(where: { $0.displayID == self.display.displayID }) else {
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) { if !self.isStopped { self.start() } } // not visible yet
                return
            }
            // Configuration and back-channel changes share q, including P1 arriving before capture starts.
            self.q.async {
                if self.isStopped { return }
                let cfg = self.cfg
                cfg.width = self.w
                cfg.height = self.h
                cfg.minimumFrameInterval = self.frameInterval
                cfg.pixelFormat = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
                if self.colorOn {
                    // What the PC viewer assumes (BT.709 matrix, video range, sRGB-like gamma, 709 primaries). Unset,
                    // capture uses the virtual display's own colour space, which the encoder may then convert.
                    cfg.colorSpaceName = CGColorSpace.sRGB
                    cfg.colorMatrix = CGDisplayStream.yCbCrMatrix_ITU_R_709_2
                }
                cfg.showsCursor = !self.hasCursorOverlay
                cfg.queueDepth = 6 // we keep one surface as `last`, the encoder holds a few
                let st = SCStream(filter: SCContentFilter(display: scd, excludingWindows: []), configuration: cfg, delegate: self)
                do {
                    try st.addStreamOutput(self, type: .screen, sampleHandlerQueue: self.q)
                } catch {
                    DispatchQueue.main.async { self.onError?("Capture setup failed: \(error.localizedDescription)") }
                    return
                }
                self.stateLock.lock()
                let cancelled = self.stopped
                if !cancelled { self.stream = st }
                self.stateLock.unlock()
                if cancelled { return }
                st.startCapture { e in
                    if let e { DispatchQueue.main.async { self.onError?("Capture failed: \(e.localizedDescription)") } }
                    if self.isStopped { st.stopCapture { _ in } } // stop() raced with startup
                }
                let t = DispatchSource.makeTimerSource(queue: self.q)
                t.schedule(deadline: .now() + .milliseconds(100), repeating: .milliseconds(100), leeway: .milliseconds(20))
                t.setEventHandler { [weak self] in self?.tick() }
                t.resume()
                self.ticker = t
                log("display \(self.index + 1) (id \(self.display.displayID)): \(self.w)x\(self.h) streaming")
            }
        }
    }

    /// Stops streaming. The virtual display disappears when this object is released.
    func stop() {
        stateLock.lock()
        stopped = true
        cursorOverlay = false
        CursorFeed.shared.unregister(self)
        let st = stream
        stream = nil
        stateLock.unlock()
        st?.stopCapture { _ in }
        link.close()
        Activity.setDisplayVisible(index: index, visible: false)
        // Asynchronous on purpose: the encoder queue may be waiting on the main queue, and this runs on main.
        q.async {
            self.ticker?.cancel()
            self.ticker = nil
            self.refinesLeft = 0
            EngineBusy.clear(self.index)
            if let s = self.session { VTCompressionSessionInvalidate(s) }
            self.session = nil
            self.last = nil
            self.softPending = nil
            self.softQ.async { // after any encode in flight
                if let e = self.soft { sb_soft_destroy(e) }
                self.soft = nil
            }
        }
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sb: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .screen, sb.isValid,
              let info = (CMSampleBufferGetSampleAttachmentsArray(sb, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]])?.first,
              let raw = info[.status] as? Int, SCFrameStatus(rawValue: raw) == .complete,
              let pb = sb.imageBuffer else { return }
        let captured = nowUs()
        last = pb
        var lag: Double?
        if let dt = info[.displayTime] as? UInt64 { // how late does capture hand us the frame?
            var tb = mach_timebase_info_data_t(); mach_timebase_info(&tb)
            lag = Double(Int64(bitPattern: mach_absolute_time() &- dt)) * Double(tb.numer) / Double(tb.denom) / 1e6
        }
        // How much of the screen changed. Nothing changed and the pointer isn't painted into the video (overlay on):
        // the encoder would only make an empty frame, so skip it. With the pointer in the video, a pointer-only move might
        // not be listed in the dirty rects, so such frames are still encoded.
        var areaPct: Double?
        var unchanged = false
        if let rects = info[.dirtyRects] as? [NSDictionary] {
            var px = 0.0
            for r in rects { if let rect = CGRect(dictionaryRepresentation: r as CFDictionary) { px += rect.width * rect.height } }
            areaPct = min(100, px / Double(w * h) * 100)
            unchanged = rects.isEmpty
        }
        stats.captured(lagMs: lag, areaPct: areaPct, unchanged: unchanged)
        if hidden || (unchanged && !forceKey && hasCursorOverlay) { return }
        burst += 1
        lastCapture = DispatchTime.now().uptimeNanoseconds
        EngineBusy.mark(index, lastCapture)
        refinesLeft = 0
        if colorOn && !enc.codec.isSoftware { matchColor(pb) }
        encode(pb, captured: captured)
    }

    /// On q, before encoding: gives the encoder the colour tags capture's buffers carry, so VideoToolbox doesn't convert
    /// each frame (vtbench: a primaries mismatch cost +4 ms). Looked at on the first frame and every 300th after.
    private func matchColor(_ pb: CVPixelBuffer) {
        colorCheckIn -= 1
        guard colorCheckIn <= 0 else { return }
        colorCheckIn = 300
        let a = CVBufferCopyAttachments(pb, .shouldPropagate) as NSDictionary?
        var want: [CFString: String] = [:]
        for (vtKey, cvKey) in [(kVTCompressionPropertyKey_ColorPrimaries, kCVImageBufferColorPrimariesKey),
                               (kVTCompressionPropertyKey_TransferFunction, kCVImageBufferTransferFunctionKey),
                               (kVTCompressionPropertyKey_YCbCrMatrix, kCVImageBufferYCbCrMatrixKey)] {
            if let v = a?[cvKey as String] as? String { want[vtKey] = v }
        }
        guard want != colorTags else { return }
        let first = colorTags.isEmpty
        colorTags = want
        let f = CVPixelBufferGetPixelFormatType(pb)
        let fourcc = String(bytes: [24, 16, 8, 0].map { UInt8((f >> UInt32($0)) & 0xff) }, encoding: .ascii) ?? "\(f)"
        log("display \(index + 1): capture \(fourcc) \(CVPixelBufferGetWidth(pb))x\(CVPixelBufferGetHeight(pb)), IOSurface \(CVPixelBufferGetIOSurface(pb) != nil ? "yes" : "NO"), colour \(want.isEmpty ? "untagged" : want.values.sorted().joined(separator: "/")); encoder tagged to match")
        guard let s = session else { return }
        let refused = want.filter { VTSessionSetProperty(s, key: $0.key, value: $0.value as CFString) != noErr }
        if !refused.isEmpty {
            log("display \(index + 1): encoder refused a colour tag on the fly, recreating it")
            makeSession()
        } else if !first {
            forceKey = true // new tags go out with the next parameter sets
        }
    }

    /// On q. 1 fps while hidden keeps `last` fresh for the keyframe sent on restore.
    var frameInterval: CMTime {
        if hidden { return CMTime(value: 1, timescale: 1) }
        return CMTime(value: 1, timescale: CMTimeScale(inactive ? inactiveFps : enc.fps))
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        stateLock.withLock { visibleSince = .max; presented = false }
        DispatchQueue.main.async { self.onError?("Capture stopped: \(error.localizedDescription)") }
    }

    /// `captured`: when the picture reached us (nowUs), for the latency probe; re-encodes of `last` pass the current time.
    func encode(_ pb: CVPixelBuffer, captured: UInt64, refine: Bool = false) {
        if enc.codec.isSoftware { return encodeSoft(pb, captured: captured, refine: refine) }
        guard let s = session else { return }
        var opts: [String: Any] = [:]
        var refresh = false
        if forceKey {
            opts[kVTEncodeFrameOptionKey_ForceKeyFrame as String] = true
            forceKey = false
            forceRefresh = false
        } else if forceRefresh {
            // A P-frame that references only acknowledged LTR frames (the encoder makes a keyframe if it has none).
            opts[kVTEncodeFrameOptionKey_ForceLTRRefresh as String] = true
            forceRefresh = false
            refresh = true
        }
        if ltrOn {
            let acked: [NSNumber] = lossLock.withLock {
                defer { ltrAcked.removeAll() }
                return ltrAcked
            }
            if !acked.isEmpty { opts[kVTEncodeFrameOptionKey_AcknowledgedLTRTokens as String] = acked }
        }
        let props: CFDictionary? = opts.isEmpty ? nil : opts as CFDictionary
        let codec = enc.codec // frames still in flight after a codec switch keep their own label
        let viaQueue = sendQOn
        // Evenly spaced timestamps, not capture times: measured on M1 Pro, wall-clock PTS makes the
        // low-latency encoder hold most frames ~12 ms (median 11.6 ms vs 1.7 ms).
        pts += 1
        let r = VTCompressionSessionEncodeFrame(
            s, imageBuffer: pb, presentationTimeStamp: CMTime(value: pts, timescale: CMTimeScale(enc.fps)),
            duration: .invalid, frameProperties: props, infoFlagsOut: nil
        ) { [weak self] status, _, sb in
            let encoded = nowUs() // the probe's t_encoded stays the callback's entry, whichever thread sends
            guard status == noErr, let sb, let self else { return }
            if viaQueue {
                // Return to VideoToolbox at once; the retained sample buffer is copied out on sendQ.
                self.sendQ.async { self.shipVT(sb, codec: codec, captured: captured, encoded: encoded, refine: refine, refresh: refresh) }
            } else {
                self.shipVT(sb, codec: codec, captured: captured, encoded: encoded, refine: refine, refresh: refresh)
            }
        }
        // A session that keeps refusing frames is a dead display: say so instead of streaming nothing forever.
        if r == noErr {
            encodeFailures = 0
        } else {
            encodeFailures += 1
            if encodeFailures == 60 {
                DispatchQueue.main.async { self.onError?("The Mac's video encoder stopped accepting frames (error \(r)).") }
            }
        }
    }

    func requestKey() {
        q.async {
            let now = DispatchTime.now().uptimeNanoseconds
            guard now - self.lastForced > 100_000_000 else { return }
            self.lastForced = now
            self.forceKey = true
            // A static screen produces no new frames, so re-encode the last one to carry the keyframe.
            if let pb = self.last { self.encode(pb, captured: nowUs()) }
        }
    }

    /// The viewer lost a frame but still holds acknowledged long-term references (`R`): send an LTR refresh, a
    /// P-frame a fraction of a keyframe's size. Without LTR on this session, a keyframe.
    func requestRefresh() {
        q.async {
            guard self.ltrOn, self.session != nil, !self.enc.codec.isSoftware else { return self.requestKey() }
            let now = DispatchTime.now().uptimeNanoseconds
            guard now - self.lastForced > 100_000_000 else { return }
            self.lastForced = now
            self.forceRefresh = true
            if let pb = self.last { self.encode(pb, captured: nowUs()) }
        }
    }

    /// Software encoders (AV1, VP9): convert and encode on `softQ`, keeping only the newest frame while busy.
    func encodeSoft(_ pb: CVPixelBuffer, captured: UInt64, refine: Bool) {
        if softBusy {
            softPending = (pb, captured)
            return
        }
        guard let e = soft else { return }
        softBusy = true
        let force = forceKey
        forceKey = false
        let codec = enc.codec
        softQ.async {
            CVPixelBufferLockBaseAddress(pb, .readOnly)
            var out = [UInt8](repeating: 0, count: 4 << 20) // a keyframe at the highest bitrates is well under this
            var isKey: Int32 = 0
            var n: Int32 = -1
            if let y = CVPixelBufferGetBaseAddressOfPlane(pb, 0), let uv = CVPixelBufferGetBaseAddressOfPlane(pb, 1) {
                n = sb_soft_encode(
                    e, y.assumingMemoryBound(to: UInt8.self), Int32(CVPixelBufferGetBytesPerRowOfPlane(pb, 0)),
                    uv.assumingMemoryBound(to: UInt8.self), Int32(CVPixelBufferGetBytesPerRowOfPlane(pb, 1)),
                    force ? 1 : 0, &out, out.count, &isKey)
            }
            CVPixelBufferUnlockBaseAddress(pb, .readOnly)
            if n > 0 {
                self.sendFrame(Array(out[0..<Int(n)]), key: isKey != 0, codec: codec, captured: captured, encoded: nowUs(), refine: refine)
            } else if n < 0 {
                self.q.async {
                    self.encodeFailures += 1
                    if self.encodeFailures == 30 {
                        DispatchQueue.main.async { self.onError?("The \(codec.label) encoder stopped working (error \(n)).") }
                    }
                }
            }
            self.q.async {
                if n > 0 { self.encodeFailures = 0 }
                self.softBusy = false
                if let next = self.softPending {
                    self.softPending = nil
                    self.encodeSoft(next.0, captured: next.1, refine: false)
                }
            }
        }
    }

    /// Hardware (VideoToolbox) output -> Annex-B bytes -> sendFrame. Runs on sendQ (pref `enc.sendq`), else on
    /// VideoToolbox's output thread.
    func shipVT(_ sb: CMSampleBuffer, codec: VideoCodec, captured: UInt64, encoded: UInt64, refine: Bool, refresh: Bool) {
        let att = (CMSampleBufferGetSampleAttachmentsArray(sb, createIfNecessary: false) as? [[String: Any]])?.first
        let key = !((att?[kCMSampleAttachmentKey_NotSync as String] as? Bool) ?? false)
        // Set on frames the encoder keeps as long-term references while LTR is on; the viewer acknowledges them.
        let token = att?[kVTSampleAttachmentKey_RequireLTRAcknowledgementToken as String] as? NSNumber
        let sc: [UInt8] = [0, 0, 0, 1]
        guard let bb = sb.dataBuffer else { return }
        let len = CMBlockBufferGetDataLength(bb)
        guard len > 0 else { return }
        var out: [UInt8] = []
        out.reserveCapacity(len + 512)
        if key, let fmt = sb.formatDescription {
            let parameterSet = codec == .hevc ? CMVideoFormatDescriptionGetHEVCParameterSetAtIndex : CMVideoFormatDescriptionGetH264ParameterSetAtIndex
            var n = 0
            _ = parameterSet(fmt, 0, nil, nil, &n, nil)
            for i in 0..<n {
                var p: UnsafePointer<UInt8>?
                var plen = 0
                _ = parameterSet(fmt, i, &p, &plen, nil, nil)
                if let p { out += sc; out += UnsafeBufferPointer(start: p, count: plen) }
            }
        }
        // One copy out of the block buffer, then each 4-byte NAL length becomes a 4-byte start code in place.
        let base = out.count
        out += repeatElement(0, count: len)
        let st = out.withUnsafeMutableBytes { CMBlockBufferCopyDataBytes(bb, atOffset: 0, dataLength: len, destination: $0.baseAddress! + base) }
        guard st == kCMBlockBufferNoErr else { return }
        var i = base
        while i + 4 <= out.count {
            let n = Int(out[i]) << 24 | Int(out[i + 1]) << 16 | Int(out[i + 2]) << 8 | Int(out[i + 3])
            guard n <= out.count - i - 4 else { out.removeSubrange(i...); break }
            out[i] = 0; out[i + 1] = 0; out[i + 2] = 0; out[i + 3] = 1
            i += 4 + n
        }
        if i < out.count { out.removeSubrange(i...) } // 1-3 stray bytes
        sendFrame(out, key: key, codec: codec, captured: captured, encoded: encoded, refine: refine,
                  ltrToken: token, ltrRefresh: refresh && !key)
    }

    /// Packetizes one encoded frame (any codec) and sends it, then its FEC parity (kind 0x04, if the viewer asked)
    /// and its latency probe (kind 0x03).
    /// `captured`/`encoded`: nowUs() when capture delivered the picture and when the encoder handed back this frame.
    /// `ltrToken`: the encoder wants this frame acknowledged; `ltrRefresh`: an LTR refresh (flags bits 4 and 5).
    func sendFrame(_ out: [UInt8], key: Bool, codec: VideoCodec, captured: UInt64, encoded: UInt64, refine: Bool,
                   ltrToken: NSNumber? = nil, ltrRefresh: Bool = false) {
        sendLock.lock()
        defer { sendLock.unlock() }
        let count = (out.count + CHUNK - 1) / CHUNK
        guard count > 0, count <= 65535 else { return }
        var flags = UInt8((key ? 1 : 0) | (codec.rawValue << 1))
        if ltrRefresh { flags |= 0x20 }
        let perGroup: Int = lossLock.withLock {
            if let ltrToken {
                ltrTokens[frameID] = ltrToken
                if ltrTokens.count > 600 { // never acknowledged (lost, or not decoded): forget the old ones
                    let id = frameID
                    ltrTokens = ltrTokens.filter { id &- $0.key < 300 }
                }
            }
            return fecPerGroup
        }
        if ltrToken != nil { flags |= 0x10 }
        var fec: FECEncoder? = perGroup > 0 ? FECEncoder(total: out.count, chunk: CHUNK, perGroup: perGroup) : nil
        sendBuf[0] = UInt8((frameID >> 24) & 0xff)
        sendBuf[1] = UInt8((frameID >> 16) & 0xff)
        sendBuf[2] = UInt8((frameID >> 8) & 0xff)
        sendBuf[3] = UInt8(frameID & 0xff)
        sendBuf[6] = UInt8((count >> 8) & 0xff)
        sendBuf[7] = UInt8(count & 0xff)
        sendBuf[8] = flags
        for c in 0..<count {
            sendBuf[4] = UInt8((c >> 8) & 0xff)
            sendBuf[5] = UInt8(c & 0xff)
            let start = c * CHUNK
            let n = min(CHUNK, out.count - start)
            out.withUnsafeBytes { src in
                _ = sendBuf.withUnsafeMutableBytes { dst in
                    memcpy(dst.baseAddress! + HDR, src.baseAddress! + start, n)
                }
                fec?.add(c, src.baseAddress! + start, n)
            }
            sendBuf.withUnsafeBytes { buf in
                if let base = buf.baseAddress { link.send(base, count: HDR + n) }
            }
        }
        // FEC parity: [frame id][0][0][0] then the kind-0x04 payload, one per group, right after the last chunk.
        var parityBytes = 0
        if let fec {
            for p in fec.packets(flags: flags) {
                let pkt = Array(sendBuf[0..<4]) + [0, 0, 0, 0, 0] + p
                link.send(pkt)
                parityBytes += pkt.count
            }
        }
        // Latency probe: [frame id][0][0][0] 0x03 t_capture_us t_encoded_us (u64 BE). The PC answers with `T...`.
        var probe = [UInt8](repeating: 0, count: HDR + 17)
        for b in 0..<4 { probe[b] = sendBuf[b] }
        probe[HDR] = 0x03
        for b in 0..<8 {
            probe[HDR + 1 + b] = UInt8((captured >> (56 - 8 * UInt64(b))) & 0xff)
            probe[HDR + 9 + b] = UInt8((encoded >> (56 - 8 * UInt64(b))) & 0xff)
        }
        link.send(probe)
        frameID &+= 1
        stats.sent(bytes: out.count + count * HDR + parityBytes, parity: parityBytes, key: key, refresh: ltrRefresh,
                   refine: refine, encodeMs: Double(encoded &- captured) / 1000, sendMs: Double(nowUs() &- encoded) / 1000)
        report()
    }
}
