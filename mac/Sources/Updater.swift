import Foundation

/// Self-update from GitHub releases, same rules as the PC/Linux updater (windows/src/update.rs): at start and every
/// hour, find the newest release on the channel (pref `update.channel`: stable = normal releases, testing =
/// pre-releases too, off = only when asked). If it is newer than this build, download that tag's source, build it here
/// with mac/build.sh (this Mac's signing identity, so Screen Recording/Accessibility and the input helper keep trusting
/// it), swap the app bundle (the old one goes to ~/Library/Caches/ScreenBridge/update/previous.app) and relaunch.
/// A release waits while this Mac is sharing, and is installed only if the new build starts (`--check`).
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
    /// Gives up on a dead connection (30 s to connect, or 60 s under 1 KB/s) instead of hanging the updater for good.
    static let curl = ["-fsSL", "--retry", "3", "--connect-timeout", "30", "--speed-limit", "1000", "--speed-time", "60"]
    static let agent = "ScreenBridge-updater"
    static var version: String { Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.0.0-dev" }
    let dir = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0].appendingPathComponent("ScreenBridge/update")

    /// Runs on the main queue once the new app is in place; it must relaunch.
    var onInstalled: () -> Void = {}
    /// Main queue: a PC is linked or this Mac drives another machine. Updates wait for it, unless asked for from the menu.
    var sharing: () -> Bool = { false }
    private(set) var status = "Not checked yet"
    private var busy = false
    private var now = false  // main queue: asked for from the menu, so don't wait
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
        if manual { now = true }
        guard !busy, manual || channel != .off else { return }
        busy = true
        let testing = channel == .testing
        say("Checking for updates…")
        DispatchQueue.global(qos: .utility).async { [self] in
            var installed = false
            do {
                while true {
                    guard let tag = try newest(testing: testing), Self.newer(tag, than: Self.version) else {
                        say("Up to date (\(Self.version))")
                        break
                    }
                    if !manual && tag == failedTag {
                        say("\(tag) failed to install; Check for Updates tries again")
                        break
                    }
                    if waitIdle(tag) {
                        if channel == .off { say("Automatic updates are off"); break }  // turned off while it waited
                        continue  // waited, maybe for days: look again for what is newest now
                    }
                    try download(tag)  // a network failure here is tried again next hour
                    failedTag = tag
                    let built = try build(tag)
                    _ = waitIdle(tag)  // sharing may have started during the build
                    try install(built)
                    installed = true
                    say("Installed \(tag), restarting")
                    break
                }
            } catch {
                say("Update failed: \(error.localizedDescription)")
            }
            DispatchQueue.main.async { [self] in
                busy = false
                now = false
                if installed { onInstalled() }
            }
        }
    }

    /// Holds an update until sharing stops or someone asks for it from the menu. True if it had to wait.
    private func waitIdle(_ tag: String) -> Bool {
        let held = { DispatchQueue.main.sync { !self.now && self.sharing() } }
        guard held() else { return false }
        say("\(tag) is ready; installs when you stop sharing")
        repeat { sleep(30) } while held()
        return true
    }

    private func say(_ s: String) {
        log("update: \(s)")
        DispatchQueue.main.async { self.status = s }
    }

    /// Highest version among the latest 30 releases (by version, not by date).
    private func newest(testing: Bool) throws -> String? {
        let body = try run("/usr/bin/curl", Self.curl + ["-A", Self.agent, "-H", "Accept: application/vnd.github+json",
                                             "https://api.github.com/repos/\(Self.repo)/releases?per_page=30"])
        guard let list = try JSONSerialization.jsonObject(with: body) as? [[String: Any]] else { throw Failure("unexpected GitHub answer") }
        let tags = list.filter { ($0["draft"] as? Bool) != true && (testing || ($0["prerelease"] as? Bool) != true) }
            .compactMap { $0["tag_name"] as? String }.filter { Self.parse($0) != nil }
        return tags.reduce(nil as String?) { best, t in best.map { Self.newer(t, than: $0) ? t : $0 } ?? t }
    }

    private var src: URL { dir.appendingPathComponent("src") }

    private func download(_ tag: String) throws {
        let fm = FileManager.default
        try? fm.removeItem(at: src)
        try fm.createDirectory(at: src, withIntermediateDirectories: true)

        say("Downloading \(tag)…")
        let tgz = dir.appendingPathComponent("src.tar.gz").path
        try run("/usr/bin/curl", Self.curl + ["-A", Self.agent, "-o", tgz, "https://codeload.github.com/\(Self.repo)/tar.gz/refs/tags/\(tag)"])
        try run("/usr/bin/tar", ["-xzf", tgz, "--strip-components=1", "-C", src.path])
        guard fm.fileExists(atPath: src.appendingPathComponent("mac/build.sh").path) else { throw Failure("\(tag) has no Mac app") }
    }

    /// The new app, checked to start on this Mac.
    private func build(_ tag: String) throws -> URL {
        let fm = FileManager.default
        say("Building \(tag)…")
        // Keep the Karabiner headers build.sh clones between updates.
        let deps = dir.appendingPathComponent("deps")
        try? fm.createDirectory(at: deps, withIntermediateDirectories: true)
        try? fm.createSymbolicLink(at: src.appendingPathComponent("mac/.deps"), withDestinationURL: deps)
        let v = tag.hasPrefix("v") ? String(tag.dropFirst()) : tag
        try run("/bin/sh", ["mac/build.sh", "--dev"], cwd: src, env: ["SB_RELEASE_VERSION": v])

        let built = src.appendingPathComponent("mac/build/ScreenBridge.app")
        do {
            try run(built.appendingPathComponent("Contents/MacOS/ScreenBridge").path, ["--check"], limit: 60)
        } catch {
            throw Failure("\(tag) doesn't start on this Mac, keeping \(Self.version): \(error.localizedDescription)")
        }
        return built
    }

    private func install(_ built: URL) throws {
        let fm = FileManager.default
        let dest = URL(fileURLWithPath: Bundle.main.bundlePath)
        let old = dir.appendingPathComponent("previous.app")
        try? fm.removeItem(at: old)
        try fm.moveItem(at: dest, to: old)
        do {
            try run("/usr/bin/ditto", [built.path, dest.path])
        } catch {
            try? fm.removeItem(at: dest)  // half a copy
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
    private func run(_ tool: String, _ args: [String], cwd: URL? = nil, env: [String: String] = [:], limit: Double? = nil) throws -> Data {
        let logURL = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Logs/ScreenBridge-update.log")
        if let size = try? FileManager.default.attributesOfItem(atPath: logURL.path)[.size] as? Int, size > 5_000_000 { rotate(logURL) }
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
        if let limit { DispatchQueue.global().asyncAfter(deadline: .now() + limit) { if p.isRunning { p.terminate() } } }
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
