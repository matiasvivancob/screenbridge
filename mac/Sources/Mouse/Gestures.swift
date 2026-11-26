// Mouse buttons and wheel, replacing Mac Mouse Fix and the Hammerspoon gestures. Button gestures only act on hardware
// events (source pid 0: real mice and the PC's virtual HID); events this app posts carry its own pid and pass through.
//   middle drag                       scroll like a trackpad, with momentum; a plain middle click is re-sent on release
//   Option + middle drag              left/right follows the pointer between Spaces, up = Mission Control, down = App Exposé
//   Cmd / Ctrl / Shift + middle click Mission Control / Show Desktop / smart zoom
//   buttons 4/5                       back/forward: browsers natively (Cmd forces the swipe), Photos with arrow keys,
//                                     elsewhere a page swipe; Shift = previous/next Space
//   Cmd + wheel                       zoom (pinch)
// Also the per-mouse wheel direction (Pointer) and Windows-style modifiers in Blender.

import AppKit

final class Gestures {
    private static let ignored: Set = ["org.blenderfoundation.blender", "tv.parsec.www"]  // apps with their own mouse controls
    private static let browsers: Set = ["com.google.Chrome", "com.apple.Safari", "company.thebrowser.Browser",
                                        "com.brave.Browser", "com.microsoft.edgemac", "org.mozilla.firefox"]
    // Arrows, F-keys and navigation keys carry fn by themselves: in Blender fn is dropped on them.
    private static let navKeys: Set<Int64> = [123, 124, 125, 126, 115, 119, 116, 121, 117, 114, 122, 120, 99, 118, 96, 97, 98, 100,
                                              101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90]
    private static let modifiers: CGEventFlags = [.maskCommand, .maskControl, .maskShift, .maskAlternate]

    private let clickSlop = 10.0, axisSlop = 6.0, scrollGain = 1.0
    private let friction = 0.95, momentumMin = 40.0, momentumStale = 0.08  // per 60 Hz frame, px/s, s

    private struct Middle {
        var mods: CGEventFlags
        var dx = 0.0, dy = 0.0, fired = false
        var axis: Character?, scale = 0.0
        var vx = 0.0, vy = 0.0, t = 0.0
        var scroll: Bool { mods.isEmpty }
    }

    private let pointer: Pointer
    private var tap: CFMachPort?
    private var front = ""
    private var mid: Middle?
    private var momentum: Timer?
    private var zoomEnd: DispatchWorkItem?

    init(pointer: Pointer) { self.pointer = pointer }

    var alive: Bool { tap.map { CGEvent.tapIsEnabled(tap: $0) } ?? false }

