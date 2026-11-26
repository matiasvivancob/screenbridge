// Per-mouse pointer speed, acceleration and wheel direction, replacing LinearMouse. Settings go on the HID services
// the same way LinearMouse sets them (same values, same formulas), and are re-applied when a mouse connects or the
// Mac wakes. Which mouse scrolled is the one that last sent input.

import AppKit
import IOKit.hid

final class Pointer {
    struct Profile {
        var linear = false     // acceleration off: movement scales linearly by `accel` when the device supports it
        var accel: Double?     // 0...40
        var speed: Double?     // 0...1, only used with acceleration on
        var reverse = false    // reverse vertical wheel
    }

    // Keyed by vendor << 16 | product (from ~/.config/linearmouse/linearmouse.json).
    static var profiles: [Int: Profile] = [
        0x1532_008F: Profile(linear: true, accel: 1.3328, speed: 0.1487, reverse: true),  // Razer Naga Pro (wired)
        0x1532_0090: Profile(linear: true, accel: 0.603, speed: 0.2567),                  // Razer Naga Pro (wireless)
        0x1532_0067: Profile(accel: 0.1, speed: 0.25, reverse: true),                      // Razer Naga Trinity
        0x16C0_27DA: Profile(linear: true, speed: 0.5),                                    // Karabiner virtual pointer (the PC)
    ]

    /// Whether the virtual pointer (the PC) takes linear scaling; nil until seen. Main thread.
    static var virtualSupportsLinear: Bool?

    private let client = IOHIDEventSystemClientCreateSimpleClient(kCFAllocatorDefault)
    private let manager = IOHIDManagerCreate(kCFAllocatorDefault, 0)
    private var lastDevice: IOHIDDevice?

    /// The menu's choice for this mouse (`mouse.reverse.<vendor:product>`), else its profile.
    var reverseScroll: Bool {
        guard let d = lastDevice else { return false }
        let k = Self.key(d)
        return UserDefaults.standard.object(forKey: "mouse.reverse.\(k)") as? Bool ?? Self.profiles[k]?.reverse ?? false
    }

    var lastMouseName: String? { lastDevice.map { IOHIDDeviceGetProperty($0, kIOHIDProductKey as CFString) as? String ?? "this mouse" } }

    func toggleReverseScroll() {
        guard let d = lastDevice else { return }
        UserDefaults.standard.set(!reverseScroll, forKey: "mouse.reverse.\(Self.key(d))")
    }

    func start() {
        NotificationCenter.default.addObserver(forName: Notification.Name("WindowsMouseProfile"), object: nil, queue: .main) { [weak self] _ in self?.applyAll() }
        let me = Unmanaged.passUnretained(self).toOpaque()
        IOHIDManagerSetDeviceMatchingMultiple(manager, [[kIOHIDDeviceUsagePageKey: 1, kIOHIDDeviceUsageKey: 2],
                                                        [kIOHIDDeviceUsagePageKey: 1, kIOHIDDeviceUsageKey: 1]] as CFArray)
        IOHIDManagerRegisterDeviceMatchingCallback(manager, { me, _, _, _ in
            let p = Unmanaged<Pointer>.fromOpaque(me!).takeUnretainedValue()
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) { p.applyAll() }  // let the HID service appear first
        }, me)
        IOHIDManagerRegisterInputValueCallback(manager, { me, _, _, value in
            Unmanaged<Pointer>.fromOpaque(me!).takeUnretainedValue().lastDevice = IOHIDElementGetDevice(IOHIDValueGetElement(value))
        }, me)
        IOHIDManagerScheduleWithRunLoop(manager, CFRunLoopGetMain(), CFRunLoopMode.defaultMode.rawValue)
        IOHIDManagerOpen(manager, 0)
        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.didWakeNotification, object: nil, queue: .main) { [weak self] _ in
            DispatchQueue.main.asyncAfter(deadline: .now() + 2) { self?.applyAll() }
        }
        applyAll()
        // macOS resets a service's settings at times nothing notifies us about (the virtual pointer went back to its
        // default curve), so keep checking; apply() only writes what has drifted.
        Timer.scheduledTimer(withTimeInterval: 5, repeats: true) { [weak self] _ in self?.applyAll() }
    }

    private static func key(_ d: IOHIDDevice) -> Int {
        let n = { (k: String) in IOHIDDeviceGetProperty(d, k as CFString) as? Int ?? 0 }
        return n(kIOHIDVendorIDKey) << 16 | n(kIOHIDProductIDKey)
    }

    func applyAll() {
        guard let services = IOHIDEventSystemClientCopyServices(client) as? [IOHIDServiceClient] else { return }
        for s in services where IOHIDServiceClientConformsTo(s, 1, 2) != 0 || IOHIDServiceClientConformsTo(s, 1, 1) != 0 {
            let n = { (k: String) in IOHIDServiceClientCopyProperty(s, k as CFString) as? Int ?? 0 }
            let k = n(kIOHIDVendorIDKey) << 16 | n(kIOHIDProductIDKey)
            if k == 0x16C0_27DA { noteVirtual(s) }
            if let p = Self.profiles[k] { apply(p, s) }
        }
    }

    /// Logs the virtual pointer's linear support when it is first seen or changes; the PC profile then re-maps.
    private func noteVirtual(_ s: IOHIDServiceClient) {
        let linear = IOHIDServiceClientCopyProperty(s, "HIDUseLinearScalingMouseAcceleration" as CFString) != nil
        guard linear != Self.virtualSupportsLinear else { return }
        Self.virtualSupportsLinear = linear
        let accel = IOHIDServiceClientCopyProperty(s, "HIDPointerAcceleration" as CFString) as? Int
        log("pointer: virtual HID linear=\(linear), accel=\(accel.map { String(Double($0) / 65536) } ?? "?")")
        if let json = UserDefaults.standard.string(forKey: "kvm.pcMouse") { applyWindowsMouse(json) }
    }

    private func apply(_ p: Profile, _ s: IOHIDServiceClient) {
        func set(_ k: String, _ v: Int) {
            if IOHIDServiceClientCopyProperty(s, k as CFString) as? Int != v { IOHIDServiceClientSetProperty(s, k as CFString, v as CFNumber) }
        }
        let fixed = { (v: Double) in Int(v * 65536) }
        let type = IOHIDServiceClientCopyProperty(s, "HIDPointerAccelerationType" as CFString) as? String ?? "HIDMouseAcceleration"
        let hasLinear = IOHIDServiceClientCopyProperty(s, "HIDUseLinearScalingMouseAcceleration" as CFString) != nil
        if p.linear && !hasLinear { return set(type, fixed(-1)) }
        if hasLinear { set("HIDUseLinearScalingMouseAcceleration", p.linear ? 1 : 0) }
        if !p.linear, let speed = p.speed {
            let resolution = 1 / (1.0 / 1200 + (1.0 / 40 - 1.0 / 1200) * speed)
            set("HIDPointerResolution", fixed(min(max(resolution, 10), 1995)))
        }
        if let a = p.accel { set(type, fixed(min(max(a, 0), 40))) }
    }
}
