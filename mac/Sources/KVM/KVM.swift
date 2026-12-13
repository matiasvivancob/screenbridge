// Mouse/keyboard sharing with the PC (screenbridge.exe or KvmBridge.exe), replacing Synergy.
// The PC owns crossing: it sends "e <f>" when its cursor enters the Mac and then streams input,
// which goes to the root HID helper so Universal Control can carry it on to the iPad.
//
// TCP line protocol on port 47812, only from the PC whose display link the Mac has approved (Display/Agent.swift);
// when that link ends or the PC is removed, its keyboard/mouse connection is closed too:
//   PC -> Mac  m dx dy | b n 0|1 | w v h | k usage 0|1 | C usage 0|1 | r   input (only during a session)
//              P <json> cached Windows mouse profile (speed, precision, x/y curves, raw, gain, stats)
//              e <f> [display x y]   session start, PC cursor crossed at fraction f of the linked Mac edge; with
//                      display x y (computer-switch hotkey) it lands on that ScreenBridge display at fraction x,y
//              l       PC took input back      h   heartbeat (echoed); 3 s (KVM.lease) without data ends the session
//              R       restart the Mac app (the PC's "Restart ScreenBridge")
//              E <f>   iPad trip: PC pushed its iPad edge (kvm.json ipad_side/ipad_screen) at fraction f; carried
//                      through the Mac to the iPad and returns to the PC (X) when Universal Control hands it back
//              c <edge> <a> <b> <clip> [<edgecont>]   PC-facing Mac edge, linked range [a,b] of it, clipboard on/off,
//                                        edge continuity on/off (default 1)
//              La id,x,y;...             move Mac displays (main stays at its origin)
//              t <base64>                clipboard: UTF-8 text, PNG, or a KVMFILES container
//   Mac -> PC  x <f>   cursor pushed through the linked edge at f: return to the PC
//              l       session ended       h   heartbeat echo      X   the iPad trip ended (or failed)
//              g x,y,w,h,id;...          Mac displays (points), on connect and on change
//              Li id edge f              where the iPad is (learned when Universal Control takes over)
//              t <base64>                clipboard
//              R       restart the PC app (Mac menu "Restart ScreenBridge (Mac and PC)")
// Every `m` line read on a connection is counted (applied or not) and the count goes back with the cursor state v2
// (Display/Cursor.swift, docs/PROTOCOL.md), so the PC knows which of its moves the reported position includes.
// Input that follows an "e" before the main queue handles it is kept; pointer moves are dropped while an iPad trip
// is still probing for the edge (the probe drives the pointer itself).
// Fractions are of the bounding box of all Mac displays.

import AppKit
import notify

final class KVM {
    static let port: UInt16 = 47812
    static let pushNeeded = 40.0   // raw pointer units pushed into the linked edge before the cursor returns to the PC
    static let pushGrace = 0.6     // seconds after entering the Mac during which pushing is ignored
    static let pushWindow = 0.25   // pushing must be continuous: a pause this long forgets it
    static let lease = 3.0         // seconds without data from the PC before the Mac takes the input back

    struct Link { var edge = "top", a = 0.0, b = 0.53, clip = false, edgeContinuity = true }

    var onChange: (() -> Void)?
    private(set) var connected = false
    /// IP of the PC the display agent has approved, nil while none is linked: the only address accepted.
    /// Called on the socket thread.
    var approvedIP: (() -> String?)?

    // Shared with the socket thread.
    private let lock = NSLock()
    private var _onMac = false
    private var entering = false  // an "e" is queued for the main thread: keep the input that follows it
    private var probing = false   // iPad trip searching for the edge: drop PC pointer moves
    private var lastRx = Date.distantPast
    private var onMac: Bool {
        get { lock.withLock { _onMac } }
        set {
            lock.withLock { _onMac = newValue }
            Activity.setKvmActive(newValue)
        }
    }

    // Main thread only.
    private var link = Link()
    private var push = 0.0
    private var pushAt = Date.distantPast
    private var enteredAt = Date.distantPast
    private var tripEndedAt = Date.distantPast
    private var ucToken: Int32 = 0
    private var ucRemote = false
    private var trip = false
    private var tripTimer: Timer?
    private var tap: CFMachPort?
    private let clipboard = Clipboard()

