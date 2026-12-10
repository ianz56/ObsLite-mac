import AppKit
import CoreGraphics
import CoreMedia
import CoreVideo
import Foundation
import ScreenCaptureKit

public typealias ObsMacDisplayCb = @convention(c) (
    UnsafeMutableRawPointer?,
    UInt32,
    UInt32,
    UInt32,
    Bool,
    UnsafePointer<CChar>?
) -> Void

public typealias ObsMacWindowCb = @convention(c) (
    UnsafeMutableRawPointer?,
    UInt32,
    UInt32,
    UnsafePointer<CChar>?,
    UnsafePointer<CChar>?
) -> Void

public typealias ObsMacAudioAppCb = @convention(c) (
    UnsafeMutableRawPointer?,
    UInt32,
    UnsafePointer<CChar>?,
    UnsafePointer<CChar>?
) -> Void

public typealias ObsMacVideoFrameCb = @convention(c) (
    UnsafeMutableRawPointer?,
    UnsafePointer<UInt8>?,
    Int,
    UInt32,
    UInt32
) -> Void

public typealias ObsMacStreamEndedCb = @convention(c) (
    UnsafeMutableRawPointer?,
    UnsafePointer<CChar>?
) -> Void

private let obsMacSckEnumQueue = DispatchQueue(
    label: "obs.lite.mac.sc.enum",
    qos: .userInitiated,
    attributes: .concurrent
)

private let obsMacSystemChromeBundleIDs: Set<String> = [
    "com.apple.dock",
    "com.apple.controlcenter",
    "com.apple.notificationcenterui",
    "com.apple.systemuiserver",
    "com.apple.Spotlight",
    "com.apple.loginwindow",
    "com.apple.WindowManager",
    "com.apple.wallpaper.agent",
    "com.apple.OSDUIHelper",
    "com.apple.AirPlayUIAgent",
    "com.apple.TextInputMenuAgent",
]

private let obsMacSystemChromeAppNames: Set<String> = [
    "Window Server",
    "Dock",
    "Control Center",
    "Notification Center",
    "SystemUIServer",
    "Spotlight",
    "Wallpaper",
    "loginwindow",
    "WindowManager",
    "ScreenSaverEngine",
]

private func obsMacFetchShareableContent(
    excludingDesktopWindows: Bool,
    onScreenWindowsOnly: Bool,
    timeoutSeconds: TimeInterval
) -> (SCShareableContent?, Error?) {
    final class Box: @unchecked Sendable {
        var content: SCShareableContent?
        var error: Error?
    }

    let box = Box()
    let semaphore = DispatchSemaphore(value: 0)
    obsMacSckEnumQueue.async {
        SCShareableContent.getExcludingDesktopWindows(
            excludingDesktopWindows,
            onScreenWindowsOnly: onScreenWindowsOnly
        ) { content, error in
            box.content = content
            box.error = error
            semaphore.signal()
        }
    }

    if semaphore.wait(timeout: .now() + timeoutSeconds) == .timedOut {
        return (
            nil,
            NSError(
                domain: "ObsLiteScreenCapture",
                code: -1,
                userInfo: [NSLocalizedDescriptionKey: "Timed out querying ScreenCaptureKit shareable content"]
            )
        )
    }
    return (box.content, box.error)
}

private func obsMacDisplayScaleFactor(_ displayID: CGDirectDisplayID) -> CGFloat {
    if let mode = CGDisplayCopyDisplayMode(displayID), mode.pixelWidth > 0 {
        let bounds = CGDisplayBounds(displayID)
        if bounds.width > 0 {
            return max(1.0, CGFloat(mode.pixelWidth) / bounds.width)
        }
        if mode.width > 0 {
            return max(1.0, CGFloat(mode.pixelWidth) / CGFloat(mode.width))
        }
    }
    return 1.0
}

