// Synthetic trackpad gestures and Dock actions. macOS ignores plain CGEvent fields for Dock swipes, so those carry
// an attached IOHIDEvent (Mac Mouse Fix's TouchSimulator technique); the other gestures are plain gesture CGEvents.
// The private functions are looked up at run time, so the build links nothing extra.

import AppKit

enum Dock {
    private static let skyLight = dlopen("/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight", RTLD_LAZY)
    private static func fn<T>(_ name: String) -> T? {
        _ = skyLight
        return dlsym(UnsafeMutableRawPointer(bitPattern: -2), name).map { unsafeBitCast($0, to: T.self) }  // RTLD_DEFAULT
    }
    private static let create: (@convention(c) (CFAllocator?, UInt32, UInt64, UInt32) -> OpaquePointer?)? = fn("IOHIDEventCreate")
    private static let setInt: (@convention(c) (OpaquePointer, UInt32, Int) -> Void)? = fn("IOHIDEventSetIntegerValue")
    private static let setFloat: (@convention(c) (OpaquePointer, UInt32, Double) -> Void)? = fn("IOHIDEventSetFloatValue")
    private static let append: (@convention(c) (OpaquePointer, OpaquePointer, UInt32) -> Void)? = fn("IOHIDEventAppendEvent")
    private static let attach: (@convention(c) (CGEvent, OpaquePointer) -> Void)? = fn("SLEventSetIOHIDEvent")
    private static let note: (@convention(c) (CFString, Int32) -> Void)? = fn("CoreDockSendNotification")
    private static let copyHID: (@convention(c) (CGEvent) -> OpaquePointer?)? = fn("CGEventCopyIOHIDEvent")
    private static let getFloat: (@convention(c) (OpaquePointer, UInt32) -> Double)? = fn("IOHIDEventGetFloatValue")

    /// Flips a wheel event's vertical direction in its attached IOHIDEvent, which apps on macOS 27 read
    /// instead of the CGEvent fields (LinearMouse does the same).
    static func negateScrollY(_ e: CGEvent) {
        guard let h = copyHID?(e), let get = getFloat, let set = setFloat else { return }
        let y = f(6, 1)  // kIOHIDEventFieldScrollY
        set(h, y, -get(h, y))
        release(h)
    }

    static func missionControl() { note?("com.apple.expose.awake" as CFString, 0) }
    static func appExpose() { note?("com.apple.expose.front.awake" as CFString, 0) }
    static func showDesktop() { note?("com.apple.showdesktop.awake" as CFString, 0) }

    // MARK: gesture CGEvents (type 29; field 110 = IOHIDEvent type, 132 = phase)

    private static func field(_ n: UInt32) -> CGEventField { unsafeBitCast(n, to: CGEventField.self) }
    private static func gesture(_ hidType: Int64) -> CGEvent? {
        guard let e = CGEvent(source: nil) else { return nil }
        e.type = unsafeBitCast(UInt32(29), to: CGEventType.self)
        e.setIntegerValueField(field(110), value: hidType)
        e.flags = []
        return e
    }

    static func smartZoom() { gesture(22)?.post(tap: .cghidEventTap) }

    /// Two-finger page swipe: back or forward in any app that supports swiping between pages.
    static func navigationSwipe(back: Bool) {
        guard let e = gesture(16) else { return }
        e.setIntegerValueField(field(132), value: 1)
        e.setIntegerValueField(field(115), value: back ? 4 : 8)  // kIOHIDSwipeLeft / Right
        e.post(tap: .cghidEventTap)
        e.setIntegerValueField(field(115), value: 0)
        e.setIntegerValueField(field(132), value: 4)
        e.post(tap: .cghidEventTap)
    }

    /// Pinch. phase: 1 began, 2 changed, 4 ended.
    static func magnify(_ amount: Double, phase: Int64) {
        guard let e = gesture(8) else { return }
        e.setIntegerValueField(field(132), value: phase)
        e.setDoubleValueField(field(113), value: amount)
        e.post(tap: .cghidEventTap)
    }