    // Writes go through one queue so a big clipboard line never blocks the main thread.
    private let wq = DispatchQueue(label: "kvm.write", qos: .userInteractive)
    private var fd: Int32 = -1

    var onPC: Bool { onMac }

    func start() {
        if let p = UserDefaults.standard.string(forKey: "kvm.pcMouse") { applyWindowsMouse(p) }
        Thread.detachNewThread { [weak self] in
            Thread.current.qualityOfService = .userInteractive
            pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0)
            self?.serve()
        }
        Timer.scheduledTimer(withTimeInterval: 0.2, repeats: true) { [weak self] _ in self?.checkLease() }
        NotificationCenter.default.addObserver(forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main) { [weak self] _ in
            self?.sendGeometry()
        }
        let key = "user.uid.\(getuid()).com.apple.universalcontrol.inputstate"
        notify_register_dispatch(key, &ucToken, .main) { [weak self] _ in self?.ucChanged() }
        clipboard.send = { [weak self] b64 in
            guard let self, self.link.clip else { return }
            self.write("t " + b64)
        }
        clipboard.start()
        installTap()
        Timer.scheduledTimer(withTimeInterval: 5, repeats: true) { [weak self] _ in
            if self?.tap == nil { self?.installTap() }
        }
    }

    // MARK: network (socket thread)

    private func serve() {
        var lfd: Int32 = -1
        while lfd < 0 {
            lfd = listenSocket()
            if lfd < 0 { log("kvm: can't bind port \(KVM.port) (errno \(errno)); retrying"); sleep(5) }  // the old vhid-bridge daemon may still hold the port
        }
        log("kvm: listening on \(KVM.port)")
        while true {
            var pa = sockaddr_in()
            var pl = socklen_t(MemoryLayout<sockaddr_in>.size)
            let c = withUnsafeMutablePointer(to: &pa) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { accept(lfd, $0, &pl) } }
            if c < 0 { continue }
            var allowed = in_addr()
            let ok = approvedIP?().map { inet_pton(AF_INET, $0, &allowed) == 1 && pa.sin_addr.s_addr == allowed.s_addr } ?? false
            if !ok {
                close(c)
                continue
            }
            var one: Int32 = 1
            setsockopt(c, IPPROTO_TCP, TCP_NODELAY, &one, socklen_t(MemoryLayout<Int32>.size))
            setsockopt(c, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
            var tv = timeval(tv_sec: 2, tv_usec: 0)  // a stuck write must fail, not freeze every later reply
            setsockopt(c, SOL_SOCKET, SO_SNDTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
            setsockopt(c, SOL_SOCKET, SO_KEEPALIVE, &one, socklen_t(MemoryLayout<Int32>.size))
            var idle: Int32 = 10
            setsockopt(c, IPPROTO_TCP, TCP_KEEPALIVE, &idle, socklen_t(MemoryLayout<Int32>.size))
            // a new connection replaces the old one; closing the old fd ends its reader
            wq.sync { if fd >= 0 { shutdown(fd, SHUT_RDWR); close(fd) }; fd = c }
            DispatchQueue.main.async { self.didConnect() }
            Thread.detachNewThread { [self] in
                Thread.current.qualityOfService = .userInteractive
                pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0)
                read(c)
                let gone = wq.sync { () -> Bool in if fd == c { close(fd); fd = -1; return true }; return false }
                if gone { DispatchQueue.main.async { self.didDisconnect() } }
            }
        }
    }

    private func listenSocket() -> Int32 {
        let s = socket(AF_INET, SOCK_STREAM, 0)
        var one: Int32 = 1
        setsockopt(s, SOL_SOCKET, SO_REUSEADDR, &one, socklen_t(MemoryLayout<Int32>.size))
        Net.bind(s)
        var a = sockaddr_in()
        a.sin_family = sa_family_t(AF_INET)
        a.sin_port = KVM.port.bigEndian
        let r = withUnsafePointer(to: &a) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(s, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) } }
        if r != 0 || listen(s, 2) != 0 {
            close(s)
            return -1
        }
        return s
    }

    private let pacer = MovePacer()

    private func read(_ c: Int32) {
        var moves: UInt32 = 0  // `m` lines read on this connection; the PC numbers the ones it writes the same way
        pacer.mark(0)
        var line = [UInt8]()
        var buf = [UInt8](repeating: 0, count: 65536)
        while true {
            let n = recv(c, &buf, buf.count, 0)
            if n <= 0 { return }
            lock.withLock { lastRx = Date() }
            line.append(contentsOf: buf[0..<n])
            // Moves are queued and handed out evenly by the pacer, so network clumping doesn't reach the pointer.
            func flush() { pacer.drain() }
            var mx = 0, my = 0
            var start = 0
            while let nl = line[start...].firstIndex(of: 10) {
                let cmd = String(decoding: line[start..<nl], as: UTF8.self)
                start = nl + 1
                guard let op = cmd.first else { continue }
                switch op {
                case "m", "b", "w", "k", "C", "r":
                    if op == "m" { moves &+= 1 }
                    guard lock.withLock({ (_onMac || entering) && !(op == "m" && probing) }) else { continue }
                    if op == "m" {
                        let p = cmd.split(separator: " ")
                        if p.count == 3, let x = Int(p[1]), let y = Int(p[2]), (-10000...10000).contains(x), (-10000...10000).contains(y) {
                            pacer.record(x, y, bytes: cmd.utf8.count + 1)
                            mx += x; my += y
                        }
                    } else {
                        if mx != 0 || my != 0 { pacer.add(mx, my, seq: moves); mx = 0; my = 0 }
                        flush()
                        HID.shared.send(cmd)  // the helper validates
                    }
                case "h":
                    write("h")
                default:
                    if op == "e" { lock.withLock { entering = true } }
                    if mx != 0 || my != 0 { pacer.add(mx, my, seq: moves); mx = 0; my = 0 }
                    flush()
                    DispatchQueue.main.async { self.handle(cmd) }
                }
            }
            if mx != 0 || my != 0 { pacer.add(mx, my, seq: moves) } else { pacer.mark(moves) }
            line.removeFirst(start)
            if line.count > 11_000_100 { return }  // clipboard lines are capped well below this
        }
    }

    /// The approved PC's display link ended (or it was removed): its keyboard/mouse connection goes too.
    func dropPC() {
        wq.async { if self.fd >= 0 { shutdown(self.fd, SHUT_RDWR) } }  // the reader then closes it and ends the session
    }

    func write(_ s: String) {
        wq.async {
            guard self.fd >= 0 else { return }
            let d = Array((s + "\n").utf8)
            var off = 0
            while off < d.count {
                let n = d.withUnsafeBytes { Darwin.send(self.fd, $0.baseAddress! + off, $0.count - off, 0) }
                if n <= 0 { return }
                off += n
            }
        }
    }

    // MARK: session (main thread)

    private func didConnect() {
        connected = true
        HID.shared.send("r")
        log("kvm: PC connected")
        sendGeometry()
        sendIpad()
        onChange?()
    }

    private func didDisconnect() {
        connected = false
        end("PC disconnected")
        log("kvm: PC disconnected")
        onChange?()
    }

    /// The PC's "Restart ScreenBridge (PC and Mac)".
    var onRestart: (() -> Void)?
    /// The Mac display showing ScreenBridge display n (the PC's numbering).
    var displayFor: ((Int) -> CGDirectDisplayID?)?

    private func handle(_ cmd: String) {
        let parts = cmd.split(separator: " ", maxSplits: 1).map(String.init)
        let arg = parts.count > 1 ? parts[1] : ""
        if !["h", "m", "t", "P"].contains(parts[0]) { log("kvm: rx \(cmd.prefix(60)) onMac=\(onMac)") }
        switch parts[0] {
        case "P":
            applyWindowsMouse(arg)
        case "e":
            // e f [display x y]: crossed at fraction f of the edge, or (computer-switch hotkey) landed on the PC's
            // viewer for that ScreenBridge display at fraction x, y of it.
            let p = arg.split(separator: " ").compactMap { Double($0) }
            lock.withLock { entering = false }
            guard let f = p.first, (0...1).contains(f), !onMac else { return }
            onMac = true
            push = 0
            enteredAt = Date()
            HID.shared.send("r")
            if p.count == 4 { log("kvm: hotkey landing display \(Int(p[1])) -> \(String(describing: displayFor?(Int(p[1]))))") }
            if p.count == 4, let id = displayFor?(Int(p[1])) {
                let b = CGDisplayBounds(id)
                warp(to: CGPoint(x: b.minX + b.width * min(max(p[2], 0), 0.999), y: b.minY + b.height * min(max(p[3], 0), 0.999)))
            } else {
                warp(to: Layout.edgePoint(link.edge, f))
            }
            log("kvm: session start at \(f)")
            updateDriven()
            onChange?()
        case "E":
            startTrip(Double(arg))
        case "l":
            end("PC took input back")
        case "c":
            let p = arg.split(separator: " ")
            guard p.count >= 4, ["top", "bottom", "left", "right"].contains(String(p[0])),
                  let a = Double(p[1]), let b = Double(p[2]), 0 <= a, a <= b, b <= 1 else { return }
            let edgeOn = p.count >= 5 ? p[4] == "1" : true  // 5th token: edge continuity (older PCs omit it)
            link = Link(edge: String(p[0]), a: a, b: b, clip: p[3] == "1", edgeContinuity: edgeOn)
        case "La":
            Layout.arrange(arg)
            DispatchQueue.main.asyncAfter(deadline: .now() + 1) { self.sendGeometry() }  // macOS may adjust it
        case "t":
            if link.clip { clipboard.receive(arg) }
        case "R":
            DispatchQueue.main.async { self.onRestart?() }
        default:
            break
        }
    }

    /// Half the iPad's width as seen along the Mac edge it hangs off: where on that edge the PC's fraction can land.
    private static let tripSpan = 350.0

    /// Puts the pointer on the Mac edge the iPad hangs off, at the PC's left-to-right position, and keeps pushing out
    /// through it until Universal Control takes over (or gives up and hands the pointer back to the PC).
    private func startTrip(_ f: Double?) {
        guard let f, (0...1).contains(f), !onMac else { return }
        // The learned edge first, then every edge with no display beyond it (main display first): one bad
        // crossing or a rearrangement no longer strands the jump. The edge that works is learned.
        let shown = Layout.displays().sorted { $0.id == CGMainDisplayID() && $1.id != CGMainDisplayID() }
        var tries: [(id: CGDirectDisplayID, b: CGRect, edge: String, at: Double)] = []
        if let i = UserDefaults.standard.dictionary(forKey: "kvm.ipad"), let edge = i["edge"] as? String,
           let at = i["f"] as? Double,
           let d = shown.first(where: { Int($0.id) == i["id"] as? Int }) ?? shown.first(where: { $0.id == CGMainDisplayID() }) {
            tries.append((d.id, d.bounds, edge, at))
        }
        for d in shown {
            for e in ["bottom", "top", "left", "right"] where Layout.free(d.bounds, e) && !tries.contains(where: { $0.id == d.id && $0.edge == e }) {
                tries.append((d.id, d.bounds, e, 0.5))
            }
        }
        guard !tries.isEmpty else {
            log("kvm: iPad trip: no free screen edge")
            return write("X")
        }
        onMac = true
        trip = true
        lock.withLock { probing = true }
        push = 0
        HID.shared.send("r")
        updateDriven()
        onChange?()
        var k = -1, ticks = 0, limit = 0, step = (0, 0)
        func next() {
            k += 1
            let (_, b, edge, at) = tries[k]
            let horizontal = edge == "top" || edge == "bottom"
            let along = (horizontal ? b.minX + at * b.width : b.minY + at * b.height) + (f - 0.5) * 2 * KVM.tripSpan
            let p: CGPoint
            switch edge {
            case "top": p = CGPoint(x: min(max(along, b.minX + 1), b.maxX - 2), y: b.minY + 1); step = (0, -6)
            case "bottom": p = CGPoint(x: min(max(along, b.minX + 1), b.maxX - 2), y: b.maxY - 2); step = (0, 6)
            case "left": p = CGPoint(x: b.minX + 1, y: min(max(along, b.minY + 1), b.maxY - 2)); step = (-6, 0)
            default: p = CGPoint(x: b.maxX - 2, y: min(max(along, b.minY + 1), b.maxY - 2)); step = (6, 0)
            }
            ticks = 0
            limit = k == 0 ? 100 : 50
            warp(to: p)
            log("kvm: iPad trip at \(f) -> \(Int(p.x)),\(Int(p.y)) \(edge)")
        }
        next()
        tripTimer = Timer.scheduledTimer(withTimeInterval: 0.01, repeats: true) { [weak self] t in
            guard let self, self.trip else { return t.invalidate() }
            ticks += 1
            if self.ucRemote {
                t.invalidate()
                let w = tries[k], old = UserDefaults.standard.dictionary(forKey: "kvm.ipad")
                if old?["id"] as? Int != Int(w.id) || old?["edge"] as? String != w.edge {
                    UserDefaults.standard.set(["id": Int(w.id), "edge": w.edge, "f": w.at], forKey: "kvm.ipad")
                    log("kvm: iPad learned at \(w.edge) of display \(w.id)")
                    self.sendIpad()
                }
                return
            }
            if ticks > limit {
                if k + 1 < tries.count { return next() }
                t.invalidate()
                log("kvm: iPad trip: Universal Control didn't take over")
                self.write("X")
                self.end("no iPad")
                return
            }
            HID.shared.send("m \(step.0) \(step.1)")
        }
    }

    private func end(_ why: String) {
        guard onMac else { return }
        onMac = false
        if trip { tripEndedAt = Date() }
        trip = false
        lock.withLock { probing = false }
        tripTimer?.invalidate()
        tripTimer = nil
        pacer.reset()
        HID.shared.send("r")
        log("kvm: session end: \(why)")
        updateDriven()
        onChange?()
    }

    private func checkLease() {
        guard onMac, lock.withLock({ Date().timeIntervalSince(lastRx) }) > KVM.lease else { return }
        end("lease expired")
        write("l")
    }

    private func sendGeometry() {
        write("g " + Layout.displays().map { "\(Int($0.bounds.minX)),\(Int($0.bounds.minY)),\(Int($0.bounds.width)),\(Int($0.bounds.height)),\($0.id)" }.joined(separator: ";"))
    }

    private func sendIpad() {
        guard let i = UserDefaults.standard.dictionary(forKey: "kvm.ipad"), let id = i["id"] as? Int,
              let edge = i["edge"] as? String, let f = i["f"] as? Double else { return }
        write(String(format: "Li %d %@ %.4f", id, edge, f))
    }

    private func ucChanged() {
        var st: UInt64 = 0
        notify_get_state(ucToken, &st)
        let remote = st & 2 != 0
        guard remote != ucRemote else { return }
        ucRemote = remote
        updateDriven()
        if remote { lock.withLock { probing = false } }
        // The pointer just went to the iPad: the Mac cursor is sitting on the edge it left through.
        if !remote && trip {
            write("X")
            end("back from the iPad")
        } else if remote, !trip, Date().timeIntervalSince(tripEndedAt) > 5, let (id, edge, f) = Layout.edgeUnderCursor() {
            UserDefaults.standard.set(["id": Int(id), "edge": edge, "f": f], forKey: "kvm.ipad")
            sendIpad()
        }
    }

    /// The PC's moves drive the Mac pointer (not the iPad, no trip): the PC may predict it.
    private func updateDriven() { PointerAck.setDriven(onMac && !trip && !ucRemote) }

    /// Posted as a move (not CGWarp) so the next hardware deltas aren't suppressed.
    private func warp(to p: CGPoint) {
        CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: p, mouseButton: .left)?.post(tap: .cghidEventTap)
    }

    // MARK: returning to the PC

    private func installTap() {
        let mask = CGEventMask(1 << CGEventType.mouseMoved.rawValue)
        let me = Unmanaged.passUnretained(self).toOpaque()
        tap = CGEvent.tapCreate(tap: .cgSessionEventTap, place: .headInsertEventTap, options: .listenOnly, eventsOfInterest: mask,
                                callback: { _, type, e, me in
                                    let k = Unmanaged<KVM>.fromOpaque(me!).takeUnretainedValue()
                                    if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
                                        if let t = k.tap { CGEvent.tapEnable(tap: t, enable: true) }
                                    } else {
                                        k.moved(e)
                                    }
                                    return Unmanaged.passUnretained(e)
                                }, userInfo: me)
        guard let tap else { return }  // Input Monitoring not granted yet: retried every 5 s
        CFRunLoopAddSource(CFRunLoopGetMain(), CFMachPortCreateRunLoopSource(nil, tap, 0), .commonModes)
    }

    func tapAlive() -> Bool { tap.map { CGEvent.tapIsEnabled(tap: $0) } ?? false }

    // Pushing the linked edge for a few points (no buttons held) sends the cursor back.
    private func moved(_ e: CGEvent) {
        guard onMac, !ucRemote, !trip, link.edgeContinuity else { return }
        let p = e.location, d = Layout.desktop()
        let dx = e.getDoubleValueField(.mouseEventDeltaX), dy = e.getDoubleValueField(.mouseEventDeltaY)
        var amount = 0.0, g = 0.0
        switch link.edge {
        case "top": amount = p.y <= d.minY + 0.5 ? -dy : 0; g = (p.x - d.minX) / d.width
        case "bottom": amount = p.y >= d.maxY - 1.5 ? dy : 0; g = (p.x - d.minX) / d.width
        case "left": amount = p.x <= d.minX + 0.5 ? -dx : 0; g = (p.y - d.minY) / d.height
        default: amount = p.x >= d.maxX - 1.5 ? dx : 0; g = (p.y - d.minY) / d.height
        }
        let now = Date()
        guard amount > 0, now.timeIntervalSince(enteredAt) > KVM.pushGrace else { push = 0; return }
        if now.timeIntervalSince(pushAt) > KVM.pushWindow { push = 0 }
        pushAt = now
        push += amount
        if push >= KVM.pushNeeded && g >= link.a && g <= link.b {
            push = 0
            write(String(format: "x %.4f", g))
            end("returned to PC")
        }
    }
}


