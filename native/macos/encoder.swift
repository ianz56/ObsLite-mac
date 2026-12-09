import AudioToolbox
import Foundation
import VideoToolbox

public typealias ObsMacVideoPacketCb = @convention(c) (
    UnsafeMutableRawPointer?,
    UnsafePointer<UInt8>?,
    Int,
    Int64,
    Int64,
    Bool,
    UnsafePointer<UInt8>?,
    Int
) -> Void

public typealias ObsMacAudioPacketCb = @convention(c) (
    UnsafeMutableRawPointer?,
    UnsafePointer<UInt8>?,
    Int,
    Int64,
    Int64
) -> Void

@_cdecl("obs_mac_vt_create")
public func obs_mac_vt_create(
    _ inW: UInt32,
    _ inH: UInt32,
    _ outW: UInt32,
    _ outH: UInt32,
    _ fps: UInt32,
    _ bitrate: UInt32,
    _ ctx: UnsafeMutableRawPointer?,
    _ onPacket: ObsMacVideoPacketCb?,
    _ encoderNameOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> UnsafeMutableRawPointer? {
    _ = (inW, inH, outW, outH, fps, bitrate, ctx, onPacket)
    if let encoderNameOut {
        encoderNameOut.pointee = nil
    }
    obsMacSetError(errOut, "VideoToolbox H.264 encoder is not implemented yet")
    return nil
}

@_cdecl("obs_mac_vt_encode_bgra")
public func obs_mac_vt_encode_bgra(
    _ handle: UnsafeMutableRawPointer?,
    _ bgra: UnsafePointer<UInt8>?,
    _ stride: Int,
    _ pts100ns: Int64,
    _ dur100ns: Int64,
    _ forceKey: Bool,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    _ = (handle, bgra, stride, pts100ns, dur100ns, forceKey)
    obsMacSetError(errOut, "VideoToolbox H.264 encoder is not implemented yet")
    return false
}

@_cdecl("obs_mac_vt_flush")
public func obs_mac_vt_flush(
    _ handle: UnsafeMutableRawPointer?,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    _ = handle
    obsMacSetError(errOut, "VideoToolbox H.264 encoder is not implemented yet")
    return false
}

@_cdecl("obs_mac_vt_destroy")
public func obs_mac_vt_destroy(_ handle: UnsafeMutableRawPointer?) {
    _ = handle
}

@_cdecl("obs_mac_aac_create")
public func obs_mac_aac_create(
    _ bitrate: UInt32,
    _ ctx: UnsafeMutableRawPointer?,
    _ onPacket: ObsMacAudioPacketCb?,
    _ magicCookieOut: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ magicCookieLenOut: UnsafeMutablePointer<Int>?,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> UnsafeMutableRawPointer? {
    _ = (bitrate, ctx, onPacket)
    if let magicCookieOut {
        magicCookieOut.pointee = nil
    }
    if let magicCookieLenOut {
        magicCookieLenOut.pointee = 0
    }
    obsMacSetError(errOut, "AudioToolbox AAC encoder is not implemented yet")
    return nil
}

@_cdecl("obs_mac_aac_encode_s16")
public func obs_mac_aac_encode_s16(
    _ handle: UnsafeMutableRawPointer?,
    _ pcmS16le: UnsafePointer<UInt8>?,
    _ byteLen: Int,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    _ = (handle, pcmS16le, byteLen)
    obsMacSetError(errOut, "AudioToolbox AAC encoder is not implemented yet")
    return false
}

@_cdecl("obs_mac_aac_flush")
public func obs_mac_aac_flush(
    _ handle: UnsafeMutableRawPointer?,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    _ = handle
    obsMacSetError(errOut, "AudioToolbox AAC encoder is not implemented yet")
    return false
}

@_cdecl("obs_mac_aac_destroy")
public func obs_mac_aac_destroy(_ handle: UnsafeMutableRawPointer?) {
    _ = handle
}