private func obsMacDisplayPixelSize(
    _ displayID: CGDirectDisplayID,
    fallbackWidth: Int,
    fallbackHeight: Int
) -> (UInt32, UInt32) {
    if let mode = CGDisplayCopyDisplayMode(displayID), mode.pixelWidth > 0, mode.pixelHeight > 0 {
        return (UInt32(mode.pixelWidth), UInt32(mode.pixelHeight))
    }
    let scale = obsMacDisplayScaleFactor(displayID)
    let wide = CGDisplayPixelsWide(displayID)
    let high = CGDisplayPixelsHigh(displayID)
    if wide > 0 && high > 0 {
        let w = Int((Double(wide) * scale).rounded())
        let h = Int((Double(high) * scale).rounded())
        return (UInt32(max(1, w)), UInt32(max(1, h)))
    }
    let w = Int((Double(max(1, fallbackWidth)) * scale).rounded())
    let h = Int((Double(max(1, fallbackHeight)) * scale).rounded())
    return (UInt32(max(1, w)), UInt32(max(1, h)))
}

private func obsMacDisplayName(_ displayID: CGDirectDisplayID) -> String {
    if Thread.isMainThread {
        let key = NSDeviceDescriptionKey("NSScreenNumber")
        if let screen = NSScreen.screens.first(where: {
            ($0.deviceDescription[key] as? NSNumber)?.uint32Value == displayID
        }) {
            let localized = screen.localizedName.trimmingCharacters(in: .whitespacesAndNewlines)
            if !localized.isEmpty {
                return localized
            }
        }
    }
    return CGDisplayIsBuiltin(displayID) != 0 ? "Built-in Display" : "External Display"
}

private func obsMacActiveDisplayIDs() -> [CGDirectDisplayID] {
    var count: UInt32 = 0
    guard CGGetActiveDisplayList(0, nil, &count) == .success, count > 0 else {
        return []
    }
    var ids = [CGDirectDisplayID](repeating: 0, count: Int(count))
    guard CGGetActiveDisplayList(count, &ids, &count) == .success else {
        return []
    }
    return Array(ids.prefix(Int(count)))
}

private func obsMacIsSystemChromeApp(bundleID: String?, name: String) -> Bool {
    if let bundleID, obsMacSystemChromeBundleIDs.contains(bundleID) {
        return true
    }
    return obsMacSystemChromeAppNames.contains(name)
}

private func obsMacScaleFactorForWindowFrame(_ frame: CGRect) -> CGFloat {
    var displayID: CGDirectDisplayID = 0
    var count: UInt32 = 0
    if CGGetDisplaysWithRect(frame, 1, &displayID, &count) == .success, count > 0 {
        return obsMacDisplayScaleFactor(displayID)
    }
    return obsMacDisplayScaleFactor(CGMainDisplayID())
}

@_cdecl("obs_mac_screen_permission_preflight")
public func obs_mac_screen_permission_preflight() -> Bool {
    CGPreflightScreenCaptureAccess()
}

@_cdecl("obs_mac_screen_permission_request")
public func obs_mac_screen_permission_request() -> Bool {
    CGRequestScreenCaptureAccess()
}

@_cdecl("obs_mac_list_displays")
public func obs_mac_list_displays(
    _ ctx: UnsafeMutableRawPointer?,
    _ cb: ObsMacDisplayCb?
) {
    guard let cb else { return }

    struct DisplayEntry {
        let id: CGDirectDisplayID
        let widthPx: UInt32
        let heightPx: UInt32
        let isMain: Bool
        let name: String
    }

    var entries: [DisplayEntry] = []

    if CGPreflightScreenCaptureAccess() {
        let (content, _) = obsMacFetchShareableContent(
            excludingDesktopWindows: false,
            onScreenWindowsOnly: true,
            timeoutSeconds: 2.5
        )
        if let content {
            entries = content.displays.map { display in
                let (w, h) = obsMacDisplayPixelSize(
                    display.displayID,
                    fallbackWidth: display.width,
                    fallbackHeight: display.height
                )
                return DisplayEntry(
                    id: display.displayID,
                    widthPx: w,
                    heightPx: h,
                    isMain: CGDisplayIsMain(display.displayID) != 0,
                    name: obsMacDisplayName(display.displayID)
                )
            }
        }
    }

    if entries.isEmpty {
        entries = obsMacActiveDisplayIDs().map { displayID in
            let (w, h) = obsMacDisplayPixelSize(displayID, fallbackWidth: 0, fallbackHeight: 0)
            return DisplayEntry(
                id: displayID,
                widthPx: w,
                heightPx: h,
                isMain: CGDisplayIsMain(displayID) != 0,
                name: obsMacDisplayName(displayID)
            )
        }
    }

    // Ensure the main display always comes first while preserving relative order otherwise.
    let mainDisplays = entries.filter { $0.isMain }
    let otherDisplays = entries.filter { !$0.isMain }
    for entry in mainDisplays + otherDisplays {
        entry.name.withCString { cName in
            cb(ctx, entry.id, entry.widthPx, entry.heightPx, entry.isMain, cName)
        }
    }
}