/// Spreads incoming pointer deltas over the next few milliseconds instead of posting them as they land.
final class MovePacer {
    private let q = DispatchQueue(label: "pacer", qos: .userInteractive)
    private var x = 0, y = 0, ticks = 0
    private lazy var timer: DispatchSourceTimer = {
        let t = DispatchSource.makeTimerSource(queue: q)
        t.schedule(deadline: .now(), repeating: .milliseconds(2), leeway: .microseconds(200))
        t.setEventHandler { [self] in tick() }
        return t
    }()
    private var running = false

    private let bench = MouseBench()

    func record(_ dx: Int, _ dy: Int, bytes: Int) {
        let now = ProcessInfo.processInfo.systemUptime
        q.async { self.bench.receive(dx, dy, time: now, bytes: bytes) }
    }

    private func submit(_ dx: Int, _ dy: Int) {
        bench.submitted()
        HID.shared.send("m \(dx) \(dy)")
    }

    private var rx = 0.0, ry = 0.0, last = 0.0
    // Speed scale `kvm.gain` (default 1), cached; refreshed when this app changes its defaults.
    private var gain = 1.0
    private var gainObserver: NSObjectProtocol?

    init() {
        gain = Self.readGain()
        gainObserver = NotificationCenter.default.addObserver(forName: UserDefaults.didChangeNotification, object: nil, queue: nil) { [weak self] _ in
            let g = Self.readGain()
            self?.q.async { self?.gain = g }
        }
    }

