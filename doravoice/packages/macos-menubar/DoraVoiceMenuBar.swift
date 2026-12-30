import AppKit
import AVFoundation
import ApplicationServices
import CoreImage
import Foundation

// MARK: - Constants & Models

private let kGatewayHost = "127.0.0.1"
private let kGatewayPort = 47820
private let kHttpBase = "http://\(kGatewayHost):\(kGatewayPort)"
private let kWsBase = "ws://\(kGatewayHost):\(kGatewayPort)/ws"
private let kKeychainService = "com.doravoice.secret.gateway_token"
private let kKeychainAccount = "doravoice"
private let kDoraVoiceHome = NSHomeDirectory() + "/.doravoice"
private let kCliPath = NSHomeDirectory() + "/.local/bin/doravoice"
private let kTailscaleBin = "/usr/local/bin/tailscale"
private let kServerPlistPath = NSHomeDirectory() + "/Library/LaunchAgents/com.doravoice.server.plist"
private let kMenuBarPlistPath = NSHomeDirectory() + "/Library/LaunchAgents/com.doravoice.menubar.plist"
private let kServerLabel = "com.doravoice.server"
private let kMenuBarLabel = "com.doravoice.menubar"
private let kMaxRawArchiveBytes = 90 * 1024 * 1024 // ~15 min @ 48kHz mono PCM16

private enum PrefKey {
    static let rightOptionEnabled = "dv.pref.rightOptionEnabled"
    static let mouse4Enabled = "dv.pref.mouse4Enabled"
    static let archiveOnly = "dv.pref.archiveOnly"
}

private struct HealthResponse: Decodable {
    let ok: Bool
    let asr_ready: Bool?
}

private struct StatsBucket: Decodable {
    let utterances: Int
    let clean_chars: Int
}

private struct StatsResponse: Decodable {
    let today: StatsBucket
    let lifetime: StatsBucket
}

private struct UtteranceRecord: Decodable {
    let id: String
    let t_start: String
    let clean_text: String
    let verbatim_raw: String?
}

private struct LatestResponse: Decodable {
    let utterances: [UtteranceRecord]
}

private struct ReprocessApiResponse: Decodable {
    let ok: Bool
    let utterance: UtteranceRecord?
}

private struct AsrSettingsResponse: Decodable {
    let ok: Bool
    let active_mode: String
    let active_model: String
    let qwen3_local_available: Bool
    let qwen3_local_ready: Bool
    let dashscope_configured: Bool
    let dashscope_model: String
}

// MARK: - Shell Helpers

private func runProcess(_ launchPath: String, _ args: [String], timeoutSec: TimeInterval = 15) -> (code: Int32, stdout: String, stderr: String) {
    let process = Process()
    process.executableURL = URL(fileURLWithPath: launchPath)
    process.arguments = args
    let outPipe = Pipe()
    let errPipe = Pipe()
    process.standardOutput = outPipe
    process.standardError = errPipe

    do {
        try process.run()
    } catch {
        return (-1, "", error.localizedDescription)
    }

    let deadline = Date().addingTimeInterval(timeoutSec)
    while process.isRunning && Date() < deadline {
        Thread.sleep(forTimeInterval: 0.05)
    }
    if process.isRunning {
        process.terminate()
    }
    process.waitUntilExit()

    let outData = outPipe.fileHandleForReading.readDataToEndOfFile()
    let errData = errPipe.fileHandleForReading.readDataToEndOfFile()
    return (
        process.terminationStatus,
        String(data: outData, encoding: .utf8) ?? "",
        String(data: errData, encoding: .utf8) ?? ""
    )
}

private func readGatewayTokenFromKeychain() -> String {
    let res = runProcess("/usr/bin/security", [
        "find-generic-password",
        "-a", kKeychainAccount,
        "-s", kKeychainService,
        "-w",
    ], timeoutSec: 5)
    guard res.code == 0 else { return "" }
    return res.stdout.trimmingCharacters(in: .whitespacesAndNewlines)
}

private func readTailscaleDnsName() -> String? {
    let bin = FileManager.default.isExecutableFile(atPath: kTailscaleBin) ? kTailscaleBin : "/opt/homebrew/bin/tailscale"
    guard FileManager.default.isExecutableFile(atPath: bin) else { return nil }
    let res = runProcess(bin, ["status", "--json"], timeoutSec: 5)
    guard res.code == 0,
          let data = res.stdout.data(using: .utf8),
          let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
          let selfInfo = obj["Self"] as? [String: Any],
          let dnsRaw = selfInfo["DNSName"] as? String else {
        return nil
    }
    let trimmed = dnsRaw.trimmingCharacters(in: CharacterSet(charactersIn: ". \n\r\t"))
    return trimmed.isEmpty ? nil : trimmed
}

private func formatShortTime(_ iso: String) -> String {
    let parser = ISO8601DateFormatter()
    parser.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
    var date = parser.date(from: iso)
    if date == nil {
        parser.formatOptions = [.withInternetDateTime]
        date = parser.date(from: iso)
    }
    guard let d = date else { return "--:--" }
    let fmt = DateFormatter()
    fmt.dateFormat = "HH:mm"
    return fmt.string(from: d)
}

private func truncateText(_ text: String, maxChars: Int = 22) -> String {
    let single = text.replacingOccurrences(of: "\n", with: " ").trimmingCharacters(in: .whitespacesAndNewlines)
    if single.count <= maxChars {
        return single.isEmpty ? "(空内容)" : single
    }
    return String(single.prefix(maxChars)) + "…"
}

// MARK: - Non-Activating Capsule Overlay

@MainActor
private final class CapsuleOverlayController {
    private let panel: NSPanel
    private let label: NSTextField
    private var hideWorkItem: DispatchWorkItem?

