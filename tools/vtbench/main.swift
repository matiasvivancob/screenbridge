// vtbench: VideoToolbox encode-latency benchmark for ScreenBridge. How to run and read it: README.md next to this file.
// Build: sh tools/vtbench/build.sh    Run: tools/vtbench/vtbench [--quick] [--only=ABCDEFS] [--sck]
//
// Latency of a frame = time the VT output callback starts - time just before VTCompressionSessionEncodeFrame was called.
// That is the same span the app's "enc" number covers (it starts at the capture callback, which calls encode at once).
import AppKit
import CoreGraphics
import CoreMedia
import CoreText
import CoreVideo
import Foundation
import ScreenCaptureKit
import VideoToolbox

setvbuf(stdout, nil, _IOLBF, 0)

// MARK: - Options

let usage = """
usage: vtbench [--quick] [--only=ABCDEFS] [--frames=N] [--sck] [--h264] [--csv=PATH]
  --quick      ~30 s instead of ~2.5 min (fewer cases, 30 frames per case)
  --only=...   run only these phases: A formats/content, B back-to-back/throughput, C settings sweep,
               D desktop-like cadence + timestamps, E idle gaps, F 3 sessions at once, S real ScreenCaptureKit frames
  --frames=N   measured frames per case (default 60, quick 30)
  --sck        also run phase S (needs Screen Recording permission for the app that runs vtbench)
  --h264       H.264 instead of HEVC everywhere
  --csv=PATH   CSV output (default ./vtbench.csv)
"""
var quick = false
var only: Set<Character>? = nil
var framesArg: Int? = nil
var useSCK = false
var csvPath = "vtbench.csv"
var codecArg: CMVideoCodecType = kCMVideoCodecType_HEVC
for a in CommandLine.arguments.dropFirst() {
    if a == "--quick" { quick = true }
    else if a == "--sck" { useSCK = true }
    else if a == "--h264" { codecArg = kCMVideoCodecType_H264 }
    else if a.hasPrefix("--only=") { only = Set(String(a.dropFirst(7)).uppercased()) }
    else if a.hasPrefix("--frames=") { framesArg = Int(String(a.dropFirst(9))) }
    else if a.hasPrefix("--csv=") { csvPath = String(a.dropFirst(6)) }
    else if a == "-h" || a == "--help" { print(usage); exit(0) }
    else { print("unknown argument: \(a)\n\(usage)"); exit(2) }
}

let fmt420v: OSType = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange // what Screen.swift asks ScreenCaptureKit for
let fmt420f: OSType = kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
let fmtBGRA: OSType = kCVPixelFormatType_32BGRA

struct Res { let w: Int; let h: Int; let name: String }
let r1440 = Res(w: 2560, h: 1440, name: "1440p")
let r1080 = Res(w: 1920, h: 1080, name: "1080p")

let F = max(5, framesArg ?? (quick ? 30 : 60)) // measured frames per case
let W = quick ? 4 : 6 // warm-up frames per case (not counted; frame 0 is the keyframe, reported as "key")
let periodNs = 1e9 / 60.0

// MARK: - Small helpers

@inline(__always) func nowNs() -> UInt64 { clock_gettime_nsec_np(CLOCK_UPTIME_RAW) }

/// Sleeps until `t` (uptime ns), spinning for the last ~0.3 ms so the 60 fps cadence is accurate.
func waitUntil(_ t: UInt64) {
    while true {
        let n = nowNs()
        if n >= t { return }
        let left = t - n
        if left > 500_000 { usleep(UInt32((left - 300_000) / 1000)) }
    }
}

func fourcc(_ v: OSType) -> String {
    let b = [UInt8((v >> 24) & 0xff), UInt8((v >> 16) & 0xff), UInt8((v >> 8) & 0xff), UInt8(v & 0xff)]
    return String(bytes: b, encoding: .ascii) ?? "\(v)"
}

func osName(_ st: OSStatus) -> String {
    let names: [Int32: String] = [
        -12900: "kVTPropertyNotSupportedErr", -12901: "kVTPropertyReadOnlyErr", -12902: "kVTParameterErr",
        -12903: "kVTInvalidSessionErr", -12904: "kVTAllocationFailedErr", -12905: "kVTPixelTransferNotSupportedErr",
        -12907: "kVTCouldNotCreateInstanceErr", -12908: "kVTCouldNotFindVideoEncoderErr",
        -12912: "kVTVideoEncoderMalfunctionErr", -12915: "kVTVideoEncoderNotAvailableNowErr",
        -6661: "kCVReturnInvalidArgument", -6662: "kCVReturnAllocationFailed",
    ]
    return "OSStatus \(st)" + (names[st].map { " (\($0))" } ?? "")
}

func lp(_ s: String, _ n: Int) -> String { s.count >= n ? s : String(repeating: " ", count: n - s.count) + s }
func rp(_ s: String, _ n: Int) -> String { s.count >= n ? s : s + String(repeating: " ", count: n - s.count) }
func num(_ x: Double, _ width: Int, _ decimals: Int = 2) -> String { lp(String(format: "%.\(decimals)f", x), width) }

struct Rng {
    var s: UInt64
    mutating func next() -> UInt64 { s ^= s << 13; s ^= s >> 7; s ^= s << 17; return s }
    mutating func int(_ n: Int) -> Int { Int(next() % UInt64(n)) }
}

func sysctlString(_ name: String) -> String {
    var size = 0
    if sysctlbyname(name, nil, &size, nil, 0) != 0 || size == 0 { return "?" }
    var buf = [CChar](repeating: 0, count: size + 1)
    if sysctlbyname(name, &buf, &size, nil, 0) != 0 { return "?" }
    return String(cString: buf)
}

// MARK: - Synthetic desktop picture

/// A desktop-like picture twice the frame height (so it can scroll): light background, sidebar, title bars, a blue
/// block and many lines of monospaced "code". Kept as BGRA and as NV12 (video and full range), converted once.
final class Page {
    let w: Int, h: Int // frame size; the page is w x 2h
    let bgra: [UInt8], yV: [UInt8], uvV: [UInt8], yF: [UInt8], uvF: [UInt8]

    init(w: Int, h: Int) {
        self.w = w
        self.h = h
        let px = Page.render(w: w, h: h * 2)
        bgra = px
        let v = Page.nv12(px, w: w, h: h * 2, full: false)
        yV = v.0
        uvV = v.1
        let f = Page.nv12(px, w: w, h: h * 2, full: true)
        yF = f.0
        uvF = f.1
    }

    static func render(w: Int, h: Int) -> [UInt8] {
        var buf = [UInt8](repeating: 0, count: w * 4 * h)
        let cs = CGColorSpaceCreateDeviceRGB()
        let info = CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue // BGRA in memory
        buf.withUnsafeMutableBytes { raw in
            guard let ctx = CGContext(data: raw.baseAddress, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4,
                                      space: cs, bitmapInfo: info) else {
                print("  ! CGContext could not be created; the synthetic page stays black")
                return
            }
            draw(ctx, w: w, h: h)
        }
        return buf
    }

