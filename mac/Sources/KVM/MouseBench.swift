import Foundation

/// All state lives on the pacer queue. Times are monotonic seconds, not wall clocks.
final class MouseBench {
    struct Sample { let time: Double; let dx: Int; let dy: Int; let gap: Double }
    private var last: Double?
    private var start = ProcessInfo.processInfo.systemUptime
    private var gaps = [Double]()
    private var bytes = 0
    private var pending = [Sample]()
    private var file: FileHandle?
    private let io = DispatchQueue(label: "mouse.bench.write")

    static func percentile(_ sorted: [Double], _ p: Double) -> Double {
        sorted.isEmpty ? 0 : sorted[min(sorted.count - 1, Int(Double(sorted.count - 1) * p))]
    }

    func receive(_ dx: Int, _ dy: Int, time: Double, bytes: Int) {
        guard UserDefaults.standard.bool(forKey: "kvm.bench") else {
            last = nil; gaps.removeAll(); pending.removeAll(); self.bytes = 0; start = time
            return
        }
        let gap = last.map { max(0, time - $0) * 1000 } ?? 0
        if last != nil { gaps.append(gap) }
        last = time
        self.bytes += bytes
        // shortcut: retain at most 10,000 unsent lines; exact cancellation tracking needs per-move IDs.
        if pending.count >= 10_000 { pending.removeFirst() }
        pending.append(Sample(time: time, dx: dx, dy: dy, gap: gap))
        if time - start >= 1 {
            let sorted = gaps.sorted()
            let elapsed = time - start
            let message = String(format: "mouse bench: events/s=%.1f gap_ms p50=%.3f p95=%.3f max=%.3f skips=%d bytes/s=%.1f", Double(gaps.count) / elapsed, Self.percentile(sorted, 0.5), Self.percentile(sorted, 0.95), sorted.last ?? 0, gaps.filter { $0 > 16 }.count, Double(self.bytes) / elapsed)
            io.async { log(message) }
            gaps.removeAll(keepingCapacity: true); self.bytes = 0; start = time
        }
    }

    /// Time before submitting to HID.send; this does not claim the helper injected the report.
    func submitted() {
        guard !pending.isEmpty else { return }
        let now = ProcessInfo.processInfo.systemUptime
        let rows = pending.map { String(format: "%.9f,%d,%d,%.3f,%.9f\n", $0.time, $0.dx, $0.dy, $0.gap, now) }.joined()
        pending.removeAll(keepingCapacity: true)
        io.async { [self] in
            do {
                if file == nil {
                    let url = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Logs/ScreenBridge-mouse.csv")
                    if !FileManager.default.fileExists(atPath: url.path) {
                        try Data("receive_s,dx,dy,gap_ms,pacer_submit_s\n".utf8).write(to: url)
                    }
                    file = try FileHandle(forWritingTo: url)
                    try file?.seekToEnd()
                }
                try file?.write(contentsOf: Data(rows.utf8))
            } catch {
                log("mouse bench: CSV write failed: \(error)")
                try? file?.close(); file = nil
            }
        }
    }
}