    init() {
        let width: CGFloat = 520
        let height: CGFloat = 68
        let rect = NSRect(x: 0, y: 0, width: width, height: height)

        let p = NSPanel(
            contentRect: rect,
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        p.level = .floating
        p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        p.isOpaque = false
        p.backgroundColor = .clear
        p.hasShadow = true
        p.ignoresMouseEvents = true
        p.hidesOnDeactivate = false

        let container = NSVisualEffectView(frame: rect)
        container.material = .popover
        container.blendingMode = .withinWindow
        container.state = .active
        container.wantsLayer = true
        container.layer?.cornerRadius = 18
        container.layer?.masksToBounds = true
        container.layer?.borderWidth = 1
        container.layer?.borderColor = NSColor.labelColor.withAlphaComponent(0.12).cgColor
        p.contentView = container

        let tf = NSTextField(wrappingLabelWithString: "")
        tf.frame = NSRect(x: 20, y: 12, width: width - 40, height: height - 24)
        tf.font = NSFont.systemFont(ofSize: 15, weight: .medium)
        tf.alignment = .center
        tf.lineBreakMode = .byTruncatingHead
        tf.maximumNumberOfLines = 2
        tf.backgroundColor = .clear
        tf.isBezeled = false
        tf.isEditable = false
        tf.isSelectable = false
        container.addSubview(tf)

        self.panel = p
        self.label = tf
    }

    private func reposition() {
        guard let screen = NSScreen.main ?? NSScreen.screens.first else { return }
        let sf = screen.visibleFrame
        let x = sf.midX - panel.frame.width / 2
        let y = sf.minY + 96
        panel.setFrameOrigin(NSPoint(x: x, y: y))
    }

    func showStreaming(committed: String, provisional: String, modeHint: String) {
        hideWorkItem?.cancel()
        let attr = NSMutableAttributedString()
        if committed.isEmpty && provisional.isEmpty {
            attr.append(NSAttributedString(
                string: modeHint,
                attributes: [
                    .foregroundColor: NSColor.secondaryLabelColor,
                    .font: NSFont.systemFont(ofSize: 15, weight: .medium),
                ]
            ))
        } else {
            if !committed.isEmpty {
                attr.append(NSAttributedString(
                    string: committed,
                    attributes: [
                        .foregroundColor: NSColor.labelColor,
                        .font: NSFont.systemFont(ofSize: 15, weight: .semibold),
                    ]
                ))
            }
            if !provisional.isEmpty {
                attr.append(NSAttributedString(
                    string: provisional,
                    attributes: [
                        .foregroundColor: NSColor.secondaryLabelColor,
                        .font: NSFont.systemFont(ofSize: 15, weight: .regular),
                    ]
                ))
            }
        }
        label.attributedStringValue = attr
        reposition()
        panel.alphaValue = 1
        panel.orderFrontRegardless()
    }

    func showToast(_ message: String, duration: TimeInterval = 2.0) {
        hideWorkItem?.cancel()
        label.attributedStringValue = NSAttributedString(
            string: message,
            attributes: [
                .foregroundColor: NSColor.labelColor,
                .font: NSFont.systemFont(ofSize: 15, weight: .medium),
            ]
        )
        reposition()
        panel.alphaValue = 1
        panel.orderFrontRegardless()

        let work = DispatchWorkItem { [weak self] in
            NSAnimationContext.runAnimationGroup({ ctx in
                ctx.duration = 0.22
                self?.panel.animator().alphaValue = 0
            }, completionHandler: {
                MainActor.assumeIsolated {
                    if self?.panel.alphaValue == 0 {
                        self?.panel.orderOut(nil)
                    }
                }
            })
        }
        hideWorkItem = work
        DispatchQueue.main.asyncAfter(deadline: .now() + duration, execute: work)
    }

    func hideImmediately() {
        hideWorkItem?.cancel()
        panel.orderOut(nil)
    }
}

// MARK: - iPhone QR Pairing Window

@MainActor
private final class QRCodeWindowController: NSWindowController {
    private let pairingURL: String
    private let statusLabel = NSTextField(labelWithString: "")

    init(url: String) {
        self.pairingURL = url
        let width: CGFloat = 340
        let height: CGFloat = 440
        let win = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: width, height: height),
            styleMask: [.titled, .closable],
            backing: .buffered,
            defer: false
        )
        win.title = "iPhone 扫码连接"
        win.isReleasedWhenClosed = false
        win.center()
        super.init(window: win)
        buildUI(width: width, height: height)
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) not supported")
    }

    private func makeQRImage(for string: String, size: CGFloat) -> NSImage? {
        guard let data = string.data(using: .utf8),
              let filter = CIFilter(name: "CIQRCodeGenerator") else { return nil }
        filter.setValue(data, forKey: "inputMessage")
        filter.setValue("M", forKey: "inputCorrectionLevel")
        guard let output = filter.outputImage else { return nil }
        let scale = size / output.extent.width
        let scaled = output.transformed(by: CGAffineTransform(scaleX: scale, y: scale))
        let rep = NSCIImageRep(ciImage: scaled)
        let img = NSImage(size: NSSize(width: size, height: size))
        img.addRepresentation(rep)
        return img
    }

    private func buildUI(width: CGFloat, height: CGFloat) {
        guard let content = window?.contentView else { return }

        let qrSize: CGFloat = 220
        let imageView = NSImageView(frame: NSRect(x: (width - qrSize) / 2, y: height - qrSize - 32, width: qrSize, height: qrSize))
        imageView.image = makeQRImage(for: pairingURL, size: qrSize)
        imageView.imageScaling = .scaleProportionallyUpOrDown
        imageView.wantsLayer = true
        imageView.layer?.backgroundColor = NSColor.white.cgColor
        imageView.layer?.cornerRadius = 12
        content.addSubview(imageView)

        let guide = NSTextField(wrappingLabelWithString: "1. 先打开 iPhone 上的 Tailscale 开关\n2. 用手机相机扫上方二维码，在 Safari 打开\n3. 点底部「分享 → 添加到主屏幕」即可随时使用")
        guide.frame = NSRect(x: 24, y: 96, width: width - 48, height: 74)
        guide.font = NSFont.systemFont(ofSize: 13)
        guide.alignment = .left
        guide.textColor = .labelColor
        content.addSubview(guide)

        let copyBtn = NSButton(title: "复制连接地址", target: self, action: #selector(copyLink))
        copyBtn.bezelStyle = .rounded
        copyBtn.frame = NSRect(x: (width - 140) / 2, y: 48, width: 140, height: 32)
        content.addSubview(copyBtn)

        statusLabel.frame = NSRect(x: 24, y: 18, width: width - 48, height: 20)
        statusLabel.alignment = .center
        statusLabel.font = NSFont.systemFont(ofSize: 12)
        statusLabel.textColor = .secondaryLabelColor
        content.addSubview(statusLabel)
    }

    @objc private func copyLink() {
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.setString(pairingURL, forType: .string)
        statusLabel.stringValue = "已复制连接地址 ✓"
    }
}

// MARK: - Live Audio Streaming Recorder

private final class LiveVoiceStreamer: NSObject, URLSessionWebSocketDelegate, @unchecked Sendable {
    var onProvisional: (@MainActor (String, String) -> Void)?
    var onCommitted: (@MainActor (String) -> Void)?
    var onFinal: (@MainActor (String, String, Data, Int, Bool) -> Void)?
    var onError: (@MainActor (String) -> Void)?

    private let lock = NSLock()
    private var engine: AVAudioEngine?
    private var converter16k: AVAudioConverter?
    private var targetFormat16k: AVAudioFormat?
    private var wsTask: URLSessionWebSocketTask?
    private var urlSession: URLSession?
    private var active = false
    private var seq = 0
    private var pcm16Buffer = Data()
    private var rawPcmBuffer = Data()
    private var rawOverflow = false
    private var nativeSampleRate = 48000
    private var tStartIso = ""
    private var pendingStartReady = false
    private var queuedChunks: [Data] = []
    private var lastRawSnapshot = Data()
    private var lastNativeRate = 48000

