import CoreGraphics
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

@_cdecl("obs_mac_list_displays")
public func obs_mac_list_displays(
    _ ctx: UnsafeMutableRawPointer?,
    _ cb: ObsMacDisplayCb?
) {
    _ = (ctx, cb)
}

@_cdecl("obs_mac_list_windows")
public func obs_mac_list_windows(
    _ ctx: UnsafeMutableRawPointer?,
    _ cb: ObsMacWindowCb?
) {
    _ = (ctx, cb)
}

@_cdecl("obs_mac_list_audio_apps")
public func obs_mac_list_audio_apps(
    _ ctx: UnsafeMutableRawPointer?,
    _ cb: ObsMacAudioAppCb?
) {
    _ = (ctx, cb)
}

@_cdecl("obs_mac_window_open")
public func obs_mac_window_open(_ windowId: UInt32) -> Bool {
    _ = windowId
    return false
}

@_cdecl("obs_mac_screen_permission_preflight")
public func obs_mac_screen_permission_preflight() -> Bool {
    CGPreflightScreenCaptureAccess()
}

@_cdecl("obs_mac_screen_permission_request")
public func obs_mac_screen_permission_request() -> Bool {
    CGRequestScreenCaptureAccess()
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
    _ = (displayId, windowId, fps, cursor, excludeSelf, ctx, onFrame, onEnded)
    obsMacSetError(errOut, "ScreenCaptureKit capture is not implemented yet")
    return nil
}

@_cdecl("obs_mac_sc_stop")
public func obs_mac_sc_stop(_ handle: UnsafeMutableRawPointer?) {
    _ = handle
}

@_cdecl("obs_mac_sc_destroy")
public func obs_mac_sc_destroy(_ handle: UnsafeMutableRawPointer?) {
    _ = handle
}
