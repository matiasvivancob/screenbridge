import ColorSync
import CoreGraphics
import Foundation

/// Keep only ScreenBridge displays on while a linked PC is actually showing one.
/// Run the checks and restores off main so a stuck menu or main thread cannot keep the lease alive.
enum NativeDisplays {
    private typealias ID = CGDirectDisplayID
    private typealias Configure = @convention(c) (CGDisplayConfigRef, ID, Bool) -> Int32
    private static let configure: Configure? = {
        guard let p = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "CGSConfigureDisplayEnabled") else {
            log("native displays: CGSConfigureDisplayEnabled unavailable, leaving displays on")
            return nil
        }
        return unsafeBitCast(p, to: Configure.self)
    }()

    private static let queue = DispatchQueue(label: "native displays")
    private static let timer = DispatchSource.makeTimerSource(queue: queue)
    private static var screens = [Screen]()
    private static var linkedUntil = Date.distantPast
    private static var testEnd = DispatchTime.distantFuture
    private static let saved = "display.native_off.restore"
    // A disabled display can disappear from the online list. Keep its ID for this run, only its UUID across runs.
    private static var off: [String: ID] = [:]

    // Allow three quick tries while the display list settles. A disconnected monitor may be gone for hours.
    private struct Retry {
        var targets = Set<String>()
        var attempts = 0
        var next = DispatchTime.now()

        mutating func due(_ names: Set<String>) -> Bool {
            if targets != names { self = Retry(targets: names) }
            guard DispatchTime.now() >= next else { return false }
            attempts += 1
            if attempts >= 3 { next = .now() + 30 }
            return true
        }
    }
    private static var disabling = Retry(), enabling = Retry()
    private static var lastResult: [String: String] = [:]

    static func start() {
        queue.sync {
            for uuid in UserDefaults.standard.stringArray(forKey: saved) ?? [] { off[uuid] = 0 }
            restore()
            // Also catches a monitor being plugged in, lid open, wake and a virtual display disappearing.
            timer.schedule(deadline: .now() + 1, repeating: .seconds(1))
            timer.setEventHandler { check() }
            timer.resume()
        }
    }

    static func watch(_ current: [Screen]) {
        queue.sync {
            screens = current
            if current.isEmpty {
                linkedUntil = .distantPast
                enabling = Retry() // one immediate attempt on Stop or quit
            }
            check()
        }
    }

    // TCP ping every 2 s. Like the session watchdog, allow 6 s before considering the PC gone.
    static func ping() {
        let until = Date().addingTimeInterval(6)
        queue.async { linkedUntil = until }
    }

    // Serialize the whole arrangement with blanking and restoration. Never save a temporary layout to disk.
    static func arrange(_ want: [CGDirectDisplayID: CGPoint]) {
        queue.sync {
            let main = CGMainDisplayID()
            guard let o = want[main] else { return }
            var cfg: CGDisplayConfigRef?
            guard CGBeginDisplayConfiguration(&cfg) == .success, let cfg else { return }
            for (id, _) in Layout.displays() where id != main {
                if let w = want[id] { CGConfigureDisplayOrigin(cfg, id, Int32(w.x - o.x), Int32(w.y - o.y)) }
            }
            if off.values.allSatisfy({ $0 == 0 }) { // only unplugged displays from earlier runs, if any
                _ = CGCompleteDisplayConfiguration(cfg, .permanently)
            } else {
                _ = SBCompleteForAppOnly(cfg)
            }
        }
    }

    private static var canBlank: Bool {
        guard !screens.isEmpty, testEnd > .now(), linkedUntil > Date(), Exp.nativeOff else { return false }
        return screens.contains { s in
            let id = s.display.displayID
            return s.showingOnPC && CGDisplayIsOnline(id) != 0 && CGDisplayIsActive(id) != 0 && CGDisplayIsInMirrorSet(id) == 0
        }
    }

    private static func check() {
        guard canBlank, configure != nil else {
            disabling = Retry()
            return restore()
        }
        var count: UInt32 = 0
        guard CGGetOnlineDisplayList(0, nil, &count) == .success, count > 0 else { return restore() }
        var ids = [ID](repeating: 0, count: Int(count))
        guard CGGetOnlineDisplayList(count, &ids, &count) == .success else { return restore() }
        let ours = Set(screens.map { $0.display.displayID })
        var targets: [String: ID] = [:]
        for id in ids.prefix(Int(count)) where !ours.contains(id) && CGDisplayVendorNumber(id) != Screen.vendor {
            guard let uuid = CGDisplayCreateUUIDFromDisplayID(id)?.takeRetainedValue() else { return restore() }
            targets[CFUUIDCreateString(nil, uuid) as String] = id
        }
        guard !targets.isEmpty else { disabling = Retry(); return }
        guard disabling.due(Set(targets.keys)) else { return }
        let seconds = UserDefaults.standard.integer(forKey: "display.native_off.test")
        if seconds > 0, testEnd == .distantFuture {
            // One deadline for the whole run. Repeated settings, reconnects and hot-plugs cannot extend it.
            testEnd = .now() + Double(seconds)
            queue.asyncAfter(deadline: testEnd) {
                log("native displays: test ended")
                enabling = Retry()
                restore()
            }
        }
        let before = off.count
        off.merge(targets) { _, new in new }
        if off.count != before { UserDefaults.standard.set(Array(off.keys), forKey: saved) }
        if !apply(Array(targets.values), enabled: false) { restore() }
    }

    private static func restore() {
        guard !off.isEmpty, enabling.due(Set(off.keys)) else { return }
        let before = off.count
        for (name, known) in off {
            guard let uuid = CFUUIDCreateFromString(nil, name as CFString) else { continue }
            let mapped = CGDisplayGetDisplayIDFromUUID(uuid)
            let id = mapped == 0 ? known : mapped
            guard id != 0 else { continue }
            // Stop can race the online list. Explicitly undo our change even if the display still looks online.
            // Restore individually so a disconnected monitor cannot block the laptop panel.
            let alreadyBack = known == 0 && CGDisplayIsActive(id) != 0
            guard alreadyBack || apply([id], enabled: true) else { continue }
            if CGDisplayIsOnline(id) != 0 && (CGDisplayIsActive(id) != 0 || CGDisplayIsInMirrorSet(id) != 0) {
                off[name] = nil
            }
        }
        if off.isEmpty { enabling = Retry() }
        if off.count != before { UserDefaults.standard.set(Array(off.keys), forKey: saved) }
    }

    private static func apply(_ ids: [ID], enabled: Bool) -> Bool {
        guard let configure else { return false }
        var status = "could not begin configuration"
        defer {
            let action = "\(ids.sorted()) enabled=\(enabled)"
            if lastResult.updateValue(status, forKey: action) != status {
                log("native displays: \(action), \(status)")
            }
        }
        var config: CGDisplayConfigRef?
        guard CGBeginDisplayConfiguration(&config) == .success, let config else { return false }
        for id in ids {
            let result = configure(config, id, enabled)
            guard result == 0 else {
                CGCancelDisplayConfiguration(config)
                status = "could not configure \(id) (\(result))"
                return false
            }
        }
        // The surviving screen must still be usable when committing. App scope lets macOS undo this on a kill.
        guard enabled || canBlank else {
            CGCancelDisplayConfiguration(config)
            status = "cancelled"
            return false
        }
        let result = SBCompleteForAppOnly(config)
        status = "result \(result.rawValue)"
        return result == .success
    }
}