    static func draw(_ ctx: CGContext, w: Int, h: Int) {
        func box(_ r: CGFloat, _ g: CGFloat, _ b: CGFloat, _ rect: CGRect) {
            ctx.setFillColor(CGColor(red: r, green: g, blue: b, alpha: 1))
            ctx.fill(rect)
        }
        box(0.97, 0.97, 0.97, CGRect(x: 0, y: 0, width: w, height: h))
        box(0.91, 0.92, 0.94, CGRect(x: 0, y: 0, width: 260, height: h))
        var y = 0
        while y < h {
            box(0.85, 0.86, 0.88, CGRect(x: 260, y: y, width: w - 260, height: 28))
            box(0.25, 0.50, 0.95, CGRect(x: w - 240, y: y + 80, width: 200, height: 120))
            y += h / 3
        }
        let font = CTFontCreateWithName("Menlo" as CFString, 13, nil)
        let attrs: [NSAttributedString.Key: Any] = [
            NSAttributedString.Key(rawValue: kCTFontAttributeName as String): font,
            NSAttributedString.Key(rawValue: kCTForegroundColorFromContextAttributeName as String): true,
        ]
        let words = ["let", "var", "func", "return", "guard", "self.session", "status", "encode(frame)", "pixelBuffer",
                     "0x1F", "=", "{", "}", "if", "else", "for", "in", "latency", "display", "print(\"ok\")", "// note",
                     "VTCompressionSession", "CMTime(value: 1)", "&&", "nil", "true", "width:", "height:", "42"]
        let colors: [(CGFloat, CGFloat, CGFloat)] = [(0.1, 0.1, 0.12), (0.1, 0.1, 0.12), (0.1, 0.1, 0.12),
                                                     (0.6, 0.1, 0.5), (0.1, 0.45, 0.1), (0.1, 0.3, 0.75)]
        var rng = Rng(s: 0x9E37_79B9_7F4A_7C15)
        ctx.textMatrix = .identity
        func text(_ s: String, _ x: Int, _ y: Int) {
            let c = colors[rng.int(colors.count)]
            ctx.setFillColor(CGColor(red: c.0, green: c.1, blue: c.2, alpha: 1))
            let line = CTLineCreateWithAttributedString(NSAttributedString(string: s, attributes: attrs) as CFAttributedString)
            ctx.textPosition = CGPoint(x: x, y: y)
            CTLineDraw(line, ctx)
        }
        var ty = h - 50
        var n = 0
        while ty > 10 {
            for col in 0..<(w >= 2400 ? 3 : 2) {
                var s = String(repeating: " ", count: rng.int(5) * 2)
                for k in 0..<(1 + rng.int(9)) { s += (k > 0 ? " " : "") + words[rng.int(words.count)] }
                text(s, 280 + col * 760, ty)
            }
            if n % 2 == 0 { text("file_\(rng.int(900)).swift", 16, ty) }
            n += 1
            ty -= 18
        }
    }

    /// BGRA -> NV12 (BT.709 coefficients, 4:2:0 by taking the top-left pixel of each 2x2 block). Done once per page.
    static func nv12(_ px: [UInt8], w: Int, h: Int, full: Bool) -> ([UInt8], [UInt8]) {
        var yp = [UInt8](repeating: 0, count: w * h)
        var uvp = [UInt8](repeating: 128, count: w * h / 2)
        px.withUnsafeBufferPointer { s in
            yp.withUnsafeMutableBufferPointer { yd in
                uvp.withUnsafeMutableBufferPointer { cd in
                    for row in 0..<h {
                        for x in 0..<w {
                            let i = (row * w + x) * 4
                            let b = Int(s[i]), g = Int(s[i + 1]), r = Int(s[i + 2])
                            var yy: Int
                            if full {
                                yy = (54 * r + 183 * g + 18 * b + 128) >> 8
                            } else {
                                yy = (47 * r + 157 * g + 16 * b + 128) >> 8
                                yy += 16
                            }
                            yd[row * w + x] = UInt8(clamping: yy)
                            if row & 1 == 0 && x & 1 == 0 {
                                var cb: Int
                                var cr: Int
                                if full {
                                    cb = (-29 * r - 99 * g + 128 * b + 128) >> 8
                                    cr = (128 * r - 116 * g - 12 * b + 128) >> 8
                                } else {
                                    cb = (-26 * r - 87 * g + 112 * b + 128) >> 8
                                    cr = (112 * r - 102 * g - 10 * b + 128) >> 8
                                }
                                cb += 128
                                cr += 128
                                let o = (row / 2) * w + x
                                cd[o] = UInt8(clamping: cb)
                                cd[o + 1] = UInt8(clamping: cr)
                            }
                        }
                    }
                }
            }
        }
        return (yp, uvp)
    }
}

var pages: [Int: Page] = [:]
func page(_ r: Res) -> Page {
    if let p = pages[r.w] { return p }
    let p = Page(w: r.w, h: r.h)
    pages[r.w] = p
    return p
}

enum Content: String, CaseIterable {
    case still = "static" // the same picture every frame (a fresh buffer each time, like capture)
    case typing           // one more "character" per frame plus a blinking caret
    case scroll           // the page moves up 6 px per frame (360 px/s)
    case noise            // every byte random: worst case
}

/// Writes frame `i` of a content type into a buffer from the pool.
final class Filler {
    let page: Page
    let content: Content
    let fmt: OSType
    var rnd: UInt64

    init(page: Page, content: Content, fmt: OSType, seed: UInt64) {
        self.page = page
        self.content = content
        self.fmt = fmt
        rnd = seed | 1
    }

    func fill(_ pb: CVPixelBuffer, _ i: Int) {
        CVPixelBufferLockBaseAddress(pb, [])
        defer { CVPixelBufferUnlockBaseAddress(pb, []) }
        let planar = CVPixelBufferIsPlanar(pb)
        if content == .noise {
            if planar {
                for p in 0..<CVPixelBufferGetPlaneCount(pb) {
                    if let b = CVPixelBufferGetBaseAddressOfPlane(pb, p) {
                        fillNoise(b, CVPixelBufferGetBytesPerRowOfPlane(pb, p) * CVPixelBufferGetHeightOfPlane(pb, p))
                    }
                }
            } else if let b = CVPixelBufferGetBaseAddress(pb) {
                fillNoise(b, CVPixelBufferGetBytesPerRow(pb) * CVPixelBufferGetHeight(pb))
            }
            return
        }
        let w = page.w, h = page.h
        let off = content == .scroll ? (i * 6) % h : 0 // always even
        if planar {
            guard let yb = CVPixelBufferGetBaseAddressOfPlane(pb, 0), let cb = CVPixelBufferGetBaseAddressOfPlane(pb, 1) else { return }
            let ybpr = CVPixelBufferGetBytesPerRowOfPlane(pb, 0), cbpr = CVPixelBufferGetBytesPerRowOfPlane(pb, 1)
            let full = fmt == fmt420f
            let ys = full ? page.yF : page.yV
            let cs = full ? page.uvF : page.uvV
            ys.withUnsafeBytes { src in
                for r in 0..<h { memcpy(yb + r * ybpr, src.baseAddress! + (off + r) * w, w) }
            }
            cs.withUnsafeBytes { src in
                for r in 0..<(h / 2) { memcpy(cb + r * cbpr, src.baseAddress! + (off / 2 + r) * w, w) }
            }
            if content == .typing { typeText(i) { x, y in yb.storeBytes(of: UInt8(40), toByteOffset: y * ybpr + x, as: UInt8.self) } }
        } else {
            guard let b = CVPixelBufferGetBaseAddress(pb) else { return }
            let bpr = CVPixelBufferGetBytesPerRow(pb)
            page.bgra.withUnsafeBytes { src in
                for r in 0..<h { memcpy(b + r * bpr, src.baseAddress! + (off + r) * w * 4, w * 4) }
            }
            if content == .typing {
                typeText(i) { x, y in b.storeBytes(of: UInt32(0xFF28_2828), toByteOffset: y * bpr + x * 4, as: UInt32.self) }
            }
        }
    }

    /// Characters 0..<k on a 120-column grid of 8x18 cells, then a 2 px caret that blinks every 30 frames.
    private func typeText(_ i: Int, _ dot: (Int, Int) -> Void) {
        let k = i % 600
        for c in 0...k {
            let x0 = 300 + (c % 120) * 8, y0 = 60 + (c / 120) * 18
            if c == k {
                if (i / 30) % 2 == 0 { for y in 0..<16 { dot(x0, y0 + y); dot(x0 + 1, y0 + y) } }
                continue
            }
            for y in 2..<14 {
                for x in 1..<7 where (x * 7 + y * 13 + c * 31) % 5 < 2 { dot(x0 + x, y0 + y) }
            }
        }
    }