    func start() {
        front = NSWorkspace.shared.frontmostApplication?.bundleIdentifier ?? ""
        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main) { [weak self] n in
            self?.front = (n.userInfo?[NSWorkspace.applicationUserInfoKey] as? NSRunningApplication)?.bundleIdentifier ?? ""
        }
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
        let mask = types.reduce(CGEventMask(0)) { $0 | 1 << $1.rawValue }
        let me = Unmanaged.passUnretained(self).toOpaque()
        tap = CGEvent.tapCreate(tap: .cgSessionEventTap, place: .headInsertEventTap, options: .defaultTap, eventsOfInterest: mask,
                                callback: { _, type, e, me in
                                    let g = Unmanaged<Gestures>.fromOpaque(me!).takeUnretainedValue()
                                    if type == .tapDisabledByTimeout || type == .tapDisabledByUserInput {
                                        if let t = g.tap { CGEvent.tapEnable(tap: t, enable: true) }
                                        return Unmanaged.passUnretained(e)
                                    }
                                    return g.handle(type, e) ? nil : Unmanaged.passUnretained(e)
                                }, userInfo: me)
        guard let tap else { return }
        CFRunLoopAddSource(CFRunLoopGetMain(), CFMachPortCreateRunLoopSource(nil, tap, 0), .commonModes)
    }

    /// true = swallow the event.
    private func handle(_ type: CGEventType, _ e: CGEvent) -> Bool {
        if front == "org.blenderfoundation.blender" { blender(type, e) }
        switch type {
        case .scrollWheel:
            return wheel(e)
        case .otherMouseDown, .otherMouseUp, .otherMouseDragged:
            let button = e.getIntegerValueField(.mouseEventButtonNumber)
            // A middle-drag that began elsewhere still gets its release if the app under it changed.
            guard hardware(e), !Self.ignored.contains(front) || (type == .otherMouseUp && button == 2 && mid != nil) else { return false }
            switch button {
            case 2: return middle(type, e)
            case 3, 4: return type != .otherMouseDragged && side(type, e)
            default: return false
            }
        default:
            return false
        }
    }

    private func hardware(_ e: CGEvent) -> Bool { e.getIntegerValueField(.eventSourceUnixProcessID) == 0 }

    /// Event modifiers merged with the live keyboard (the PC's keys and the Mac's own both count).
    private func mods(_ e: CGEvent) -> CGEventFlags {
        e.flags.union(CGEventSource.flagsState(.combinedSessionState)).intersection(Self.modifiers)
    }

    // MARK: middle button

    private func middle(_ type: CGEventType, _ e: CGEvent) -> Bool {
        let ddx = e.getDoubleValueField(.mouseEventDeltaX), ddy = e.getDoubleValueField(.mouseEventDeltaY)
        if type == .otherMouseDown {
            stopMomentum()
            mid = Middle(mods: mods(e))
            return true
        }
        guard var s = mid else { return false }
        if type == .otherMouseUp {
            mid = nil
            if s.scroll {
                if s.fired && CACurrentMediaTime() - s.t < momentumStale { startMomentum(s.vx, s.vy) }
                if !s.fired { click() }
                return true
            }
            if s.axis == "h" { Dock.swipeEnd() }
            if !s.fired && abs(s.dx) <= clickSlop && abs(s.dy) <= clickSlop {
                if s.mods.contains(.maskCommand) { Dock.missionControl() }
                else if s.mods.contains(.maskControl) { Dock.showDesktop() }
                else if s.mods.contains(.maskShift) { Dock.smartZoom() }
            }
            return true
        }
        defer { mid = s }
        s.dx += ddx; s.dy += ddy
        if s.scroll {
            if !s.fired && abs(s.dx) < clickSlop && abs(s.dy) < clickSlop { return true }
            s.fired = true
            let sx = ddx * scrollGain, sy = ddy * scrollGain
            scroll(sx, sy)
            // smoothed velocity (px/s) for momentum on release
            let now = CACurrentMediaTime(), dt = now - s.t
            if s.t > 0 && dt > 0.001 {
                s.vx = s.vx * 0.5 + sx / dt * 0.5
                s.vy = s.vy * 0.5 + sy / dt * 0.5
            }
            s.t = now
            return true
        }
        guard s.mods.contains(.maskAlternate) else { return true }
        if s.axis == nil {
            if abs(s.dx) < axisSlop && abs(s.dy) < axisSlop { return true }
            s.fired = true
            if abs(s.dy) > abs(s.dx) {
                s.axis = "v"
                if s.dy < 0 { Dock.missionControl() } else { Dock.appExpose() }
                return true
            }
            // Mac Mouse Fix's scale: the desktop follows the pointer (one Space ~ screen width plus the gap).
            s.axis = "h"
            let n = Double(Dock.spaceCount()), w = NSScreen.main?.frame.width ?? 1440
            s.scale = (n <= 1 ? 2 : 1 + 1 / (n - 1)) / (w + 63)
            Dock.swipeBegin()
            Dock.swipeChange(s.dx * s.scale)  // what moved before the axis was decided
            return true
        }
        if s.axis == "h" { Dock.swipeChange(ddx * s.scale) }
        return true
    }

    private func click() {
        let pos = CGEvent(source: nil)?.location ?? .zero
        for t in [CGEventType.otherMouseDown, .otherMouseUp] {
            let c = CGEvent(mouseEventSource: nil, mouseType: t, mouseCursorPosition: pos, mouseButton: .center)
            c?.flags = []
            c?.post(tap: .cgSessionEventTap)
        }
    }

    private func scroll(_ dx: Double, _ dy: Double) {
        let e = CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 2, wheel1: Int32(dy), wheel2: Int32(dx), wheel3: 0)
        e?.flags = []
        e?.post(tap: .cgSessionEventTap)
    }

    private func stopMomentum() { momentum?.invalidate(); momentum = nil }

    private func startMomentum(_ vx0: Double, _ vy0: Double) {
        stopMomentum()
        var vx = vx0, vy = vy0, ax = 0.0, ay = 0.0, last = CACurrentMediaTime()
        momentum = Timer.scheduledTimer(withTimeInterval: 1.0 / 60, repeats: true) { [weak self] _ in
            guard let self else { return }
            let now = CACurrentMediaTime(), dt = now - last
            last = now
            let d = pow(self.friction, dt * 60)
            vx *= d; vy *= d
            if abs(vx) < self.momentumMin && abs(vy) < self.momentumMin { return self.stopMomentum() }
            ax += vx * dt; ay += vy * dt
            let ix = ax.rounded(.towardZero), iy = ay.rounded(.towardZero)
            ax -= ix; ay -= iy
            if ix != 0 || iy != 0 { self.scroll(ix, iy) }
        }
    }

    // MARK: buttons 4/5

    private func side(_ type: CGEventType, _ e: CGEvent) -> Bool {
        let back = e.getIntegerValueField(.mouseEventButtonNumber) == 3, down = type == .otherMouseDown, m = mods(e)
        if m.contains(.maskShift) {
            if down { Dock.swipeFull(back ? 1 : -1) }
            return true
        }
        if m.contains(.maskAlternate) || m.contains(.maskControl) { return false }
        if Self.browsers.contains(front) && !m.contains(.maskCommand) { return false }
        guard down else { return true }
        if front == "com.apple.Photos" {
            for d in [true, false] {
                let k = CGEvent(keyboardEventSource: nil, virtualKey: back ? 123 : 124, keyDown: d)
                k?.flags = []
                k?.post(tap: .cgSessionEventTap)
            }
        } else {
            Dock.navigationSwipe(back: back)
        }
        return true
    }

    // MARK: wheel

    private func wheel(_ e: CGEvent) -> Bool {
        guard hardware(e), e.getIntegerValueField(.scrollWheelEventIsContinuous) == 0 else { return false }
        let lines = e.getIntegerValueField(.scrollWheelEventDeltaAxis1)
        if lines != 0 && mods(e) == .maskCommand && !Self.ignored.contains(front) {
            zoom(Double(lines))
            return true
        }
        if pointer.reverseScroll {
            // Read before writing: setting one delta makes macOS recompute the others.
            let point = e.getDoubleValueField(.scrollWheelEventPointDeltaAxis1)
            let fixed = e.getDoubleValueField(.scrollWheelEventFixedPtDeltaAxis1)
            e.setIntegerValueField(.scrollWheelEventDeltaAxis1, value: -lines)
            e.setDoubleValueField(.scrollWheelEventPointDeltaAxis1, value: -point)
            e.setDoubleValueField(.scrollWheelEventFixedPtDeltaAxis1, value: -fixed)
            Dock.negateScrollY(e)
        }
        return false
    }

    private func zoom(_ lines: Double) {
        if let z = zoomEnd { z.cancel() } else { Dock.magnify(0, phase: 1) }
        Dock.magnify(lines * 0.05, phase: 2)
        let end = DispatchWorkItem { [weak self] in
            Dock.magnify(0, phase: 4)
            self?.zoomEnd = nil
        }
        zoomEnd = end
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15, execute: end)
    }

    // MARK: Blender: fn -> Ctrl, Option -> Cmd, Cmd -> Option; Ctrl and Shift kept

    private func blender(_ type: CGEventType, _ e: CGEvent) {
        let f = e.flags
        guard !f.isDisjoint(with: [.maskSecondaryFn, .maskAlternate, .maskCommand]) else { return }
        let key = type == .keyDown || type == .keyUp ? e.getIntegerValueField(.keyboardEventKeycode) : -1
        var o = CGEventFlags()
        if f.contains(.maskControl) || (f.contains(.maskSecondaryFn) && !Self.navKeys.contains(key)) { o.insert(.maskControl) }
        if f.contains(.maskShift) { o.insert(.maskShift) }
        if f.contains(.maskAlternate) { o.insert(.maskCommand) }
        if f.contains(.maskCommand) { o.insert(.maskAlternate) }
        // drop the old modifiers and their left/right device bits
        let old = Self.modifiers.union(.maskSecondaryFn).rawValue | 0xFFFF
        e.flags = CGEventFlags(rawValue: f.rawValue & ~old).union(o)
    }
}
