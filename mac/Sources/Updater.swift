import Foundation

/// Self-update from GitHub releases, same rules as the PC/Linux updater (windows/src/update.rs): at start and every
/// hour, find the newest release on the channel (pref `update.channel`: stable = normal releases, testing =
/// pre-releases too, off = only when asked). If it is newer than this build, download that tag's source, build it here
/// with mac/build.sh (this Mac's signing identity, so Screen Recording/Accessibility and the input helper keep trusting
/// it), swap the app bundle (the old one goes to ~/Library/Caches/ScreenBridge/update/previous.app) and relaunch.
/// Never downgrades; a hand build ("-dev") is replaced only by a higher version number.
/// The root input helper keeps running its old copy until the next reboot.
final class Updater {
    enum Channel: String, CaseIterable {
        case stable, testing, off
        var title: String {
            switch self {
            case .stable: "Install Stable Releases Automatically"
            case .testing: "Install Testing Releases (Pre-releases) Too"
            case .off: "Don't Install Automatically"
            }
        }
    }

    static let repo = "matiasvivancob/screenbridge"
    static let agent = "ScreenBridge-updater"
    static var version: String { Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.0.0-dev" }
    let dir = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0].appendingPathComponent("ScreenBridge/update")

    /// Runs on the main queue once the new app is in place; it must relaunch.
    var onInstalled: () -> Void = {}
    private(set) var status = "Not checked yet"
    private var busy = false
    private var failedTag: String?  // retried only from the menu
    private var timer: Timer?

    var channel: Channel {
        get { Channel(rawValue: UserDefaults.standard.string(forKey: "update.channel") ?? "") ?? .stable }
        set { UserDefaults.standard.set(newValue.rawValue, forKey: "update.channel") }
    }

    func start() {
        check(manual: false)
        timer = Timer.scheduledTimer(withTimeInterval: 3600, repeats: true) { [weak self] _ in self?.check(manual: false) }
    }

    /// Main queue only.
    func check(manual: Bool) {
        guard !busy, manual || channel != .off else { return }
        busy = true
        let testing = channel == .testing
        say("Checking for updates…")
        DispatchQueue.global(qos: .utility).async { [self] in
            var installed = false
            do {
                if let tag = try newest(testing: testing), Self.newer(tag, than: Self.version) {
                    if !manual && tag == failedTag {
                        say("\(tag) failed to install; Check for Updates tries again")
                    } else {
                        failedTag = tag
                        try install(tag)
                        installed = true
                        say("Installed \(tag), restarting")
                    }
                } else {
                    say("Up to date (\(Self.version))")
                }
            } catch {
                say("Update failed: \(error.localizedDescription)")
            }
            DispatchQueue.main.async { [self] in
                busy = false
                if installed { onInstalled() }
            }
        }
    }

    private func say(_ s: String) {
        log("update: \(s)")
        DispatchQueue.main.async { self.status = s }
    }

    /// Highest version among the latest 30 releases (by version, not by date).
    private func newest(testing: Bool) throws -> String? {
        let body = try run("/usr/bin/curl", ["-fsSL", "-A", Self.agent, "-H", "Accept: application/vnd.github+json",
                                             "https://api.github.com/repos/\(Self.repo)/releases?per_page=30"])
        guard let list = try JSONSerialization.jsonObject(with: body) as? [[String: Any]] else { throw Failure("unexpected GitHub answer") }
        let tags = list.filter { ($0["draft"] as? Bool) != true && (testing || ($0["prerelease"] as? Bool) != true) }
            .compactMap { $0["tag_name"] as? String }.filter { Self.parse($0) != nil }
        return tags.reduce(nil as String?) { best, t in best.map { Self.newer(t, than: $0) ? t : $0 } ?? t }
    }

    private func install(_ tag: String) throws {
        let fm = FileManager.default
        let src = dir.appendingPathComponent("src")
        try? fm.removeItem(at: src)
        try fm.createDirectory(at: src, withIntermediateDirectories: true)

        say("Downloading \(tag)…")
        let tgz = dir.appendingPathComponent("src.tar.gz").path
        try run("/usr/bin/curl", ["-fsSL", "-A", Self.agent, "-o", tgz, "https://codeload.github.com/\(Self.repo)/tar.gz/refs/tags/\(tag)"])
        try run("/usr/bin/tar", ["-xzf", tgz, "--strip-components=1", "-C", src.path])
        guard fm.fileExists(atPath: src.appendingPathComponent("mac/build.sh").path) else { throw Failure("\(tag) has no Mac app") }

        say("Building \(tag)…")
        // Keep the Karabiner headers build.sh clones between updates.
        let deps = dir.appendingPathComponent("deps")
        try? fm.createDirectory(at: deps, withIntermediateDirectories: true)
        try? fm.createSymbolicLink(at: src.appendingPathComponent("mac/.deps"), withDestinationURL: deps)
        let v = tag.hasPrefix("v") ? String(tag.dropFirst()) : tag
        try run("/bin/sh", ["mac/build.sh", "--dev"], cwd: src, env: ["SB_RELEASE_VERSION": v])

        let built = src.appendingPathComponent("mac/build/ScreenBridge.app")
        let dest = URL(fileURLWithPath: Bundle.main.bundlePath)
        let old = dir.appendingPathComponent("previous.app")
        try? fm.removeItem(at: old)
        try fm.moveItem(at: dest, to: old)
        do {
            try run("/usr/bin/ditto", [built.path, dest.path])
        } catch {
            try? fm.moveItem(at: old, to: dest)
            throw error
        }
        log("update: replaced \(dest.path) (previous: \(old.path))")
    }