    private func fillNoise(_ p: UnsafeMutableRawPointer, _ n: Int) {
        let q = p.bindMemory(to: UInt64.self, capacity: n / 8)
        var x = rnd
        for k in 0..<(n / 8) {
            x ^= x << 13; x ^= x >> 7; x ^= x << 17
            q[k] = x
        }
        rnd = x
    }
}

func makePool(_ r: Res, _ fmt: OSType) -> CVPixelBufferPool? {
    let attrs: [String: Any] = [
        kCVPixelBufferPixelFormatTypeKey as String: NSNumber(value: fmt),
        kCVPixelBufferWidthKey as String: NSNumber(value: r.w),
        kCVPixelBufferHeightKey as String: NSNumber(value: r.h),
        kCVPixelBufferIOSurfacePropertiesKey as String: [String: Any](),
    ]
    var pool: CVPixelBufferPool?
    let st = CVPixelBufferPoolCreate(kCFAllocatorDefault, nil, attrs as CFDictionary, &pool)
    if st != kCVReturnSuccess || pool == nil {
        print("  ! CVPixelBufferPoolCreate \(fourcc(fmt)) \(r.w)x\(r.h) failed: \(osName(st))")
        return nil
    }
    return pool
}

/// Copies the picture (all planes) of `src` into `dst` of the same format and size.
func copyPixels(_ src: CVPixelBuffer, _ dst: CVPixelBuffer) {
    CVPixelBufferLockBaseAddress(src, .readOnly)
    CVPixelBufferLockBaseAddress(dst, [])
    defer {
        CVPixelBufferUnlockBaseAddress(dst, [])
        CVPixelBufferUnlockBaseAddress(src, .readOnly)
    }
    if CVPixelBufferIsPlanar(src) {
        for p in 0..<min(CVPixelBufferGetPlaneCount(src), CVPixelBufferGetPlaneCount(dst)) {
            guard let s = CVPixelBufferGetBaseAddressOfPlane(src, p), let d = CVPixelBufferGetBaseAddressOfPlane(dst, p) else { continue }
            let sb = CVPixelBufferGetBytesPerRowOfPlane(src, p), db = CVPixelBufferGetBytesPerRowOfPlane(dst, p)
            let rows = min(CVPixelBufferGetHeightOfPlane(src, p), CVPixelBufferGetHeightOfPlane(dst, p))
            for r in 0..<rows { memcpy(d + r * db, s + r * sb, min(sb, db)) }
        }
    } else if let s = CVPixelBufferGetBaseAddress(src), let d = CVPixelBufferGetBaseAddress(dst) {
        let sb = CVPixelBufferGetBytesPerRow(src), db = CVPixelBufferGetBytesPerRow(dst)
        for r in 0..<min(CVPixelBufferGetHeight(src), CVPixelBufferGetHeight(dst)) { memcpy(d + r * db, s + r * sb, min(sb, db)) }
    }
}

// MARK: - Encoder settings and how frames are fed

enum Tag { case none, bt709, p3 }

/// Defaults = what Screen.swift sets today with the owner's prefs (enc.llrc = false, enc.delay0 default true, 30 Mbps, 60 fps).
struct Settings {
    var codec: CMVideoCodecType = codecArg
    var realTime: Bool? = true
    var llrc = false // kVTVideoEncoderSpecification_EnableLowLatencyRateControl
    var delay0 = true // MaxFrameDelayCount 0
    var speed: Bool? = nil // PrioritizeEncodingSpeedOverQuality
    var reorder: Bool? = false // AllowFrameReordering
    var fps: Int? = 60 // ExpectedFrameRate
    var mbps: Int? = 30 // AverageBitRate
    var quality: Double? = nil // Quality (used instead of a bitrate in the quality case)
    var powerEff: Bool? = false // MaximizePowerEfficiency
    var maxKeyInterval = true // MaxKeyFrameInterval 1e6
    var complete = false // VTCompressionSessionCompleteFrames after every frame
    var keyFalseProp = false // pass {ForceKeyFrame: false} instead of nil on ordinary frames
    var colorSession = false // set the session's colour primaries/transfer/matrix to BT.709
    var bufferTag = Tag.none // colour attachments on each input buffer
    var useVTPool = false // buffers from VTCompressionSessionGetPixelBufferPool instead of our own pool
}

enum Mode { case schedule, serial, flood }
enum PtsMode: String { case count, slot, wall }

struct Drive {
    var mode = Mode.schedule
    var offsets: [UInt64] = [] // schedule: when frame i is submitted, ns after the start
    var frames = 0 // serial / flood: how many frames
    var pts = PtsMode.count
    var qos = QualityOfService.userInteractive // the submitting thread (production: a .userInteractive queue)
    var cbWorkUs: UInt32 = 0 // simulated work in the output callback (production sends the frame there)
    var phaseNs: UInt64 = 0
    var total: Int { mode == .schedule ? offsets.count : frames }
}

func cadence(_ n: Int) -> Drive {
    var d = Drive()
    d.offsets = (0..<n).map { UInt64(Double($0) * periodNs) }
    return d
}

// MARK: - One encoder session and its measurements

final class Enc {
    let label: String
    let res: Res
    let fmt: OSType
    let conf: Settings
    let cap: Int
    var session: VTCompressionSession?
    var pool: CVPixelBufferPool?
    var filler: Filler?
    var custom: ((Int) -> CVPixelBuffer?)? // a frame source other than the synthetic page (phase S)
    var ok = false
    var notes: [String] = []
    var hw = "?"
    // Per frame, written once each (submit thread or output callback), read after the run.
    let submitNs: UnsafeMutablePointer<UInt64>
    let retNs: UnsafeMutablePointer<UInt64>
    let doneNs: UnsafeMutablePointer<UInt64>
    let bytes: UnsafeMutablePointer<Int>
    let flags: UnsafeMutablePointer<UInt8> // 1 key, 2 dropped, 4 callback error, 8 submit failed, 16 callback seen
    let lock = NSLock()
    var callbacks = 0, submitted = 0, cbErrors = 0, submitErrors = 0, late = 0, poolErrors = 0
    var firstError = ""
    var cbWorkUs: UInt32 = 0
    let sem = DispatchSemaphore(value: 0)

