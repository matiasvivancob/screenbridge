import Foundation

/// Experimental settings the PC sends on the video back channel, `E<key>=<value>` (docs/PROTOCOL.md "Experimental";
/// the PC's settings window, Experimental page). A value from the PC wins over the Mac pref of the same name
/// (`defaults write`), which wins over the built-in default; `E<key>=` drops the PC's value. Held in memory for the
/// current PC link only (cleared when it ends). Unknown keys and out-of-range values are ignored.
enum Exp {
    /// Keys the PC may set, with their allowed values (on/off settings are 0...1). Prefs read through `int`/`bool`
    /// are clamped to the same ranges.
    static let ranges: [String: ClosedRange<Int>] = [
        "enc.ltr": 0...1, "enc.sendq": 0...1, "enc.color": 0...1, "enc.refine": 0...4, "enc.refine.yield": 0...1,
        "cap.away": 0...60_000, "cap.inactive": 0...120, "net.fec": 0...1000, "enc.llrc": 0...1,
        "display.native_off": 0...1,
    ]
    private static let lock = NSLock()
    private static var overrides: [String: Int] = [:] // guarded by lock
    private static var gen = 0 // guarded by lock: +1 per change, so each display notices (Screen.tick)

    static var generation: Int { lock.withLock { gen } }

    // Only an explicit request from the linked PC may turn displays off.
    static var nativeOff: Bool { override("display.native_off") == 1 }

    /// A whole back-channel message starting with "E".
    static func receive(_ m: String) {
        let body = m.dropFirst()
        guard let eq = body.firstIndex(of: "=") else { return }
        let key = String(body[..<eq])
        let raw = body[body.index(after: eq)...]
        guard let range = ranges[key] else { return }
        var value: Int?
        if !raw.isEmpty {
            guard let v = Int(raw), range.contains(v) else { return }
            value = v
        }
        let changed = lock.withLock { () -> Bool in
            guard overrides[key] != value else { return false }
            overrides[key] = value
            gen += 1
            return true
        }
        if changed { log("experimental: \(key)=\(value.map { String($0) } ?? "default") (from PC)") }
    }

    /// The PC link ended: back to the Mac's own prefs.
    static func clear() {
        let had = lock.withLock { () -> Bool in
            defer { overrides.removeAll() }
            if !overrides.isEmpty { gen += 1 }
            return !overrides.isEmpty
        }
        if had { log("experimental: PC values cleared") }
    }

    private static func override(_ key: String) -> Int? { lock.withLock { overrides[key] } }

    /// PC value, else the Mac pref (clamped to the key's range), else `def`.
    static func int(_ key: String, default def: Int) -> Int {
        if let v = override(key) { return v }
        let v = UserDefaults.standard.object(forKey: key) as? Int ?? def
        guard let r = ranges[key] else { return v }
        return min(max(v, r.lowerBound), r.upperBound)
    }

    static func bool(_ key: String, default def: Bool) -> Bool { optionalBool(key) ?? def }

    /// PC value, else the Mac pref; nil when neither is set.
    static func optionalBool(_ key: String) -> Bool? {
        if let v = override(key) { return v != 0 }
        return UserDefaults.standard.object(forKey: key) as? Bool
    }
}
