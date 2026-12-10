import AVFoundation
import AudioToolbox
import CoreMedia
import CoreVideo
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

private let ticksPerSecond: Int32 = 10_000_000
private let aacSampleRate: Float64 = 48_000
private let aacChannels: UInt32 = 2
private let aacFrameSamples: Int64 = 1024
private let aacBytesPerFrame: Int = 4 // 2 channels * 16-bit S16LE
private let aacChunkBytes: Int = Int(aacFrameSamples) * aacBytesPerFrame // 4096
private let kAudioConverterNeedMoreInput: OSStatus = 0x6E65_6564 // 'need'

private struct OSStatusError: Error {
    let status: OSStatus
}

// MARK: - VideoToolbox H.264

private enum VTEncoderBackend: Int32 {
    case unknown = 0
    case hardware = 1
    case software = 2
}

private enum VTEncoderInitStatus: Int32 {
    case hardwareActive = 1
    case softwareActive = 2
    case unknownCapabilityActive = 3
    case hardwareInitFailedSoftwareFallbackActive = 4
    case hardwareUnavailable = 5
    case softwareFallbackFailed = 6
}

private final class VTEncoderState {
    let inW: UInt32
    let inH: UInt32
    let outW: UInt32
    let outH: UInt32
    let fps: UInt32
    let bitrate: UInt32
    let ctx: UnsafeMutableRawPointer?
    let onPacket: ObsMacVideoPacketCb

    var session: VTCompressionSession?
    var backend: VTEncoderBackend = .unknown
    var inPool: CVPixelBufferPool?
    var outPool: CVPixelBufferPool?
    var transferSession: VTPixelTransferSession?
    var lastEncodeBuffer: CVPixelBuffer?

    var firstFrameSent: Bool = false
    let lock = NSLock()
    var invalidated: Bool = false
    var hasEmittedPacket: Bool = false
    var callbackError: OSStatus = noErr

    init(
        inW: UInt32,
        inH: UInt32,
        outW: UInt32,
        outH: UInt32,
        fps: UInt32,
        bitrate: UInt32,
        ctx: UnsafeMutableRawPointer?,
        onPacket: @escaping ObsMacVideoPacketCb
    ) {
        self.inW = inW
        self.inH = inH
        self.outW = outW
        self.outH = outH
        self.fps = max(fps, 1)
        self.bitrate = bitrate
        self.ctx = ctx
        self.onPacket = onPacket
    }

    func createSession(requireHardware: Bool) -> Result<(VTCompressionSession, VTEncoderBackend), OSStatusError> {
        let spec: [CFString: Any]
        if requireHardware {
            spec = [
                kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder: kCFBooleanTrue as Any
            ]
        } else {
            spec = [
                kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder: kCFBooleanFalse as Any
            ]
        }

        let imageAttrs: [CFString: Any] = [
            kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_32BGRA,
            kCVPixelBufferWidthKey: Int(outW),
            kCVPixelBufferHeightKey: Int(outH),
            kCVPixelBufferIOSurfacePropertiesKey: [:] as CFDictionary,
        ]

        var created: VTCompressionSession?
        let refCon = Unmanaged.passUnretained(self).toOpaque()
        let status = VTCompressionSessionCreate(
            allocator: kCFAllocatorDefault,
            width: Int32(outW),
            height: Int32(outH),
            codecType: kCMVideoCodecType_H264,
            encoderSpecification: spec as CFDictionary,
            imageBufferAttributes: imageAttrs as CFDictionary,
            compressedDataAllocator: nil,
            outputCallback: vtCompressionOutputCallback,
            refcon: refCon,
            compressionSessionOut: &created
        )
        guard status == noErr, let session = created else {
            return .failure(OSStatusError(status: status != noErr ? status : kVTPropertyNotSupportedErr))
        }

        _ = VTSessionSetProperty(session, key: kVTCompressionPropertyKey_RealTime, value: kCFBooleanTrue)
        _ = VTSessionSetProperty(session, key: kVTCompressionPropertyKey_AllowFrameReordering, value: kCFBooleanFalse)
        if VTSessionSetProperty(
            session,
            key: kVTCompressionPropertyKey_ProfileLevel,
            value: kVTProfileLevel_H264_High_AutoLevel
        ) != noErr {
            _ = VTSessionSetProperty(
                session,
                key: kVTCompressionPropertyKey_ProfileLevel,
                value: kVTProfileLevel_H264_Main_AutoLevel
            )
        }
        _ = VTSessionSetProperty(session, key: kVTCompressionPropertyKey_ExpectedFrameRate, value: NSNumber(value: fps))
        _ = VTSessionSetProperty(session, key: kVTCompressionPropertyKey_MaxKeyFrameInterval, value: NSNumber(value: fps * 2))
        _ = VTSessionSetProperty(session, key: kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, value: NSNumber(value: 2.0))
        _ = VTSessionSetProperty(session, key: kVTCompressionPropertyKey_AverageBitRate, value: NSNumber(value: bitrate))

        let softCapBytesPerSec = max(Int64(bitrate) / 4, 250_000)
        let dataRateLimits: [NSNumber] = [NSNumber(value: softCapBytesPerSec), NSNumber(value: 1)]
        _ = VTSessionSetProperty(
            session,
            key: kVTCompressionPropertyKey_DataRateLimits,
            value: dataRateLimits as CFArray
        )

        // BT.709 color signalling
        _ = VTSessionSetProperty(
            session,
            key: kVTCompressionPropertyKey_ColorPrimaries,
            value: kCVImageBufferColorPrimaries_ITU_R_709_2
        )
        _ = VTSessionSetProperty(
            session,
            key: kVTCompressionPropertyKey_TransferFunction,
            value: kCVImageBufferTransferFunction_ITU_R_709_2
        )
        _ = VTSessionSetProperty(
            session,
            key: kVTCompressionPropertyKey_YCbCrMatrix,
            value: kCVImageBufferYCbCrMatrix_ITU_R_709_2
        )

        let prepStatus = VTCompressionSessionPrepareToEncodeFrames(session)
        if prepStatus != noErr {
            VTCompressionSessionInvalidate(session)
            return .failure(OSStatusError(status: prepStatus))
        }

        var usingHWRef: CFTypeRef?
        let hwStatus = VTSessionCopyProperty(
            session,
            key: kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder,
            allocator: kCFAllocatorDefault,
            valueOut: &usingHWRef
        )
        let actualBackend: VTEncoderBackend
        if hwStatus == noErr, let cfVal = usingHWRef, CFGetTypeID(cfVal) == CFBooleanGetTypeID() {
            actualBackend = CFBooleanGetValue((cfVal as! CFBoolean)) ? .hardware : .software
        } else if !requireHardware {
            actualBackend = .software
        } else {
            // Do not infer hardware acceleration solely from session creation succeeding.
            actualBackend = .unknown
        }

        return .success((session, actualBackend))
    }