    init(label: String, res: Res, fmt: OSType, content: Content?, settings: Settings, capacity: Int) {
        self.label = label
        self.res = res
        self.fmt = fmt
        conf = settings
        cap = max(1, capacity)
        submitNs = UnsafeMutablePointer<UInt64>.allocate(capacity: cap); submitNs.initialize(repeating: 0, count: cap)
        retNs = UnsafeMutablePointer<UInt64>.allocate(capacity: cap); retNs.initialize(repeating: 0, count: cap)
        doneNs = UnsafeMutablePointer<UInt64>.allocate(capacity: cap); doneNs.initialize(repeating: 0, count: cap)
        bytes = UnsafeMutablePointer<Int>.allocate(capacity: cap); bytes.initialize(repeating: 0, count: cap)
        flags = UnsafeMutablePointer<UInt8>.allocate(capacity: cap); flags.initialize(repeating: 0, count: cap)
        if let content { filler = Filler(page: page(res), content: content, fmt: fmt, seed: UInt64(res.w * 31 + Int(fmt & 0xffff))) }

        var spec: [String: Any] = [kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder as String: true]
        if conf.llrc { spec[kVTVideoEncoderSpecification_EnableLowLatencyRateControl as String] = true }
        var s: VTCompressionSession?
        let st = VTCompressionSessionCreate(
            allocator: nil, width: Int32(res.w), height: Int32(res.h), codecType: conf.codec,
            encoderSpecification: spec as CFDictionary, imageBufferAttributes: nil, compressedDataAllocator: nil,
            outputCallback: nil, refcon: nil, compressionSessionOut: &s)
        guard st == noErr, let s else {
            print("  ! \(label): VTCompressionSessionCreate failed: \(osName(st))")
            notes.append("create-failed")
            return
        }
        session = s
        var props: [(String, CFString, CFTypeRef)] = []
        func add(_ name: String, _ key: CFString, _ value: CFTypeRef) { props.append((name, key, value)) }
        if let v = conf.realTime { add("RealTime", kVTCompressionPropertyKey_RealTime, NSNumber(value: v)) }
        let profile = conf.codec == kCMVideoCodecType_HEVC ? kVTProfileLevel_HEVC_Main_AutoLevel : kVTProfileLevel_H264_ConstrainedHigh_AutoLevel
        add("ProfileLevel", kVTCompressionPropertyKey_ProfileLevel, profile as CFTypeRef)
        if let v = conf.reorder { add("AllowFrameReordering", kVTCompressionPropertyKey_AllowFrameReordering, NSNumber(value: v)) }
        if let v = conf.mbps { add("AverageBitRate", kVTCompressionPropertyKey_AverageBitRate, NSNumber(value: v * 1_000_000)) }
        if let v = conf.quality { add("Quality", kVTCompressionPropertyKey_Quality, NSNumber(value: Float(v))) }
        if let v = conf.fps { add("ExpectedFrameRate", kVTCompressionPropertyKey_ExpectedFrameRate, NSNumber(value: v)) }
        if conf.maxKeyInterval { add("MaxKeyFrameInterval", kVTCompressionPropertyKey_MaxKeyFrameInterval, NSNumber(value: 1_000_000)) }
        if let v = conf.powerEff { add("MaximizePowerEfficiency", kVTCompressionPropertyKey_MaximizePowerEfficiency, NSNumber(value: v)) }
        if conf.delay0 { add("MaxFrameDelayCount", kVTCompressionPropertyKey_MaxFrameDelayCount, NSNumber(value: 0)) }
        if let v = conf.speed {
            add("PrioritizeEncodingSpeedOverQuality", kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality, NSNumber(value: v))
        }
        if conf.colorSession {
            add("ColorPrimaries", kVTCompressionPropertyKey_ColorPrimaries, kCVImageBufferColorPrimaries_ITU_R_709_2 as CFTypeRef)
            add("TransferFunction", kVTCompressionPropertyKey_TransferFunction, kCVImageBufferTransferFunction_ITU_R_709_2 as CFTypeRef)
            add("YCbCrMatrix", kVTCompressionPropertyKey_YCbCrMatrix, kCVImageBufferYCbCrMatrix_ITU_R_709_2 as CFTypeRef)
        }
        for (name, k, v) in props {
            let r = VTSessionSetProperty(s, key: k, value: v)
            if r != noErr {
                print("  ! \(label): \(name) rejected: \(osName(r))")
                notes.append("\(name)-rejected")
            }
        }
        let pr = VTCompressionSessionPrepareToEncodeFrames(s)
        if pr != noErr {
            print("  ! \(label): VTCompressionSessionPrepareToEncodeFrames failed: \(osName(pr))")
            notes.append("prepare-failed")
        }
        var hv: CFTypeRef?
        let hr = VTSessionCopyProperty(s, key: kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder, allocator: nil, valueOut: &hv)
        if hr == noErr { hw = ((hv as? Bool) ?? false) ? "hw" : "SOFTWARE" } else { hw = "hw?" }
        if hw == "SOFTWARE" { notes.append("SOFTWARE-ENCODER") }

        if conf.useVTPool {
            guard let p = VTCompressionSessionGetPixelBufferPool(s) else {
                print("  ! \(label): VTCompressionSessionGetPixelBufferPool returned nil")
                notes.append("no-vt-pool")
                return
            }
            var t: CVPixelBuffer?
            let cr = CVPixelBufferPoolCreatePixelBuffer(kCFAllocatorDefault, p, &t)
            guard cr == kCVReturnSuccess, let t else { print("  ! \(label): VT pool buffer: \(osName(cr))"); notes.append("vt-pool-failed"); return }
            let f = CVPixelBufferGetPixelFormatType(t)
            if f != fmt {
                print("  ! \(label): VT's own pool makes \(fourcc(f)), not \(fourcc(fmt)); case skipped")
                notes.append("vt-pool-is-\(fourcc(f))")
                return
            }
            pool = p
        } else if content != nil {
            pool = makePool(res, fmt)
            if pool == nil { notes.append("pool-failed"); return }
        }
        ok = true
    }

    deinit {
        if let s = session { VTCompressionSessionInvalidate(s) }
        submitNs.deallocate(); retNs.deallocate(); doneNs.deallocate(); bytes.deallocate(); flags.deallocate()
    }

    func frame(_ i: Int) -> CVPixelBuffer? {
        if let custom { return custom(i) }
        guard let pool, let filler else { return nil }
        var pb: CVPixelBuffer?
        let r = CVPixelBufferPoolCreatePixelBuffer(kCFAllocatorDefault, pool, &pb)
        guard r == kCVReturnSuccess, let pb else {
            if poolErrors == 0 { print("  ! \(label): CVPixelBufferPoolCreatePixelBuffer failed: \(osName(r))") }
            poolErrors += 1
            return nil
        }
        filler.fill(pb, i)
        switch conf.bufferTag {
        case .none: break
        case .bt709, .p3:
            let prim = conf.bufferTag == .p3 ? kCVImageBufferColorPrimaries_P3_D65 : kCVImageBufferColorPrimaries_ITU_R_709_2
            CVBufferSetAttachment(pb, kCVImageBufferColorPrimariesKey, prim, .shouldPropagate)
            CVBufferSetAttachment(pb, kCVImageBufferTransferFunctionKey, kCVImageBufferTransferFunction_ITU_R_709_2, .shouldPropagate)
            CVBufferSetAttachment(pb, kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_709_2, .shouldPropagate)
        }
        return pb
    }

    /// Submits frame `i`. The output callback records its arrival time first thing, like Screen.swift's `encoded: nowUs()`.
    @discardableResult
    func submit(_ i: Int, _ pb: CVPixelBuffer, _ pts: CMTime) -> Bool {
        guard let s = session, i < cap else { return false }
        var fp: CFDictionary?
        if i == 0 {
            fp = [kVTEncodeFrameOptionKey_ForceKeyFrame as String: true] as CFDictionary
        } else if conf.keyFalseProp {
            fp = [kVTEncodeFrameOptionKey_ForceKeyFrame as String: false] as CFDictionary
        }
        let work = cbWorkUs
        submitNs[i] = nowNs()
        let r = VTCompressionSessionEncodeFrame(
            s, imageBuffer: pb, presentationTimeStamp: pts, duration: .invalid, frameProperties: fp, infoFlagsOut: nil
        ) { status, info, sb in
            self.doneNs[i] = nowNs()
            var f: UInt8 = 16
            if status != noErr { f |= 4 }
            if info.contains(.frameDropped) { f |= 2 }
            if status == noErr, let sb {
                if let bb = sb.dataBuffer { self.bytes[i] = CMBlockBufferGetDataLength(bb) }
                let att = (CMSampleBufferGetSampleAttachmentsArray(sb, createIfNecessary: false) as? [[String: Any]])?.first
                if !((att?[kCMSampleAttachmentKey_NotSync as String] as? Bool) ?? false) { f |= 1 }
            } else if status == noErr {
                f |= 2 // no sample buffer: nothing came out for this frame
            }
            self.flags[i] = f
            self.lock.lock()
            self.callbacks += 1
            if status != noErr {
                self.cbErrors += 1
                if self.firstError.isEmpty { self.firstError = "callback \(osName(status))" }
            }
            self.lock.unlock()
            if work > 0 { usleep(work) }
            self.sem.signal()
        }
        retNs[i] = nowNs()
        lock.lock()
        defer { lock.unlock() }
        if r != noErr {
            flags[i] = 8
            submitErrors += 1
            if firstError.isEmpty { firstError = "EncodeFrame \(osName(r))"; print("  ! \(label): VTCompressionSessionEncodeFrame failed: \(osName(r))") }
            return false
        }
        submitted += 1
        return true
    }