    private static func readGain() -> Double { UserDefaults.standard.object(forKey: "kvm.gain") as? Double ?? 1 }

    // `m` lines whose motion is queued here or already submitted, for cursor state v2.
    private var ack: UInt32 = 0
    private func publish() { PointerAck.publish(moves: ack, pend: (Double(x) + rx, Double(y) + ry), gain: gain) }

    /// Nothing to queue, but `seq` lines have been read (moves dropped while the Mac had the input count too).
    func mark(_ seq: UInt32) {
        q.async { [self] in ack = seq; publish() }
    }

    func add(_ dx: Int, _ dy: Int, seq: UInt32) {
        let now = ProcessInfo.processInfo.systemUptime
        q.async { [self] in
            defer { ack = seq; publish() }
            rx += Double(dx) * gain; ry += Double(dy) * gain
            let ix = Int(rx.rounded(.towardZero)), iy = Int(ry.rounded(.towardZero))
            rx -= Double(ix); ry -= Double(iy)
            let dt = now - last; last = now
            if dt < 0.005 {
                // Fast source (500-1000 Hz): send at once, with anything still being spread.
                let sx = x + ix, sy = y + iy
                x = 0; y = 0; ticks = 0
                if running { running = false; timer.suspend() }
                if sx != 0 || sy != 0 { submit(sx, sy) }
                return
            }
            // Spread over the arrival gap (2 ms ticks, at most 8 ms): a 125 Hz mouse sends every 8 ms,
            // and a fixed 6 ms spread left a 2 ms stall per packet.
            ticks = min(max(Int((dt * 500).rounded()), 1), 4)
            x += ix; y += iy
            if !running { running = true; timer.resume() }
        }
    }

