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

@_cdecl("obs_mac_hotkeys_create")
public func obs_mac_hotkeys_create(
    _ ctx: UnsafeMutableRawPointer?,
    _ onEvent: ObsMacHotkeyEventCb?,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> UnsafeMutableRawPointer? {
    _ = (ctx, onEvent)
    obsMacSetError(errOut, "Carbon global hotkeys are not implemented yet")
    return nil
}

@_cdecl("obs_mac_hotkeys_register")
public func obs_mac_hotkeys_register(
    _ handle: UnsafeMutableRawPointer?,
    _ id: UInt32,
    _ keyCode: UInt32,
    _ carbonMods: UInt32
) -> Bool {
    _ = (handle, id, keyCode, carbonMods)
    return false
}

@_cdecl("obs_mac_hotkeys_unregister_all")
public func obs_mac_hotkeys_unregister_all(_ handle: UnsafeMutableRawPointer?) {
    _ = handle
}

@_cdecl("obs_mac_hotkeys_destroy")
public func obs_mac_hotkeys_destroy(_ handle: UnsafeMutableRawPointer?) {
    _ = handle
}

@_cdecl("obs_mac_window_exclude_from_capture")
public func obs_mac_window_exclude_from_capture(
    _ nsViewOrWindow: UnsafeMutableRawPointer?,
    _ exclude: Bool
) {
    _ = (nsViewOrWindow, exclude)
}

@_cdecl("obs_mac_set_dock_visible")
public func obs_mac_set_dock_visible(
    _ nsViewOrWindow: UnsafeMutableRawPointer?,
    _ visible: Bool
) {
    _ = (nsViewOrWindow, visible)
}

@_cdecl("obs_mac_activate_window")
public func obs_mac_activate_window(_ nsViewOrWindow: UnsafeMutableRawPointer?) {
    _ = nsViewOrWindow
}

@_cdecl("obs_mac_flash")
public func obs_mac_flash(_ text: UnsafePointer<CChar>?, _ on: Bool) {
    _ = (text, on)
}

@_cdecl("obs_mac_notify")
public func obs_mac_notify(_ text: UnsafePointer<CChar>?) {
    _ = text
}

@_cdecl("obs_mac_open_folder")
public func obs_mac_open_folder(_ path: UnsafePointer<CChar>?) {
    _ = path
}

@_cdecl("obs_mac_show_in_folder")
public func obs_mac_show_in_folder(_ path: UnsafePointer<CChar>?) {
    _ = path
}

@_cdecl("obs_mac_preferred_language")
public func obs_mac_preferred_language() -> UnsafeMutablePointer<CChar>? {
    nil
}

@_cdecl("obs_mac_cjk_font_path")
public func obs_mac_cjk_font_path(
    _ langKind: Int32,
    _ pathOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?,
    _ indexOut: UnsafeMutablePointer<UInt32>?
) -> Bool {
    _ = langKind
    if let pathOut {
        pathOut.pointee = nil
    }
    if let indexOut {
        indexOut.pointee = 0
    }
    return false
}
