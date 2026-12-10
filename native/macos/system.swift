import AppKit
import Carbon
import CoreText
import Foundation
import UserNotifications

public typealias ObsMacHotkeyEventCb = @convention(c) (
    UnsafeMutableRawPointer?,
    UInt32,
    Bool
) -> Void

private let obsMacHotkeySignature: OSType = 0x4F42_534C // 'OBSL'

private final class ObsMacHotkeysManager {
    let ctx: UnsafeMutableRawPointer?
    let onEvent: ObsMacHotkeyEventCb
    let lock = NSLock()
    let callbackGroup = DispatchGroup()
    var destroyed = false
    var eventHandler: EventHandlerRef?
    var hotKeys: [EventHotKeyRef] = []

    init(ctx: UnsafeMutableRawPointer?, onEvent: @escaping ObsMacHotkeyEventCb) {
        self.ctx = ctx
        self.onEvent = onEvent
    }
}

private func obsMacHotkeyCarbonHandler(
    _ nextHandler: EventHandlerCallRef?,
    _ event: EventRef?,
    _ userData: UnsafeMutableRawPointer?
) -> OSStatus {
    _ = nextHandler
    guard let event, let userData else {
        return OSStatus(eventNotHandledErr)
    }
    let manager = Unmanaged<ObsMacHotkeysManager>.fromOpaque(userData).takeUnretainedValue()
    var hotKeyID = EventHotKeyID()
    let status = GetEventParameter(
        event,
        EventParamName(kEventParamDirectObject),
        EventParamType(typeEventHotKeyID),
        nil,
        MemoryLayout<EventHotKeyID>.size,
        nil,
        &hotKeyID
    )
    guard status == noErr, hotKeyID.signature == obsMacHotkeySignature else {
        return OSStatus(eventNotHandledErr)
    }
    let kind = GetEventKind(event)
    let down: Bool
    if kind == UInt32(kEventHotKeyPressed) {
        down = true
    } else if kind == UInt32(kEventHotKeyReleased) {
        down = false
    } else {
        return OSStatus(eventNotHandledErr)
    }
    manager.lock.lock()
    if manager.destroyed {
        manager.lock.unlock()
        return OSStatus(eventNotHandledErr)
    }
    manager.callbackGroup.enter()
    let ctx = manager.ctx
    let cb = manager.onEvent
    manager.lock.unlock()
    defer { manager.callbackGroup.leave() }

    cb(ctx, hotKeyID.id, down)
    return noErr
}

@_cdecl("obs_mac_hotkeys_create")
public func obs_mac_hotkeys_create(
    _ ctx: UnsafeMutableRawPointer?,
    _ onEvent: ObsMacHotkeyEventCb?,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> UnsafeMutableRawPointer? {
    guard let onEvent else {
        obsMacSetError(errOut, "Missing hotkey event callback")
        return nil
    }
    let manager = ObsMacHotkeysManager(ctx: ctx, onEvent: onEvent)
    let selfPtr = Unmanaged.passUnretained(manager).toOpaque()
    var eventTypes = [
        EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed)),
        EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyReleased)),
    ]
    var handlerRef: EventHandlerRef?
    let status = InstallEventHandler(
        GetApplicationEventTarget(),
        obsMacHotkeyCarbonHandler,
        eventTypes.count,
        &eventTypes,
        selfPtr,
        &handlerRef
    )
    guard status == noErr, let handlerRef else {
        obsMacSetError(errOut, "InstallApplicationEventHandler failed (OSStatus \(status))")
        return nil
    }
    manager.eventHandler = handlerRef
    return Unmanaged.passRetained(manager).toOpaque()
}

@_cdecl("obs_mac_hotkeys_register")
public func obs_mac_hotkeys_register(
    _ handle: UnsafeMutableRawPointer?,
    _ id: UInt32,
    _ keyCode: UInt32,
    _ carbonMods: UInt32
) -> Bool {
    guard let handle else { return false }
    let manager = Unmanaged<ObsMacHotkeysManager>.fromOpaque(handle).takeUnretainedValue()
    manager.lock.lock()
    defer { manager.lock.unlock() }
    if manager.destroyed {
        return false
    }
    let hotKeyID = EventHotKeyID(signature: obsMacHotkeySignature, id: id)
    var hotKeyRef: EventHotKeyRef?
    let status = RegisterEventHotKey(
        keyCode,
        carbonMods,
        hotKeyID,
        GetApplicationEventTarget(),
        0,
        &hotKeyRef
    )
    guard status == noErr, let hotKeyRef else {
        return false
    }
    manager.hotKeys.append(hotKeyRef)
    return true
}