    func createPixelBufferPool(width: UInt32, height: UInt32) -> CVPixelBufferPool? {
        let poolAttrs: [CFString: Any] = [
            kCVPixelBufferPoolMinimumBufferCountKey: 4,
        ]
        let pbAttrs: [CFString: Any] = [
            kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_32BGRA,
            kCVPixelBufferWidthKey: Int(width),
            kCVPixelBufferHeightKey: Int(height),
            kCVPixelBufferIOSurfacePropertiesKey: [:] as CFDictionary,
            kCVPixelBufferCGImageCompatibilityKey: kCFBooleanTrue as Any,
            kCVPixelBufferCGBitmapContextCompatibilityKey: kCFBooleanTrue as Any,
        ]
        var pool: CVPixelBufferPool?
        let status = CVPixelBufferPoolCreate(
            kCFAllocatorDefault,
            poolAttrs as CFDictionary,
            pbAttrs as CFDictionary,
            &pool
        )
        return status == kCVReturnSuccess ? pool : nil
    }

    func fallbackToSoftware() -> Bool {
        lastEncodeBuffer = nil
        if let oldSession = session {
            VTCompressionSessionCompleteFrames(oldSession, untilPresentationTimeStamp: .invalid)
            VTCompressionSessionInvalidate(oldSession)
            session = nil
        }
        lock.lock()
        callbackError = noErr
        lock.unlock()

        switch createSession(requireHardware: false) {
        case .success(let (swSession, actualBackend)):
            session = swSession
            backend = actualBackend
            return true
        case .failure:
            return false
        }
    }

    func handleOutput(status: OSStatus, sampleBuffer: CMSampleBuffer?) {
        lock.lock()
        let isInvalidated = invalidated
        lock.unlock()
        if isInvalidated {
            return
        }

        var delivered = false
        defer {
            if !delivered {
                lock.lock()
                let stillValid = !invalidated
                lock.unlock()
                if stillValid {
                    onPacket(ctx, nil, 0, 0, 0, false, nil, 0)
                }
            }
        }

        if status != noErr {
            lock.lock()
            callbackError = status
            lock.unlock()
            return
        }

        guard let sampleBuffer, CMSampleBufferDataIsReady(sampleBuffer) else {
            return
        }

        let pts = CMSampleBufferGetPresentationTimeStamp(sampleBuffer)
        let dur = CMSampleBufferGetDuration(sampleBuffer)
        let pts100ns = CMTimeConvertScale(pts, timescale: ticksPerSecond, method: .default).value
        let dur100ns: Int64
        if dur.isValid && !dur.isIndefinite && dur.value > 0 {
            dur100ns = CMTimeConvertScale(dur, timescale: ticksPerSecond, method: .default).value
        } else {
            dur100ns = Int64(ticksPerSecond) / Int64(fps)
        }

        var isKey = true
        if let attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, createIfNecessary: false) as? [[CFString: Any]],
           let first = attachments.first,
           let notSync = first[kCMSampleAttachmentKey_NotSync] as? Bool {
            isKey = !notSync
        }

        var avccData: Data?
        if isKey, let formatDesc = CMSampleBufferGetFormatDescription(sampleBuffer) {
            if let atoms = CMFormatDescriptionGetExtension(
                formatDesc,
                extensionKey: kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms
            ) as? NSDictionary,
               let avcc = atoms["avcC"] as? Data {
                avccData = avcc
            }
        }

        guard let dataBuffer = CMSampleBufferGetDataBuffer(sampleBuffer) else {
            return
        }

        var lengthAtOffset: Int = 0
        var totalLength: Int = 0
        var rawPointer: UnsafeMutablePointer<CChar>?
        if CMBlockBufferGetDataPointer(
            dataBuffer,
            atOffset: 0,
            lengthAtOffsetOut: &lengthAtOffset,
            totalLengthOut: &totalLength,
            dataPointerOut: &rawPointer
        ) == kCMBlockBufferNoErr,
           let ptr = rawPointer,
           lengthAtOffset == totalLength,
           totalLength > 0 {
            let u8Ptr = UnsafeRawPointer(ptr).assumingMemoryBound(to: UInt8.self)
            delivered = true
            emitPacket(dataPtr: u8Ptr, len: totalLength, pts100ns: pts100ns, dur100ns: dur100ns, isKey: isKey, avccData: avccData)
            return
        }