    func run(_ d: Drive, start: UInt64) {
        guard ok, let s = session else { return }
        cbWorkUs = d.cbWorkUs
        for i in 0..<min(d.total, cap) {
            if d.mode == .flood { // keep at most 3 frames queued, so throughput is measured without an ever-growing backlog
                while true {
                    lock.lock()
                    let queued = submitted - callbacks
                    lock.unlock()
                    if queued < 3 { break }
                    usleep(100)
                }
            }
            guard let pb = frame(i) else { continue }
            var slot = Int64(i + 1)
            if d.mode == .schedule {
                let target = start + d.phaseNs + d.offsets[i]
                if nowNs() > target + 2_000_000 { late += 1 }
                waitUntil(target)
                slot = Int64((Double(d.offsets[i]) / periodNs).rounded()) + 1
            }
            let pts: CMTime
            switch d.pts {
            case .count: pts = CMTime(value: Int64(i + 1), timescale: 60) // Screen.swift: pts += 1 per encoded frame
            case .slot: pts = CMTime(value: slot, timescale: 60) // real elapsed time, rounded to 1/60 s
            case .wall: pts = CMTime(value: Int64(nowNs()), timescale: 1_000_000_000) // host clock
            }
            let sent = submit(i, pb, pts)
            if sent && conf.complete {
                let r = VTCompressionSessionCompleteFrames(s, untilPresentationTimeStamp: pts)
                if r != noErr && i == 1 { print("  ! \(label): VTCompressionSessionCompleteFrames failed: \(osName(r))") }
            }
            if sent && d.mode == .serial && sem.wait(timeout: .now() + 2) == .timedOut {
                print("  ! \(label): frame \(i) not back after 2 s")
            }
        }
        finish()
    }

    func finish() {
        guard let s = session else { return }
        let r = VTCompressionSessionCompleteFrames(s, untilPresentationTimeStamp: .invalid)
        if r != noErr { print("  ! \(label): VTCompressionSessionCompleteFrames failed: \(osName(r))") }
        let deadline = nowNs() + 3_000_000_000
        while nowNs() < deadline {
            lock.lock()
            let doneAll = callbacks >= submitted
            lock.unlock()
            if doneAll { break }
            usleep(1000)
        }
    }

    struct Summary {
        var n = 0, drops = 0, errs = 0
        var p50 = 0.0, p95 = 0.0, mx = 0.0, mean = 0.0, call = 0.0, fps = 0.0, kb = 0.0
    }

    func summarize(_ idx: [Int]) -> Summary {
        var s = Summary()
        var lat: [Double] = [], calls: [Double] = []
        var kb = 0.0
        var first = UInt64.max, last: UInt64 = 0
        for i in idx where i >= 0 && i < cap {
            let f = flags[i]
            if f & 16 == 0 || f & 8 != 0 || f & 4 != 0 { s.errs += 1; continue }
            if f & 2 != 0 { s.drops += 1; continue }
            lat.append(Double(doneNs[i] &- submitNs[i]) / 1e6)
            calls.append(Double(retNs[i] &- submitNs[i]) / 1e6)
            kb += Double(bytes[i]) / 1000
            first = min(first, submitNs[i])
            last = max(last, doneNs[i])
        }
        s.n = lat.count
        guard s.n > 0 else { return s }
        lat.sort()
        calls.sort()
        s.p50 = lat[lat.count / 2]
        s.p95 = lat[min(lat.count - 1, Int(Double(lat.count) * 0.95))]
        s.mx = lat[lat.count - 1]
        s.mean = lat.reduce(0, +) / Double(lat.count)
        s.call = calls[calls.count / 2]
        s.kb = kb / Double(s.n)
        if s.n > 1 && last > first { s.fps = Double(s.n) * 1e9 / Double(last - first) }
        return s
    }

    var keyMs: Double { flags[0] & 16 != 0 && flags[0] & 12 == 0 ? Double(doneNs[0] &- submitNs[0]) / 1e6 : -1 }
}

// MARK: - Output

struct Row {
    let phase, setting, res, fmt, content, drive, pts: String
    let sessions: Int
    let session: String
    let s: Enc.Summary
    let key: Double
    let notes: String
}

var rows: [Row] = []
var csv = "phase,setting,res,format,content,drive,pts,sessions,session,n,p50_ms,p95_ms,max_ms,mean_ms,key_ms,call_p50_ms,fps,kb_per_frame,notes\n"

func header() {
    print(rp("ph", 3) + rp("setting", 16) + rp("res", 6) + rp("fmt", 5) + rp("content", 8) + rp("drive", 12) + rp("pts", 6)
          + rp("sess", 5) + lp("n", 4) + lp("p50", 7) + lp("p95", 7) + lp("max", 7) + lp("key", 7) + lp("call", 6)
          + lp("fps", 7) + lp("KB/f", 8) + "  notes")
}

func emit(_ phase: String, _ setting: String, _ e: Enc, content: String, drive: String, pts: String,
          sessions: Int = 1, session: String = "-", idx: [Int], key: Bool = true, extra: String = "") {
    let s = e.summarize(idx)
    var n = e.notes
    if !extra.isEmpty { n.append(extra) }
    if e.hw != "hw" { n.append("encoder=\(e.hw)") }
    if e.late > 0 { n.append("late\(e.late)") }
    if s.drops > 0 { n.append("dropped\(s.drops)") }
    if s.errs > 0 { n.append("errors\(s.errs)") }
    if e.poolErrors > 0 { n.append("poolErrors\(e.poolErrors)") }
    if !e.firstError.isEmpty { n.append(e.firstError) }
    let notes = n.joined(separator: ";")
    let k = key ? e.keyMs : -1
    let r = Row(phase: phase, setting: setting, res: e.res.name, fmt: fourcc(e.fmt), content: content, drive: drive, pts: pts,
                sessions: sessions, session: session, s: s, key: k, notes: notes)
    rows.append(r)
    let sessTxt = sessions > 1 ? "\(session)/\(sessions)" : "1"
    print(rp(phase, 3) + rp(setting, 16) + rp(r.res, 6) + rp(r.fmt, 5) + rp(content, 8) + rp(drive, 12) + rp(pts, 6)
          + rp(sessTxt, 5) + lp("\(s.n)", 4) + num(s.p50, 7) + num(s.p95, 7) + num(s.mx, 7)
          + (k >= 0 ? num(k, 7) : lp("-", 7)) + num(s.call, 6) + num(s.fps, 7, 1) + num(s.kb, 8, 1) + "  " + notes)
    let f = [phase, setting, r.res, r.fmt, content, drive, pts, "\(sessions)", session, "\(s.n)",
             String(format: "%.3f", s.p50), String(format: "%.3f", s.p95), String(format: "%.3f", s.mx), String(format: "%.3f", s.mean),
             String(format: "%.3f", k), String(format: "%.3f", s.call), String(format: "%.2f", s.fps), String(format: "%.2f", s.kb),
             notes.replacingOccurrences(of: ",", with: ";")]
    csv += f.joined(separator: ",") + "\n"
    do { try csv.write(toFile: csvPath, atomically: true, encoding: .utf8) } catch { print("  ! CSV write to \(csvPath) failed: \(error)") }
}

func section(_ t: String) {
    print("\n== \(t)")
    header()
}

// MARK: - Running sessions

/// Busy threads to mimic the Mac's usual load (~9 on 8 cores) for `seconds`.
func startLoad(_ threads: Int, seconds: Double) {
    let end = nowNs() + UInt64(seconds * 1e9)
    for _ in 0..<threads {
        let t = Thread {
            var x: UInt64 = 1
            while nowNs() < end { for _ in 0..<2000 { x = x &* 6364136223846793005 &+ 1442695040888963407 } }
            if x == 42 { print("") }
        }
        t.qualityOfService = .default
        t.start()
    }
}