@_cdecl("obs_mac_hotkeys_unregister_all")
public func obs_mac_hotkeys_unregister_all(_ handle: UnsafeMutableRawPointer?) {
    guard let handle else { return }
    let manager = Unmanaged<ObsMacHotkeysManager>.fromOpaque(handle).takeUnretainedValue()
    manager.lock.lock()
    defer { manager.lock.unlock() }
    let refs = manager.hotKeys
    manager.hotKeys.removeAll()
    for ref in refs {
        UnregisterEventHotKey(ref)
    }
}

@_cdecl("obs_mac_hotkeys_destroy")
public func obs_mac_hotkeys_destroy(_ handle: UnsafeMutableRawPointer?) {
    guard let handle else { return }
    let manager = Unmanaged<ObsMacHotkeysManager>.fromOpaque(handle).takeRetainedValue()
    manager.lock.lock()
    manager.destroyed = true
    let refs = manager.hotKeys
    manager.hotKeys.removeAll()
    let handler = manager.eventHandler
    manager.eventHandler = nil
    for ref in refs {
        UnregisterEventHotKey(ref)
    }
    if let handler {
        RemoveEventHandler(handler)
    }
    manager.lock.unlock()
    manager.callbackGroup.wait()
}

private func resolveNSWindow(from obj: AnyObject) -> NSWindow? {
    if let window = obj as? NSWindow {
        return window
    }
    if let view = obj as? NSView {
        return view.window
    }
    return nil
}

@_cdecl("obs_mac_window_exclude_from_capture")
public func obs_mac_window_exclude_from_capture(
    _ nsViewOrWindow: UnsafeMutableRawPointer?,
    _ exclude: Bool
) {
    guard let nsViewOrWindow else { return }
    let obj = Unmanaged<AnyObject>.fromOpaque(nsViewOrWindow).takeUnretainedValue()
    if Thread.isMainThread {
        resolveNSWindow(from: obj)?.sharingType = exclude ? .none : .readOnly
    } else {
        // Swift ARC retains `obj` in the closure capture until the main-queue block completes.
        DispatchQueue.main.async {
            resolveNSWindow(from: obj)?.sharingType = exclude ? .none : .readOnly
        }
    }
}

@_cdecl("obs_mac_set_dock_visible")
public func obs_mac_set_dock_visible(
    _ nsViewOrWindow: UnsafeMutableRawPointer?,
    _ visible: Bool
) {
    _ = nsViewOrWindow
    DispatchQueue.main.async {
        NSApplication.shared.setActivationPolicy(visible ? .regular : .accessory)
    }
}

@_cdecl("obs_mac_activate_window")
public func obs_mac_activate_window(_ nsViewOrWindow: UnsafeMutableRawPointer?) {
    guard let nsViewOrWindow else { return }
    let obj = Unmanaged<AnyObject>.fromOpaque(nsViewOrWindow).takeUnretainedValue()
    let activate: (NSWindow) -> Void = { window in
        if window.isMiniaturized {
            window.deminiaturize(nil)
        }
        window.makeKeyAndOrderFront(nil)
        NSApplication.shared.activate(ignoringOtherApps: true)
    }
    if Thread.isMainThread {
        if let window = resolveNSWindow(from: obj) {
            activate(window)
        }
    } else {
        // Swift ARC retains `obj` in the closure capture until the main-queue block completes.
        DispatchQueue.main.async {
            if let window = resolveNSWindow(from: obj) {
                activate(window)
            }
        }
    }
}

private final class ObsMacFlashController {
    static let shared = ObsMacFlashController()

    private var panel: NSPanel?
    private var pillView: NSView?
    private var dotView: NSView?
    private var label: NSTextField?
    private var dismissWork: DispatchWorkItem?
    private var generation: UInt64 = 0

