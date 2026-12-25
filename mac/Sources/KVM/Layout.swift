// Mac display geometry for the KVM, in global points (origin top-left of the main display).

import CoreGraphics

enum Layout {
    static func displays() -> [(id: CGDirectDisplayID, bounds: CGRect)] {
        var n: UInt32 = 0
        CGGetActiveDisplayList(0, nil, &n)
        var ids = [CGDirectDisplayID](repeating: 0, count: Int(n))
        CGGetActiveDisplayList(n, &ids, &n)
        return ids.map { ($0, CGDisplayBounds($0)) }
    }

    /// Bounding box of all displays.
    static func desktop() -> CGRect {
        displays().map(\.bounds).reduce(CGRect.null) { $0.union($1) }
    }

    /// Point on `edge` of the desktop at fraction f, a pixel inside.
    static func edgePoint(_ edge: String, _ f: Double) -> CGPoint {
        let d = desktop()
        switch edge {
        case "top": return CGPoint(x: d.minX + f * d.width, y: d.minY + 1)
        case "bottom": return CGPoint(x: d.minX + f * d.width, y: d.maxY - 2)
        case "left": return CGPoint(x: d.minX + 1, y: d.minY + f * d.height)
        default: return CGPoint(x: d.maxX - 2, y: d.minY + f * d.height)
        }
    }

    /// The display edge the cursor is on (within 4 points), with the fraction along it.
    /// No display just beyond edge `edge` of `b` (at `p`, else the edge's middle).
    static func free(_ b: CGRect, _ edge: String, at p: CGPoint? = nil) -> Bool {
        let p = p ?? CGPoint(x: b.midX, y: b.midY)
        let q: CGPoint
        switch edge {
        case "top": q = CGPoint(x: p.x, y: b.minY - 1)
        case "bottom": q = CGPoint(x: p.x, y: b.maxY)
        case "left": q = CGPoint(x: b.minX - 1, y: p.y)
        default: q = CGPoint(x: b.maxX, y: p.y)
        }
        return !displays().contains { $0.bounds.contains(q) }
    }

    static func edgeUnderCursor() -> (CGDirectDisplayID, String, Double)? {
        guard let p = CGEvent(source: nil)?.location,
              let (id, f) = displays().first(where: { $0.bounds.contains(p) }) else { return nil }
        // Only edges with no display beyond them: the iPad can't sit between two screens.
        let d = ["left": p.x - f.minX, "right": f.maxX - 1 - p.x, "top": p.y - f.minY, "bottom": f.maxY - 1 - p.y]
            .filter { free(f, $0.key, at: p) }
        guard let (edge, dist) = d.min(by: { $0.value < $1.value }), dist <= 4 else { return nil }
        let frac = edge == "left" || edge == "right" ? (p.y - f.minY) / f.height : (p.x - f.minX) / f.width
        return (id, edge, Double(frac))
    }

    /// "id,x,y;...": wanted display origins; offsets are kept relative to the main display.
    static func arrange(_ arg: String) {
        var want = [CGDirectDisplayID: CGPoint]()
        for item in arg.split(separator: ";") {
            let p = item.split(separator: ",").compactMap { Int($0) }
            if p.count == 3, p[0] >= 0 { want[CGDirectDisplayID(p[0])] = CGPoint(x: p[1], y: p[2]) }
        }
        let main = CGMainDisplayID()
        guard let o = want[main] else { return }
        var cfg: CGDisplayConfigRef?
        guard CGBeginDisplayConfiguration(&cfg) == .success else { return }
        for (id, _) in displays() where id != main {
            if let w = want[id] { CGConfigureDisplayOrigin(cfg, id, Int32(w.x - o.x), Int32(w.y - o.y)) }
        }
        CGCompleteDisplayConfiguration(cfg, .permanently)
    }
}