    // MARK: Dock swipes (Spaces)

    private static let began: UInt32 = 1, changed: UInt32 = 2, ended: UInt32 = 4, cancelled: UInt32 = 8
    private static func f(_ type: UInt32, _ i: UInt32) -> UInt32 { type << 16 | i }
    private static func release(_ p: OpaquePointer) { Unmanaged<AnyObject>.fromOpaque(UnsafeRawPointer(p)).release() }

    private static func swipe(_ phase: UInt32, _ progress: Double, _ velocity: Double = 0) {
        guard let create, let setInt, let setFloat, let append, let attach,
              let h = create(nil, 23, 0, phase << 24), let e = CGEvent(source: nil) else { return }
        setInt(h, f(23, 1), 1)  // horizontal: macOS 27 ignores synthetic vertical ones
        setInt(h, f(23, 5), 3)  // dock flavor
        setFloat(h, f(23, 2), progress)
        if phase == ended || phase == cancelled, let v = create(nil, 9, 0, 0) {
            setFloat(v, f(9, 0), velocity)
            setFloat(v, f(9, 1), velocity)
            append(h, v, 0)
            release(v)
        }
        e.type = unsafeBitCast(UInt32(30), to: CGEventType.self)
        attach(e, h)
        e.post(tap: .cgSessionEventTap)
        release(h)
    }

    private static let queue = DispatchQueue(label: "dockswipe")

    /// One whole Space: s = 1 previous, -1 next. The end is re-sent at 0.2 s and 0.5 s: with a single one the Dock
    /// can stay stuck in the gesture and block Mission Control later.
    static func swipeFull(_ s: Double) {
        queue.async {
            var p = 0.0
            swipe(began, 0)
            for _ in 0..<6 { p += s * 0.08; swipe(changed, p); usleep(8000) }
            swipe(ended, p, s * 24)
            usleep(200_000); swipe(ended, p, s * 24)
            usleep(300_000); swipe(ended, p, s * 24)
        }
    }

    // Continuous swipe that follows the pointer (main thread). 1.0 of progress is about one Space.
    private static var progress = 0.0, last = 0.0, lastAt = 0.0, generation = 0

    static func swipeBegin() {
        generation += 1
        progress = 0; last = 0
        swipe(began, 0)
    }

    static func swipeChange(_ d: Double) {
        guard d != 0 else { return }
        progress += d; last = d; lastAt = CACurrentMediaTime()
        swipe(changed, progress)
    }

    /// Finishes if the last movement was toward the progress, else cancels; still pointer = no fling.
    static func swipeEnd() {
        let phase = (last > 0) == (progress > 0) ? ended : cancelled
        let v = CACurrentMediaTime() - lastAt > 0.05 ? 0 : last * 300, p = progress, g = generation
        swipe(phase, p, v)
        for t in [0.2, 0.5] {
            DispatchQueue.main.asyncAfter(deadline: .now() + t) { if generation == g { swipe(phase, p, v) } }
        }
    }

    /// Spaces on the screen with the focused window.
    static func spaceCount() -> Int {
        guard let conn: (@convention(c) () -> Int32) = fn("CGSMainConnectionID"),
              let copy: (@convention(c) (Int32) -> Unmanaged<CFArray>?) = fn("CGSCopyManagedDisplaySpaces"),
              let displays = copy(conn())?.takeRetainedValue() as? [[String: Any]] else { return 1 }
        let uuid = (NSScreen.main?.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)
            .flatMap { CGDisplayCreateUUIDFromDisplayID($0.uint32Value)?.takeRetainedValue() }
            .map { CFUUIDCreateString(nil, $0) as String }
        let id = { (d: [String: Any]) in d["Display Identifier"] as? String }
        let d = displays.first { id($0) == uuid } ?? displays.first { id($0) == "Main" } ?? displays.first
        return (d?["Spaces"] as? [Any])?.count ?? 1
    }
}