        let len = CMBlockBufferGetDataLength(dataBuffer)
        guard len > 0 else { return }
        var contiguous = [UInt8](repeating: 0, count: len)
        let copyStatus = contiguous.withUnsafeMutableBytes { buf -> OSStatus in
            guard let dst = buf.baseAddress else { return -1 }
            return CMBlockBufferCopyDataBytes(dataBuffer, atOffset: 0, dataLength: len, destination: dst)
        }
        guard copyStatus == kCMBlockBufferNoErr else { return }
        contiguous.withUnsafeBufferPointer { buf in
            guard let base = buf.baseAddress else { return }
            delivered = true
            emitPacket(dataPtr: base, len: len, pts100ns: pts100ns, dur100ns: dur100ns, isKey: isKey, avccData: avccData)
        }
    }

    private func emitPacket(
        dataPtr: UnsafePointer<UInt8>,
        len: Int,
        pts100ns: Int64,
        dur100ns: Int64,
        isKey: Bool,
        avccData: Data?
    ) {
        lock.lock()
        if invalidated {
            lock.unlock()
            return
        }
        hasEmittedPacket = true
        lock.unlock()

        if let avccData, !avccData.isEmpty {
            avccData.withUnsafeBytes { avccRaw in
                let avccPtr = avccRaw.bindMemory(to: UInt8.self).baseAddress
                onPacket(ctx, dataPtr, len, pts100ns, dur100ns, isKey, avccPtr, avccData.count)
            }
        } else {
            onPacket(ctx, dataPtr, len, pts100ns, dur100ns, isKey, nil, 0)
        }
    }
}

private let vtCompressionOutputCallback: VTCompressionOutputCallback = {
    outputCallbackRefCon,
    _,
    status,
    _,
    sampleBuffer in
    guard let outputCallbackRefCon else { return }
    let state = Unmanaged<VTEncoderState>.fromOpaque(outputCallbackRefCon).takeUnretainedValue()
    state.handleOutput(status: status, sampleBuffer: sampleBuffer)
}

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
    obs_mac_vt_create_with_mode(
        inW,
        inH,
        outW,
        outH,
        fps,
        bitrate,
        0,
        ctx,
        onPacket,
        nil,
        encoderNameOut,
        errOut
    )
}

