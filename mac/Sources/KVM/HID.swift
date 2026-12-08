// Client for screenbridge-hid, the root helper that posts Karabiner virtual HID reports.
// Commands are the helper's line protocol: "m dx dy", "b n 0|1", "w v h", "k usage 0|1", "C usage 0|1", "r".

import Foundation
import ServiceManagement

final class HID {
    static let shared = HID()
    static let plist = "com.matiasvivancob.screenbridge.hid.plist"
    private let path = "/var/run/screenbridge-hid.sock"
    private let q = DispatchQueue(label: "hid", qos: .userInteractive)
    private var fd: Int32 = -1
    private var retryAt = Date.distantPast

    var service: SMAppService { SMAppService.daemon(plistName: HID.plist) }

    /// Registers the helper. The first time macOS asks the user to allow it in Login Items.
    func register() throws {
        try service.register()
        if service.status == .requiresApproval { SMAppService.openSystemSettingsLoginItems() }
    }

    func send(_ line: String) {
        q.async { self.write(line + "\n") }
    }

    private func write(_ s: String) {
        if fd < 0 && !connect() { return }
        let ok = s.utf8CString.withUnsafeBufferPointer { b in
            Darwin.send(fd, b.baseAddress, b.count - 1, 0) == b.count - 1
        }
        if !ok {
            close(fd)
            fd = -1
        }
    }

    // Retries at most every 2 s so a missing helper doesn't cost a syscall per mouse move.
    private func connect() -> Bool {
        guard Date() >= retryAt else { return false }
        let s = socket(AF_UNIX, SOCK_STREAM, 0)
        var a = sockaddr_un()
        a.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutableBytes(of: &a.sun_path) { p in
            _ = path.utf8CString.withUnsafeBytes { memcpy(p.baseAddress, $0.baseAddress, min(p.count - 1, $0.count)) }
        }
        let r = withUnsafePointer(to: &a) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(s, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) }
        }
        if r != 0 {
            close(s)
            retryAt = Date().addingTimeInterval(2)
            return false
        }
        var one: Int32 = 1
        setsockopt(s, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
        fd = s
        return true
    }
}