    func isRecording() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return active
    }

    func start(token: String, mode: String, onReady: @escaping @MainActor (Bool, String?) -> Void) {
        AVCaptureDevice.requestAccess(for: .audio) { [weak self] granted in
            guard let self else { return }
            if !granted {
                Task { @MainActor in onReady(false, "请先在系统设置允许 DoraVoice 使用麦克风") }
                return
            }
            self.beginSession(token: token, mode: mode, onReady: onReady)
        }
    }

    private func beginSession(token: String, mode: String, onReady: @escaping @MainActor (Bool, String?) -> Void) {
        stopInternalCleanup()

        guard let wsUrl = URL(string: kWsBase) else {
            Task { @MainActor in onReady(false, "本地语音地址无效") }
            return
        }

        var req = URLRequest(url: wsUrl)
        req.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")

        let session = URLSession(configuration: .default, delegate: self, delegateQueue: nil)
        let ws = session.webSocketTask(with: req)

        let iso = ISO8601DateFormatter()
        iso.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let nowIso = iso.string(from: Date())

        lock.lock()
        self.urlSession = session
        self.wsTask = ws
        self.tStartIso = nowIso
        self.seq = 0
        self.pcm16Buffer = Data()
        self.rawPcmBuffer = Data()
        self.rawOverflow = false
        self.queuedChunks = []
        self.pendingStartReady = false
        self.active = true
        lock.unlock()

        ws.resume()
        receiveNextMessage(on: ws)

        let startFrame: [String: Any] = [
            "type": "start",
            "t_start": nowIso,
            "sample_rate": 16000,
            "channels": 1,
            "device": [
                "kind": "desktop_mac",
                "model": "DoraVoice MenuBar",
            ],
            "mode": mode,
            "refine_mode": "local_only",
        ]
        if let startData = try? JSONSerialization.data(withJSONObject: startFrame),
           let startStr = String(data: startData, encoding: .utf8) {
            ws.send(.string(startStr)) { [weak self] err in
                guard let self else { return }
                if let err {
                    self.stopInternalCleanup()
                    Task { @MainActor in onReady(false, "连接本地服务失败：\(err.localizedDescription)") }
                    return
                }
                self.lock.lock()
                self.pendingStartReady = true
                let pending = self.queuedChunks
                self.queuedChunks.removeAll()
                self.lock.unlock()
                for chunk in pending {
                    ws.send(.data(chunk)) { _ in }
                }
            }
        }

        // Start native AVAudioEngine capture
        let audioEngine = AVAudioEngine()
        let inputNode = audioEngine.inputNode
        let hwFormat = inputNode.outputFormat(forBus: 0)
        let sr = max(8000, Int(hwFormat.sampleRate.rounded()))

        guard let fmt16k = AVAudioFormat(
            commonFormat: .pcmFormatInt16,
            sampleRate: 16000,
            channels: 1,
            interleaved: true
        ), let converter = AVAudioConverter(from: hwFormat, to: fmt16k) else {
            stopInternalCleanup()
            Task { @MainActor in onReady(false, "麦克风音频格式初始化失败") }
            return
        }

        lock.lock()
        self.engine = audioEngine
        self.targetFormat16k = fmt16k
        self.converter16k = converter
        self.nativeSampleRate = sr
        lock.unlock()

        let bufferSize: AVAudioFrameCount = 1024
        inputNode.installTap(onBus: 0, bufferSize: bufferSize, format: hwFormat) { [weak self] buffer, _ in
            self?.processInputBuffer(buffer)
        }

        do {
            audioEngine.prepare()
            try audioEngine.start()
            Task { @MainActor in onReady(true, nil) }
        } catch {
            stopInternalCleanup()
            Task { @MainActor in onReady(false, "无法启动麦克风：\(error.localizedDescription)") }
        }
    }

    private func processInputBuffer(_ buffer: AVAudioPCMBuffer) {
        lock.lock()
        guard active, let converter = converter16k, let fmt16k = targetFormat16k else {
            lock.unlock()
            return
        }
        let nativeRate = self.nativeSampleRate
        lock.unlock()

        // 1. Archive native-rate mono Int16 raw PCM for 48kHz Opus upgrade
        if let floatData = buffer.floatChannelData {
            let frames = Int(buffer.frameLength)
            let channel0 = floatData[0]
            var rawChunk = Data(capacity: frames * 2)
            for i in 0..<frames {
                let s = max(-1.0, min(1.0, channel0[i]))
                let val: Int16 = s < 0 ? Int16(s * 32767.0) : Int16(s * 32767.0)
                var le = val.littleEndian
                withUnsafeBytes(of: &le) { rawChunk.append(contentsOf: $0) }
            }
            lock.lock()
            if !rawOverflow {
                if rawPcmBuffer.count + rawChunk.count <= kMaxRawArchiveBytes {
                    rawPcmBuffer.append(rawChunk)
                } else {
                    rawOverflow = true
                }
            }
            lock.unlock()
        }

        // 2. Convert to 16kHz Int16LE mono for live streaming WS
        let ratio = 16000.0 / max(1.0, buffer.format.sampleRate)
        let outCap = AVAudioFrameCount(max(64, Int(Double(buffer.frameLength) * ratio) + 32))
        guard let outBuf = AVAudioPCMBuffer(pcmFormat: fmt16k, frameCapacity: outCap) else { return }

        var error: NSError?
        var consumed = false
        let status = converter.convert(to: outBuf, error: &error) { _, outStatus in
            if consumed {
                outStatus.pointee = .noDataNow
                return nil
            }
            consumed = true
            outStatus.pointee = .haveData
            return buffer
        }
        guard error == nil, status != .error, outBuf.frameLength > 0,
              let int16Ptr = outBuf.int16ChannelData else { return }

        let byteCount = Int(outBuf.frameLength) * 2
        let chunkData = Data(bytes: int16Ptr[0], count: byteCount)

        var framesToSend: [Data] = []
        var wsToSend: URLSessionWebSocketTask?
        var canSendNow = false

        lock.lock()
        pcm16Buffer.append(chunkData)
        // 100ms @ 16kHz Int16 = 3200 bytes
        while pcm16Buffer.count >= 3200 {
            let slice = pcm16Buffer.prefix(3200)
            framesToSend.append(Data(slice))
            pcm16Buffer.removeFirst(3200)
        }
        wsToSend = self.wsTask
        canSendNow = self.pendingStartReady
        if !canSendNow {
            self.queuedChunks.append(contentsOf: framesToSend)
            framesToSend.removeAll()
        }
        lock.unlock()

        _ = nativeRate
        if let ws = wsToSend, canSendNow {
            for f in framesToSend {
                ws.send(.data(f)) { _ in }
            }
        }
    }

    func stop() {
        lock.lock()
        guard active else {
            lock.unlock()
            return
        }
        active = false
        let tail = pcm16Buffer
        pcm16Buffer.removeAll()
        let rawSnap = rawOverflow ? Data() : rawPcmBuffer
        rawPcmBuffer.removeAll()
        let nativeRate = self.nativeSampleRate
        self.lastRawSnapshot = rawSnap
        self.lastNativeRate = nativeRate
        let ws = self.wsTask
        let eng = self.engine
        self.engine = nil
        lock.unlock()

        eng?.inputNode.removeTap(onBus: 0)
        eng?.stop()

        let iso = ISO8601DateFormatter()
        iso.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let tEndIso = iso.string(from: Date())

        if let ws {
            if !tail.isEmpty {
                ws.send(.data(tail)) { _ in }
            }
            let stopFrame: [String: Any] = [
                "type": "stop",
                "t_end": tEndIso,
                "output_action": "pasted",
            ]
            if let data = try? JSONSerialization.data(withJSONObject: stopFrame),
               let str = String(data: data, encoding: .utf8) {
                ws.send(.string(str)) { _ in }
            }
        }
    }

    func cancel() {
        lock.lock()
        let ws = self.wsTask
        lock.unlock()

        if let ws {
            let frame = #"{"type":"cancel","reason":"user_cancel"}"#
            ws.send(.string(frame)) { _ in }
        }
        stopInternalCleanup()
    }

    private func stopInternalCleanup() {
        lock.lock()
        active = false
        let eng = self.engine
        let ws = self.wsTask
        let sess = self.urlSession
        self.engine = nil
        self.converter16k = nil
        self.targetFormat16k = nil
        self.wsTask = nil
        self.urlSession = nil
        self.pcm16Buffer.removeAll()
        self.rawPcmBuffer.removeAll()
        self.queuedChunks.removeAll()
        self.pendingStartReady = false
        lock.unlock()

        eng?.inputNode.removeTap(onBus: 0)
        eng?.stop()
        ws?.cancel(with: .normalClosure, reason: nil)
        sess?.invalidateAndCancel()
    }

    private func receiveNextMessage(on ws: URLSessionWebSocketTask) {
        ws.receive { [weak self] result in
            guard let self else { return }
            switch result {
            case .failure:
                return
            case .success(let message):
                if case .string(let text) = message,
                   let data = text.data(using: .utf8),
                   let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                   let type = obj["type"] as? String {
                    switch type {
                    case "provisional":
                        let committed = obj["committed_prefix"] as? String ?? ""
                        let prov = obj["provisional_text"] as? String ?? ""
                        Task { @MainActor in
                            self.onProvisional?(committed, prov)
                        }
                    case "committed":
                        let committed = obj["committed_prefix"] as? String ?? ""
                        Task { @MainActor in
                            self.onCommitted?(committed)
                        }
                    case "final":
                        let utt = obj["utterance"] as? [String: Any]
                        let uttId = utt?["id"] as? String ?? ""
                        let clean = utt?["clean_text"] as? String ?? ""
                        let degraded = obj["degraded_to_local"] as? Bool ?? false
                        self.lock.lock()
                        let rawData = self.lastRawSnapshot
                        let rate = self.lastNativeRate
                        self.lastRawSnapshot = Data()
                        self.lock.unlock()
                        self.stopInternalCleanup()
                        Task { @MainActor in
                            self.onFinal?(uttId, clean, rawData, rate, degraded)
                        }
                        return
                    case "error":
                        let msg = obj["message"] as? String ?? "识别出错"
                        let fatal = obj["fatal"] as? Bool ?? false
                        Task { @MainActor in
                            self.onError?(msg)
                        }
                        if fatal {
                            self.stopInternalCleanup()
                            return
                        }
                    default:
                        break
                    }
                }
                self.receiveNextMessage(on: ws)
            }
        }
    }
}

