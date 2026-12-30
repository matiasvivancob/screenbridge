// Menu-bar app: no Dock icon, one status item, all work done by Agent.

import AppKit
import ServiceManagement

final class AppDelegate: NSObject, NSApplicationDelegate, NSMenuDelegate {
    let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
    let agent = Agent()
    let kvm = KVM()
    let pointer = Pointer()
    lazy var gestures = Gestures(pointer: pointer)
    let host = KVMHost()
    let updater = Updater()
    var status = "Waiting for a PC"

    func applicationDidFinishLaunching(_ note: Notification) {
        NativeDisplays.start()
        setIcon(active: false)
        let menu = NSMenu()
        menu.delegate = self
        item.menu = menu
        agent.onStatus = { [weak self] text, active in
            self?.status = text
            self?.setIcon(active: active)
        }
        agent.approve = { [weak self] name, done in self?.askToAllow(name, done) }
        // Ask for Screen Recording up front so the first Extend from the PC just works.
        if !CGPreflightScreenCaptureAccess() { CGRequestScreenCaptureAccess() }
        agent.start()
        kvm.displayFor = { [weak self] in self?.agent.displayID(forIndex: $0) }
        kvm.approvedIP = { [weak self] in self?.agent.activePCIP }
        agent.onPCGone = { [weak self] in self?.kvm.dropPC() }
        kvm.onRestart = { Self.relaunch() }
        kvm.start()
        pointer.start()
        gestures.start()
        host.target = { [weak self] in self?.agent.activePCIP }
        host.busy = { [weak self] in self?.kvm.onPC == true }
        host.reverseWheel = { [weak self] in self?.pointer.reverseScroll == true }
        host.start()  // after gestures: the newer tap sees events first
        updater.onInstalled = { Self.relaunch() }
        updater.sharing = { [weak self] in self.map { $0.agent.linkInfo != nil || $0.host.active } ?? false }
        updater.start()
    }

    func applicationWillTerminate(_ note: Notification) {
        NativeDisplays.watch([]) // quit, restart from either machine, or update
    }

    func setIcon(active: Bool) {
        let img = NSImage(systemSymbolName: active ? "display.2" : "rectangle.on.rectangle", accessibilityDescription: "ScreenBridge")
        img?.isTemplate = true
        item.button?.image = img
    }

    func askToAllow(_ name: String, _ done: @escaping (Bool) -> Void) {
        NSApp.activate(ignoringOtherApps: true)
        let a = NSAlert()
        a.messageText = "Allow “\(name)” to use this Mac's displays?"
        a.informativeText = "\(name) will create extra displays on this Mac and receive everything shown on them. Only allow computers you trust. You can remove it later from the ScreenBridge menu."
        a.addButton(withTitle: "Allow")
        a.addButton(withTitle: "Don't Allow")
        done(a.runModal() == .alertFirstButtonReturn)
    }