@_cdecl("obs_mac_vt_create_with_mode")
public func obs_mac_vt_create_with_mode(
    _ inW: UInt32,
    _ inH: UInt32,
    _ outW: UInt32,
    _ outH: UInt32,
    _ fps: UInt32,
    _ bitrate: UInt32,
    _ mode: Int32, /* 0=Auto, 1=ForceHardwareOnly, 2=ForceSoftwareOnly, 3=SimulateHwInitFail, 4=SimulateBothInitFail */
    _ ctx: UnsafeMutableRawPointer?,
    _ onPacket: ObsMacVideoPacketCb?,
    _ statusOut: UnsafeMutablePointer<Int32>?,
    _ encoderNameOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> UnsafeMutableRawPointer? {
    if let encoderNameOut {
        encoderNameOut.pointee = nil
    }
    if let statusOut {
        statusOut.pointee = 0
    }
    guard let onPacket else {
        obsMacSetError(errOut, "VideoToolbox output callback is null")
        return nil
    }
    guard inW > 0, inH > 0, outW > 0, outH > 0 else {
        obsMacSetError(errOut, "Invalid video encoder dimensions \(inW)x\(inH) -> \(outW)x\(outH)")
        return nil
    }

    let state = VTEncoderState(
        inW: inW,
        inH: inH,
        outW: outW,
        outH: outH,
        fps: fps,
        bitrate: bitrate,
        ctx: ctx,
        onPacket: onPacket
    )

    let sessionResult: Result<(VTCompressionSession, VTEncoderBackend), OSStatusError>
    var initStatus: VTEncoderInitStatus

    switch mode {
    case 1: // ForceHardwareOnly
        switch state.createSession(requireHardware: true) {
        case .success(let pair):
            sessionResult = .success(pair)
            initStatus = pair.1 == .hardware ? .hardwareActive : (pair.1 == .software ? .softwareActive : .unknownCapabilityActive)
        case .failure(let err):
            statusOut?.pointee = VTEncoderInitStatus.hardwareUnavailable.rawValue
            obsMacSetError(errOut, "Hardware VideoToolbox encoder unavailable (OSStatus \(err.status))")
            return nil
        }
    case 2: // ForceSoftwareOnly
        sessionResult = state.createSession(requireHardware: false)
        initStatus = .softwareActive
    case 3: // SimulateHwInitFail -> exercise software fallback path
        switch state.createSession(requireHardware: false) {
        case .success(let pair):
            sessionResult = .success(pair)
            initStatus = .hardwareInitFailedSoftwareFallbackActive
        case .failure(let err):
            statusOut?.pointee = VTEncoderInitStatus.softwareFallbackFailed.rawValue
            obsMacSetError(errOut, "Software VideoToolbox fallback failed after simulated HW failure (OSStatus \(err.status))")
            return nil
        }
    case 4: // SimulateBothInitFail
        statusOut?.pointee = VTEncoderInitStatus.softwareFallbackFailed.rawValue
        obsMacSetError(errOut, "Simulated hardware and software VideoToolbox initialization failure")
        return nil
    default: // Auto (HW preferred -> SW fallback)
        switch state.createSession(requireHardware: true) {
        case .success(let pair):
            sessionResult = .success(pair)
            switch pair.1 {
            case .hardware:
                initStatus = .hardwareActive
            case .software:
                initStatus = .softwareActive
            case .unknown:
                initStatus = .unknownCapabilityActive
            }
        case .failure:
            switch state.createSession(requireHardware: false) {
            case .success(let pair):
                sessionResult = .success(pair)
                initStatus = .hardwareInitFailedSoftwareFallbackActive
            case .failure(let err):
                statusOut?.pointee = VTEncoderInitStatus.softwareFallbackFailed.rawValue
                obsMacSetError(errOut, "VTCompressionSessionCreate failed on both HW and SW fallback (OSStatus \(err.status))")
                return nil
            }
        }
    }

    switch sessionResult {
    case .success(let (session, actualBackend)):
        state.session = session
        state.backend = actualBackend
    case .failure(let err):
        statusOut?.pointee = VTEncoderInitStatus.softwareFallbackFailed.rawValue
        obsMacSetError(errOut, "VTCompressionSessionCreate failed (OSStatus \(err.status))")
        return nil
    }

    guard let inPool = state.createPixelBufferPool(width: inW, height: inH) else {
        if let s = state.session {
            VTCompressionSessionInvalidate(s)
        }
        obsMacSetError(errOut, "Failed to create input CVPixelBufferPool")
        return nil
    }
    state.inPool = inPool

    if inW != outW || inH != outH {
        var xfer: VTPixelTransferSession?
        let xferStatus = VTPixelTransferSessionCreate(allocator: kCFAllocatorDefault, pixelTransferSessionOut: &xfer)
        guard xferStatus == noErr, let xfer, let outPool = state.createPixelBufferPool(width: outW, height: outH) else {
            if let xfer {
                VTPixelTransferSessionInvalidate(xfer)
            }
            if let s = state.session {
                VTCompressionSessionInvalidate(s)
            }
            obsMacSetError(errOut, "Failed to initialize VideoToolbox scaler (\(xferStatus))")
            return nil
        }
        state.transferSession = xfer
        state.outPool = outPool
    }

    statusOut?.pointee = initStatus.rawValue
    if let encoderNameOut {
        let name: String
        switch state.backend {
        case .hardware:
            name = "VideoToolbox H.264 (Hardware)"
        case .software:
            name = "VideoToolbox H.264 (Software)"
        case .unknown:
            name = "VideoToolbox H.264 (Unknown)"
        }
        encoderNameOut.pointee = obsMacMakeCString(name)
    }

    return Unmanaged.passRetained(state).toOpaque()
}

@_cdecl("obs_mac_vt_backend_status")
public func obs_mac_vt_backend_status(_ handle: UnsafeMutableRawPointer?) -> Int32 {
    guard let handle else { return VTEncoderBackend.unknown.rawValue }
    let state = Unmanaged<VTEncoderState>.fromOpaque(handle).takeUnretainedValue()
    return state.backend.rawValue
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
    guard let handle, let bgra else {
        obsMacSetError(errOut, "Invalid VideoToolbox encode arguments")
        return false
    }
    let state = Unmanaged<VTEncoderState>.fromOpaque(handle).takeUnretainedValue()
    guard let inPool = state.inPool else {
        obsMacSetError(errOut, "VideoToolbox encoder has no pixel buffer pool")
        return false
    }

    let minRowBytes = Int(state.inW) * 4
    guard stride >= minRowBytes else {
        obsMacSetError(errOut, "Invalid BGRA stride \(stride) for width \(state.inW)")
        return false
    }

    state.lock.lock()
    let prevCbErr = state.callbackError
    let emitted = state.hasEmittedPacket
    state.lock.unlock()

    if prevCbErr != noErr {
        if !emitted && state.backend != .software && state.fallbackToSoftware() {
            // Transparently recovered from async first-frame HW failure.
        } else {
            let role = state.backend == .hardware ? "hardware encoder" : "encoder"
            obsMacSetError(errOut, "VideoToolbox \(role) failed during recording (OSStatus \(prevCbErr))")
            return false
        }
    }

    var srcPB: CVPixelBuffer?
    let poolStatus = CVPixelBufferPoolCreatePixelBuffer(kCFAllocatorDefault, inPool, &srcPB)
    guard poolStatus == kCVReturnSuccess, let srcBuffer = srcPB else {
        obsMacSetError(errOut, "CVPixelBufferPoolCreatePixelBuffer failed (\(poolStatus))")
        return false
    }

    CVPixelBufferLockBaseAddress(srcBuffer, [])
    if let base = CVPixelBufferGetBaseAddress(srcBuffer) {
        let dstStride = CVPixelBufferGetBytesPerRow(srcBuffer)
        let dstPtr = base.assumingMemoryBound(to: UInt8.self)
        if dstStride == stride && dstStride == minRowBytes {
            memcpy(dstPtr, bgra, Int(state.inH) * minRowBytes)
        } else {
            for y in 0..<Int(state.inH) {
                memcpy(dstPtr.advanced(by: y * dstStride), bgra.advanced(by: y * stride), minRowBytes)
            }
        }
    }
    CVPixelBufferUnlockBaseAddress(srcBuffer, [])

    let encodeBuffer: CVPixelBuffer
    if let xfer = state.transferSession, let outPool = state.outPool {
        var dstPB: CVPixelBuffer?
        let outPoolStatus = CVPixelBufferPoolCreatePixelBuffer(kCFAllocatorDefault, outPool, &dstPB)
        guard outPoolStatus == kCVReturnSuccess, let dstBuffer = dstPB else {
            obsMacSetError(errOut, "CVPixelBufferPoolCreatePixelBuffer (scaled) failed (\(outPoolStatus))")
            return false
        }
        let xferStatus = VTPixelTransferSessionTransferImage(xfer, from: srcBuffer, to: dstBuffer)
        guard xferStatus == noErr else {
            obsMacSetError(errOut, "VTPixelTransferSessionTransferImage failed (\(xferStatus))")
            return false
        }
        encodeBuffer = dstBuffer
    } else {
        encodeBuffer = srcBuffer
    }

    return encodePixelBuffer(
        state,
        encodeBuffer,
        pts100ns: pts100ns,
        dur100ns: dur100ns,
        forceKey: forceKey,
        errOut: errOut
    )
}

@_cdecl("obs_mac_vt_repeat_last")
public func obs_mac_vt_repeat_last(
    _ handle: UnsafeMutableRawPointer?,
    _ pts100ns: Int64,
    _ dur100ns: Int64,
    _ forceKey: Bool,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    guard let handle else {
        obsMacSetError(errOut, "Invalid VideoToolbox repeat arguments")
        return false
    }
    let state = Unmanaged<VTEncoderState>.fromOpaque(handle).takeUnretainedValue()
    guard let encodeBuffer = state.lastEncodeBuffer else {
        obsMacSetError(errOut, "VideoToolbox repeat requested before first encoded frame")
        return false
    }
    return encodePixelBuffer(
        state,
        encodeBuffer,
        pts100ns: pts100ns,
        dur100ns: dur100ns,
        forceKey: forceKey,
        errOut: errOut
    )
}

private func encodePixelBuffer(
    _ state: VTEncoderState,
    _ encodeBuffer: CVPixelBuffer,
    pts100ns: Int64,
    dur100ns: Int64,
    forceKey: Bool,
    errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    state.lock.lock()
    let prevCbErr = state.callbackError
    let emitted = state.hasEmittedPacket
    state.lock.unlock()

    if prevCbErr != noErr {
        if !emitted && state.backend != .software && state.fallbackToSoftware() {
            // Transparently recovered from async first-frame HW failure.
        } else {
            let role = state.backend == .hardware ? "hardware encoder" : "encoder"
            obsMacSetError(errOut, "VideoToolbox \(role) failed during recording (OSStatus \(prevCbErr))")
            return false
        }
    }

    guard var session = state.session else {
        obsMacSetError(errOut, "VideoToolbox compression session is missing")
        return false
    }

    let pts = CMTime(value: pts100ns, timescale: ticksPerSecond)
    let dur = CMTime(value: dur100ns, timescale: ticksPerSecond)
    let frameProps: CFDictionary? = forceKey
        ? ([kVTEncodeFrameOptionKey_ForceKeyFrame: kCFBooleanTrue as Any] as CFDictionary)
        : nil
    var infoFlags = VTEncodeInfoFlags()

    var encodeStatus = VTCompressionSessionEncodeFrame(
        session,
        imageBuffer: encodeBuffer,
        presentationTimeStamp: pts,
        duration: dur,
        frameProperties: frameProps,
        sourceFrameRefcon: nil,
        infoFlagsOut: &infoFlags
    )

    if encodeStatus != noErr && !state.firstFrameSent && state.backend != .software {
        if state.fallbackToSoftware(), let swSession = state.session {
            session = swSession
            encodeStatus = VTCompressionSessionEncodeFrame(
                session,
                imageBuffer: encodeBuffer,
                presentationTimeStamp: pts,
                duration: dur,
                frameProperties: frameProps,
                sourceFrameRefcon: nil,
                infoFlagsOut: &infoFlags
            )
        }
    }

    state.firstFrameSent = true

    if encodeStatus != noErr {
        obsMacSetError(errOut, "VTCompressionSessionEncodeFrame failed (OSStatus \(encodeStatus))")
        return false
    }
    state.lastEncodeBuffer = encodeBuffer
    return true
}

@_cdecl("obs_mac_vt_flush")
public func obs_mac_vt_flush(
    _ handle: UnsafeMutableRawPointer?,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    guard let handle else {
        obsMacSetError(errOut, "Invalid VideoToolbox handle")
        return false
    }
    let state = Unmanaged<VTEncoderState>.fromOpaque(handle).takeUnretainedValue()
    guard let session = state.session else {
        obsMacSetError(errOut, "VideoToolbox compression session is missing")
        return false
    }
    let status = VTCompressionSessionCompleteFrames(session, untilPresentationTimeStamp: .invalid)
    if status != noErr {
        obsMacSetError(errOut, "VTCompressionSessionCompleteFrames failed (OSStatus \(status))")
        return false
    }
    state.lock.lock()
    let cbErr = state.callbackError
    state.lock.unlock()
    if cbErr != noErr {
        obsMacSetError(errOut, "VideoToolbox encode callback failed (OSStatus \(cbErr))")
        return false
    }
    return true
}

@_cdecl("obs_mac_vt_destroy")
public func obs_mac_vt_destroy(_ handle: UnsafeMutableRawPointer?) {
    guard let handle else { return }
    let unmanaged = Unmanaged<VTEncoderState>.fromOpaque(handle)
    let state = unmanaged.takeUnretainedValue()

    state.lock.lock()
    state.invalidated = true
    state.lock.unlock()

    if let session = state.session {
        VTCompressionSessionCompleteFrames(session, untilPresentationTimeStamp: .invalid)
        VTCompressionSessionInvalidate(session)
        state.session = nil
    }
    if let xfer = state.transferSession {
        VTPixelTransferSessionInvalidate(xfer)
        state.transferSession = nil
    }
    state.lastEncodeBuffer = nil
    state.inPool = nil
    state.outPool = nil

    unmanaged.release()
}

// MARK: - AudioToolbox AAC-LC

private final class AACEncoderState {
    let converter: AudioConverterRef
    let ctx: UnsafeMutableRawPointer?
    let onPacket: ObsMacAudioPacketCb
    let maxOutputPacketSize: Int

    var pendingPcm: [UInt8] = []
    var samplesEmitted: Int64 = 0

    // Per-encode-call state accessed from audioConverterInputProc on the caller thread
    var inputSliceStart: Int = 0
    var inputSliceEnd: Int = 0
    var isFlushing: Bool = false
    var scratchInputPtr: UnsafeMutableRawPointer?
    var scratchInputCap: Int = 0
    var outputBuffer: [UInt8]

    init(
        converter: AudioConverterRef,
        maxOutputPacketSize: Int,
        ctx: UnsafeMutableRawPointer?,
        onPacket: @escaping ObsMacAudioPacketCb
    ) {
        self.converter = converter
        self.maxOutputPacketSize = max(maxOutputPacketSize, 1024)
        self.ctx = ctx
        self.onPacket = onPacket
        self.outputBuffer = [UInt8](repeating: 0, count: self.maxOutputPacketSize)
    }

    deinit {
        scratchInputPtr?.deallocate()
    }

    func encodeAvailable(flushing: Bool) -> OSStatus {
        self.isFlushing = flushing
        let wholeBytes = (pendingPcm.count / aacChunkBytes) * aacChunkBytes
        if wholeBytes == 0 && !flushing {
            return noErr
        }

        if wholeBytes > 0 {
            if scratchInputPtr == nil || scratchInputCap < wholeBytes {
                scratchInputPtr?.deallocate()
                scratchInputPtr = UnsafeMutableRawPointer.allocate(byteCount: wholeBytes, alignment: 16)
                scratchInputCap = wholeBytes
            }
            if let dst = scratchInputPtr {
                pendingPcm.withUnsafeBytes { raw in
                    if let src = raw.baseAddress {
                        memcpy(dst, src, wholeBytes)
                    }
                }
            }
            pendingPcm.removeFirst(wholeBytes)
            inputSliceStart = 0
            inputSliceEnd = wholeBytes
        } else {
            inputSliceStart = 0
            inputSliceEnd = 0
        }

        let selfPtr = Unmanaged.passUnretained(self).toOpaque()
        while true {
            var ioOutputPacketCount: UInt32 = 1
            var packetDesc = AudioStreamPacketDescription()

            let status = outputBuffer.withUnsafeMutableBytes { outRaw -> OSStatus in
                guard let outBase = outRaw.baseAddress else { return kAudioConverterErr_UnspecifiedError }
                var outBufferList = AudioBufferList(
                    mNumberBuffers: 1,
                    mBuffers: AudioBuffer(
                        mNumberChannels: aacChannels,
                        mDataByteSize: UInt32(maxOutputPacketSize),
                        mData: outBase
                    )
                )
                return AudioConverterFillComplexBuffer(
                    converter,
                    aacInputDataProc,
                    selfPtr,
                    &ioOutputPacketCount,
                    &outBufferList,
                    &packetDesc
                )
            }

            if ioOutputPacketCount > 0 && (status == noErr || status == kAudioConverterNeedMoreInput) {
                let dataOffset = Int(packetDesc.mStartOffset)
                let dataSize = Int(packetDesc.mDataByteSize)
                if dataSize > 0 && dataOffset >= 0 && dataOffset + dataSize <= maxOutputPacketSize {
                    let pts100ns = samplesEmitted * Int64(ticksPerSecond) / Int64(aacSampleRate)
                    let dur100ns = aacFrameSamples * Int64(ticksPerSecond) / Int64(aacSampleRate)
                    samplesEmitted += aacFrameSamples
                    outputBuffer.withUnsafeBufferPointer { buf in
                        if let base = buf.baseAddress {
                            onPacket(ctx, base.advanced(by: dataOffset), dataSize, pts100ns, dur100ns)
                        }
                    }
                }
                if flushing && status == noErr && inputSliceStart >= inputSliceEnd {
                    continue
                }
                if !flushing && status == kAudioConverterNeedMoreInput {
                    break
                }
                continue
            }

            if status == kAudioConverterNeedMoreInput && ioOutputPacketCount == 0 {
                break
            }
            if status == noErr && ioOutputPacketCount == 0 {
                break
            }
            return status
        }

        return noErr
    }
}

private let aacInputDataProc: AudioConverterComplexInputDataProc = {
    _,
    ioNumberDataPackets,
    ioData,
    outDataPacketDescription,
    inUserData in
    guard let inUserData else {
        ioNumberDataPackets.pointee = 0
        return kAudioConverterErr_UnspecifiedError
    }
    let state = Unmanaged<AACEncoderState>.fromOpaque(inUserData).takeUnretainedValue()
    if let outDataPacketDescription {
        outDataPacketDescription.pointee = nil
    }

    let remaining = state.inputSliceEnd - state.inputSliceStart
    if remaining <= 0 {
        ioNumberDataPackets.pointee = 0
        ioData.pointee.mNumberBuffers = 1
        ioData.pointee.mBuffers.mDataByteSize = 0
        ioData.pointee.mBuffers.mData = nil
        return state.isFlushing ? noErr : kAudioConverterNeedMoreInput
    }

    let maxFrames = Int(ioNumberDataPackets.pointee)
    let availableFrames = remaining / aacBytesPerFrame
    let framesToGive = min(maxFrames, availableFrames)
    let bytesToGive = framesToGive * aacBytesPerFrame
    let offset = state.inputSliceStart
    state.inputSliceStart += bytesToGive

    ioNumberDataPackets.pointee = UInt32(framesToGive)
    ioData.pointee.mNumberBuffers = 1
    ioData.pointee.mBuffers.mNumberChannels = aacChannels
    ioData.pointee.mBuffers.mDataByteSize = UInt32(bytesToGive)
    if let base = state.scratchInputPtr {
        ioData.pointee.mBuffers.mData = base.advanced(by: offset)
    } else {
        ioData.pointee.mBuffers.mData = nil
    }
    return noErr
}

private func parseDescriptorLength(_ data: [UInt8], offset: inout Int) -> Int? {
    var length = 0
    for _ in 0..<4 {
        guard offset < data.count else { return nil }
        let b = Int(data[offset])
        offset += 1
        length = (length << 7) | (b & 0x7F)
        if (b & 0x80) == 0 {
            return length
        }
    }
    return length
}

private func extractAudioSpecificConfig(from cookie: [UInt8]) -> [UInt8] {
    let fallback: [UInt8] = [0x11, 0x90] // 48 kHz stereo AAC-LC
    if cookie.isEmpty {
        return fallback
    }
    if cookie.count == 2 {
        return cookie
    }

    // Walk ISO 14496-1 ES_Descriptor (tag 0x03) -> DecoderConfig (0x04) -> DecoderSpecificInfo (0x05).
    var i = 0
    while i < cookie.count {
        let tag = cookie[i]
        var pos = i + 1
        guard let len = parseDescriptorLength(cookie, offset: &pos), pos + len <= cookie.count else {
            break
        }
        if tag == 0x05 && len > 0 {
            return Array(cookie[pos..<(pos + len)])
        } else if tag == 0x03 {
            // Skip ES_ID (2B) + flags (1B) + optional fields inside ES_Descriptor
            var inner = pos
            guard inner + 3 <= pos + len else { break }
            let flags = cookie[inner + 2]
            inner += 3
            if (flags & 0x80) != 0 { inner += 2 } // streamDependenceFlag
            if (flags & 0x40) != 0 { // URL_Flag
                guard inner < pos + len else { break }
                inner += 1 + Int(cookie[inner])
            }
            if (flags & 0x20) != 0 { inner += 2 } // OCRstreamFlag
            i = inner
            continue
        } else if tag == 0x04 {
            // Skip 13 fixed bytes of DecoderConfigDescriptor
            guard pos + 13 <= pos + len else { break }
            i = pos + 13
            continue
        } else {
            i = pos + len
        }
    }

    return fallback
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
    if let magicCookieOut {
        magicCookieOut.pointee = nil
    }
    if let magicCookieLenOut {
        magicCookieLenOut.pointee = 0
    }
    guard let onPacket else {
        obsMacSetError(errOut, "AudioToolbox output callback is null")
        return nil
    }

    var inDesc = AudioStreamBasicDescription(
        mSampleRate: aacSampleRate,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kLinearPCMFormatFlagIsSignedInteger | kLinearPCMFormatFlagIsPacked,
        mBytesPerPacket: UInt32(aacBytesPerFrame),
        mFramesPerPacket: 1,
        mBytesPerFrame: UInt32(aacBytesPerFrame),
        mChannelsPerFrame: aacChannels,
        mBitsPerChannel: 16,
        mReserved: 0
    )

    var outDesc = AudioStreamBasicDescription(
        mSampleRate: aacSampleRate,
        mFormatID: kAudioFormatMPEG4AAC,
        mFormatFlags: UInt32(MPEG4ObjectID.AAC_LC.rawValue),
        mBytesPerPacket: 0,
        mFramesPerPacket: UInt32(aacFrameSamples),
        mBytesPerFrame: 0,
        mChannelsPerFrame: aacChannels,
        mBitsPerChannel: 0,
        mReserved: 0
    )

    var converterRef: AudioConverterRef?
    let createStatus = AudioConverterNew(&inDesc, &outDesc, &converterRef)
    guard createStatus == noErr, let converter = converterRef else {
        obsMacSetError(errOut, "AudioConverterNew failed (OSStatus \(createStatus))")
        return nil
    }

    var targetBitrate = bitrate > 0 ? bitrate : 192_000
    _ = AudioConverterSetProperty(
        converter,
        kAudioConverterEncodeBitRate,
        UInt32(MemoryLayout<UInt32>.size),
        &targetBitrate
    )

    var maxOutSize: UInt32 = 4096
    var propSize = UInt32(MemoryLayout<UInt32>.size)
    _ = AudioConverterGetProperty(
        converter,
        kAudioConverterPropertyMaximumOutputPacketSize,
        &propSize,
        &maxOutSize
    )

    var cookieSize: UInt32 = 0
    var asc: [UInt8] = [0x11, 0x90]
    if AudioConverterGetPropertyInfo(converter, kAudioConverterCompressionMagicCookie, &cookieSize, nil) == noErr,
       cookieSize > 0 {
        var cookie = [UInt8](repeating: 0, count: Int(cookieSize))
        if AudioConverterGetProperty(converter, kAudioConverterCompressionMagicCookie, &cookieSize, &cookie) == noErr {
            asc = extractAudioSpecificConfig(from: cookie)
        }
    }

    if let magicCookieOut, let magicCookieLenOut {
        if let rawMem = malloc(asc.count) {
            asc.withUnsafeBytes { buf in
                if let src = buf.baseAddress {
                    memcpy(rawMem, src, asc.count)
                }
            }
            magicCookieOut.pointee = rawMem.assumingMemoryBound(to: UInt8.self)
            magicCookieLenOut.pointee = asc.count
        }
    }

    let state = AACEncoderState(
        converter: converter,
        maxOutputPacketSize: Int(maxOutSize),
        ctx: ctx,
        onPacket: onPacket
    )
    return Unmanaged.passRetained(state).toOpaque()
}

@_cdecl("obs_mac_aac_encode_s16")
public func obs_mac_aac_encode_s16(
    _ handle: UnsafeMutableRawPointer?,
    _ pcmS16le: UnsafePointer<UInt8>?,
    _ byteLen: Int,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    guard let handle else {
        obsMacSetError(errOut, "Invalid AudioToolbox handle")
        return false
    }
    if byteLen == 0 {
        return true
    }
    guard let pcmS16le, byteLen > 0 else {
        obsMacSetError(errOut, "Invalid AudioToolbox PCM input")
        return false
    }

    let state = Unmanaged<AACEncoderState>.fromOpaque(handle).takeUnretainedValue()
    let slice = UnsafeBufferPointer(start: pcmS16le, count: byteLen)
    state.pendingPcm.append(contentsOf: slice)

    let status = state.encodeAvailable(flushing: false)
    if status != noErr {
        obsMacSetError(errOut, "AudioConverterFillComplexBuffer failed (OSStatus \(status))")
        return false
    }
    return true
}

@_cdecl("obs_mac_aac_flush")
public func obs_mac_aac_flush(
    _ handle: UnsafeMutableRawPointer?,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    guard let handle else {
        obsMacSetError(errOut, "Invalid AudioToolbox handle")
        return false
    }
    let state = Unmanaged<AACEncoderState>.fromOpaque(handle).takeUnretainedValue()

    let aligned = state.pendingPcm.count - (state.pendingPcm.count % aacBytesPerFrame)
    if aligned < state.pendingPcm.count {
        state.pendingPcm.removeLast(state.pendingPcm.count - aligned)
    }
    if !state.pendingPcm.isEmpty {
        let remainder = state.pendingPcm.count % aacChunkBytes
        if remainder != 0 {
            state.pendingPcm.append(contentsOf: repeatElement(UInt8(0), count: aacChunkBytes - remainder))
        }
    }

    let status = state.encodeAvailable(flushing: true)
    if status != noErr {
        obsMacSetError(errOut, "AudioConverterFillComplexBuffer flush failed (OSStatus \(status))")
        return false
    }
    return true
}

@_cdecl("obs_mac_aac_destroy")
public func obs_mac_aac_destroy(_ handle: UnsafeMutableRawPointer?) {
    guard let handle else { return }
    let unmanaged = Unmanaged<AACEncoderState>.fromOpaque(handle)
    let state = unmanaged.takeUnretainedValue()
    AudioConverterDispose(state.converter)
    unmanaged.release()
}

// MARK: - Independent AVFoundation MP4 Verification (for Integration Tests)

@_cdecl("obs_mac_verify_mp4_avfoundation")
public func obs_mac_verify_mp4_avfoundation(
    _ pathPtr: UnsafePointer<CChar>?,
    _ videoFramesOut: UnsafeMutablePointer<UInt32>?,
    _ audioBuffersOut: UnsafeMutablePointer<UInt32>?,
    _ durationMsOut: UnsafeMutablePointer<UInt64>?,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> Bool {
    videoFramesOut?.pointee = 0
    audioBuffersOut?.pointee = 0
    durationMsOut?.pointee = 0

    guard let pathPtr else {
        obsMacSetError(errOut, "MP4 path is null")
        return false
    }
    let path = String(cString: pathPtr)
    let url = URL(fileURLWithPath: path)
    let asset = AVURLAsset(url: url)

    final class LoadResult: @unchecked Sendable {
        var videoTracks: [AVAssetTrack] = []
        var audioTracks: [AVAssetTrack] = []
        var duration: CMTime = .zero
        var error: Error?
    }

    let box = LoadResult()
    let sem = DispatchSemaphore(value: 0)
    Task {
        do {
            box.videoTracks = try await asset.loadTracks(withMediaType: .video)
            box.audioTracks = try await asset.loadTracks(withMediaType: .audio)
            box.duration = try await asset.load(.duration)
        } catch {
            box.error = error
        }
        sem.signal()
    }
    if sem.wait(timeout: .now() + 10.0) == .timedOut {
        obsMacSetError(errOut, "Timed out loading AVURLAsset tracks")
        return false
    }
    if let err = box.error {
        obsMacSetError(errOut, "AVURLAsset load failed: \(err.localizedDescription)")
        return false
    }
    guard let vTrack = box.videoTracks.first else {
        obsMacSetError(errOut, "AVURLAsset found no video track")
        return false
    }

    let reader: AVAssetReader
    do {
        reader = try AVAssetReader(asset: asset)
    } catch {
        obsMacSetError(errOut, "AVAssetReader init failed: \(error.localizedDescription)")
        return false
    }

    let videoSettings: [String: Any] = [
        kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
    ]
    let vOutput = AVAssetReaderTrackOutput(track: vTrack, outputSettings: videoSettings)
    vOutput.alwaysCopiesSampleData = false
    guard reader.canAdd(vOutput) else {
        obsMacSetError(errOut, "AVAssetReader cannot add video output")
        return false
    }
    reader.add(vOutput)

    var aOutput: AVAssetReaderTrackOutput?
    if let aTrack = box.audioTracks.first {
        let audioSettings: [String: Any] = [
            AVFormatIDKey: kAudioFormatLinearPCM,
            AVLinearPCMBitDepthKey: 16,
            AVLinearPCMIsFloatKey: false,
            AVLinearPCMIsNonInterleaved: false,
        ]
        let out = AVAssetReaderTrackOutput(track: aTrack, outputSettings: audioSettings)
        out.alwaysCopiesSampleData = false
        if reader.canAdd(out) {
            reader.add(out)
            aOutput = out
        }
    }

    guard reader.startReading() else {
        obsMacSetError(errOut, "AVAssetReader failed to start: \(reader.error?.localizedDescription ?? "unknown")")
        return false
    }

    var vCount: UInt32 = 0
    while let sample = vOutput.copyNextSampleBuffer() {
        if CMSampleBufferGetImageBuffer(sample) != nil {
            vCount &+= 1
        }
    }

    var aCount: UInt32 = 0
    if let aOutput {
        while aOutput.copyNextSampleBuffer() != nil {
            aCount &+= 1
        }
    }

    if reader.status == .failed {
        obsMacSetError(errOut, "AVAssetReader failed during decode: \(reader.error?.localizedDescription ?? "unknown")")
        return false
    }

    let durMs: UInt64
    if box.duration.isValid && !box.duration.isIndefinite {
        let sec = CMTimeGetSeconds(box.duration)
        durMs = sec > 0 ? UInt64((sec * 1000.0).rounded()) : 0
    } else {
        durMs = 0
    }

    videoFramesOut?.pointee = vCount
    audioBuffersOut?.pointee = aCount
    durationMsOut?.pointee = durMs
    return true
}
