// Clipboard sharing with the PC. One payload per change, base64 on the wire:
// UTF-8 text, a PNG (recognized by its signature), or Finder files in a container
// "KVMFILES\n<count>\n" followed by "<name>\n<length>\n<bytes>" per file (8 MB total).

import AppKit

final class Clipboard {
    static let maxFiles = 8_000_000
    static let maxImage = 8_100_000
    static let maxText = 1_000_000

    var send: ((String) -> Void)?
    private let pb = NSPasteboard.general
    private var count = NSPasteboard.general.changeCount
    private let dir = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0].appendingPathComponent("ScreenBridge/clipboard")

    func start() {
        Timer.scheduledTimer(withTimeInterval: 0.5, repeats: true) { [weak self] _ in self?.poll() }
    }

    private func poll() {
        guard pb.changeCount != count else { return }
        count = pb.changeCount
        guard let send, let data = payload() else { return }
        DispatchQueue.global().async { send(data.base64EncodedString()) }
    }

    private func payload() -> Data? {
        if let urls = pb.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL], !urls.isEmpty {
            var out = Data("KVMFILES\n\(urls.count)\n".utf8), total = 0
            for u in urls {
                guard let d = try? Data(contentsOf: u) else { return nil }  // folders aren't sent
                total += d.count
                if total > Clipboard.maxFiles {
                    log("clipboard: files too big to share (8 MB max)")
                    return nil
                }
                out += Data("\(u.lastPathComponent)\n\(d.count)\n".utf8) + d
            }
            return out
        }
        if let s = pb.string(forType: .string), !s.isEmpty {
            let d = Data(s.utf8)
            return d.count <= Clipboard.maxText ? d : nil
        }
        if let img = NSImage(pasteboard: pb), let tiff = img.tiffRepresentation,
           let png = NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:]), png.count <= Clipboard.maxImage {
            return png
        }
        return nil
    }

    private let rq = DispatchQueue(label: "clipboard.rx")

    /// Decodes (and writes files) off the main thread; the pasteboard is set on main.
    func receive(_ b64: String) {
        rq.async { [self] in
            guard let d = Data(base64Encoded: b64) else { return }
            let urls = d.starts(with: Data("KVMFILES\n".utf8)) ? unpack(d) : nil
            DispatchQueue.main.async { [self] in
                if let urls {
                    if !urls.isEmpty {
                        pb.clearContents()
                        pb.writeObjects(urls as [NSURL])
                    }
                } else if d.starts(with: [0x89, 0x50, 0x4E, 0x47]) {
                    pb.clearContents()
                    pb.setData(d, forType: .png)
                } else if let s = String(data: d, encoding: .utf8), s != pb.string(forType: .string) {
                    pb.clearContents()
                    pb.setString(s, forType: .string)
                }
                count = pb.changeCount  // don't send it back
            }
        }
    }

    private func unpack(_ d: Data) -> [URL] {
        try? FileManager.default.removeItem(at: dir)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        var pos = d.startIndex
        func line() -> String? {
            guard let nl = d[pos...].firstIndex(of: 10) else { return nil }
            defer { pos = nl + 1 }
            return String(data: d[pos..<nl], encoding: .utf8)
        }
        _ = line()
        guard let n = line().flatMap({ Int($0) }), n > 0, n <= 1000 else { return [] }
        var urls = [URL]()
        for _ in 0..<n {
            guard let name = line(), let len = line().flatMap({ Int($0) }), len >= 0, len <= d.endIndex - pos else { break }
            let safe = name.replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: ":", with: "_")
            let u = dir.appendingPathComponent(safe.isEmpty || safe.hasPrefix(".") ? "file" + safe : safe)
            if (try? d[pos..<pos + len].write(to: u)) != nil { urls.append(u) }
            pos += len
        }
        return urls
    }
}