    struct Failure: LocalizedError {
        let errorDescription: String?
        init(_ s: String) { errorDescription = s }
    }

    /// Runs to the end at low priority; stdout on success. Output and errors go to ~/Library/Logs/ScreenBridge-update.log,
    /// the last error line to the menu.
    @discardableResult
    private func run(_ tool: String, _ args: [String], cwd: URL? = nil, env: [String: String] = [:]) throws -> Data {
        let logURL = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Logs/ScreenBridge-update.log")
        if !FileManager.default.fileExists(atPath: logURL.path) { FileManager.default.createFile(atPath: logURL.path, contents: nil) }
        let logFile = try FileHandle(forWritingTo: logURL)
        defer { try? logFile.close() }
        _ = try logFile.seekToEnd()
        logFile.write(Data("\n\(Date().formatted(.iso8601)) \(tool) \(args.joined(separator: " "))\n".utf8))

        let p = Process()
        p.executableURL = URL(fileURLWithPath: tool)
        p.arguments = args
        if let cwd { p.currentDirectoryURL = cwd }
        p.environment = ProcessInfo.processInfo.environment.merging(env) { $1 }
        p.qualityOfService = .utility
        let out = Pipe(), err = Pipe()
        p.standardOutput = out
        p.standardError = err
        // Drain both pipes while it runs: a build writes more than a pipe holds.
        var stdout = Data(), stderr = Data()
        let group = DispatchGroup()
        group.enter()
        DispatchQueue.global().async { stdout = out.fileHandleForReading.readDataToEndOfFile(); group.leave() }
        group.enter()
        DispatchQueue.global().async { stderr = err.fileHandleForReading.readDataToEndOfFile(); group.leave() }
        try p.run()
        p.waitUntilExit()
        group.wait()
        if tool != "/usr/bin/curl" || p.terminationStatus != 0 { logFile.write(stdout) }
        logFile.write(stderr)
        guard p.terminationStatus == 0 else {
            let last = String(decoding: stderr, as: UTF8.self).split(separator: "\n").last(where: { !$0.trimmingCharacters(in: .whitespaces).isEmpty }) ?? ""
            throw Failure("\(URL(fileURLWithPath: tool).lastPathComponent): \(last)")
        }
        return stdout
    }

    /// "v1.2.3", "1.2.3-beta.2"; a trailing "-dev" (built by hand) counts as the version it was built from.
    static func parse(_ s: String) -> (nums: [Int], pre: [String])? {
        var s = s.trimmingCharacters(in: .whitespaces)
        if s.hasPrefix("v") { s.removeFirst() }
        if s.hasSuffix("-dev") { s.removeLast(4) }
        let halves = s.split(separator: "-", maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
        let core = halves[0].split(separator: ".", omittingEmptySubsequences: false)
        let nums = core.compactMap { Int($0) }
        guard core.count == 3, nums.count == 3 else { return nil }
        return (nums, halves.count > 1 ? halves[1].split(separator: ".", omittingEmptySubsequences: false).map(String.init) : [])
    }

    /// Semver order: numbers, then a pre-release below the release, then its parts (numbers below words).
    /// An unreadable current version counts as oldest.
    static func newer(_ tag: String, than current: String) -> Bool {
        guard let a = parse(tag) else { return false }
        guard let b = parse(current) else { return true }
        if a.nums != b.nums { return b.nums.lexicographicallyPrecedes(a.nums) }
        if a.pre.isEmpty != b.pre.isEmpty { return a.pre.isEmpty }
        for (x, y) in zip(a.pre, b.pre) where x != y {
            switch (Int(x), Int(y)) {
            case let (i?, j?): return i > j
            case (_?, nil): return false
            case (nil, _?): return true
            case (nil, nil): return x > y
            }
        }
        return a.pre.count > b.pre.count
    }
}