    // Rebuilt every time the menu opens, so it always shows current state.
    func menuNeedsUpdate(_ menu: NSMenu) {
        menu.removeAllItems()
        let head = NSMenuItem(title: status, action: nil, keyEquivalent: "")
        head.isEnabled = false
        menu.addItem(head)
        // One toggle per display the linked PC offers. The PC opens/closes its viewer window.
        if let link = agent.linkInfo {
            menu.addItem(.separator())
            if link.displays.isEmpty {
                let none = NSMenuItem(title: "No displays configured on \(link.pc)", action: nil, keyEquivalent: "")
                none.isEnabled = false
                menu.addItem(none)
            }
            for d in link.displays {
                let i = NSMenuItem(title: "\(d.name) · \(d.width)×\(d.height)", action: #selector(toggleDisplay(_:)), keyEquivalent: "")
                i.target = self
                i.representedObject = d.id
                i.state = link.on.contains(d.id) ? .on : .off
                menu.addItem(i)
                let r = NSMenuItem(title: "Retina (sharper text)", action: #selector(toggleRetina(_:)), keyEquivalent: "")
                r.target = self
                r.representedObject = d.id
                r.indentationLevel = 1
                r.state = Screen.retina(d.id) ? .on : .off
                menu.addItem(r)
            }
            menu.addItem(.separator())
            menu.addItem(withTitle: "Disconnect from \(link.pc)", action: #selector(stopSession), keyEquivalent: "").target = self
        }
        if !CGPreflightScreenCaptureAccess() {
            menu.addItem(withTitle: "Grant Screen Recording Permission…", action: #selector(openPrivacy), keyEquivalent: "").target = self
        }
        let k = NSMenuItem(title: kvm.onPC ? "Keyboard & mouse: PC is controlling this Mac" : kvm.connected ? "Keyboard & mouse: PC linked" : "Keyboard & mouse: waiting for the PC", action: nil, keyEquivalent: "")
        k.isEnabled = false
        menu.addItem(k)
        if let pc = agent.linkInfo?.pc, agent.activePCIP != nil {
            let h = NSMenuItem(title: "Control \(pc) from This Mac", action: #selector(toggleHost), keyEquivalent: "k")
            h.keyEquivalentModifierMask = [.control, .option, .command]  // shown here; Host catches the keys
            h.target = self
            h.state = host.active ? .on : .off
            menu.addItem(h)
        }
        if !kvm.tapAlive() || !gestures.alive || !AXIsProcessTrusted() {
            menu.addItem(withTitle: "Grant Input Monitoring & Accessibility…", action: #selector(openInputPrivacy), keyEquivalent: "").target = self
        }
        switch HID.shared.service.status {
        case .enabled:
            menu.addItem(withTitle: "Test Input Helper", action: #selector(testHID), keyEquivalent: "").target = self
        case .requiresApproval:
            menu.addItem(withTitle: "Allow Input Helper in Login Items…", action: #selector(openLoginItems), keyEquivalent: "").target = self
        default:
            menu.addItem(withTitle: "Install Input Helper…", action: #selector(installHID), keyEquivalent: "").target = self
        }
        if let name = pointer.lastMouseName {
            let r = NSMenuItem(title: "Reverse Scroll · \(name)", action: #selector(toggleReverseScroll), keyEquivalent: "")
            r.target = self
            r.state = pointer.reverseScroll ? .on : .off
            menu.addItem(r)
        }
        menu.addItem(.separator())

        let pcs = NSMenuItem(title: "Allowed PCs", action: nil, keyEquivalent: "")
        let sub = NSMenu()
        let allowed = agent.allowed
        if allowed.isEmpty {
            let none = NSMenuItem(title: "None yet: a PC asks the first time it connects", action: nil, keyEquivalent: "")
            none.isEnabled = false
            sub.addItem(none)
        }
        for (id, name) in allowed.sorted(by: { $0.value < $1.value }) {
            let i = NSMenuItem(title: "Remove “\(name)”", action: #selector(revoke(_:)), keyEquivalent: "")
            i.representedObject = id
            i.target = self
            sub.addItem(i)
        }
        pcs.submenu = sub
        menu.addItem(pcs)

        let net = NSMenuItem(title: "Network", action: nil, keyEquivalent: "")
        let nsub = NSMenu()
        let cur = Net.selected
        let auto = NSMenuItem(title: "Automatic", action: #selector(pickNetwork(_:)), keyEquivalent: "")
        auto.target = self
        auto.representedObject = ""
        auto.state = cur.isEmpty ? .on : .off
        nsub.addItem(auto)
        let ifs = Net.interfaces()
        for i in ifs {
            let m = NSMenuItem(title: "\(i.title) (\(i.bsd)) · \(i.ip)", action: #selector(pickNetwork(_:)), keyEquivalent: "")
            m.target = self
            m.representedObject = i.bsd
            m.state = cur == i.bsd ? .on : .off
            nsub.addItem(m)
        }
        if !cur.isEmpty, !ifs.contains(where: { $0.bsd == cur }) {
            let m = NSMenuItem(title: "\(cur) (not connected)", action: nil, keyEquivalent: "")
            m.isEnabled = false
            m.state = .on
            nsub.addItem(m)
        }
        net.submenu = nsub
        menu.addItem(net)

        let login = NSMenuItem(title: "Open at Login", action: #selector(toggleLogin), keyEquivalent: "")
        login.target = self
        login.state = SMAppService.mainApp.status == .enabled ? .on : .off
        menu.addItem(login)
        menu.addItem(.separator())
        let about = NSMenuItem(title: "ScreenBridge \(Updater.version) · \(agent.name)", action: nil, keyEquivalent: "")
        let usub = NSMenu()
        let note = NSMenuItem(title: updater.status, action: nil, keyEquivalent: "")
        note.isEnabled = false
        usub.addItem(note)
        usub.addItem(withTitle: "Check for Updates", action: #selector(checkUpdates), keyEquivalent: "").target = self
        usub.addItem(.separator())
        for c in Updater.Channel.allCases {
            let i = NSMenuItem(title: c.title, action: #selector(pickChannel(_:)), keyEquivalent: "")
            i.target = self
            i.representedObject = c.rawValue
            i.state = updater.channel == c ? .on : .off
            usub.addItem(i)
        }
        about.submenu = usub
        menu.addItem(about)
        menu.addItem(withTitle: "Restart ScreenBridge (Mac and PC)", action: #selector(restartBoth), keyEquivalent: "").target = self
        menu.addItem(withTitle: "Quit ScreenBridge", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
    }

    @objc func stopSession() { agent.stop() }
    @objc func checkUpdates() { updater.check(manual: true) }

    @objc func pickChannel(_ sender: NSMenuItem) {
        guard let c = (sender.representedObject as? String).flatMap(Updater.Channel.init(rawValue:)) else { return }
        updater.channel = c
        if c != .off { updater.check(manual: true) }
    }

    /// Sockets are pinned when they are created, so the app restarts to apply the new interface; the PC reconnects by itself.
    @objc func pickNetwork(_ sender: NSMenuItem) {
        guard let n = sender.representedObject as? String, n != Net.selected else { return }
        Net.selected = n
        Self.relaunch()
    }

    @objc func restartBoth() {
        kvm.write("R")
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { Self.relaunch() }  // let the line go out
    }

    /// A fresh copy opens once this one has quit.
    static func relaunch() {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/bin/sh")
        p.arguments = ["-c", "sleep 1; open \"$0\"", Bundle.main.bundlePath]
        try? p.run()
        NSApp.terminate(nil)
    }
    @objc func toggleHost() { host.toggle() }
    @objc func toggleReverseScroll() { pointer.toggleReverseScroll() }

    @objc func toggleDisplay(_ sender: NSMenuItem) {
        guard let id = sender.representedObject as? Int else { return }
        agent.toggle(id: id, on: sender.state != .on)
    }

    @objc func toggleRetina(_ sender: NSMenuItem) {
        guard let id = sender.representedObject as? Int else { return }
        agent.toggleRetina(id: id)
    }

    @objc func revoke(_ sender: NSMenuItem) {
        guard let id = sender.representedObject as? String else { return }
        agent.revoke(id: id)
    }

    @objc func toggleLogin() {
        do {
            if SMAppService.mainApp.status == .enabled { try SMAppService.mainApp.unregister() } else { try SMAppService.mainApp.register() }
        } catch {
            let a = NSAlert(error: error)
            a.informativeText = "Move ScreenBridge to the Applications folder and try again."
            a.runModal()
        }
    }

    @objc func openInputPrivacy() {
        let opts = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary
        if !AXIsProcessTrustedWithOptions(opts) { return }
        CGRequestListenEventAccess()
        NSWorkspace.shared.open(URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent")!)
    }

    @objc func installHID() {
        do { try HID.shared.register() } catch { NSAlert(error: error).runModal() }
    }

    @objc func openLoginItems() { SMAppService.openSystemSettingsLoginItems() }

    /// Moves the pointer around a small square through the virtual mouse.
    @objc func testHID() {
        for (i, d) in [(40, 0), (0, 40), (-40, 0), (0, -40)].enumerated() {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.25 * Double(i)) { HID.shared.send("m \(d.0) \(d.1)") }
        }
    }

    @objc func openPrivacy() {
        CGRequestScreenCaptureAccess()
        NSWorkspace.shared.open(URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")!)
    }
}

// The updater runs a new build with --check before installing it: does it start on this Mac?
if CommandLine.arguments.contains("--check") {
    print(Updater.version)
    exit(0)
}
let app = NSApplication.shared
let delegate = AppDelegate()
app.delegate = delegate
app.setActivationPolicy(.accessory)
app.run()