    func show(text: String, on: Bool) {
        dismissWork?.cancel()
        generation &+= 1
        let currentGen = generation

        let panel = ensurePanel()
        guard let pillView, let dotView, let label else { return }

        let dotColor = on
            ? NSColor(srgbRed: 0xE3 / 255.0, green: 0x3B / 255.0, blue: 0x57 / 255.0, alpha: 1.0)
            : NSColor(srgbRed: 0x5B / 255.0, green: 0x62 / 255.0, blue: 0x73 / 255.0, alpha: 1.0)
        dotView.layer?.backgroundColor = dotColor.cgColor

        label.stringValue = text
        label.sizeToFit()
        let textSize = label.frame.size

        let leftPad: CGFloat = 16.0
        let dotSize: CGFloat = 10.0
        let dotGap: CGFloat = 10.0
        let rightPad: CGFloat = 18.0
        let verticalPad: CGFloat = 10.0

        let width = ceil(leftPad + dotSize + dotGap + textSize.width + rightPad)
        let height = ceil(max(dotSize, textSize.height) + verticalPad * 2.0)

        pillView.frame = NSRect(x: 0, y: 0, width: width, height: height)
        pillView.layer?.cornerRadius = height / 2.0
        dotView.frame = NSRect(x: leftPad, y: (height - dotSize) / 2.0, width: dotSize, height: dotSize)
        label.frame = NSRect(
            x: leftPad + dotSize + dotGap,
            y: (height - textSize.height) / 2.0,
            width: ceil(textSize.width),
            height: ceil(textSize.height)
        )

        if let screen = NSScreen.main ?? NSScreen.screens.first {
            let visible = screen.visibleFrame
            let x = visible.origin.x + (visible.width - width) / 2.0
            let y = visible.maxY - height - 24.0
            panel.setFrame(NSRect(x: x, y: y, width: width, height: height), display: true)
        } else {
            panel.setContentSize(NSSize(width: width, height: height))
        }

        NSAnimationContext.runAnimationGroup { ctx in
            ctx.duration = 0.0
            panel.animator().alphaValue = 1.0
        }
        panel.alphaValue = 1.0
        panel.orderFrontRegardless()

        let work = DispatchWorkItem { [weak self, weak panel] in
            guard let self, let panel, self.generation == currentGen else { return }
            NSAnimationContext.runAnimationGroup({ ctx in
                ctx.duration = 0.2
                panel.animator().alphaValue = 0.0
            }, completionHandler: { [weak self, weak panel] in
                guard let self, let panel, self.generation == currentGen else { return }
                panel.orderOut(nil)
            })
        }
        dismissWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 2.0, execute: work)
    }

    private func ensurePanel() -> NSPanel {
        if let panel {
            return panel
        }
        let panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 160, height: 38),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        panel.isFloatingPanel = true
        panel.becomesKeyOnlyIfNeeded = true
        panel.hidesOnDeactivate = false
        panel.level = .statusBar
        panel.ignoresMouseEvents = true
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.sharingType = .none
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]

        let pill = NSView(frame: panel.contentView?.bounds ?? .zero)
        pill.wantsLayer = true
        pill.layer?.backgroundColor = NSColor(
            srgbRed: 0x27 / 255.0,
            green: 0x2A / 255.0,
            blue: 0x33 / 255.0,
            alpha: 0.92
        ).cgColor
        pill.layer?.masksToBounds = true

        let dot = NSView(frame: NSRect(x: 0, y: 0, width: 10, height: 10))
        dot.wantsLayer = true
        dot.layer?.cornerRadius = 5.0
        dot.layer?.masksToBounds = true
        pill.addSubview(dot)

        let label = NSTextField(labelWithString: "")
        label.font = NSFont.systemFont(ofSize: 14, weight: .semibold)
        label.textColor = NSColor(
            srgbRed: 0xE8 / 255.0,
            green: 0xEA / 255.0,
            blue: 0xF0 / 255.0,
            alpha: 1.0
        )
        label.drawsBackground = false
        label.isBezeled = false
        label.isEditable = false
        label.isSelectable = false
        pill.addSubview(label)

        panel.contentView = pill
        self.panel = panel
        self.pillView = pill
        self.dotView = dot
        self.label = label
        return panel
    }
}

