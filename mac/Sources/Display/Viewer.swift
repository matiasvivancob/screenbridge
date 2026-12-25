// The linked computer's extra monitor, full screen on this Mac while it is driven from here (KVM/Host.swift).
// TCP 47813 on that computer: H.264 NAL units behind a 4-byte big-endian length, each picture one NAL unit
// (linux/src/share.rs). We say the size of our screen, then send a line a second so it knows we are here.

import AppKit
import AVFoundation
import Network

final class Viewer {
    private let queue = DispatchQueue(label: "viewer")
    private let layer = AVSampleBufferDisplayLayer()
    private var link: NWConnection?  // main thread
    private var beat: Timer?
    private var window: NSWindow?
    private var before: NSRunningApplication?
    // queue only
    private var data = Data()
    private var sps = Data(), pps = Data()
    private var format: CMVideoFormatDescription?

    func open(_ ip: String) {
        close()
        let tcp = NWProtocolTCP.Options()
        tcp.noDelay = true
        tcp.connectionTimeout = 3
        let c = NWConnection(host: NWEndpoint.Host(ip), port: 47813, using: NWParameters(tls: nil, tcp: tcp))
        link = c
        queue.async { self.data = Data(); self.sps = Data(); self.pps = Data(); self.format = nil }
        c.stateUpdateHandler = { [weak self] s in
            switch s {
            case .waiting(let e), .failed(let e): self?.ended(c, "\(e)")
            default: break
            }
        }
        c.start(queue: queue)
        receive(c)
        if let s = NSScreen.screens.first { c.send(content: Data(size(s).utf8), completion: .idempotent) }
        beat = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { _ in c.send(content: Data("h\n".utf8), completion: .idempotent) }
    }

    func close() {
        link?.cancel()
        link = nil
        beat?.invalidate()
        guard let w = window else { return }
        window = nil
        w.orderOut(nil)
        NSCursor.unhide()
        before?.activate(options: [])
        layer.flushAndRemoveImage()
    }

    /// `s width height points`: the panel's own pixels below the camera, at most 4096 wide (H.264).
    private func size(_ s: NSScreen) -> String {
        let id = s.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as! CGDirectDisplayID
        let modes = CGDisplayCopyAllDisplayModes(id, [kCGDisplayShowDuplicateLowResolutionModes: true] as CFDictionary) as? [CGDisplayMode] ?? []
        let native = modes.first { $0.ioFlags & UInt32(kDisplayModeNativeFlag) != 0 }?.pixelWidth ?? Int(s.frame.width * s.backingScaleFactor)
        let w = min(native, 4096)
        let h = Int((s.frame.height - s.safeAreaInsets.top) * CGFloat(w) / s.frame.width)
        return "s \(w & ~7) \(h & ~1) \(min(Int(s.frame.width), w & ~7))\n"
    }

    private func ended(_ c: NWConnection, _ why: String) {
        DispatchQueue.main.async {
            guard self.link === c else { return }
            log("viewer: ended (\(why))")
            self.close()
        }
    }

    private func receive(_ c: NWConnection) {
        c.receive(minimumIncompleteLength: 1, maximumLength: 1 << 20) { [weak self] d, _, end, err in
            guard let self else { return }
            if let d {
                self.data.append(d)
                guard self.parse(c) else { return self.ended(c, "bad data") }
            }
            if end || err != nil { return self.ended(c, err.map { "\($0)" } ?? "closed there") }
            self.receive(c)
        }
    }

    /// Takes every complete NAL unit out of `data`; false = not our stream.
    private func parse(_ c: NWConnection) -> Bool {
        while data.count >= 4 {
            let n = data.prefix(4).reduce(0) { $0 << 8 | Int($1) }
            if n == 0xFFFF_FFFF { ended(c, "another computer has that screen now"); return true }  // linux/src/share.rs REPLACED
            guard n > 0, n < 1 << 24 else { return false }
            guard data.count >= 4 + n else { break }
            let unit = Data(data.prefix(4 + n))  // with its length, as VideoToolbox wants it
            data = Data(data.dropFirst(4 + n))
            switch unit[4] & 31 {
            case 7: sps = unit.dropFirst(4)
            case 8:
                pps = unit.dropFirst(4)
                makeFormat()
            case 1, 5: show(unit, c)
            default: break
            }
        }
        return true
    }

    private func makeFormat() {
        let a = [UInt8](sps), b = [UInt8](pps)
        guard !a.isEmpty else { return }
        a.withUnsafeBufferPointer { a in
            b.withUnsafeBufferPointer { b in
                _ = CMVideoFormatDescriptionCreateFromH264ParameterSets(
                    allocator: nil, parameterSetCount: 2, parameterSetPointers: [a.baseAddress!, b.baseAddress!],
                    parameterSetSizes: [a.count, b.count], nalUnitHeaderLength: 4, formatDescriptionOut: &format)
            }
        }
    }

    private func show(_ unit: Data, _ c: NWConnection) {
        guard let format else { return }
        var block: CMBlockBuffer?
        guard CMBlockBufferCreateWithMemoryBlock(allocator: nil, memoryBlock: nil, blockLength: unit.count, blockAllocator: nil,
                                                 customBlockSource: nil, offsetToData: 0, dataLength: unit.count,
                                                 flags: kCMBlockBufferAssureMemoryNowFlag, blockBufferOut: &block) == noErr, let block else { return }
        unit.withUnsafeBytes { _ = CMBlockBufferReplaceDataBytes(with: $0.baseAddress!, blockBuffer: block, offsetIntoDestination: 0, dataLength: unit.count) }
        var sample: CMSampleBuffer?
        var size = unit.count
        CMSampleBufferCreateReady(allocator: nil, dataBuffer: block, formatDescription: format, sampleCount: 1, sampleTimingEntryCount: 0,
                                  sampleTimingArray: nil, sampleSizeEntryCount: 1, sampleSizeArray: &size, sampleBufferOut: &sample)
        guard let sample, let a = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: true) else { return }
        let first = unsafeBitCast(CFArrayGetValueAtIndex(a, 0), to: CFMutableDictionary.self)
        CFDictionarySetValue(first, Unmanaged.passUnretained(kCMSampleAttachmentKey_DisplayImmediately).toOpaque(),
                             Unmanaged.passUnretained(kCFBooleanTrue).toOpaque())
        let key = unit[4] & 31 == 5
        if layer.status == .failed || layer.requiresFlushToResumeDecoding {
            guard key else { return }  // share.py sends one at most every 1024 pictures
            layer.flush()
        }
        layer.enqueue(sample)
        if key {
            let d = CMVideoFormatDescriptionGetDimensions(format)
            DispatchQueue.main.async { self.present(c, "\(d.width)x\(d.height)") }
        }
    }

    private func present(_ c: NWConnection, _ size: String) {
        guard link === c, window == nil, let screen = NSScreen.screens.first else { return }
        log("viewer: showing \(size)")
        let w = NSWindow(contentRect: screen.frame, styleMask: .borderless, backing: .buffered, defer: false)
        w.isReleasedWhenClosed = false
        w.level = .screenSaver
        w.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        w.backgroundColor = .black
        layer.videoGravity = .resizeAspect
        let v = NSView(frame: NSRect(x: 0, y: 0, width: screen.frame.width, height: screen.frame.height - screen.safeAreaInsets.top))
        v.layer = layer
        v.wantsLayer = true
        w.contentView!.addSubview(v)
        window = w
        before = NSWorkspace.shared.frontmostApplication
        w.orderFrontRegardless()
        NSApp.activate(ignoringOtherApps: true)
        NSCursor.hide()
    }
}