/// Runs each session on its own thread (QoS from its Drive), all sharing one start time, and waits for all.
func runEncs(_ encs: [Enc], _ drives: [Drive]) {
    let start = nowNs() + 100_000_000
    let g = DispatchGroup()
    for k in 0..<encs.count {
        let e = encs[k], d = drives[k]
        g.enter()
        let t = Thread {
            e.run(d, start: start)
            g.leave()
        }
        t.qualityOfService = d.qos
        t.start()
    }
    g.wait()
}

@discardableResult
func runOne(_ phase: String, _ setting: String, _ s: Settings, _ r: Res, _ fmt: OSType, _ c: Content, _ d: Drive,
            drive: String, load: Int = 0) -> Enc {
    let e = Enc(label: "\(phase) \(setting) \(r.name) \(fourcc(fmt)) \(c.rawValue)", res: r, fmt: fmt, content: c, settings: s, capacity: d.total)
    if load > 0 { startLoad(load, seconds: Double(d.total) / 60 + 1.5) }
    runEncs([e], [d])
    emit(phase, setting, e, content: c.rawValue, drive: drive, pts: d.pts.rawValue, idx: Array(W..<d.total))
    return e
}

func want(_ c: Character) -> Bool {
    if c == "S" { return useSCK || (only?.contains("S") ?? false) }
    return only?.contains(c) ?? true
}

// MARK: - Phases

func phaseA() {
    section("A: input format x content x resolution; production settings, frames at a steady 60 fps")
    var cases: [(Res, OSType, Content)] = []
    if quick {
        for c in Content.allCases { cases.append((r1440, fmt420v, c)) }
        cases.append((r1440, fmtBGRA, .typing))
        cases.append((r1080, fmt420v, .typing))
    } else {
        for f in [fmt420v, fmt420f, fmtBGRA] { for c in Content.allCases { cases.append((r1440, f, c)) } }
        for c in Content.allCases { cases.append((r1080, fmt420v, c)) }
    }
    for (r, f, c) in cases { runOne("A", "prod", Settings(), r, f, c, cadence(W + F), drive: "60fps") }
}

func phaseB() {
    section("B: no cadence; serial = next frame only after the previous came back (pure latency), flood = as fast as possible (throughput)")
    var serial = Drive()
    serial.mode = .serial
    serial.frames = W + F
    for c in (quick ? [Content.typing, .noise] : [Content.typing, .scroll, .noise]) {
        runOne("B", "prod", Settings(), r1440, fmt420v, c, serial, drive: "serial")
    }
    var flood = Drive()
    flood.mode = .flood
    flood.frames = W + F * (quick ? 2 : 3)
    let fl: [(Res, Content)] = quick ? [(r1440, .noise)] : [(r1440, .scroll), (r1440, .noise), (r1080, .noise)]
    for (r, c) in fl { runOne("B", "prod", Settings(), r, fmt420v, c, flood, drive: "flood") }
}

struct Variant {
    let name: String
    var s = Settings()
    var qos = QualityOfService.userInteractive
    var cb: UInt32 = 0
    var load = 0
}

func variant(_ name: String, _ f: (inout Variant) -> Void) -> Variant {
    var v = Variant(name: name)
    f(&v)
    return v
}

let variants: [Variant] = [
    variant("prod") { _ in },
    variant("llrc-on") { $0.s.llrc = true },
    variant("rt-off") { $0.s.realTime = false },
    variant("rt-unset") { $0.s.realTime = nil },
    variant("delay-unset") { $0.s.delay0 = false },
    variant("speed-on") { $0.s.speed = true },
    variant("llrc+speed") { $0.s.llrc = true; $0.s.speed = true },
    variant("reorder-unset") { $0.s.reorder = nil },
    variant("fps-unset") { $0.s.fps = nil },
    variant("fps-120") { $0.s.fps = 120 },
    variant("br-10") { $0.s.mbps = 10 },
    variant("br-60") { $0.s.mbps = 60 },
    variant("quality-0.6") { $0.s.mbps = nil; $0.s.quality = 0.6 },
    variant("powereff-on") { $0.s.powerEff = true },
    variant("powereff-unset") { $0.s.powerEff = nil },
    variant("maxkey-unset") { $0.s.maxKeyInterval = false },
    variant("complete-each") { $0.s.complete = true },
    variant("keyprop-false") { $0.s.keyFalseProp = true },
    variant("qos-default") { $0.qos = .default },
    variant("qos-utility") { $0.qos = .utility },
    variant("vt-pool") { $0.s.useVTPool = true },
    variant("tag709+sess709") { $0.s.bufferTag = .bt709; $0.s.colorSession = true },
    variant("tagP3+sess709") { $0.s.bufferTag = .p3; $0.s.colorSession = true },
    variant("cb-work-4ms") { $0.cb = 4000 },
    variant("cb-work-12ms") { $0.cb = 12000 },
    variant("cpu-load-8") { $0.load = 8 },
    variant("h264") { $0.s.codec = kCMVideoCodecType_H264 },
]

func phaseC() {
    section("C: settings, one change at a time from production; 1440p 420v, steady 60 fps")
    for c in (quick ? [Content.typing] : [Content.scroll, .typing]) {
        for v in variants {
            var d = cadence(W + F)
            d.qos = v.qos
            d.cbWorkUs = v.cb
            runOne("C", v.name, v.s, r1440, fmt420v, c, d, drive: "60fps", load: v.load)
        }
    }
}

/// Desktop-like arrival pattern on a 60 Hz grid: bursts of 3-20 frames, then a short stutter (1-3 slots),
/// a pause (100-500 ms) or an idle second. Returns the schedule and the frames that come after a pause of 100 ms or more.
func desktopDrive(seconds: Double, seed: UInt64) -> (Drive, [Int]) {
    var rng = Rng(s: seed)
    var slot = 0
    var offsets: [UInt64] = []
    var afterPause: [Int] = []
    let end = Int(seconds * 60)
    for _ in 0..<W { offsets.append(UInt64(Double(slot) * periodNs)); slot += 1 } // warm-up at 60 fps
    while slot < end {
        let burst = 3 + rng.int(18)
        for _ in 0..<burst { offsets.append(UInt64(Double(slot) * periodNs)); slot += 1 }
        let r = rng.int(10)
        if r < 4 { slot += 1 + rng.int(3) } else if r < 8 { slot += 6 + rng.int(24) } else { slot += 30 + rng.int(30) }
        if r >= 4 { afterPause.append(offsets.count) }
    }
    var d = Drive()
    d.offsets = offsets
    return (d, afterPause.filter { $0 < offsets.count })
}

func phaseD() {
    section("D: desktop-like irregular frames (bursts and pauses) x timestamp style; count = production (pts += 1/60 per frame)")
    let (base, after) = desktopDrive(seconds: quick ? 1.5 : 3, seed: 7)
    var runs: [(String, Settings, PtsMode)] = [("prod", Settings(), .count), ("prod", Settings(), .wall)]
    var llrc = Settings()
    llrc.llrc = true
    if !quick { runs += [("prod", Settings(), .slot), ("llrc-on", llrc, .count), ("llrc-on", llrc, .slot), ("llrc-on", llrc, .wall)] }
    for (name, s, p) in runs {
        var d = base
        d.pts = p
        let e = Enc(label: "D \(name) \(p.rawValue)", res: r1440, fmt: fmt420v, content: .typing, settings: s, capacity: d.total)
        runEncs([e], [d])
        emit("D", name, e, content: "typing", drive: "desktop", pts: p.rawValue, idx: Array(W..<d.total))
        emit("D", name, e, content: "typing", drive: "after-pause", pts: p.rawValue, idx: after, key: false)
    }
}