@_cdecl("obs_mac_flash")
public func obs_mac_flash(_ text: UnsafePointer<CChar>?, _ on: Bool) {
    guard let text else { return }
    let message = String(cString: text)
    guard !message.isEmpty else { return }
    DispatchQueue.main.async {
        ObsMacFlashController.shared.show(text: message, on: on)
    }
}

private var obsMacNotifyAuthRequested = false

private final class ObsMacNotificationDelegate: NSObject, UNUserNotificationCenterDelegate {
    static let shared = ObsMacNotificationDelegate()

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        _ = center
        _ = notification
        completionHandler([.banner])
    }
}

@_cdecl("obs_mac_notify")
public func obs_mac_notify(_ text: UnsafePointer<CChar>?) {
    guard let text else { return }
    let body = String(cString: text)
    guard !body.isEmpty, Bundle.main.bundleIdentifier != nil else { return }

    DispatchQueue.main.async {
        let center = UNUserNotificationCenter.current()
        if center.delegate == nil {
            center.delegate = ObsMacNotificationDelegate.shared
        }
        let post = {
            let content = UNMutableNotificationContent()
            content.title = "Obs Lite"
            content.body = body
            let request = UNNotificationRequest(
                identifier: UUID().uuidString,
                content: content,
                trigger: nil
            )
            center.add(request, withCompletionHandler: nil)
        }
        if !obsMacNotifyAuthRequested {
            obsMacNotifyAuthRequested = true
            center.requestAuthorization(options: [.alert]) { granted, _ in
                if granted {
                    post()
                }
            }
        } else {
            center.getNotificationSettings { settings in
                switch settings.authorizationStatus {
                case .authorized, .provisional:
                    post()
                default:
                    break
                }
            }
        }
    }
}

@_cdecl("obs_mac_open_folder")
public func obs_mac_open_folder(_ path: UnsafePointer<CChar>?) {
    guard let path else { return }
    let pathStr = String(cString: path)
    guard !pathStr.isEmpty else { return }
    DispatchQueue.main.async {
        let url = URL(fileURLWithPath: pathStr, isDirectory: true)
        NSWorkspace.shared.open(url)
    }
}

@_cdecl("obs_mac_show_in_folder")
public func obs_mac_show_in_folder(_ path: UnsafePointer<CChar>?) {
    guard let path else { return }
    let pathStr = String(cString: path)
    guard !pathStr.isEmpty else { return }
    DispatchQueue.main.async {
        let url = URL(fileURLWithPath: pathStr)
        NSWorkspace.shared.activateFileViewerSelecting([url])
    }
}

@_cdecl("obs_mac_preferred_language")
public func obs_mac_preferred_language() -> UnsafeMutablePointer<CChar>? {
    let joined = Locale.preferredLanguages.joined(separator: "\n")
    return obsMacMakeCString(joined)
}

private func readBEU16(_ data: Data, _ offset: Int) -> UInt16? {
    guard offset >= 0, offset + 2 <= data.count else { return nil }
    return (UInt16(data[offset]) << 8) | UInt16(data[offset + 1])
}

private func readBEU32(_ data: Data, _ offset: Int) -> UInt32? {
    guard offset >= 0, offset + 4 <= data.count else { return nil }
    return (UInt32(data[offset]) << 24)
        | (UInt32(data[offset + 1]) << 16)
        | (UInt32(data[offset + 2]) << 8)
        | UInt32(data[offset + 3])
}

