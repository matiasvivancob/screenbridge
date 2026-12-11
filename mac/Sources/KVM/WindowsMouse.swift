import Foundation

struct WindowsMouse: Codable {
    let speed: Int
    let precision: Bool
    let x: [Double]
    let y: [Double]
    let raw: Bool
    let gain: Double
}

func pointerProfile(fromWindows p: WindowsMouse) -> (profile: Pointer.Profile, gain: Double)? {
    guard (1...20).contains(p.speed), p.gain.isFinite, p.gain > 0, p.gain <= 100,
          p.x.count == 5, p.y.count == 5,
          p.x.allSatisfy({ $0.isFinite && $0 >= 0 && $0 < 1e6 }),
          p.y.allSatisfy({ $0.isFinite && $0 >= 0 && $0 < 1e6 }),
          zip(p.x, p.x.dropFirst()).allSatisfy({ $0 < $1 }) else { return nil }
    // Windows slider table: https://esreality.com/index.php?a=post&id=2708731
    let speeds: [Double] = [1/32, 1/16, 1/8, 1/4, 3/8, 1/2, 5/8, 3/4, 7/8, 1, 1.25, 1.5, 1.75, 2, 2.25, 2.5, 2.75, 3, 3.25, 3.5]
    var scale = speeds[p.speed - 1]
    if p.precision {
        // Approximate by average slope over 0..40 counts, with linear tail extrapolation.
        // Curve sensitivity = (Y/X)/(3.5*150/96), at assumed 96 DPI:
        // https://esreality.com/post/1945096/tutorial-how-to-customize-windows-accel/
        func value(_ c: Double) -> Double {
            let i = (1..<5).first(where: { p.x[$0] >= c }) ?? 4
            return p.y[i-1] + (c-p.x[i-1])*(p.y[i]-p.y[i-1])/(p.x[i]-p.x[i-1])
        }
        scale = (value(40)-value(0))/40 / (3.5*150/96) * Double(p.speed)/10
    }
    // Non-raw deltas already carry the Windows curve; undo only the PC gain.
    let gain = (p.raw ? scale : 1) / p.gain
    guard gain.isFinite, gain > 0, gain <= 100 else { return nil }
    return (Pointer.Profile(linear: true, accel: 1, speed: 0.5), gain)
}

func applyWindowsMouse(_ json: String) {
    guard json.utf8.count <= 8192, let data = json.data(using: .utf8),
          let p = try? JSONDecoder().decode(WindowsMouse.self, from: data),
          let mapped = pointerProfile(fromWindows: p),
          let compact = try? JSONEncoder().encode(p), let safeJSON = String(data: compact, encoding: .utf8) else { return }
    let prefs = UserDefaults.standard
    if prefs.string(forKey: "kvm.pcMouse") != json { log("kvm: PC mouse \(safeJSON)") }
    prefs.set(json, forKey: "kvm.pcMouse")
    DispatchQueue.main.async {  // Pointer reads profiles on main
        // Linear virtual pointer: macOS scales by `accel` (no rounding in MovePacer); otherwise MovePacer scales.
        let linear = Pointer.virtualSupportsLinear != false
        var profile = mapped.profile
        if linear { profile.accel = min(mapped.gain, 40) }
        prefs.set(linear ? 1.0 : mapped.gain, forKey: "kvm.gain")
        PointerAck.setScale(linear ? profile.accel ?? 1 : 1)
        Pointer.profiles[0x16C0_27DA] = profile
        NotificationCenter.default.post(name: Notification.Name("WindowsMouseProfile"), object: nil)
    }
}
