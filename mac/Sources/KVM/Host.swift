// This Mac's keyboard and mouse drive the linked computer: the same line protocol as KVM.swift with the Mac as the
// sender, plus `W v h` (wheel in 1/120 notches). Control+Option+Command+K switches over and back; losing the connection,
// a locked screen or a password field here, or the PC taking this Mac also gives the input back.

import AppKit
import Carbon.HIToolbox
import Network

final class KVMHost {  // Host is Foundation's
    var target: (() -> String?)?   // the linked computer's address
    var busy: (() -> Bool)?        // the PC is driving this Mac
    var reverseWheel: (() -> Bool)?
    private(set) var active = false
    private var tap: CFMachPort?
    private var link: NWConnection?
    private var beat: Timer?
    private var heard = Date()
    private let viewer = Viewer()

    func start() {
        install()
        // Without Accessibility there is no tap yet: retried every 5 s.
        Timer.scheduledTimer(withTimeInterval: 5, repeats: true) { [weak self] t in
            guard let self, self.tap == nil else { return t.invalidate() }
            self.install()
        }
    }

    private func install() {
        let types: [CGEventType] = [.mouseMoved, .leftMouseDown, .leftMouseUp, .leftMouseDragged, .rightMouseDown, .rightMouseUp,
                                    .rightMouseDragged, .otherMouseDown, .otherMouseUp, .otherMouseDragged, .scrollWheel,
                                    .keyDown, .keyUp, .flagsChanged]
        let mask = types.reduce(CGEventMask(1) << Self.systemDefined) { $0 | 1 << $1.rawValue }
        tap = CGEvent.tapCreate(tap: .cgSessionEventTap, place: .headInsertEventTap, options: .defaultTap, eventsOfInterest: mask,
                                callback: { _, type, e, me in
                                    let h = Unmanaged<KVMHost>.fromOpaque(me!).takeUnretainedValue()
                                    if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
                                        if let t = h.tap { CGEvent.tapEnable(tap: t, enable: true) }
                                        return Unmanaged.passUnretained(e)
                                    }
                                    return h.handle(type, e) ? nil : Unmanaged.passUnretained(e)
                                }, userInfo: Unmanaged.passUnretained(self).toOpaque())
        guard let tap else { return }
        CFRunLoopAddSource(CFRunLoopGetMain(), CFMachPortCreateRunLoopSource(nil, tap, 0), .commonModes)
    }

    func toggle() {
        if link != nil { return stop("switched back") }
        guard tap != nil, busy?() != true, !IsSecureEventInputEnabled(), let ip = target?() else { return NSSound.beep() }
        let tcp = NWProtocolTCP.Options()
        tcp.noDelay = true
        tcp.connectionTimeout = 2
        let c = NWConnection(host: NWEndpoint.Host(ip), port: NWEndpoint.Port(rawValue: KVM.port)!, using: NWParameters(tls: nil, tcp: tcp))
        link = c
        heard = Date()
        c.stateUpdateHandler = { [weak self] s in
            guard let self, self.link === c else { return }
            switch s {
            case .ready: self.began()
            case .waiting(let e), .failed(let e): self.stop("\(e)")
            default: break
            }
        }
        c.start(queue: .main)
        receive(c)
        beat = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in self?.check() }
        RunLoop.main.add(beat!, forMode: .common)
    }

    private func began() {
        if active { return }  // .ready can come twice
        active = true
        heard = Date()
        CGAssociateMouseAndMouseCursorPosition(0)
        send("e 0.5")
        log("host: driving \(target?() ?? "?")")
        if let ip = target?() { viewer.open(ip) }
    }

    func stop(_ why: String) {
        guard let c = link else { return }
        log("host: stopped (\(why))")
        link = nil
        beat?.invalidate()
        viewer.close()
        guard active else {  // never got through
            c.cancel()
            return NSSound.beep()
        }
        active = false
        CGAssociateMouseAndMouseCursorPosition(1)
        c.send(content: Data("l\n".utf8), completion: .contentProcessed { _ in c.cancel() })
    }

    private func check() {
        if Date().timeIntervalSince(heard) > KVM.lease { return stop("no answer") }
        if IsSecureEventInputEnabled() { return stop("password field or locked screen") }
        if busy?() == true { return stop("the PC took over") }
        if let tap, !CGEvent.tapIsEnabled(tap: tap) { return stop("input capture is off") }
        if active { send("h") }
    }

    private func receive(_ c: NWConnection) {
        c.receive(minimumIncompleteLength: 1, maximumLength: 4096) { [weak self] data, _, end, err in
            guard let self, self.link === c else { return }
            if end || err != nil { return self.stop("disconnected") }
            self.heard = Date()
            self.receive(c)
        }
    }

    private func send(_ s: String) { link?.send(content: Data((s + "\n").utf8), completion: .idempotent) }

    /// true = swallow the event. Only hardware events count (source pid 0).
    private func handle(_ type: CGEventType, _ e: CGEvent) -> Bool {
        guard e.getIntegerValueField(.eventSourceUnixProcessID) == 0 else { return false }
        let code = Int(e.getIntegerValueField(.keyboardEventKeycode))
        if type == .keyDown, code == kVK_ANSI_K, e.flags.isSuperset(of: [.maskControl, .maskAlternate, .maskCommand]) {
            if e.getIntegerValueField(.keyboardEventAutorepeat) == 0 { toggle() }
            return true
        }
        guard active else { return false }
        switch type {
        case .mouseMoved, .leftMouseDragged, .rightMouseDragged, .otherMouseDragged:
            let x = e.getIntegerValueField(.mouseEventDeltaX), y = e.getIntegerValueField(.mouseEventDeltaY)
            if x != 0 || y != 0 { send("m \(x) \(y)") }
        case .leftMouseDown, .leftMouseUp: send("b 1 \(type == .leftMouseDown ? 1 : 0)")
        case .rightMouseDown, .rightMouseUp: send("b 2 \(type == .rightMouseDown ? 1 : 0)")
        case .otherMouseDown, .otherMouseUp:
            let n = e.getIntegerValueField(.mouseEventButtonNumber) + 1
            if n <= 5 { send("b \(n) \(type == .otherMouseDown ? 1 : 0)") }
        case .scrollWheel: wheel(e)
        case .keyDown, .keyUp:
            // ISO Mac keyboards swap the keys left of 1 and right of left Shift.
            let iso = KBGetLayoutType(Int16(e.getIntegerValueField(.keyboardEventKeyboardType))) == kKeyboardISO
            let key = iso && code == kVK_ISO_Section ? kVK_ANSI_Grave : iso && code == kVK_ANSI_Grave ? kVK_ISO_Section : code
            if let u = Self.usage[key], e.getIntegerValueField(.keyboardEventAutorepeat) == 0 { send("k \(u) \(type == .keyDown ? 1 : 0)") }
        case .flagsChanged:
            if code == kVK_CapsLock {
                send("k 57 1\nk 57 0")
            } else if let m = Self.modifiers[code] {
                send("k \(m.usage) \(e.flags.rawValue & m.bit != 0 ? 1 : 0)")
            }
        default: return media(e)
        }
        return true
    }

    private func wheel(_ e: CGEvent) {
        let smooth = e.getIntegerValueField(.scrollWheelEventIsContinuous) != 0
        var v = e.getIntegerValueField(smooth ? .scrollWheelEventPointDeltaAxis1 : .scrollWheelEventDeltaAxis1) * (smooth ? 3 : 120)
        let h = e.getIntegerValueField(smooth ? .scrollWheelEventPointDeltaAxis2 : .scrollWheelEventDeltaAxis2) * (smooth ? 3 : 120)
        if !smooth, reverseWheel?() == true { v = -v }
        let top: Int64 = 127 * 120
        if v != 0 || h != 0 { send("W \(min(top, max(-top, v))) \(min(top, max(-top, -h)))") }
    }

    /// Volume and playback keys; brightness and the rest stay with this Mac.
    private func media(_ e: CGEvent) -> Bool {
        guard let n = NSEvent(cgEvent: e), n.type == .systemDefined, n.subtype.rawValue == 8,
              let u = Self.consumer[n.data1 >> 16] else { return false }
        let down = n.data1 >> 8 & 0xFF == 0xA
        if !(down && n.data1 & 1 != 0) { send("C \(u) \(down ? 1 : 0)") }  // bit 0: repeat
        return true
    }

    private static let systemDefined = 14
    private static let consumer = [0: 0xE9, 1: 0xEA, 7: 0xE2, 16: 0xCD, 17: 0xB5, 18: 0xB6, 19: 0xB5, 20: 0xB6]  // NX_KEYTYPE
    private static let modifiers: [Int: (usage: Int, bit: UInt64)] = [  // device-dependent flag bits
        kVK_Control: (0xE0, 0x1), kVK_Shift: (0xE1, 0x2), kVK_Option: (0xE2, 0x20), kVK_Command: (0xE3, 0x8),
        kVK_RightControl: (0xE4, 0x2000), kVK_RightShift: (0xE5, 0x4), kVK_RightOption: (0xE6, 0x40), kVK_RightCommand: (0xE7, 0x10),
    ]
    /// Virtual key code -> HID keyboard usage.
    private static let usage: [Int: Int] = {
        var m: [Int: Int] = [:]
        func run(_ first: Int, _ codes: [Int]) { for (i, c) in codes.enumerated() { m[c] = first + i } }
        run(0x04, [0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16, 6])  // A...Z
        run(0x1E, [18, 19, 20, 21, 23, 22, 26, 28, 25, 29])                      // 1...0
        run(0x28, [36, 53, 51, 48, 49, 27, 24, 33, 30, 42])                      // Return Esc Delete Tab Space - = [ ] \
        run(0x33, [41, 39, 50, 43, 47, 44])                                      // ; ' ` , . /
        run(0x3A, [122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111])      // F1...F12
        run(0x46, [105, 107, 113, 114, 115, 116, 117, 119, 121, 124, 123, 125, 126])  // F13-F15 Help Home PgUp Del End PgDn → ← ↓ ↑
        run(0x53, [71, 75, 67, 78, 69, 76, 83, 84, 85, 86, 87, 88, 89, 91, 92, 82, 65, 10, 110])  // keypad, ISO key, menu
        m[81] = 0x67                                                             // keypad =
        run(0x6B, [106, 64, 79, 80, 90])                                         // F16...F20
        return m
    }()
}