private func findTTCFaceIndex(url: URL, psName: String, familyCandidate: String) -> UInt32? {
    guard let data = try? Data(contentsOf: url, options: .mappedIfSafe),
          readBEU32(data, 0) == 0x7474_6366, // 'ttcf'
          let numFonts = readBEU32(data, 8)
    else {
        return nil
    }

    var fallbackMatch: UInt32?
    for i in 0..<Int(numFonts) {
        guard let faceOffsetU32 = readBEU32(data, 12 + i * 4) else { break }
        let faceOffset = Int(faceOffsetU32)
        guard let numTables = readBEU16(data, faceOffset + 4) else { continue }

        var nameTableOffset: Int?
        for t in 0..<Int(numTables) {
            let entryOffset = faceOffset + 12 + t * 16
            if readBEU32(data, entryOffset) == 0x6E61_6D65 { // 'name'
                nameTableOffset = readBEU32(data, entryOffset + 8).map(Int.init)
                break
            }
        }
        guard let nameOffset = nameTableOffset,
              let count = readBEU16(data, nameOffset + 2),
              let stringStorageRel = readBEU16(data, nameOffset + 4)
        else {
            continue
        }
        let stringStorage = nameOffset + Int(stringStorageRel)
        for r in 0..<Int(count) {
            let recOffset = nameOffset + 6 + r * 12
            guard let platformID = readBEU16(data, recOffset),
                  let nameID = readBEU16(data, recOffset + 6),
                  let length = readBEU16(data, recOffset + 8),
                  let strRel = readBEU16(data, recOffset + 10)
            else {
                break
            }
            guard nameID == 6 || nameID == 1 || nameID == 16 || nameID >= 256 else { continue }
            let start = stringStorage + Int(strRel)
            let end = start + Int(length)
            guard start >= 0, end <= data.count else { continue }
            let slice = data[start..<end]
            let decoded: String?
            if platformID == 3 || platformID == 0 {
                decoded = String(data: slice, encoding: .utf16BigEndian)
            } else if platformID == 1 {
                decoded = String(data: slice, encoding: .macOSRoman)
            } else {
                decoded = nil
            }
            guard let decoded else { continue }
            if nameID == 6, decoded == psName {
                return UInt32(i)
            }
            if fallbackMatch == nil,
               (nameID >= 256 && decoded == psName)
                || ((nameID == 1 || nameID == 16) && decoded == familyCandidate)
            {
                fallbackMatch = UInt32(i)
            }
        }
    }
    return fallbackMatch
}

@_cdecl("obs_mac_cjk_font_path")
public func obs_mac_cjk_font_path(
    _ langKind: Int32,
    _ pathOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?,
    _ indexOut: UnsafeMutablePointer<UInt32>?
) -> Bool {
    if let pathOut {
        pathOut.pointee = nil
    }
    if let indexOut {
        indexOut.pointee = 0
    }

    let candidates: [String]
    switch langKind {
    case 0:
        candidates = ["Hiragino Sans", "Hiragino Kaku Gothic ProN"]
    case 1:
        candidates = ["PingFang SC", "STHeitiSC-Light", "Heiti SC"]
    case 2:
        candidates = ["PingFang TC", "STHeitiTC-Light", "Heiti TC"]
    default:
        return false
    }

    for candidate in candidates {
        let queryDesc = CTFontDescriptorCreateWithNameAndSize(candidate as CFString, 0.0)
        guard let matchedDesc = CTFontDescriptorCreateMatchingFontDescriptor(queryDesc, nil) else {
            continue
        }
        let font = CTFontCreateWithFontDescriptor(matchedDesc, 0.0, nil)
        let psName = CTFontCopyPostScriptName(font) as String
        guard let url = CTFontCopyAttribute(font, kCTFontURLAttribute) as? URL,
              url.isFileURL
        else {
            continue
        }
        let path = url.path
        guard !path.isEmpty else { continue }

        var faceIndex: UInt32 = 0
        if let ttcIndex = findTTCFaceIndex(url: url, psName: psName, familyCandidate: candidate) {
            faceIndex = ttcIndex
        } else if let descriptors = CTFontManagerCreateFontDescriptorsFromURL(url as CFURL) as? [CTFontDescriptor] {
            for (idx, desc) in descriptors.enumerated() {
                if let name = CTFontDescriptorCopyAttribute(desc, kCTFontNameAttribute) as? String,
                   name == psName
                {
                    faceIndex = UInt32(idx)
                    break
                }
            }
        }

        if let pathOut {
            pathOut.pointee = obsMacMakeCString(path)
        }
        if let indexOut {
            indexOut.pointee = faceIndex
        }
        return pathOut?.pointee != nil
    }
    return false
}
