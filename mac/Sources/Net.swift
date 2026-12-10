import Foundation
import SystemConfiguration

/// Which network interface ScreenBridge talks over. Pref `net.iface` = BSD name ("en0", "en11"); empty = macOS picks.
/// Sockets are pinned with IP_BOUND_IF, so the PC reaches the Mac only through that interface.
enum Net {
    static let key = "net.iface"

    static var selected: String {
        get { UserDefaults.standard.string(forKey: key) ?? "" }
        set { UserDefaults.standard.set(newValue, forKey: key) }
    }

    /// Active IPv4 interfaces: BSD name, address and a readable name ("Ethernet", "Wi-Fi").
    static func interfaces() -> [(bsd: String, ip: String, title: String)] {
        var titles: [String: String] = [:]
        for i in SCNetworkInterfaceCopyAll() as? [SCNetworkInterface] ?? [] {
            if let b = SCNetworkInterfaceGetBSDName(i) as String?, let t = SCNetworkInterfaceGetLocalizedDisplayName(i) as String? { titles[b] = t }
        }
        var out: [(String, String, String)] = []
        var head: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&head) == 0 else { return [] }
        defer { freeifaddrs(head) }
        var p = head
        while let i = p?.pointee {
            p = i.ifa_next
            guard let a = i.ifa_addr, a.pointee.sa_family == sa_family_t(AF_INET),
                  Int32(i.ifa_flags) & (IFF_UP | IFF_RUNNING) == (IFF_UP | IFF_RUNNING), Int32(i.ifa_flags) & IFF_LOOPBACK == 0 else { continue }
            let bsd = String(cString: i.ifa_name)
            guard let t = titles[bsd] else { continue } // skips utun, bridge, awdl... anything that isn't a real adapter
            var sin = UnsafeRawPointer(a).load(as: sockaddr_in.self)
            var buf = [CChar](repeating: 0, count: Int(INET_ADDRSTRLEN))
            inet_ntop(AF_INET, &sin.sin_addr, &buf, socklen_t(INET_ADDRSTRLEN))
            out.append((bsd, String(cString: buf), t))
        }
        return out
    }

    /// Link speed in bit/s of the adapter a connected socket sends through (0 if unknown), e.g. 100 Mbit/s for a USB 10/100 dongle.
    static func linkSpeed(of fd: Int32) -> UInt64 {
        var local = sockaddr_in()
        var len = socklen_t(MemoryLayout<sockaddr_in>.size)
        let r = withUnsafeMutablePointer(to: &local) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(fd, $0, &len) } }
        guard r == 0 else { return 0 }
        var head: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&head) == 0 else { return 0 }
        defer { freeifaddrs(head) }
        var name: String?
        var p = head
        while let i = p?.pointee, name == nil {
            p = i.ifa_next
            if let a = i.ifa_addr, a.pointee.sa_family == sa_family_t(AF_INET),
               UnsafeRawPointer(a).load(as: sockaddr_in.self).sin_addr.s_addr == local.sin_addr.s_addr { name = String(cString: i.ifa_name) }
        }
        guard let name else { return 0 }
        p = head
        while let i = p?.pointee {
            p = i.ifa_next
            if let a = i.ifa_addr, a.pointee.sa_family == sa_family_t(AF_LINK), String(cString: i.ifa_name) == name, let d = i.ifa_data {
                return UInt64(d.assumingMemoryBound(to: if_data.self).pointee.ifi_baudrate)
            }
        }
        return 0
    }

    /// Pins `fd` to the chosen interface (no-op for "automatic", or when that interface is gone).
    static func bind(_ fd: Int32) {
        let n = selected
        guard !n.isEmpty, interfaces().contains(where: { $0.bsd == n }) else { return }
        var idx = if_nametoindex(n)
        guard idx != 0 else { return }
        if setsockopt(fd, IPPROTO_IP, IP_BOUND_IF, &idx, socklen_t(MemoryLayout<UInt32>.size)) != 0 { log("net: can't bind to \(n) (errno \(errno))") }
    }
}