func phaseE() {
    section("E: idle gaps; latency of the 1st and 2nd frame after a pause of G ms (steady 60 fps around it)")
    let gaps = [0, 50, 200, 1000]
    let reps = quick ? 2 : 5
    var offsets: [UInt64] = []
    var first: [Int: [Int]] = [:], second: [Int: [Int]] = [:]
    var t = 0.0
    for _ in 0..<20 { offsets.append(UInt64(t)); t += periodNs }
    for _ in 0..<reps {
        for g in gaps {
            t += Double(g) * 1e6
            first[g, default: []].append(offsets.count)
            second[g, default: []].append(offsets.count + 1)
            for _ in 0..<4 { offsets.append(UInt64(t)); t += periodNs }
        }
    }
    var llrc = Settings()
    llrc.llrc = true
    var runs: [(String, Settings, PtsMode)] = [("prod", Settings(), .count)]
    if !quick { runs += [("prod", Settings(), .slot), ("llrc-on", llrc, .count)] }
    for (name, s, p) in runs {
        var d = Drive()
        d.offsets = offsets
        d.pts = p
        let e = Enc(label: "E \(name) \(p.rawValue)", res: r1440, fmt: fmt420v, content: .typing, settings: s, capacity: d.total)
        runEncs([e], [d])
        for g in gaps {
            emit("E", name, e, content: "typing", drive: "gap\(g)-1st", pts: p.rawValue, idx: first[g] ?? [], key: false)
            emit("E", name, e, content: "typing", drive: "gap\(g)-2nd", pts: p.rawValue, idx: second[g] ?? [], key: false)
        }
    }
}

func phaseF() {
    section("F: several sessions at once like production (1440p + 2x 1080p); aligned = same instant, staggered = 1/3 frame apart")
    struct Case { let name: String; let res: [Res]; let content: Content; let staggered: Bool; let s: Settings }
    var llrc = Settings()
    llrc.llrc = true
    var cases = [
        Case(name: "alone", res: [r1440], content: .scroll, staggered: false, s: Settings()),
        Case(name: "3-aligned", res: [r1440, r1080, r1080], content: .scroll, staggered: false, s: Settings()),
        Case(name: "3-staggered", res: [r1440, r1080, r1080], content: .scroll, staggered: true, s: Settings()),
    ]
    if !quick {
        cases += [
            Case(name: "2-aligned", res: [r1440, r1080], content: .scroll, staggered: false, s: Settings()),
            Case(name: "3-aligned", res: [r1440, r1080, r1080], content: .typing, staggered: false, s: Settings()),
            Case(name: "3-aligned", res: [r1440, r1080, r1080], content: .noise, staggered: false, s: Settings()),
            Case(name: "3-aligned-llrc", res: [r1440, r1080, r1080], content: .scroll, staggered: false, s: llrc),
        ]
    }
    for c in cases {
        var encs: [Enc] = [], drives: [Drive] = []
        for (k, r) in c.res.enumerated() {
            var d = cadence(W + F)
            if c.staggered { d.phaseNs = UInt64(Double(k) * periodNs / Double(c.res.count)) }
            drives.append(d)
            encs.append(Enc(label: "F \(c.name) s\(k + 1)", res: r, fmt: fmt420v, content: c.content, settings: c.s, capacity: d.total))
        }
        runEncs(encs, drives)
        for (k, e) in encs.enumerated() {
            emit("F", c.name, e, content: c.content.rawValue, drive: "60fps", pts: "count", sessions: encs.count, session: "s\(k + 1)",
                 idx: Array(W..<drives[k].total))
        }
    }
}

// MARK: - Phase S: real ScreenCaptureKit frames

final class Grabber: NSObject, SCStreamOutput, SCStreamDelegate {
    private let lock = NSLock()
    private var handler: ((CVPixelBuffer) -> Void)?
    private var lastPB: CVPixelBuffer?
    private(set) var frames = 0

    func setHandler(_ h: ((CVPixelBuffer) -> Void)?) { lock.lock(); handler = h; lock.unlock() }
    var last: CVPixelBuffer? { lock.lock(); defer { lock.unlock() }; return lastPB }

    func stream(_ stream: SCStream, didOutputSampleBuffer sb: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .screen, sb.isValid,
              let info = (CMSampleBufferGetSampleAttachmentsArray(sb, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]])?.first,
              let raw = info[.status] as? Int, SCFrameStatus(rawValue: raw) == .complete,
              let pb = sb.imageBuffer else { return }
        lock.lock()
        lastPB = pb
        frames += 1
        let h = handler
        lock.unlock()
        h?(pb)
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) { print("  ! SCStream stopped: \(error.localizedDescription)") }
}

final class Box { var display: SCDisplay?; var err: Error? }

func describe(_ pb: CVPixelBuffer) {
    var t = "  SCK buffer: \(fourcc(CVPixelBufferGetPixelFormatType(pb))) \(CVPixelBufferGetWidth(pb))x\(CVPixelBufferGetHeight(pb))"
    t += ", IOSurface \(CVPixelBufferGetIOSurface(pb) != nil ? "yes" : "NO")"
    if CVPixelBufferIsPlanar(pb) {
        for p in 0..<CVPixelBufferGetPlaneCount(pb) {
            t += ", plane\(p) \(CVPixelBufferGetWidthOfPlane(pb, p))x\(CVPixelBufferGetHeightOfPlane(pb, p)) stride \(CVPixelBufferGetBytesPerRowOfPlane(pb, p))"
        }
    } else {
        t += ", stride \(CVPixelBufferGetBytesPerRow(pb))"
    }
    print(t)
    if let a = CVBufferCopyAttachments(pb, .shouldPropagate) {
        print("  SCK attachments: \((a as NSDictionary).description.replacingOccurrences(of: "\n", with: " "))")
    } else {
        print("  SCK attachments: none")
    }
}