    /// Drops queued motion (session end), so nothing leaks into the next session.
    func reset() {
        q.async { [self] in x = 0; y = 0; rx = 0; ry = 0; ticks = 0; publish() }
    }

    /// Sends everything queued now (before a button or key, so order is kept).
    func drain() {
        q.sync {
            if x != 0 || y != 0 { submit(x, y) }
            x = 0; y = 0; ticks = 0
            publish()
        }
    }

    private func tick() {
        guard ticks > 0 else {
            if x == 0 && y == 0 { running = false; timer.suspend() }
            return
        }
        let dx = x / ticks, dy = y / ticks
        ticks -= 1
        if dx != 0 || dy != 0 { submit(dx, dy); x -= dx; y -= dy }
        if ticks == 0 && (x != 0 || y != 0) { submit(x, y); x = 0; y = 0 }
        publish()
    }
}

/// What cursor state v2 reports besides the position (docs/PROTOCOL.md): `m` lines read on the current KVM
/// connection, motion they carried that the pacer hasn't handed to the pointer yet, points per PC count, and whether
/// the PC drives the pointer now. Written by KVM/MovePacer, read by CursorFeed; any thread.
enum PointerAck {
    private static let lock = NSLock()
    private static var moves: UInt32 = 0
    private static var pend = (0.0, 0.0)  // HID units
    private static var gain = 1.0          // HID units per PC count (`kvm.gain`)
    private static var hidScale = 1.0      // points per HID unit: macOS's linear scaling when it applies the PC's speed
    private static var drivenAt: UInt64 = 0  // uptime ns from which the pointer counts as driven; 0 = not driven

    static func publish(moves m: UInt32, pend p: (Double, Double), gain g: Double) {
        lock.withLock { moves = m; pend = p; gain = g }
    }

    static func setScale(_ s: Double) { lock.withLock { hidScale = s.isFinite && s > 0 ? s : 1 } }

    /// 30 ms after a session starts: the entry warp has landed by then.
    static func setDriven(_ on: Bool) {
        let at = on ? DispatchTime.now().uptimeNanoseconds + 30_000_000 : 0
        lock.withLock { if !on || drivenAt == 0 { drivenAt = at } }
    }

    /// Pending motion in points, points per PC count, driven.
    static func snapshot() -> (moves: UInt32, pend: (Double, Double), gain: Double, driven: Bool) {
        let now = DispatchTime.now().uptimeNanoseconds
        return lock.withLock {
            (moves, (pend.0 * hidScale, pend.1 * hidScale), gain * hidScale, drivenAt != 0 && now >= drivenAt)
        }
    }
}