// MARK: - App Delegate

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate, NSMenuDelegate {
    private var statusItem: NSStatusItem!
    private let menu = NSMenu()
    private let capsule = CapsuleOverlayController()
    private let streamer = LiveVoiceStreamer()
    private var qrController: QRCodeWindowController?

    private var gatewayToken = ""
    private var serverOnline = false
    private var todayCount = 0
    private var todayChars = 0
    private var lifetimeChars = 0
    private var recentUtterances: [UtteranceRecord] = []
    private var pollTimer: Timer?
    private var reprocessing = false
    private var activeAsrMode = "qwen3_local"
    private var qwen3LocalAvailable = false
    private var qwen3LocalReady = false
    private var dashscopeConfigured = false
    private var dashscopeModel = "qwen-audio-3.1-asr-flash-message"

    // Hotkey state machine
    private var globalFlagsMonitor: Any?
    private var localFlagsMonitor: Any?
    private var globalMouseMonitor: Any?
    private var localMouseMonitor: Any?
    private var globalKeyMonitor: Any?
    private var localKeyMonitor: Any?
    private var rightOptionHeld = false
    private var mouse4Held = false
    private var triggerDownAt: Date?
    private var lockedMode = false

    private var rightOptionEnabled: Bool {
        get {
            if UserDefaults.standard.object(forKey: PrefKey.rightOptionEnabled) == nil { return true }
            return UserDefaults.standard.bool(forKey: PrefKey.rightOptionEnabled)
        }
        set { UserDefaults.standard.set(newValue, forKey: PrefKey.rightOptionEnabled) }
    }

    private var mouse4Enabled: Bool {
        get { UserDefaults.standard.bool(forKey: PrefKey.mouse4Enabled) }
        set { UserDefaults.standard.set(newValue, forKey: PrefKey.mouse4Enabled) }
    }

    private var archiveOnly: Bool {
        get { UserDefaults.standard.bool(forKey: PrefKey.archiveOnly) }
        set { UserDefaults.standard.set(newValue, forKey: PrefKey.archiveOnly) }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.accessory)
        gatewayToken = readGatewayTokenFromKeychain()

        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        statusItem.button?.font = NSFont.monospacedDigitSystemFont(ofSize: 12.5, weight: .medium)
        menu.delegate = self
        statusItem.menu = menu
        updateStatusTitle()

        wireStreamerCallbacks()
        installHotkeyMonitors()
        refreshAllState()

        pollTimer = Timer.scheduledTimer(withTimeInterval: 3.0, repeats: true) { [weak self] _ in
            Task { @MainActor in
                self?.refreshAllState()
            }
        }
    }

    func applicationWillTerminate(_ notification: Notification) {
        pollTimer?.invalidate()
        streamer.cancel()
        removeHotkeyMonitors()
    }

    // MARK: - Status & Polling

    private func updateStatusTitle() {
        guard let btn = statusItem.button else { return }
        if streamer.isRecording() {
            btn.title = "🔴 录音中…"
        } else if !serverOnline {
            btn.title = "🎙️ 语音服务未启动"
        } else {
            btn.title = "🎙️ 今日 \(todayCount) 条 · \(todayChars) 字 · 累计 \(lifetimeChars) 字"
        }
    }

    private func refreshAllState() {
        if gatewayToken.isEmpty {
            gatewayToken = readGatewayTokenFromKeychain()
        }
        guard let healthURL = URL(string: "\(kHttpBase)/healthz") else { return }
        URLSession.shared.dataTask(with: healthURL) { [weak self] data, _, err in
            guard let self else { return }
            let ok: Bool
            if err == nil, let data, let h = try? JSONDecoder().decode(HealthResponse.self, from: data) {
                ok = h.ok
            } else {
                ok = false
            }
            Task { @MainActor in
                self.serverOnline = ok
                self.updateStatusTitle()
                if ok && !self.gatewayToken.isEmpty {
                    self.fetchStatsAndLatest()
                }
            }
        }.resume()
    }

    private func fetchStatsAndLatest() {
        let token = gatewayToken
        guard let statsURL = URL(string: "\(kHttpBase)/api/v1/stats"),
              let latestURL = URL(string: "\(kHttpBase)/api/v1/latest?count=8&verbatim=1") else { return }

        var statsReq = URLRequest(url: statsURL)
        statsReq.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        URLSession.shared.dataTask(with: statsReq) { [weak self] data, _, _ in
            guard let self, let data,
                  let decoded = try? JSONDecoder().decode(StatsResponse.self, from: data) else { return }
            Task { @MainActor in
                self.todayCount = decoded.today.utterances
                self.todayChars = decoded.today.clean_chars
                self.lifetimeChars = decoded.lifetime.clean_chars
                self.updateStatusTitle()
            }
        }.resume()

        var latestReq = URLRequest(url: latestURL)
        latestReq.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        URLSession.shared.dataTask(with: latestReq) { [weak self] data, _, _ in
            guard let self, let data,
                  let decoded = try? JSONDecoder().decode(LatestResponse.self, from: data) else { return }
            Task { @MainActor in
                self.recentUtterances = decoded.utterances
            }
        }.resume()

        if let asrURL = URL(string: "\(kHttpBase)/api/v1/settings/asr") {
            var asrReq = URLRequest(url: asrURL)
            asrReq.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
            URLSession.shared.dataTask(with: asrReq) { [weak self] data, _, _ in
                guard let self, let data,
                      let decoded = try? JSONDecoder().decode(AsrSettingsResponse.self, from: data) else { return }
                Task { @MainActor in
                    self.activeAsrMode = decoded.active_mode
                    self.qwen3LocalAvailable = decoded.qwen3_local_available
                    self.qwen3LocalReady = decoded.qwen3_local_ready
                    self.dashscopeConfigured = decoded.dashscope_configured
                    self.dashscopeModel = decoded.dashscope_model
                }
            }.resume()
        }
    }

    // MARK: - NSMenuDelegate

    func menuWillOpen(_ menu: NSMenu) {
        rebuildMenu()
    }

    private func rebuildMenu() {
        menu.removeAllItems()

        // 1. Live status line
        let statusLine = NSMenuItem(
            title: serverOnline ? "🟢 语音服务运行中" : "🔴 语音服务未启动",
            action: nil,
            keyEquivalent: ""
        )
        statusLine.isEnabled = false
        menu.addItem(statusLine)

        // Accessibility prompt only when missing
        if !AXIsProcessTrusted() {
            let axItem = NSMenuItem(
                title: "⚠️ 开启快捷键与自动粘贴（点此授权）",
                action: #selector(openAccessibilitySettings),
                keyEquivalent: ""
            )
            axItem.target = self
            menu.addItem(axItem)
        }

        menu.addItem(.separator())

        // 2. Recording action
        if streamer.isRecording() {
            let stopItem = NSMenuItem(title: "⏹ 停止录音并完成", action: #selector(stopRecordingClicked), keyEquivalent: "")
            stopItem.target = self
            menu.addItem(stopItem)

            let cancelItem = NSMenuItem(title: "✕ 取消本次录音", action: #selector(cancelRecordingClicked), keyEquivalent: "")
            cancelItem.target = self
            menu.addItem(cancelItem)
        } else {
            let startItem = NSMenuItem(title: "🎙️ 开始录音", action: #selector(startRecordingClicked), keyEquivalent: "")
            startItem.target = self
            startItem.isEnabled = serverOnline
            menu.addItem(startItem)
        }

        // 3. Recent utterances submenu
        let recentItem = NSMenuItem(title: "最近说的话", action: nil, keyEquivalent: "")
        let sub = NSMenu()
        if recentUtterances.isEmpty {
            let empty = NSMenuItem(title: "暂时还没有录音记录", action: nil, keyEquivalent: "")
            empty.isEnabled = false
            sub.addItem(empty)
        } else {
            for utt in recentUtterances {
                let title = "\(formatShortTime(utt.t_start))  \(truncateText(utt.clean_text))"
                let mi = NSMenuItem(title: title, action: #selector(copyRecentUtterance(_:)), keyEquivalent: "")
                mi.target = self
                mi.representedObject = utt.clean_text
                sub.addItem(mi)
            }
        }
        recentItem.submenu = sub
        menu.addItem(recentItem)

        // 4. Reprocess latest with active high-accuracy engine
        let reprocessTitle = reprocessing ? "正在高精度重转…" : "高精度重转上一条并复制"
        let reprocessItem = NSMenuItem(title: reprocessTitle, action: #selector(reprocessLatestClicked), keyEquivalent: "")
        reprocessItem.target = self
        reprocessItem.isEnabled = !reprocessing && !recentUtterances.isEmpty
        menu.addItem(reprocessItem)

        menu.addItem(.separator())

        // 4b. Dual-track ASR Engine Switcher
        let engHeader = NSMenuItem(title: "识别引擎（随时一键切换）", action: nil, keyEquivalent: "")
        engHeader.isEnabled = false
        menu.addItem(engHeader)

        let localLabel = qwen3LocalReady
            ? "本地免费 · Qwen3-ASR-0.6B（中英+口音）"
            : (qwen3LocalAvailable ? "本地免费 · Qwen3-ASR-0.6B（加载中）" : "本地免费 · Qwen3-ASR-0.6B（未安装）")
        let localItem = NSMenuItem(title: localLabel, action: #selector(selectLocalQwen3Engine), keyEquivalent: "")
        localItem.target = self
        localItem.state = (activeAsrMode == "qwen3_local") ? .on : .off
        localItem.isEnabled = qwen3LocalAvailable || activeAsrMode == "qwen3_local"
        menu.addItem(localItem)

        let cloudSuffix = dashscopeConfigured ? "已配 Key" : "点此填 Key"
        let cloudItem = NSMenuItem(
            title: "云端极速 · 阿里 Qwen-Audio-3.1-ASR（\(cloudSuffix)）",
            action: #selector(selectDashScopeEngine),
            keyEquivalent: ""
        )
        cloudItem.target = self
        cloudItem.state = (activeAsrMode == "dashscope_qwen31") ? .on : .off
        menu.addItem(cloudItem)

        let keyItem = NSMenuItem(
            title: dashscopeConfigured ? "更换阿里百炼 API Key…" : "配置阿里百炼 API Key…",
            action: #selector(promptDashScopeApiKey),
            keyEquivalent: ""
        )
        keyItem.target = self
        menu.addItem(keyItem)

        menu.addItem(.separator())

        // 5. Open Web UI & iPhone QR & Folder
        let webItem = NSMenuItem(title: "打开记录与播放页面", action: #selector(openWebUI), keyEquivalent: "")
        webItem.target = self
        menu.addItem(webItem)

        let qrItem = NSMenuItem(title: "iPhone 扫码连接", action: #selector(showIPhoneQR), keyEquivalent: "")
        qrItem.target = self
        menu.addItem(qrItem)

        let folderItem = NSMenuItem(title: "打开录音文件夹", action: #selector(openDataFolder), keyEquivalent: "")
        folderItem.target = self
        menu.addItem(folderItem)

        menu.addItem(.separator())

        // 6. Plain-Chinese toggles
        let roItem = NSMenuItem(title: "右 Option 键说话（按住说 / 轻点连续说）", action: #selector(toggleRightOption), keyEquivalent: "")
        roItem.target = self
        roItem.state = rightOptionEnabled ? .on : .off
        menu.addItem(roItem)

        let m4Item = NSMenuItem(title: "鼠标侧键说话（Mouse4）", action: #selector(toggleMouse4), keyEquivalent: "")
        m4Item.target = self
        m4Item.state = mouse4Enabled ? .on : .off
        menu.addItem(m4Item)

        let archItem = NSMenuItem(title: "只录不粘贴（纯存档）", action: #selector(toggleArchiveOnly), keyEquivalent: "")
        archItem.target = self
        archItem.state = archiveOnly ? .on : .off
        menu.addItem(archItem)

        let loginItem = NSMenuItem(title: "开机自动启动", action: #selector(toggleLaunchAtLogin), keyEquivalent: "")
        loginItem.target = self
        loginItem.state = isLaunchAtLoginEnabled() ? .on : .off
        menu.addItem(loginItem)

        menu.addItem(.separator())

        // 7. Restart & single Quit
        let restartItem = NSMenuItem(title: "重启后台服务", action: #selector(restartBackendService), keyEquivalent: "")
        restartItem.target = self
        menu.addItem(restartItem)

        let quitItem = NSMenuItem(title: "退出 DoraVoice", action: #selector(quitApp), keyEquivalent: "q")
        quitItem.target = self
        menu.addItem(quitItem)
    }

    // MARK: - Menu Actions

    @objc private func openAccessibilitySettings() {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility") {
            NSWorkspace.shared.open(url)
        }
        let opts = ["AXTrustedCheckOptionPrompt": true] as CFDictionary
        _ = AXIsProcessTrustedWithOptions(opts)
    }

    @objc private func startRecordingClicked() {
        lockedMode = true
        beginVoiceCapture(mode: "locked")
    }

    @objc private func stopRecordingClicked() {
        endVoiceCapture()
    }

    @objc private func cancelRecordingClicked() {
        lockedMode = false
        streamer.cancel()
        updateStatusTitle()
        capsule.showToast("已取消本次录音", duration: 1.4)
    }

    @objc private func copyRecentUtterance(_ sender: NSMenuItem) {
        guard let text = sender.representedObject as? String, !text.isEmpty else { return }
        writeToClipboard(text)
        capsule.showToast("已复制到剪贴板", duration: 1.6)
    }

    @objc private func selectLocalQwen3Engine() {
        updateAsrSettings(payload: ["mode": "qwen3_local"], successToast: "已切换：本地免费 Qwen3-ASR-0.6B ✓")
    }

    @objc private func selectDashScopeEngine() {
        if !dashscopeConfigured {
            promptDashScopeApiKey()
            return
        }
        updateAsrSettings(payload: ["mode": "dashscope_qwen31"], successToast: "已切换：云端阿里 Qwen-Audio-3.1-ASR ✓")
    }

    @objc private func promptDashScopeApiKey() {
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.messageText = "配置阿里百炼 API Key"
        alert.informativeText = "粘贴 Key 后将安全存入苹果系统钥匙串，不会保存为明文。开启后自动切换到云端极速 Qwen-Audio-3.1-ASR（断网时自动无缝切回本地免费模型）。"
        alert.alertStyle = .informational

        let input = NSSecureTextField(frame: NSRect(x: 0, y: 0, width: 320, height: 24))
        input.placeholderString = "sk-..."
        alert.accessoryView = input

        alert.addButton(withTitle: "保存并启用云端")
        alert.addButton(withTitle: "打开阿里云百炼获取 Key")
        alert.addButton(withTitle: "取消")

        let resp = alert.runModal()
        if resp == .alertSecondButtonReturn {
            if let url = URL(string: "https://bailian.console.aliyun.com/?apiKey=1#/api-key") {
                NSWorkspace.shared.open(url)
            }
            return
        }
        guard resp == .alertFirstButtonReturn else { return }
        let apiKey = input.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !apiKey.isEmpty else {
            capsule.showToast("API Key 不能为空", duration: 1.8)
            return
        }
        updateAsrSettings(
            payload: ["dashscope_api_key": apiKey, "mode": "dashscope_qwen31"],
            successToast: "已安全保存 Key 并启用阿里 Qwen-Audio-3.1-ASR ✓"
        )
    }

    private func updateAsrSettings(payload: [String: Any], successToast: String) {
        if gatewayToken.isEmpty {
            gatewayToken = readGatewayTokenFromKeychain()
        }
        guard let url = URL(string: "\(kHttpBase)/api/v1/settings/asr"),
              let body = try? JSONSerialization.data(withJSONObject: payload) else { return }
        var req = URLRequest(url: url)
        req.httpMethod = "POST"
        req.setValue("Bearer \(gatewayToken)", forHTTPHeaderField: "Authorization")
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        req.httpBody = body
        URLSession.shared.dataTask(with: req) { [weak self] data, resp, err in
            let code = (resp as? HTTPURLResponse)?.statusCode ?? 0
            let decoded = data.flatMap { try? JSONDecoder().decode(AsrSettingsResponse.self, from: $0) }
            Task { @MainActor in
                guard let self else { return }
                if err == nil && code == 200, let d = decoded, d.ok {
                    self.activeAsrMode = d.active_mode
                    self.qwen3LocalAvailable = d.qwen3_local_available
                    self.qwen3LocalReady = d.qwen3_local_ready
                    self.dashscopeConfigured = d.dashscope_configured
                    self.dashscopeModel = d.dashscope_model
                    self.capsule.showToast(successToast, duration: 2.2)
                } else {
                    self.capsule.showToast("切换失败，请检查后台服务状态", duration: 2.2)
                }
            }
        }.resume()
    }

    @objc private func reprocessLatestClicked() {
        guard let latest = recentUtterances.first, !reprocessing else { return }
        reprocessing = true
        capsule.showToast("正在用高精度模型重转上一条…", duration: 8.0)

        let targetId = latest.id
        let token = gatewayToken
        let mode = (activeAsrMode == "qwen3_local" || activeAsrMode == "dashscope_qwen31")
            ? activeAsrMode
            : "sensevoice"
        guard let url = URL(string: "\(kHttpBase)/api/v1/reprocess/\(targetId)") else {
            reprocessing = false
            return
        }
        var req = URLRequest(url: url)
        req.httpMethod = "POST"
        req.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        req.httpBody = try? JSONSerialization.data(withJSONObject: ["mode": mode])

        URLSession.shared.dataTask(with: req) { [weak self] data, resp, err in
            let code = (resp as? HTTPURLResponse)?.statusCode ?? 0
            let parsed = data.flatMap { try? JSONDecoder().decode(ReprocessApiResponse.self, from: $0) }
            Task { @MainActor in
                guard let self else { return }
                self.reprocessing = false
                if err == nil && code == 200, let text = parsed?.utterance?.clean_text, !text.isEmpty {
                    self.writeToClipboard(text)
                    self.capsule.showToast("已高精度重转并复制 ✓", duration: 2.2)
                    self.refreshAllState()
                } else {
                    self.capsule.showToast("重转失败，请稍后重试", duration: 2.2)
                }
            }
        }.resume()
    }

    @objc private func openWebUI() {
        let suffix = gatewayToken.isEmpty ? "" : "?token=\(gatewayToken)"
        if let url = URL(string: "\(kHttpBase)/\(suffix)") {
            NSWorkspace.shared.open(url)
        }
    }

    @objc private func showIPhoneQR() {
        let token = gatewayToken
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let dns = readTailscaleDnsName()
            Task { @MainActor in
                guard let self else { return }
                let targetUrl: String
                if let dns {
                    targetUrl = "https://\(dns):8443/\(token.isEmpty ? "" : "?token=\(token)")"
                } else {
                    targetUrl = "\(kHttpBase)/\(token.isEmpty ? "" : "?token=\(token)")"
                }
                self.qrController?.close()
                let ctrl = QRCodeWindowController(url: targetUrl)
                self.qrController = ctrl
                ctrl.showWindow(nil)
                NSApp.activate(ignoringOtherApps: true)
            }
        }
    }

    @objc private func openDataFolder() {
        let url = URL(fileURLWithPath: kDoraVoiceHome)
        NSWorkspace.shared.open(url)
    }

    @objc private func toggleRightOption() {
        rightOptionEnabled.toggle()
        capsule.showToast(rightOptionEnabled ? "已开启：右 Option 键说话" : "已关闭：右 Option 键说话", duration: 1.5)
    }

    @objc private func toggleMouse4() {
        mouse4Enabled.toggle()
        capsule.showToast(mouse4Enabled ? "已开启：鼠标侧键说话" : "已关闭：鼠标侧键说话", duration: 1.5)
    }

    @objc private func toggleArchiveOnly() {
        archiveOnly.toggle()
        capsule.showToast(archiveOnly ? "已切换：只录不粘贴（纯存档）" : "已切换：说完自动粘贴", duration: 1.6)
    }

    private func isLaunchAtLoginEnabled() -> Bool {
        return FileManager.default.fileExists(atPath: kMenuBarPlistPath)
            && FileManager.default.fileExists(atPath: kServerPlistPath)
    }

    @objc private func toggleLaunchAtLogin() {
        let enable = !isLaunchAtLoginEnabled()
        let uid = getuid()
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            if enable {
                let plist = """
                <?xml version="1.0" encoding="UTF-8"?>
                <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
                <plist version="1.0">
                <dict>
                    <key>Label</key>
                    <string>\(kMenuBarLabel)</string>
                    <key>ProgramArguments</key>
                    <array>
                        <string>/Applications/DoraVoice.app/Contents/MacOS/DoraVoice</string>
                    </array>
                    <key>RunAtLoad</key>
                    <true/>
                    <key>KeepAlive</key>
                    <false/>
                </dict>
                </plist>
                """
                let dir = (kMenuBarPlistPath as NSString).deletingLastPathComponent
                try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
                try? plist.write(toFile: kMenuBarPlistPath, atomically: true, encoding: .utf8)
                _ = runProcess("/bin/launchctl", ["bootstrap", "gui/\(uid)", kMenuBarPlistPath], timeoutSec: 5)
                if !FileManager.default.fileExists(atPath: kServerPlistPath) {
                    _ = runProcess(kCliPath, ["service", "install"], timeoutSec: 15)
                }
            } else {
                _ = runProcess("/bin/launchctl", ["bootout", "gui/\(uid)/\(kMenuBarLabel)"], timeoutSec: 5)
                try? FileManager.default.removeItem(atPath: kMenuBarPlistPath)
            }
            Task { @MainActor in
                self?.capsule.showToast(enable ? "已开启开机自动启动 ✓" : "已关闭开机自动启动", duration: 1.8)
            }
        }
    }

    @objc private func restartBackendService() {
        capsule.showToast("正在重启后台服务…", duration: 2.0)
        let uid = getuid()
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            if FileManager.default.fileExists(atPath: kServerPlistPath) {
                _ = runProcess("/bin/launchctl", ["kickstart", "-k", "gui/\(uid)/\(kServerLabel)"], timeoutSec: 10)
            } else {
                _ = runProcess(kCliPath, ["service", "install"], timeoutSec: 15)
            }
            Thread.sleep(forTimeInterval: 1.5)
            Task { @MainActor in
                self?.refreshAllState()
                self?.capsule.showToast("后台服务已重启", duration: 1.8)
            }
        }
    }

    @objc private func quitApp() {
        NSApp.terminate(nil)
    }

    // MARK: - Voice Capture & Streaming Callbacks

    private func wireStreamerCallbacks() {
        streamer.onProvisional = { [weak self] committed, prov in
            self?.capsule.showStreaming(committed: committed, provisional: prov, modeHint: "正在听…")
        }
        streamer.onCommitted = { [weak self] committed in
            self?.capsule.showStreaming(committed: committed, provisional: "", modeHint: "正在听…")
        }
        streamer.onFinal = { [weak self] uttId, cleanText, rawData, sampleRate, _ in
            guard let self else { return }
            self.lockedMode = false
            self.updateStatusTitle()
            self.refreshAllState()

            if !uttId.isEmpty && !rawData.isEmpty {
                self.uploadRawArchiveUpgrade(uttId: uttId, rawPcm: rawData, sampleRate: sampleRate)
            }

            let trimmed = cleanText.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else {
                self.capsule.showToast("没听清内容", duration: 1.5)
                return
            }

            if self.archiveOnly {
                self.capsule.showToast("已存档：\(truncateText(trimmed, maxChars: 18))", duration: 2.0)
            } else if AXIsProcessTrusted() {
                self.pasteWithClipboardRestore(trimmed)
                self.capsule.showToast("已输入 ✓", duration: 1.2)
            } else {
                self.writeToClipboard(trimmed)
                self.capsule.showToast("已复制，按 ⌘V 粘贴", duration: 2.2)
            }
        }
        streamer.onError = { [weak self] msg in
            guard let self else { return }
            self.lockedMode = false
            self.updateStatusTitle()
            self.capsule.showToast(msg, duration: 2.5)
        }
    }

    private func beginVoiceCapture(mode: String) {
        guard !streamer.isRecording() else { return }
        if !serverOnline {
            capsule.showToast("语音服务还没启动，点菜单「重启后台服务」", duration: 2.4)
            return
        }
        if gatewayToken.isEmpty {
            gatewayToken = readGatewayTokenFromKeychain()
        }
        capsule.showStreaming(committed: "", provisional: "", modeHint: "正在听…")
        streamer.start(token: gatewayToken, mode: mode) { [weak self] ok, errMsg in
            guard let self else { return }
            self.updateStatusTitle()
            if !ok {
                self.lockedMode = false
                self.capsule.showToast(errMsg ?? "无法启动麦克风", duration: 2.5)
            }
        }
    }

    private func endVoiceCapture() {
        guard streamer.isRecording() else { return }
        capsule.showStreaming(committed: "", provisional: "", modeHint: "正在整理…")
        streamer.stop()
    }

    private func uploadRawArchiveUpgrade(uttId: String, rawPcm: Data, sampleRate: Int) {
        guard let url = URL(string: "\(kHttpBase)/api/v1/audio/\(uttId)/upgrade") else { return }
        var req = URLRequest(url: url)
        req.httpMethod = "POST"
        req.setValue("Bearer \(gatewayToken)", forHTTPHeaderField: "Authorization")
        req.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
        req.setValue("\(sampleRate)", forHTTPHeaderField: "X-Sample-Rate")
        let profile = """
        {"sample_rate":\(sampleRate),"bitrate":\(sampleRate >= 32000 ? 48000 : 32000),"application":"audio","noise_suppression":false,"auto_gain_control":false,"echo_cancellation":false}
        """
        req.setValue(profile, forHTTPHeaderField: "X-Capture-Profile")
        req.httpBody = rawPcm
        URLSession.shared.dataTask(with: req) { _, _, _ in }.resume()
    }

    // MARK: - Clipboard Transaction Paste

    private func writeToClipboard(_ text: String) {
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.setString(text, forType: .string)
    }

    private func pasteWithClipboardRestore(_ text: String) {
        let pb = NSPasteboard.general
        let savedItems: [[(NSPasteboard.PasteboardType, Data)]] = (pb.pasteboardItems ?? []).map { item in
            item.types.compactMap { t in
                guard let data = item.data(forType: t) else { return nil }
                return (t, data)
            }
        }

        pb.clearContents()
        pb.setString(text, forType: .string)

        // Post Cmd+V (keyCode 9 = 'v')
        let src = CGEventSource(stateID: .hidSystemState)
        if let down = CGEvent(keyboardEventSource: src, virtualKey: 9, keyDown: true),
           let up = CGEvent(keyboardEventSource: src, virtualKey: 9, keyDown: false) {
            down.flags = .maskCommand
            up.flags = .maskCommand
            down.post(tap: .cghidEventTap)
            up.post(tap: .cghidEventTap)
        }

        // Restore original clipboard after target app consumes Cmd+V
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.30) {
            pb.clearContents()
            let restored = savedItems.compactMap { pairs -> NSPasteboardItem? in
                guard !pairs.isEmpty else { return nil }
                let item = NSPasteboardItem()
                for (t, d) in pairs {
                    item.setData(d, forType: t)
                }
                return item
            }
            if !restored.isEmpty {
                pb.writeObjects(restored)
            }
        }
    }

    // MARK: - Global Hotkeys (Right Option + optional Mouse4 + Escape)

    private func handleTriggerDown() {
        if streamer.isRecording() && lockedMode {
            endVoiceCapture()
            return
        }
        triggerDownAt = Date()
        lockedMode = false
        beginVoiceCapture(mode: "ptt")
    }

    private func handleTriggerUp() {
        guard let downAt = triggerDownAt else { return }
        triggerDownAt = nil
        let heldMs = Date().timeIntervalSince(downAt) * 1000.0
        if heldMs < 280 {
            lockedMode = true
            capsule.showStreaming(committed: "", provisional: "", modeHint: "连续说模式 · 再点结束")
        } else {
            endVoiceCapture()
        }
    }

    private func handleFlagsChanged(_ event: NSEvent) {
        guard rightOptionEnabled, event.keyCode == 61 else { return }
        let optionDown = event.modifierFlags.contains(.option)
        if optionDown && !rightOptionHeld {
            rightOptionHeld = true
            handleTriggerDown()
        } else if !optionDown && rightOptionHeld {
            rightOptionHeld = false
            handleTriggerUp()
        }
    }

    private func handleMouseEvent(_ event: NSEvent) {
        guard mouse4Enabled, event.buttonNumber == 3 else { return }
        if event.type == .otherMouseDown && !mouse4Held {
            mouse4Held = true
            handleTriggerDown()
        } else if event.type == .otherMouseUp && mouse4Held {
            mouse4Held = false
            handleTriggerUp()
        }
    }

    private func handleKeyDown(_ event: NSEvent) {
        guard event.keyCode == 53, streamer.isRecording() else { return }
        cancelRecordingClicked()
    }

    private func installHotkeyMonitors() {
        globalFlagsMonitor = NSEvent.addGlobalMonitorForEvents(matching: .flagsChanged) { [weak self] ev in
            Task { @MainActor in self?.handleFlagsChanged(ev) }
        }
        localFlagsMonitor = NSEvent.addLocalMonitorForEvents(matching: .flagsChanged) { [weak self] ev in
            Task { @MainActor in self?.handleFlagsChanged(ev) }
            return ev
        }
        globalMouseMonitor = NSEvent.addGlobalMonitorForEvents(matching: [.otherMouseDown, .otherMouseUp]) { [weak self] ev in
            Task { @MainActor in self?.handleMouseEvent(ev) }
        }
        localMouseMonitor = NSEvent.addLocalMonitorForEvents(matching: [.otherMouseDown, .otherMouseUp]) { [weak self] ev in
            Task { @MainActor in self?.handleMouseEvent(ev) }
            return ev
        }
        globalKeyMonitor = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { [weak self] ev in
            Task { @MainActor in self?.handleKeyDown(ev) }
        }
        localKeyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] ev in
            Task { @MainActor in self?.handleKeyDown(ev) }
            return ev
        }
    }

    private func removeHotkeyMonitors() {
        for m in [globalFlagsMonitor, localFlagsMonitor, globalMouseMonitor, localMouseMonitor, globalKeyMonitor, localKeyMonitor] {
            if let m { NSEvent.removeMonitor(m) }
        }
        globalFlagsMonitor = nil
        localFlagsMonitor = nil
        globalMouseMonitor = nil
        localMouseMonitor = nil
        globalKeyMonitor = nil
        localKeyMonitor = nil
    }
}

@main
enum DoraVoiceMenuBarMain {
    static func main() {
        let app = NSApplication.shared
        let delegate = AppDelegate()
        app.delegate = delegate
        app.run()
    }
}