func phaseS() {
    section("S: real ScreenCaptureKit frames (main display scaled to 2560x1440 420v, like Screen.swift) vs our own copies")
    let box = Box()
    let got = DispatchSemaphore(value: 0)
    SCShareableContent.getExcludingDesktopWindows(false, onScreenWindowsOnly: false) { content, err in
        box.display = content?.displays.first
        box.err = err
        got.signal()
    }
    if got.wait(timeout: .now() + 15) == .timedOut { print("  ! SCShareableContent did not answer in 15 s"); return }
    guard let scd = box.display else {
        print("  ! ScreenCaptureKit gave no display: \(box.err.map { $0.localizedDescription } ?? "unknown error")."
              + " Give Screen Recording permission to the app that runs vtbench (e.g. Terminal) and run again.")
        return
    }
    let cfg = SCStreamConfiguration()
    cfg.width = r1440.w
    cfg.height = r1440.h
    cfg.minimumFrameInterval = CMTime(value: 1, timescale: 60)
    cfg.pixelFormat = fmt420v
    cfg.showsCursor = true
    cfg.queueDepth = 6
    let g = Grabber()
    let q = DispatchQueue(label: "sck", qos: .userInteractive)
    let st = SCStream(filter: SCContentFilter(display: scd, excludingWindows: []), configuration: cfg, delegate: g)
    do { try st.addStreamOutput(g, type: .screen, sampleHandlerQueue: q) } catch {
        print("  ! SCStream addStreamOutput failed: \(error.localizedDescription)")
        return
    }
    box.err = nil
    let started = DispatchSemaphore(value: 0)
    st.startCapture { e in
        box.err = e
        started.signal()
    }
    if started.wait(timeout: .now() + 15) == .timedOut { print("  ! SCStream startCapture did not answer in 15 s"); return }
    if let e = box.err { print("  ! SCStream startCapture failed: \(e.localizedDescription)"); return }
    defer { st.stopCapture { _ in } }

    let liveSecs = quick ? 3.0 : 5.0
    let ownPool = makePool(r1440, fmt420v)
    for copy in [false, true] {
        print("  live (\(copy ? "copied into our own pool buffer" : "SCK surface as is")): move a window or scroll on the main display for \(Int(liveSecs)) s ...")
        let e = Enc(label: "S live", res: r1440, fmt: fmt420v, content: nil, settings: Settings(), capacity: 2000)
        e.ok = e.session != nil
        var n = 0 // only touched on q
        g.setHandler { pb in
            guard n < e.cap else { return }
            var src = pb
            if copy {
                guard let ownPool else { return }
                var dst: CVPixelBuffer?
                guard CVPixelBufferPoolCreatePixelBuffer(kCFAllocatorDefault, ownPool, &dst) == kCVReturnSuccess, let dst else { return }
                copyPixels(pb, dst)
                src = dst
            }
            e.submit(n, src, CMTime(value: Int64(n + 1), timescale: 60))
            n += 1
        }
        usleep(UInt32(liveSecs * 1e6))
        g.setHandler(nil)
        q.sync {}
        e.finish()
        let count = q.sync { n }
        emit("S", copy ? "live-copy" : "live-direct", e, content: "screen", drive: "capture", pts: "count",
             idx: count > 1 ? Array(1..<count) : [], extra: "frames\(count)")
    }
    guard let last = g.last else { print("  ! no frame captured; the repeat cases need one"); return }
    describe(last)
    // The same captured picture re-encoded at 60 fps (what the app's refinement and keyframe re-encodes do),
    // straight from the SCK surface vs copied into a fresh buffer from our pool every frame (with/without SCK's attachments).
    for mode in ["repeat-direct", "repeat-copy", "repeat-copy+att"] {
        let e = Enc(label: "S \(mode)", res: r1440, fmt: fmt420v, content: nil, settings: Settings(), capacity: W + F)
        e.ok = e.session != nil
        if mode == "repeat-direct" {
            e.custom = { _ in last }
        } else {
            let att = mode == "repeat-copy+att"
            e.custom = { _ in
                guard let ownPool else { return nil }
                var dst: CVPixelBuffer?
                guard CVPixelBufferPoolCreatePixelBuffer(kCFAllocatorDefault, ownPool, &dst) == kCVReturnSuccess, let dst else { return nil }
                copyPixels(last, dst)
                if att { CVBufferPropagateAttachments(last, dst) }
                return dst
            }
        }
        let d = cadence(W + F)
        runEncs([e], [d])
        emit("S", mode, e, content: "screen", drive: "60fps", pts: "count", idx: Array(W..<d.total))
    }
}

// MARK: - Verdicts

func find(_ phase: String, _ setting: String? = nil, content: String? = nil, drive: String? = nil, session: String? = nil,
          res: String? = nil, fmt: String? = nil, pts: String? = nil) -> Row? {
    rows.first {
        $0.phase == phase && $0.s.n > 0 && (setting == nil || $0.setting == setting!) && (content == nil || $0.content == content!)
            && (drive == nil || $0.drive == drive!) && (session == nil || $0.session == session!) && (res == nil || $0.res == res!)
            && (fmt == nil || $0.fmt == fmt!) && (pts == nil || $0.pts == pts!)
    }
}

func ms(_ r: Row?) -> String { r.map { String(format: "%.2f ms (p95 %.2f, max %.2f, n %ld)", $0.s.p50, $0.s.p95, $0.s.mx, $0.s.n) } ?? "n/a" }

func verdicts() {
    print("\n== Summary (p50 per frame; compare with the app's ~7 ms 'enc', ~9.5 ms with low-latency rate control)")
    for c in Content.allCases { print("  A steady 60 fps, 1440p 420v, \(rp(c.rawValue, 7)): \(ms(find("A", "prod", content: c.rawValue, res: "1440p", fmt: "420v")))") }
    for c in ["typing", "scroll", "noise"] { print("  B serial (no cadence), \(rp(c, 7)):            \(ms(find("B", content: c, drive: "serial")))") }
    if let f = find("B", content: "noise", drive: "flood", res: "1440p") { print(String(format: "  B max throughput 1440p noise: %.1f fps", f.s.fps)) }
    let sweep = rows.filter { $0.phase == "C" && $0.s.n > 0 && $0.setting != "h264" }
    for c in ["scroll", "typing"] {
        let rs = sweep.filter { $0.content == c }
        guard let best = rs.min(by: { $0.s.p50 < $1.s.p50 }), let worst = rs.max(by: { $0.s.p50 < $1.s.p50 }) else { continue }
        print("  C \(c): prod \(ms(rs.first { $0.setting == "prod" })); best \(best.setting) \(String(format: "%.2f", best.s.p50)); worst \(worst.setting) \(String(format: "%.2f", worst.s.p50))")
    }
    for p in ["count", "slot", "wall"] {
        if let a = find("D", "prod", drive: "desktop", pts: p) {
            print("  D desktop cadence, pts \(rp(p, 5)): all \(ms(a)); after a pause \(ms(find("D", "prod", drive: "after-pause", pts: p)))")
        }
    }
    for gp in [0, 50, 200, 1000] { print("  E 1st frame after \(lp("\(gp)", 4)) ms idle: \(ms(find("E", "prod", drive: "gap\(gp)-1st", pts: "count")))") }
    print("  F 1440p alone:               \(ms(find("F", "alone", session: "s1")))")
    print("  F 1440p with 2x1080 aligned:  \(ms(find("F", "3-aligned", content: "scroll", session: "s1")))")
    print("  F 1440p with 2x1080 staggered: \(ms(find("F", "3-staggered", session: "s1")))")
    if find("S", "repeat-direct") != nil {
        print("  S live SCK surface \(ms(find("S", "live-direct"))) vs copy \(ms(find("S", "live-copy")))")
        print("  S repeat SCK surface \(ms(find("S", "repeat-direct"))) vs copy \(ms(find("S", "repeat-copy"))) vs copy+attachments \(ms(find("S", "repeat-copy+att")))")
    }
}

// MARK: - Main

func environment() {
    let pi = ProcessInfo.processInfo
    print("vtbench: \(codecArg == kCMVideoCodecType_HEVC ? "HEVC" : "H.264"), \(quick ? "quick" : "full") run, \(F) measured frames per case, \(W) warm-up")
    print("machine \(sysctlString("hw.model")), \(sysctlString("machdep.cpu.brand_string")), \(pi.operatingSystemVersionString)")
    print("thermal state \(pi.thermalState.rawValue) (0 nominal), low power mode \(pi.isLowPowerModeEnabled ? "ON" : "off"), CPUs \(pi.activeProcessorCount)")
    let p = Process()
    p.executableURL = URL(fileURLWithPath: "/usr/bin/pgrep")
    p.arguments = ["-x", "ScreenBridge"]
    p.standardOutput = FileHandle.nullDevice
    if (try? p.run()) != nil {
        p.waitUntilExit()
        if p.terminationStatus == 0 { print("WARNING: ScreenBridge is running; its encoders share the media engine with this test. Quit it for clean numbers.") }
    }
    print("latency = output callback - EncodeFrame call, ms. key = the first (key)frame. call = time inside EncodeFrame. CSV: \(csvPath)")
}

func runAll() {
    environment()
    let t0 = nowNs()
    print("rendering test pictures ...")
    _ = page(r1440)
    if !quick || want("A") || want("B") || want("F") { _ = page(r1080) }
    if want("A") { phaseA() }
    if want("B") { phaseB() }
    if want("C") { phaseC() }
    if want("D") { phaseD() }
    if want("E") { phaseE() }
    if want("F") { phaseF() }
    if want("S") { phaseS() }
    verdicts()
    print(String(format: "\ndone in %.0f s; CSV written to %@", Double(nowNs() - t0) / 1e9, csvPath))
}

if want("S") { _ = NSApplication.shared } // ScreenCaptureKit wants a window-server connection
Thread {
    runAll()
    exit(0)
}.start()
dispatchMain()