@_cdecl("obs_mac_list_windows")
public func obs_mac_list_windows(
    _ ctx: UnsafeMutableRawPointer?,
    _ cb: ObsMacWindowCb?
) {
    guard let cb else { return }
    guard CGPreflightScreenCaptureAccess() else { return }

    let (content, _) = obsMacFetchShareableContent(
        excludingDesktopWindows: true,
        onScreenWindowsOnly: true,
        timeoutSeconds: 2.5
    )
    guard let content else { return }

    let selfPid = getpid()
    for window in content.windows {
        guard let app = window.owningApplication else { continue }
        if app.processID == selfPid { continue }
        if window.windowLayer != 0 { continue }
        if !window.isOnScreen { continue }
        if window.frame.width < 1 || window.frame.height < 1 { continue }

        let title = (window.title ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        if title.isEmpty { continue }

        var appName = app.applicationName.trimmingCharacters(in: .whitespacesAndNewlines)
        if appName.isEmpty, let running = NSRunningApplication(processIdentifier: app.processID) {
            appName = (running.localizedName ?? running.executableURL?.lastPathComponent ?? "")
                .trimmingCharacters(in: .whitespacesAndNewlines)
        }
        if obsMacIsSystemChromeApp(bundleID: app.bundleIdentifier, name: appName) {
            continue
        }

        let pid = UInt32(max(0, app.processID))
        title.withCString { cTitle in
            appName.withCString { cApp in
                cb(ctx, window.windowID, pid, cTitle, cApp)
            }
        }
    }
}

@_cdecl("obs_mac_list_audio_apps")
public func obs_mac_list_audio_apps(
    _ ctx: UnsafeMutableRawPointer?,
    _ cb: ObsMacAudioAppCb?
) {
    guard let cb else { return }

    let selfPid = getpid()
    var windowTitleByPid: [pid_t: String] = [:]
    var scAppByPid: [pid_t: SCRunningApplication] = [:]

    if CGPreflightScreenCaptureAccess() {
        let (content, _) = obsMacFetchShareableContent(
            excludingDesktopWindows: true,
            onScreenWindowsOnly: true,
            timeoutSeconds: 2.5
        )
        if let content {
            for window in content.windows {
                guard let app = window.owningApplication else { continue }
                if app.processID == selfPid { continue }
                if window.windowLayer != 0 || !window.isOnScreen { continue }
                if window.frame.width < 1 || window.frame.height < 1 { continue }
                let title = (window.title ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                if !title.isEmpty && windowTitleByPid[app.processID] == nil {
                    windowTitleByPid[app.processID] = title
                }
                if scAppByPid[app.processID] == nil {
                    scAppByPid[app.processID] = app
                }
            }
        }
    }

    var seenPids = Set<pid_t>()

    for running in NSWorkspace.shared.runningApplications {
        let pid = running.processIdentifier
        if running.isTerminated || pid <= 0 || pid == selfPid { continue }

        let hasVisibleWindow = windowTitleByPid[pid] != nil
        if running.activationPolicy != .regular && !hasVisibleWindow {
            continue
        }

        let localized = (running.localizedName ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        if obsMacIsSystemChromeApp(bundleID: running.bundleIdentifier, name: localized) {
            continue
        }

        let exeName = [
            running.executableURL?.lastPathComponent,
            running.bundleURL?.deletingPathExtension().lastPathComponent,
            running.bundleIdentifier,
            localized,
        ]
        .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
        .first { !$0.isEmpty } ?? ""

        if exeName.isEmpty { continue }

        let title = [
            localized,
            windowTitleByPid[pid],
            exeName,
        ]
        .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
        .first { !$0.isEmpty } ?? exeName

        seenPids.insert(pid)
        exeName.withCString { cExe in
            title.withCString { cTitle in
                cb(ctx, UInt32(pid), cExe, cTitle)
            }
        }
    }

    for (pid, scApp) in scAppByPid where !seenPids.contains(pid) && pid > 0 && pid != selfPid {
        let appName = scApp.applicationName.trimmingCharacters(in: .whitespacesAndNewlines)
        if obsMacIsSystemChromeApp(bundleID: scApp.bundleIdentifier, name: appName) {
            continue
        }
        let exeName = !appName.isEmpty ? appName : scApp.bundleIdentifier
        if exeName.isEmpty { continue }
        let title = windowTitleByPid[pid] ?? exeName
        exeName.withCString { cExe in
            title.withCString { cTitle in
                cb(ctx, UInt32(pid), cExe, cTitle)
            }
        }
    }
}

@_cdecl("obs_mac_window_open")
public func obs_mac_window_open(_ windowId: UInt32) -> Bool {
    guard windowId != 0 else { return false }
    guard let info = CGWindowListCopyWindowInfo(.optionIncludingWindow, CGWindowID(windowId)) as? [[String: Any]] else {
        return false
    }
    return !info.isEmpty
}

private final class ObsMacScCaptureSession: NSObject, SCStreamDelegate, SCStreamOutput, @unchecked Sendable {
    let captureQueue = DispatchQueue(label: "obs.lite.mac.sc.capture", qos: .userInteractive)
    private let lock = NSLock()
    private var stopped = false
    private var endedCalled = false
    private var updatingConfig = false

    private let displayId: UInt32
    private let windowId: UInt32
    private let fps: UInt32
    private let cursor: Bool
    private var configWidth: UInt32
    private var configHeight: UInt32

    private let ctx: UnsafeMutableRawPointer?
    private let onFrame: ObsMacVideoFrameCb?
    private let onEnded: ObsMacStreamEndedCb?

    var stream: SCStream?

    init(
        displayId: UInt32,
        windowId: UInt32,
        fps: UInt32,
        cursor: Bool,
        width: UInt32,
        height: UInt32,
        ctx: UnsafeMutableRawPointer?,
        onFrame: ObsMacVideoFrameCb?,
        onEnded: ObsMacStreamEndedCb?
    ) {
        self.displayId = displayId
        self.windowId = windowId
        self.fps = max(1, fps)
        self.cursor = cursor
        self.configWidth = max(2, width)
        self.configHeight = max(2, height)
        self.ctx = ctx
        self.onFrame = onFrame
        self.onEnded = onEnded
        super.init()
    }

    func makeStreamConfig(width: UInt32, height: UInt32) -> SCStreamConfiguration {
        let config = SCStreamConfiguration()
        config.width = Int(max(2, width))
        config.height = Int(max(2, height))
        config.pixelFormat = kCVPixelFormatType_32BGRA
        config.showsCursor = cursor
        config.minimumFrameInterval = CMTime(value: 1, timescale: CMTimeScale(max(1, fps)))
        config.queueDepth = 4
        return config
    }

    func markStopped() -> SCStream? {
        lock.lock()
        let already = stopped
        stopped = true
        let active = stream
        stream = nil
        lock.unlock()
        return already ? nil : active
    }

    private func isStopped() -> Bool {
        lock.lock()
        let value = stopped
        lock.unlock()
        return value
    }

    private func maybeUpdateResolution(info: [SCStreamFrameInfo: Any]) {
        guard !isStopped(), !updatingConfig else { return }

        let targetW: UInt32
        let targetH: UInt32

        if displayId != 0 {
            let (w, h) = obsMacDisplayPixelSize(
                CGDirectDisplayID(displayId),
                fallbackWidth: Int(configWidth),
                fallbackHeight: Int(configHeight)
            )
            targetW = max(2, w)
            targetH = max(2, h)
        } else if let rectRaw = info[.contentRect] {
            let rectRef = rectRaw as CFTypeRef
            guard CFGetTypeID(rectRef) == CFDictionaryGetTypeID() else {
                return
            }
            let rectDict = unsafeBitCast(rectRef, to: CFDictionary.self)
            guard let rect = CGRect(dictionaryRepresentation: rectDict),
                  rect.width >= 2,
                  rect.height >= 2
            else {
                return
            }
            let contentScale = max(0.01, (info[.contentScale] as? CGFloat) ?? 1.0)
            let scale = max(1.0, (info[.scaleFactor] as? CGFloat) ?? 1.0)
            let logicalW = rect.width / contentScale
            let logicalH = rect.height / contentScale
            targetW = UInt32(max(2, Int((logicalW * scale).rounded())))
            targetH = UInt32(max(2, Int((logicalH * scale).rounded())))
        } else {
            return
        }

        guard targetW != configWidth || targetH != configHeight else { return }
        guard let activeStream = lock.withLock({ stopped ? nil : stream }) else { return }

        updatingConfig = true
        let updated = makeStreamConfig(width: targetW, height: targetH)
        activeStream.updateConfiguration(updated) { [weak self] error in
            guard let self else { return }
            self.captureQueue.async {
                if error == nil {
                    self.configWidth = targetW
                    self.configHeight = targetH
                }
                self.updatingConfig = false
            }
        }
    }

    func stream(
        _ stream: SCStream,
        didOutputSampleBuffer sampleBuffer: CMSampleBuffer,
        of type: SCStreamOutputType
    ) {
        guard type == .screen else { return }
        guard !isStopped() else { return }
        guard CMSampleBufferIsValid(sampleBuffer) else { return }

        guard let attachments = CMSampleBufferGetSampleAttachmentsArray(
            sampleBuffer,
            createIfNecessary: false
        ) as? [[SCStreamFrameInfo: Any]],
              let info = attachments.first,
              let statusRaw = info[.status] as? Int,
              let status = SCFrameStatus(rawValue: statusRaw),
              status == .complete
        else {
            return
        }

        maybeUpdateResolution(info: info)

        guard let pixelBuffer = CMSampleBufferGetImageBuffer(sampleBuffer) else { return }
        guard CVPixelBufferLockBaseAddress(pixelBuffer, .readOnly) == kCVReturnSuccess else { return }
        defer { CVPixelBufferUnlockBaseAddress(pixelBuffer, .readOnly) }

        guard let baseAddress = CVPixelBufferGetBaseAddress(pixelBuffer) else { return }
        let width = UInt32(CVPixelBufferGetWidth(pixelBuffer))
        let height = UInt32(CVPixelBufferGetHeight(pixelBuffer))
        let bytesPerRow = CVPixelBufferGetBytesPerRow(pixelBuffer)
        guard width > 0, height > 0, bytesPerRow >= Int(width) * 4 else { return }

        let ptr = baseAddress.assumingMemoryBound(to: UInt8.self)
        onFrame?(ctx, ptr, bytesPerRow, width, height)
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        let message = error.localizedDescription
        captureQueue.async { [weak self] in
            guard let self else { return }
            self.lock.lock()
            let shouldNotify = !self.stopped && !self.endedCalled
            if shouldNotify {
                self.endedCalled = true
            }
            self.lock.unlock()
            guard shouldNotify else { return }

            if self.windowId != 0 && !obs_mac_window_open(self.windowId) {
                self.onEnded?(self.ctx, nil)
            } else {
                message.withCString { cStr in
                    self.onEnded?(self.ctx, cStr)
                }
            }
        }
    }
}

@_cdecl("obs_mac_sc_start")
public func obs_mac_sc_start(
    _ displayId: UInt32,
    _ windowId: UInt32,
    _ fps: UInt32,
    _ cursor: Bool,
    _ excludeSelf: Bool,
    _ ctx: UnsafeMutableRawPointer?,
    _ onFrame: ObsMacVideoFrameCb?,
    _ onEnded: ObsMacStreamEndedCb?,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> UnsafeMutableRawPointer? {
    guard onFrame != nil else {
        obsMacSetError(errOut, "Missing frame callback")
        return nil
    }
    guard displayId != 0 || windowId != 0 else {
        obsMacSetError(errOut, "No display or window source specified")
        return nil
    }

    if !CGPreflightScreenCaptureAccess() {
        let granted = CGRequestScreenCaptureAccess()
        if !granted && !CGPreflightScreenCaptureAccess() {
            obsMacSetError(
                errOut,
                "Screen Recording permission is required. Grant access in System Settings > Privacy & Security > Screen & System Audio Recording."
            )
            return nil
        }
    }

    let (content, contentError) = obsMacFetchShareableContent(
        excludingDesktopWindows: windowId != 0,
        onScreenWindowsOnly: true,
        timeoutSeconds: 5.0
    )
    guard let content else {
        obsMacSetError(
            errOut,
            contentError?.localizedDescription ?? "Failed to query ScreenCaptureKit shareable content"
        )
        return nil
    }

    let filter: SCContentFilter
    let widthPx: UInt32
    let heightPx: UInt32

    if displayId != 0 {
        guard let display = content.displays.first(where: { $0.displayID == CGDirectDisplayID(displayId) }) else {
            obsMacSetError(errOut, "Selected display is no longer available")
            return nil
        }
        let selfPid = getpid()
        let selfApp = content.applications.first { $0.processID == selfPid }
        let excluded: [SCRunningApplication] = (excludeSelf && selfApp != nil) ? [selfApp!] : []
        filter = SCContentFilter(
            display: display,
            excludingApplications: excluded,
            exceptingWindows: []
        )
        (widthPx, heightPx) = obsMacDisplayPixelSize(
            display.displayID,
            fallbackWidth: display.width,
            fallbackHeight: display.height
        )
    } else {
        guard let window = content.windows.first(where: { $0.windowID == CGWindowID(windowId) }) else {
            obsMacSetError(errOut, "Selected window is no longer available")
            return nil
        }
        filter = SCContentFilter(desktopIndependentWindow: window)
        let scale = obsMacScaleFactorForWindowFrame(window.frame)
        widthPx = UInt32(max(2, Int((window.frame.width * scale).rounded())))
        heightPx = UInt32(max(2, Int((window.frame.height * scale).rounded())))
    }

    let session = ObsMacScCaptureSession(
        displayId: displayId,
        windowId: windowId,
        fps: fps,
        cursor: cursor,
        width: widthPx,
        height: heightPx,
        ctx: ctx,
        onFrame: onFrame,
        onEnded: onEnded
    )
    let config = session.makeStreamConfig(width: widthPx, height: heightPx)
    let stream = SCStream(filter: filter, configuration: config, delegate: session)
    session.stream = stream

    do {
        try stream.addStreamOutput(
            session,
            type: .screen,
            sampleHandlerQueue: session.captureQueue
        )
    } catch {
        obsMacSetError(errOut, error.localizedDescription)
        return nil
    }

    final class StartBox: @unchecked Sendable {
        var error: Error?
        var completed = false
    }

    let startBox = StartBox()
    let semaphore = DispatchSemaphore(value: 0)
    obsMacSckEnumQueue.async {
        stream.startCapture { error in
            startBox.error = error
            startBox.completed = true
            semaphore.signal()
        }
    }

    if semaphore.wait(timeout: .now() + 5.0) == .timedOut {
        _ = session.markStopped()
        let stopSem = DispatchSemaphore(value: 0)
        obsMacSckEnumQueue.async {
            stream.stopCapture { _ in
                stopSem.signal()
            }
        }
        _ = stopSem.wait(timeout: .now() + 1.0)
        session.captureQueue.sync {}
        obsMacSetError(errOut, "Timed out starting ScreenCaptureKit stream")
        return nil
    }

    if let error = startBox.error {
        _ = session.markStopped()
        session.captureQueue.sync {}
        obsMacSetError(errOut, error.localizedDescription)
        return nil
    }

    return Unmanaged.passRetained(session).toOpaque()
}

@_cdecl("obs_mac_sc_stop")
public func obs_mac_sc_stop(_ handle: UnsafeMutableRawPointer?) {
    guard let handle else { return }
    let session = Unmanaged<ObsMacScCaptureSession>.fromOpaque(handle).takeUnretainedValue()
    let activeStream = session.markStopped()

    if let activeStream {
        let semaphore = DispatchSemaphore(value: 0)
        obsMacSckEnumQueue.async {
            activeStream.stopCapture { _ in
                semaphore.signal()
            }
        }
        _ = semaphore.wait(timeout: .now() + 3.0)
    }

    // Drain any in-flight sample or didStop callbacks so zero callbacks fire after return.
    session.captureQueue.sync {}
}

@_cdecl("obs_mac_sc_destroy")
public func obs_mac_sc_destroy(_ handle: UnsafeMutableRawPointer?) {
    guard let handle else { return }
    Unmanaged<ObsMacScCaptureSession>.fromOpaque(handle).release()
}
