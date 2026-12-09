import AVFoundation
import CoreAudio
import Foundation
import ScreenCaptureKit

public typealias ObsMacCameraCb = @convention(c) (
    UnsafeMutableRawPointer?,
    UnsafePointer<CChar>?,
    UnsafePointer<CChar>?
) -> Void

public typealias ObsMacMicDeviceCb = @convention(c) (
    UnsafeMutableRawPointer?,
    UnsafePointer<CChar>?,
    UnsafePointer<CChar>?
) -> Void

public typealias ObsMacAudioSamplesCb = @convention(c) (
    UnsafeMutableRawPointer?,
    UnsafePointer<Float>?,
    Int
) -> Void

public typealias ObsMacCameraOpenedCb = @convention(c) (
    UnsafeMutableRawPointer?
) -> Void

@_cdecl("obs_mac_list_cameras")
public func obs_mac_list_cameras(
    _ ctx: UnsafeMutableRawPointer?,
    _ cb: ObsMacCameraCb?
) {
    _ = (ctx, cb)
}

@_cdecl("obs_mac_list_mic_devices")
public func obs_mac_list_mic_devices(
    _ ctx: UnsafeMutableRawPointer?,
    _ cb: ObsMacMicDeviceCb?
) {
    _ = (ctx, cb)
}

@_cdecl("obs_mac_mic_start")
public func obs_mac_mic_start(
    _ deviceUid: UnsafePointer<CChar>?,
    _ ctx: UnsafeMutableRawPointer?,
    _ onSamples: ObsMacAudioSamplesCb?,
    _ onEnded: ObsMacStreamEndedCb?,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> UnsafeMutableRawPointer? {
    _ = (deviceUid, ctx, onSamples, onEnded)
    obsMacSetError(errOut, "Core Audio microphone capture is not implemented yet")
    return nil
}

@_cdecl("obs_mac_mic_stop")
public func obs_mac_mic_stop(_ handle: UnsafeMutableRawPointer?) {
    _ = handle
}

@_cdecl("obs_mac_mic_destroy")
public func obs_mac_mic_destroy(_ handle: UnsafeMutableRawPointer?) {
    _ = handle
}

@_cdecl("obs_mac_sc_audio_start")
public func obs_mac_sc_audio_start(
    _ mode: Int32,
    _ targetPid: UInt32,
    _ ctx: UnsafeMutableRawPointer?,
    _ onSamples: ObsMacAudioSamplesCb?,
    _ onEnded: ObsMacStreamEndedCb?,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> UnsafeMutableRawPointer? {
    _ = (mode, targetPid, ctx, onSamples, onEnded)
    obsMacSetError(errOut, "ScreenCaptureKit audio capture is not implemented yet")
    return nil
}

@_cdecl("obs_mac_sc_audio_stop")
public func obs_mac_sc_audio_stop(_ handle: UnsafeMutableRawPointer?) {
    _ = handle
}

@_cdecl("obs_mac_sc_audio_destroy")
public func obs_mac_sc_audio_destroy(_ handle: UnsafeMutableRawPointer?) {
    _ = handle
}

@_cdecl("obs_mac_camera_start")
public func obs_mac_camera_start(
    _ uniqueId: UnsafePointer<CChar>?,
    _ ctx: UnsafeMutableRawPointer?,
    _ onOpened: ObsMacCameraOpenedCb?,
    _ onFrame: ObsMacVideoFrameCb?,
    _ onEnded: ObsMacStreamEndedCb?,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> UnsafeMutableRawPointer? {
    _ = (uniqueId, ctx, onOpened, onFrame, onEnded)
    obsMacSetError(errOut, "AVFoundation camera capture is not implemented yet")
    return nil
}

@_cdecl("obs_mac_camera_stop")
public func obs_mac_camera_stop(_ handle: UnsafeMutableRawPointer?) {
    _ = handle
}

@_cdecl("obs_mac_camera_destroy")
public func obs_mac_camera_destroy(_ handle: UnsafeMutableRawPointer?) {
    _ = handle
}
