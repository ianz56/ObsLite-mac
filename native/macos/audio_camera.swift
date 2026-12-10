import AVFoundation
import AudioToolbox
import CoreAudio
import CoreMedia
import CoreVideo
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

private typealias AudioCamVideoFrameCb = @convention(c) (
    UnsafeMutableRawPointer?,
    UnsafePointer<UInt8>?,
    Int,
    UInt32,
    UInt32
) -> Void

private typealias AudioCamStreamEndedCb = @convention(c) (
    UnsafeMutableRawPointer?,
    UnsafePointer<CChar>?
) -> Void

// MARK: - Audio Resampling & Format Normalization

private final class StereoResampler {
    private var srcFormat: AudioStreamBasicDescription
    private var converter: AudioConverterRef?
    private var scratchStereo: [Float] = []
    private var outStereo: [Float] = []

    init(format: AudioStreamBasicDescription) throws {
        self.srcFormat = format
        try rebuildConverter(for: format)
    }

    deinit {
        if let converter {
            AudioConverterDispose(converter)
        }
    }

    func updateFormat(_ format: AudioStreamBasicDescription) throws {
        if format.mSampleRate == srcFormat.mSampleRate &&
            format.mChannelsPerFrame == srcFormat.mChannelsPerFrame &&
            format.mFormatFlags == srcFormat.mFormatFlags &&
            format.mBitsPerChannel == srcFormat.mBitsPerChannel &&
            format.mBytesPerFrame == srcFormat.mBytesPerFrame
        {
            return
        }
        try rebuildConverter(for: format)
        srcFormat = format
    }

    private func rebuildConverter(for format: AudioStreamBasicDescription) throws {
        guard abs(format.mSampleRate - 48_000.0) >= 0.5 else {
            if let converter {
                AudioConverterDispose(converter)
                self.converter = nil
            }
            return
        }
        var inDesc = AudioStreamBasicDescription(
            mSampleRate: format.mSampleRate,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
            mBytesPerPacket: 8,
            mFramesPerPacket: 1,
            mBytesPerFrame: 8,
            mChannelsPerFrame: 2,
            mBitsPerChannel: 32,
            mReserved: 0
        )
        var outDesc = AudioStreamBasicDescription(
            mSampleRate: 48_000.0,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
            mBytesPerPacket: 8,
            mFramesPerPacket: 1,
            mBytesPerFrame: 8,
            mChannelsPerFrame: 2,
            mBitsPerChannel: 32,
            mReserved: 0
        )
        var conv: AudioConverterRef?
        let status = AudioConverterNew(&inDesc, &outDesc, &conv)
        guard status == noErr, let conv else {
            throw NSError(
                domain: NSOSStatusErrorDomain,
                code: Int(status),
                userInfo: [NSLocalizedDescriptionKey: "AudioConverterNew failed (\(status))"]
            )
        }
        if let old = self.converter {
            AudioConverterDispose(old)
        }
        self.converter = conv
    }

    @inline(__always)
    private static func readSigned24Packed(_ ptr: UnsafePointer<UInt8>, index: Int) -> Float {
        let off = index * 3
        let b0 = Int32(ptr[off])
        let b1 = Int32(ptr[off + 1]) << 8
        let b2 = Int32(Int8(bitPattern: ptr[off + 2])) << 16
        let sample = b0 | b1 | b2
        return Float(sample) * (1.0 / 8_388_608.0)
    }

    func process(
        abl: UnsafeMutableAudioBufferListPointer,
        frameCount: Int,
        deliver: (UnsafePointer<Float>, Int) -> Void
    ) {
        guard frameCount > 0, abl.count > 0 else { return }

        let sampleCount = frameCount * 2
        if scratchStereo.count < sampleCount {
            scratchStereo = [Float](repeating: 0, count: sampleCount)
        }

        let isFloat = (srcFormat.mFormatFlags & kAudioFormatFlagIsFloat) != 0
        let isSignedInt = (srcFormat.mFormatFlags & kAudioFormatFlagIsSignedInteger) != 0
        let bits = Int(srcFormat.mBitsPerChannel)
        let isNonInterleaved = (srcFormat.mFormatFlags & kAudioFormatFlagIsNonInterleaved) != 0 || abl.count > 1

        if isNonInterleaved {
            let leftBuf = abl[0]
            let rightBuf = abl.count >= 2 ? abl[1] : abl[0]
            guard let lPtr = leftBuf.mData, let rPtr = rightBuf.mData else { return }
            let defaultBytesPerSample = max(1, (bits + 7) / 8)
            let bytesPerSample: Int
            if bits == 24 && srcFormat.mBytesPerFrame == 4 {
                bytesPerSample = 4
            } else if bits == 24 && Int(leftBuf.mDataByteSize) >= frameCount * 4 && srcFormat.mBytesPerFrame == 0 {
                bytesPerSample = 4
            } else {
                bytesPerSample = defaultBytesPerSample
            }
            let lCount = Int(leftBuf.mDataByteSize) / bytesPerSample
            let rCount = Int(rightBuf.mDataByteSize) / bytesPerSample
            let frames = min(frameCount, min(lCount, rCount))
            guard frames > 0 else { return }

            if isFloat && bits == 32 {
                let l = lPtr.assumingMemoryBound(to: Float.self)
                let r = rPtr.assumingMemoryBound(to: Float.self)
                for i in 0..<frames {
                    scratchStereo[i * 2] = l[i]
                    scratchStereo[i * 2 + 1] = r[i]
                }
            } else if isSignedInt && bits == 16 {
                let l = lPtr.assumingMemoryBound(to: Int16.self)
                let r = rPtr.assumingMemoryBound(to: Int16.self)
                let scale: Float = 1.0 / 32768.0
                for i in 0..<frames {
                    scratchStereo[i * 2] = Float(l[i]) * scale
                    scratchStereo[i * 2 + 1] = Float(r[i]) * scale
                }
            } else if isSignedInt && bits == 24 && bytesPerSample == 3 {
                let l = lPtr.assumingMemoryBound(to: UInt8.self)
                let r = rPtr.assumingMemoryBound(to: UInt8.self)
                for i in 0..<frames {
                    scratchStereo[i * 2] = Self.readSigned24Packed(l, index: i)
                    scratchStereo[i * 2 + 1] = Self.readSigned24Packed(r, index: i)
                }
            } else if isSignedInt && (bits == 32 || (bits == 24 && bytesPerSample == 4)) {
                let l = lPtr.assumingMemoryBound(to: Int32.self)
                let r = rPtr.assumingMemoryBound(to: Int32.self)
                let scale: Float = 1.0 / 2147483648.0
                for i in 0..<frames {
                    scratchStereo[i * 2] = Float(l[i]) * scale
                    scratchStereo[i * 2 + 1] = Float(r[i]) * scale
                }
            } else {
                return
            }

            emitStereo(frames: frames, deliver: deliver)
        } else {
            let buf = abl[0]
            guard let ptr = buf.mData else { return }
            let channels = max(1, Int(srcFormat.mChannelsPerFrame))
            let defaultBytesPerSample = max(1, (bits + 7) / 8)
            let frameStride = srcFormat.mBytesPerFrame > 0
                ? Int(srcFormat.mBytesPerFrame)
                : (defaultBytesPerSample * channels)
            let bytesPerSample = max(1, frameStride / channels)
            let availableFrames = Int(buf.mDataByteSize) / max(1, frameStride)
            let frames = min(frameCount, availableFrames)
            guard frames > 0 else { return }

            if isFloat && bits == 32 {
                let samples = ptr.assumingMemoryBound(to: Float.self)
                if channels == 1 {
                    for i in 0..<frames {
                        let s = samples[i]
                        scratchStereo[i * 2] = s
                        scratchStereo[i * 2 + 1] = s
                    }
                } else {
                    for i in 0..<frames {
                        scratchStereo[i * 2] = samples[i * channels]
                        scratchStereo[i * 2 + 1] = samples[i * channels + 1]
                    }
                }
            } else if isSignedInt && bits == 16 {
                let samples = ptr.assumingMemoryBound(to: Int16.self)
                let scale: Float = 1.0 / 32768.0
                if channels == 1 {
                    for i in 0..<frames {
                        let s = Float(samples[i]) * scale
                        scratchStereo[i * 2] = s
                        scratchStereo[i * 2 + 1] = s
                    }
                } else {
                    for i in 0..<frames {
                        scratchStereo[i * 2] = Float(samples[i * channels]) * scale
                        scratchStereo[i * 2 + 1] = Float(samples[i * channels + 1]) * scale
                    }
                }
            } else if isSignedInt && bits == 24 && bytesPerSample == 3 {
                let samples = ptr.assumingMemoryBound(to: UInt8.self)
                if channels == 1 {
                    for i in 0..<frames {
                        let s = Self.readSigned24Packed(samples, index: i)
                        scratchStereo[i * 2] = s
                        scratchStereo[i * 2 + 1] = s
                    }
                } else {
                    for i in 0..<frames {
                        scratchStereo[i * 2] = Self.readSigned24Packed(samples, index: i * channels)
                        scratchStereo[i * 2 + 1] = Self.readSigned24Packed(samples, index: i * channels + 1)
                    }
                }
            } else if isSignedInt && (bits == 32 || (bits == 24 && bytesPerSample == 4)) {
                let samples = ptr.assumingMemoryBound(to: Int32.self)
                let scale: Float = 1.0 / 2147483648.0
                if channels == 1 {
                    for i in 0..<frames {
                        let s = Float(samples[i]) * scale
                        scratchStereo[i * 2] = s
                        scratchStereo[i * 2 + 1] = s
                    }
                } else {
                    for i in 0..<frames {
                        scratchStereo[i * 2] = Float(samples[i * channels]) * scale
                        scratchStereo[i * 2 + 1] = Float(samples[i * channels + 1]) * scale
                    }
                }
            } else {
                return
            }

            emitStereo(frames: frames, deliver: deliver)
        }
    }

    private func emitStereo(frames: Int, deliver: (UnsafePointer<Float>, Int) -> Void) {
        guard let converter else {
            scratchStereo.withUnsafeBufferPointer { buf in
                if let base = buf.baseAddress {
                    deliver(base, frames * 2)
                }
            }
            return
        }

        let ratio = 48_000.0 / max(1.0, srcFormat.mSampleRate)
        let maxOutFrames = max(64, Int(ceil(Double(frames) * ratio)) + 32)
        if outStereo.count < maxOutFrames * 2 {
            outStereo = [Float](repeating: 0, count: maxOutFrames * 2)
        }

        struct InputFeed {
            let ptr: UnsafePointer<Float>
            let totalFrames: Int
            var offsetFrames: Int = 0
        }

        scratchStereo.withUnsafeBufferPointer { inBuf in
            guard let inBase = inBuf.baseAddress else { return }
            var feed = InputFeed(ptr: inBase, totalFrames: frames)

            while feed.offsetFrames < feed.totalFrames {
                var packetCount = UInt32(maxOutFrames)
                let status = withUnsafeMutablePointer(to: &feed) { feedPtr in
                    outStereo.withUnsafeMutableBufferPointer { outBuf -> OSStatus in
                        guard let outBase = outBuf.baseAddress else { return kAudioConverterErr_UnspecifiedError }
                        var outList = AudioBufferList(
                            mNumberBuffers: 1,
                            mBuffers: AudioBuffer(
                                mNumberChannels: 2,
                                mDataByteSize: UInt32(maxOutFrames * 8),
                                mData: UnsafeMutableRawPointer(outBase)
                            )
                        )
                        return AudioConverterFillComplexBuffer(
                            converter,
                            { _, ioNumberDataPackets, ioData, _, inUserData -> OSStatus in
                                guard let inUserData else {
                                    ioNumberDataPackets.pointee = 0
                                    return OSStatus(0x6E65_6564)
                                }
                                let feed = inUserData.assumingMemoryBound(to: InputFeed.self)
                                let remaining = feed.pointee.totalFrames - feed.pointee.offsetFrames
                                if remaining <= 0 {
                                    ioNumberDataPackets.pointee = 0
                                    let abl = UnsafeMutableAudioBufferListPointer(ioData)
                                    if abl.count > 0 {
                                        abl[0].mData = nil
                                        abl[0].mDataByteSize = 0
                                    }
                                    return OSStatus(0x6E65_6564)
                                }
                                let toProvide = min(remaining, Int(ioNumberDataPackets.pointee))
                                let startPtr = feed.pointee.ptr.advanced(by: feed.pointee.offsetFrames * 2)
                                feed.pointee.offsetFrames += toProvide
                                ioNumberDataPackets.pointee = UInt32(toProvide)
                                let abl = UnsafeMutableAudioBufferListPointer(ioData)
                                if abl.count > 0 {
                                    abl[0].mNumberChannels = 2
                                    abl[0].mData = UnsafeMutableRawPointer(mutating: startPtr)
                                    abl[0].mDataByteSize = UInt32(toProvide * 8)
                                }
                                return noErr
                            },
                            UnsafeMutableRawPointer(feedPtr),
                            &packetCount,
                            &outList,
                            nil
                        )
                    }
                }
                if packetCount > 0 {
                    let count = Int(packetCount) * 2
                    outStereo.withUnsafeBufferPointer { outBuf in
                        if let base = outBuf.baseAddress {
                            deliver(base, count)
                        }
                    }
                }
                if (status != noErr && status != OSStatus(0x6E65_6564)) || packetCount == 0 {
                    break
                }
            }
        }
    }
}

@_cdecl("obs_mac_test_resample_run")
public func obs_mac_test_resample_run(
    _ sampleRate: Float64,
    _ channels: UInt32,
    _ bitsPerChannel: UInt32,
    _ isFloat: Bool,
    _ isNonInterleaved: Bool,
    _ rawBytes: UnsafePointer<UInt8>?,
    _ totalBytes: Int,
    _ chunkFrames: Int,
    _ ctx: UnsafeMutableRawPointer?,
    _ onSamples: ObsMacAudioSamplesCb?
) -> Bool {
    guard let rawBytes, let onSamples, totalBytes > 0, chunkFrames > 0, channels > 0 else {
        return false
    }
    var flags: AudioFormatFlags = kAudioFormatFlagIsPacked
    if isFloat {
        flags |= kAudioFormatFlagIsFloat
    } else {
        flags |= kAudioFormatFlagIsSignedInteger
    }
    if isNonInterleaved {
        flags |= kAudioFormatFlagIsNonInterleaved
    }
    let bytesPerSample = max(1, Int((bitsPerChannel + 7) / 8))
    let bytesPerFrame = isNonInterleaved ? UInt32(bytesPerSample) : UInt32(bytesPerSample * Int(channels))
    let asbd = AudioStreamBasicDescription(
        mSampleRate: sampleRate,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: flags,
        mBytesPerPacket: bytesPerFrame,
        mFramesPerPacket: 1,
        mBytesPerFrame: bytesPerFrame,
        mChannelsPerFrame: channels,
        mBitsPerChannel: bitsPerChannel,
        mReserved: 0
    )
    guard let resampler = try? StereoResampler(format: asbd) else {
        return false
    }

    let chCount = Int(channels)
    if isNonInterleaved {
        let totalFrames = totalBytes / (bytesPerSample * chCount)
        let numBufs = chCount
        let ablSize = MemoryLayout<AudioBufferList>.size + max(0, numBufs - 1) * MemoryLayout<AudioBuffer>.stride
        let ablRaw = UnsafeMutableRawPointer.allocate(byteCount: ablSize, alignment: MemoryLayout<AudioBufferList>.alignment)
        defer { ablRaw.deallocate() }
        let ablPtr = ablRaw.assumingMemoryBound(to: AudioBufferList.self)
        let planeBytesTotal = totalFrames * bytesPerSample

        var offset = 0
        while offset < totalFrames {
            let n = min(chunkFrames, totalFrames - offset)
            ablPtr.pointee.mNumberBuffers = UInt32(numBufs)
            let abl = UnsafeMutableAudioBufferListPointer(ablPtr)
            for c in 0..<numBufs {
                abl[c].mNumberChannels = 1
                abl[c].mDataByteSize = UInt32(n * bytesPerSample)
                abl[c].mData = UnsafeMutableRawPointer(mutating: rawBytes.advanced(by: c * planeBytesTotal + offset * bytesPerSample))
            }
            resampler.process(abl: abl, frameCount: n) { ptr, count in
                onSamples(ctx, ptr, count)
            }
            offset += n
        }
    } else {
        let frameStride = bytesPerSample * chCount
        let totalFrames = totalBytes / frameStride
        var ablStorage = AudioBufferList(
            mNumberBuffers: 1,
            mBuffers: AudioBuffer(mNumberChannels: channels, mDataByteSize: 0, mData: nil)
        )
        var offset = 0
        while offset < totalFrames {
            let n = min(chunkFrames, totalFrames - offset)
            ablStorage.mBuffers.mDataByteSize = UInt32(n * frameStride)
            ablStorage.mBuffers.mData = UnsafeMutableRawPointer(mutating: rawBytes.advanced(by: offset * frameStride))
            withUnsafeMutablePointer(to: &ablStorage) { ptr in
                let abl = UnsafeMutableAudioBufferListPointer(ptr)
                resampler.process(abl: abl, frameCount: n) { outPtr, count in
                    onSamples(ctx, outPtr, count)
                }
            }
            offset += n
        }
    }
    return true
}

// MARK: - Core Audio Helpers

private func coreAudioDeviceIDs() -> [AudioDeviceID] {
    var address = AudioObjectPropertyAddress(
        mSelector: kAudioHardwarePropertyDevices,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain
    )
    var size: UInt32 = 0
    guard AudioObjectGetPropertyDataSize(AudioObjectID(kAudioObjectSystemObject), &address, 0, nil, &size) == noErr,
          size >= UInt32(MemoryLayout<AudioDeviceID>.size) else {
        return []
    }
    let count = Int(size) / MemoryLayout<AudioDeviceID>.size
    var devices = [AudioDeviceID](repeating: 0, count: count)
    let status = devices.withUnsafeMutableBytes { buf in
        AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &address, 0, nil, &size, buf.baseAddress!)
    }
    guard status == noErr else { return [] }
    return devices
}

private func coreAudioInputChannels(_ deviceID: AudioDeviceID) -> UInt32 {
    var address = AudioObjectPropertyAddress(
        mSelector: kAudioDevicePropertyStreamConfiguration,
        mScope: kAudioObjectPropertyScopeInput,
        mElement: kAudioObjectPropertyElementMain
    )
    var size: UInt32 = 0
    guard AudioObjectGetPropertyDataSize(deviceID, &address, 0, nil, &size) == noErr,
          size >= UInt32(MemoryLayout<AudioBufferList>.size) else {
        return 0
    }
    let raw = UnsafeMutableRawPointer.allocate(
        byteCount: Int(size),
        alignment: MemoryLayout<AudioBufferList>.alignment
    )
    defer { raw.deallocate() }
    guard AudioObjectGetPropertyData(deviceID, &address, 0, nil, &size, raw) == noErr else {
        return 0
    }
    let abl = UnsafeMutableAudioBufferListPointer(raw.assumingMemoryBound(to: AudioBufferList.self))
    var total: UInt32 = 0
    for buf in abl {
        total &+= buf.mNumberChannels
    }
    return total
}

private func coreAudioStringProperty(_ deviceID: AudioDeviceID, selector: AudioObjectPropertySelector) -> String? {
    var address = AudioObjectPropertyAddress(
        mSelector: selector,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain
    )
    var cfStr: Unmanaged<CFString>?
    var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
    let status = withUnsafeMutablePointer(to: &cfStr) { ptr in
        AudioObjectGetPropertyData(deviceID, &address, 0, nil, &size, ptr)
    }
    guard status == noErr, let unm = cfStr else { return nil }
    return unm.takeRetainedValue() as String
}

private func coreAudioDefaultInputDevice() -> AudioDeviceID? {
    var address = AudioObjectPropertyAddress(
        mSelector: kAudioHardwarePropertyDefaultInputDevice,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain
    )
    var deviceID: AudioDeviceID = kAudioObjectUnknown
    var size = UInt32(MemoryLayout<AudioDeviceID>.size)
    let status = AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &address, 0, nil, &size, &deviceID)
    guard status == noErr, deviceID != kAudioObjectUnknown else { return nil }
    return deviceID
}

private func coreAudioDeviceIsAlive(_ deviceID: AudioDeviceID) -> Bool {
    var address = AudioObjectPropertyAddress(
        mSelector: kAudioDevicePropertyDeviceIsAlive,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain
    )
    var alive: UInt32 = 0
    var size = UInt32(MemoryLayout<UInt32>.size)
    let status = AudioObjectGetPropertyData(deviceID, &address, 0, nil, &size, &alive)
    return status == noErr && alive != 0
}

@_cdecl("obs_mac_list_mic_devices")
public func obs_mac_list_mic_devices(
    _ ctx: UnsafeMutableRawPointer?,
    _ cb: ObsMacMicDeviceCb?
) {
    guard let cb else { return }
    for deviceID in coreAudioDeviceIDs() {
        guard coreAudioInputChannels(deviceID) > 0,
              let uid = coreAudioStringProperty(deviceID, selector: kAudioDevicePropertyDeviceUID),
              !uid.isEmpty
        else {
            continue
        }
        let name = coreAudioStringProperty(deviceID, selector: kAudioObjectPropertyName) ?? uid
        uid.withCString { uidPtr in
            name.withCString { namePtr in
                cb(ctx, uidPtr, namePtr)
            }
        }
    }
}

// MARK: - Core Audio Microphone Capture

private final class ObsMacMicCapture {
    private let targetUID: String?
    private let ctx: UnsafeMutableRawPointer?
    private let onSamples: ObsMacAudioSamplesCb
    private let onEnded: AudioCamStreamEndedCb?

    private let controlQueue = DispatchQueue(label: "obs.mac.mic.control")
    private let lock = NSLock()
    private var stopped = false
    private var endedSent = false

    private var audioUnit: AudioComponentInstance?
    private var activeDeviceID: AudioDeviceID = kAudioObjectUnknown
    private var resampler: StereoResampler?
    private var streamFormat = AudioStreamBasicDescription()

    private var renderBufferStorage: UnsafeMutableRawPointer?
    private var renderBufferStorageBytes: Int = 0
    private var renderABL: UnsafeMutableRawPointer?
    private var renderABLBytes: Int = 0
    private var maxRenderFrames: Int = 0

    private var defaultListenerBlock: AudioObjectPropertyListenerBlock?
    private var aliveListenerBlock: AudioObjectPropertyListenerBlock?
    private var aliveListenerDeviceID: AudioDeviceID = kAudioObjectUnknown
    private var rateListenerBlock: AudioObjectPropertyListenerBlock?
    private var rateListenerDeviceID: AudioDeviceID = kAudioObjectUnknown

    init(
        targetUID: String?,
        ctx: UnsafeMutableRawPointer?,
        onSamples: @escaping ObsMacAudioSamplesCb,
        onEnded: AudioCamStreamEndedCb?
    ) {
        self.targetUID = targetUID
        self.ctx = ctx
        self.onSamples = onSamples
        self.onEnded = onEnded
    }

    deinit {
        freeRenderBuffers()
    }

    private func freeRenderBuffers() {
        if let renderABL {
            renderABL.deallocate()
            self.renderABL = nil
            renderABLBytes = 0
        }
        if let renderBufferStorage {
            renderBufferStorage.deallocate()
            self.renderBufferStorage = nil
            renderBufferStorageBytes = 0
        }
        maxRenderFrames = 0
    }

    func start() throws {
        var initialError: Error?
        controlQueue.sync {
            do {
                let deviceID = try resolveDeviceID()
                try openDevice(deviceID)
                if targetUID == nil {
                    installDefaultDeviceListener()
                }
            } catch {
                teardownUnitLocked()
                initialError = error
            }
        }
        if let initialError {
            throw initialError
        }
    }

    func stop() {
        lock.lock()
        stopped = true
        lock.unlock()

        controlQueue.sync {
            removeDefaultDeviceListener()
            teardownUnitLocked()
        }
    }

    private func isStopped() -> Bool {
        lock.lock()
        let s = stopped
        lock.unlock()
        return s
    }

    private func notifyEnded(_ message: String) {
        lock.lock()
        defer { lock.unlock() }
        if stopped || endedSent {
            return
        }
        endedSent = true

        if let onEnded {
            message.withCString { ptr in
                onEnded(ctx, ptr)
            }
        }
    }

    private func resolveDeviceID() throws -> AudioDeviceID {
        if let targetUID {
            for deviceID in coreAudioDeviceIDs() {
                if coreAudioInputChannels(deviceID) > 0,
                   coreAudioStringProperty(deviceID, selector: kAudioDevicePropertyDeviceUID) == targetUID
                {
                    return deviceID
                }
            }
            throw NSError(
                domain: "ObsLiteAudio",
                code: -1,
                userInfo: [NSLocalizedDescriptionKey: "Microphone device not found"]
            )
        }
        guard let deviceID = coreAudioDefaultInputDevice(),
              coreAudioInputChannels(deviceID) > 0
        else {
            throw NSError(
                domain: "ObsLiteAudio",
                code: -2,
                userInfo: [NSLocalizedDescriptionKey: "No default microphone device available"]
            )
        }
        return deviceID
    }

    private func ensureRenderBuffers(frames: Int, format: AudioStreamBasicDescription) {
        let isNonInterleaved = (format.mFormatFlags & kAudioFormatFlagIsNonInterleaved) != 0
        let channels = max(1, Int(format.mChannelsPerFrame))
        let numBuffers = isNonInterleaved ? channels : 1
        let bytesPerSample = max(1, Int(format.mBitsPerChannel) / 8)
        let bytesPerChannelFrame = isNonInterleaved ? bytesPerSample : bytesPerSample * channels
        let perBufBytes = frames * bytesPerChannelFrame
        let totalDataBytes = perBufBytes * numBuffers

        let ablHeaderSize = MemoryLayout<AudioBufferList>.size + max(0, numBuffers - 1) * MemoryLayout<AudioBuffer>.stride

        if renderABL == nil || renderABLBytes < ablHeaderSize {
            renderABL?.deallocate()
            renderABL = UnsafeMutableRawPointer.allocate(
                byteCount: ablHeaderSize,
                alignment: MemoryLayout<AudioBufferList>.alignment
            )
            renderABLBytes = ablHeaderSize
        }

        if renderBufferStorage == nil || renderBufferStorageBytes < totalDataBytes {
            renderBufferStorage?.deallocate()
            renderBufferStorage = UnsafeMutableRawPointer.allocate(byteCount: totalDataBytes, alignment: 16)
            renderBufferStorageBytes = totalDataBytes
        }

        maxRenderFrames = frames
    }

    private func openDevice(_ deviceID: AudioDeviceID) throws {
        teardownUnitLocked()

        var desc = AudioComponentDescription(
            componentType: kAudioUnitType_Output,
            componentSubType: kAudioUnitSubType_HALOutput,
            componentManufacturer: kAudioUnitManufacturer_Apple,
            componentFlags: 0,
            componentFlagsMask: 0
        )
        guard let component = AudioComponentFindNext(nil, &desc) else {
            throw NSError(
                domain: "ObsLiteAudio",
                code: -3,
                userInfo: [NSLocalizedDescriptionKey: "Core Audio HAL output component unavailable"]
            )
        }

        var unit: AudioComponentInstance?
        var status = AudioComponentInstanceNew(component, &unit)
        guard status == noErr, let unit else {
            throw NSError(
                domain: NSOSStatusErrorDomain,
                code: Int(status),
                userInfo: [NSLocalizedDescriptionKey: "AudioComponentInstanceNew failed (\(status))"]
            )
        }

        var cleanupNeeded = true
        defer {
            if cleanupNeeded {
                AudioComponentInstanceDispose(unit)
            }
        }

        var enableInput: UInt32 = 1
        status = AudioUnitSetProperty(
            unit,
            kAudioOutputUnitProperty_EnableIO,
            kAudioUnitScope_Input,
            1,
            &enableInput,
            UInt32(MemoryLayout<UInt32>.size)
        )
        guard status == noErr else {
            throw NSError(
                domain: NSOSStatusErrorDomain,
                code: Int(status),
                userInfo: [NSLocalizedDescriptionKey: "Failed to enable HAL input (\(status))"]
            )
        }

        var disableOutput: UInt32 = 0
        status = AudioUnitSetProperty(
            unit,
            kAudioOutputUnitProperty_EnableIO,
            kAudioUnitScope_Output,
            0,
            &disableOutput,
            UInt32(MemoryLayout<UInt32>.size)
        )
        guard status == noErr else {
            throw NSError(
                domain: NSOSStatusErrorDomain,
                code: Int(status),
                userInfo: [NSLocalizedDescriptionKey: "Failed to disable HAL output (\(status))"]
            )
        }

        var devID = deviceID
        status = AudioUnitSetProperty(
            unit,
            kAudioOutputUnitProperty_CurrentDevice,
            kAudioUnitScope_Global,
            0,
            &devID,
            UInt32(MemoryLayout<AudioDeviceID>.size)
        )
        guard status == noErr else {
            throw NSError(
                domain: NSOSStatusErrorDomain,
                code: Int(status),
                userInfo: [NSLocalizedDescriptionKey: "Failed to select microphone device (\(status))"]
            )
        }

        var hwFormat = AudioStreamBasicDescription()
        var propSize = UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
        status = AudioUnitGetProperty(
            unit,
            kAudioUnitProperty_StreamFormat,
            kAudioUnitScope_Input,
            1,
            &hwFormat,
            &propSize
        )
        guard status == noErr, hwFormat.mSampleRate > 0, hwFormat.mChannelsPerFrame > 0 else {
            throw NSError(
                domain: NSOSStatusErrorDomain,
                code: Int(status),
                userInfo: [NSLocalizedDescriptionKey: "Failed to query microphone format (\(status))"]
            )
        }

        let ch = hwFormat.mChannelsPerFrame
        var desiredFormat = AudioStreamBasicDescription(
            mSampleRate: hwFormat.mSampleRate,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
            mBytesPerPacket: 4 * ch,
            mFramesPerPacket: 1,
            mBytesPerFrame: 4 * ch,
            mChannelsPerFrame: ch,
            mBitsPerChannel: 32,
            mReserved: 0
        )

        status = AudioUnitSetProperty(
            unit,
            kAudioUnitProperty_StreamFormat,
            kAudioUnitScope_Output,
            1,
            &desiredFormat,
            UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
        )
        if status != noErr {
            desiredFormat.mFormatFlags = kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked | kAudioFormatFlagIsNonInterleaved
            desiredFormat.mBytesPerFrame = 4
            desiredFormat.mBytesPerPacket = 4
            status = AudioUnitSetProperty(
                unit,
                kAudioUnitProperty_StreamFormat,
                kAudioUnitScope_Output,
                1,
                &desiredFormat,
                UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
            )
        }
        guard status == noErr else {
            throw NSError(
                domain: NSOSStatusErrorDomain,
                code: Int(status),
                userInfo: [NSLocalizedDescriptionKey: "Failed to set microphone stream format (\(status))"]
            )
        }

        var actualFormat = AudioStreamBasicDescription()
        propSize = UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
        status = AudioUnitGetProperty(
            unit,
            kAudioUnitProperty_StreamFormat,
            kAudioUnitScope_Output,
            1,
            &actualFormat,
            &propSize
        )
        guard status == noErr else {
            throw NSError(
                domain: NSOSStatusErrorDomain,
                code: Int(status),
                userInfo: [NSLocalizedDescriptionKey: "Failed to read microphone stream format (\(status))"]
            )
        }

        self.streamFormat = actualFormat
        self.resampler = try StereoResampler(format: actualFormat)
        ensureRenderBuffers(frames: 4096, format: actualFormat)

        var cbStruct = AURenderCallbackStruct(
            inputProc: { inRefCon, ioActionFlags, inTimeStamp, inBusNumber, inNumberFrames, _ -> OSStatus in
                let me = Unmanaged<ObsMacMicCapture>.fromOpaque(inRefCon).takeUnretainedValue()
                return me.handleRender(
                    ioActionFlags: ioActionFlags,
                    inTimeStamp: inTimeStamp,
                    inBusNumber: inBusNumber,
                    inNumberFrames: inNumberFrames
                )
            },
            inputProcRefCon: Unmanaged.passUnretained(self).toOpaque()
        )
        status = AudioUnitSetProperty(
            unit,
            kAudioOutputUnitProperty_SetInputCallback,
            kAudioUnitScope_Global,
            0,
            &cbStruct,
            UInt32(MemoryLayout<AURenderCallbackStruct>.size)
        )
        guard status == noErr else {
            throw NSError(
                domain: NSOSStatusErrorDomain,
                code: Int(status),
                userInfo: [NSLocalizedDescriptionKey: "Failed to set microphone render callback (\(status))"]
            )
        }

        status = AudioUnitInitialize(unit)
        guard status == noErr else {
            throw NSError(
                domain: NSOSStatusErrorDomain,
                code: Int(status),
                userInfo: [NSLocalizedDescriptionKey: "AudioUnitInitialize failed (\(status))"]
            )
        }

        self.audioUnit = unit
        self.activeDeviceID = deviceID

        status = AudioOutputUnitStart(unit)
        guard status == noErr else {
            self.audioUnit = nil
            self.activeDeviceID = kAudioObjectUnknown
            AudioUnitUninitialize(unit)
            throw NSError(
                domain: NSOSStatusErrorDomain,
                code: Int(status),
                userInfo: [NSLocalizedDescriptionKey: "AudioOutputUnitStart failed (\(status))"]
            )
        }

        cleanupNeeded = false
        installAliveListener(for: deviceID)
    }

    private func teardownUnitLocked() {
        removeAliveListener()
        if let unit = audioUnit {
            AudioOutputUnitStop(unit)
            AudioUnitUninitialize(unit)
            AudioComponentInstanceDispose(unit)
            audioUnit = nil
        }
        activeDeviceID = kAudioObjectUnknown
    }

    private func handleRender(
        ioActionFlags: UnsafeMutablePointer<AudioUnitRenderActionFlags>,
        inTimeStamp: UnsafePointer<AudioTimeStamp>,
        inBusNumber: UInt32,
        inNumberFrames: UInt32
    ) -> OSStatus {
        guard !isStopped(), let unit = audioUnit, let resampler else {
            return noErr
        }
        let frames = Int(inNumberFrames)
        guard frames > 0 else { return noErr }

        if frames > maxRenderFrames {
            ensureRenderBuffers(frames: frames, format: streamFormat)
        }
        guard let ablRaw = renderABL, let dataRaw = renderBufferStorage else {
            return kAudioUnitErr_FailedInitialization
        }

        let isNonInterleaved = (streamFormat.mFormatFlags & kAudioFormatFlagIsNonInterleaved) != 0
        let channels = max(1, Int(streamFormat.mChannelsPerFrame))
        let numBuffers = isNonInterleaved ? channels : 1
        let bytesPerSample = max(1, Int(streamFormat.mBitsPerChannel) / 8)
        let bytesPerChannelFrame = isNonInterleaved ? bytesPerSample : bytesPerSample * channels
        let perBufBytes = frames * bytesPerChannelFrame

        let ablPtr = ablRaw.assumingMemoryBound(to: AudioBufferList.self)
        ablPtr.pointee.mNumberBuffers = UInt32(numBuffers)
        let abl = UnsafeMutableAudioBufferListPointer(ablPtr)
        for i in 0..<numBuffers {
            abl[i].mNumberChannels = isNonInterleaved ? 1 : UInt32(channels)
            abl[i].mDataByteSize = UInt32(perBufBytes)
            abl[i].mData = dataRaw.advanced(by: i * perBufBytes)
        }

        let status = AudioUnitRender(unit, ioActionFlags, inTimeStamp, inBusNumber, inNumberFrames, ablPtr)
        if status != noErr {
            let devID = activeDeviceID
            if devID != kAudioObjectUnknown && !coreAudioDeviceIsAlive(devID) {
                controlQueue.async { [weak self] in
                    self?.handleDeviceAliveChanged(deviceID: devID)
                }
            }
            return status
        }

        resampler.process(abl: abl, frameCount: frames) { ptr, count in
            if !self.isStopped() {
                self.onSamples(self.ctx, ptr, count)
            }
        }
        return noErr
    }

    private func installDefaultDeviceListener() {
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyDefaultInputDevice,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        let block: AudioObjectPropertyListenerBlock = { [weak self] _, _ in
            self?.handleDefaultDeviceChanged()
        }
        let status = AudioObjectAddPropertyListenerBlock(
            AudioObjectID(kAudioObjectSystemObject),
            &address,
            controlQueue,
            block
        )
        if status == noErr {
            defaultListenerBlock = block
        }
    }

    private func removeDefaultDeviceListener() {
        guard let block = defaultListenerBlock else { return }
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyDefaultInputDevice,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        AudioObjectRemovePropertyListenerBlock(
            AudioObjectID(kAudioObjectSystemObject),
            &address,
            controlQueue,
            block
        )
        defaultListenerBlock = nil
    }

    private func installAliveListener(for deviceID: AudioDeviceID) {
        removeAliveListener()
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyDeviceIsAlive,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        let block: AudioObjectPropertyListenerBlock = { [weak self] _, _ in
            self?.handleDeviceAliveChanged(deviceID: deviceID)
        }
        let status = AudioObjectAddPropertyListenerBlock(deviceID, &address, controlQueue, block)
        if status == noErr {
            aliveListenerBlock = block
            aliveListenerDeviceID = deviceID
        }

        var rateAddress = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyNominalSampleRate,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        let rateBlock: AudioObjectPropertyListenerBlock = { [weak self] _, _ in
            self?.handleSampleRateChanged(deviceID: deviceID)
        }
        if AudioObjectAddPropertyListenerBlock(deviceID, &rateAddress, controlQueue, rateBlock) == noErr {
            rateListenerBlock = rateBlock
            rateListenerDeviceID = deviceID
        }
    }

    private func removeAliveListener() {
        if let block = aliveListenerBlock, aliveListenerDeviceID != kAudioObjectUnknown {
            var address = AudioObjectPropertyAddress(
                mSelector: kAudioDevicePropertyDeviceIsAlive,
                mScope: kAudioObjectPropertyScopeGlobal,
                mElement: kAudioObjectPropertyElementMain
            )
            AudioObjectRemovePropertyListenerBlock(aliveListenerDeviceID, &address, controlQueue, block)
        }
        aliveListenerBlock = nil
        aliveListenerDeviceID = kAudioObjectUnknown

        if let rateBlock = rateListenerBlock, rateListenerDeviceID != kAudioObjectUnknown {
            var rateAddress = AudioObjectPropertyAddress(
                mSelector: kAudioDevicePropertyNominalSampleRate,
                mScope: kAudioObjectPropertyScopeGlobal,
                mElement: kAudioObjectPropertyElementMain
            )
            AudioObjectRemovePropertyListenerBlock(rateListenerDeviceID, &rateAddress, controlQueue, rateBlock)
        }
        rateListenerBlock = nil
        rateListenerDeviceID = kAudioObjectUnknown
    }

    private func handleSampleRateChanged(deviceID: AudioDeviceID) {
        guard !isStopped(), deviceID == activeDeviceID, coreAudioDeviceIsAlive(deviceID) else { return }
        do {
            try openDevice(deviceID)
        } catch {
            teardownUnitLocked()
            notifyEnded(error.localizedDescription)
        }
    }

    private func handleDefaultDeviceChanged() {
        guard !isStopped(), targetUID == nil else { return }
        guard let newID = coreAudioDefaultInputDevice(), coreAudioInputChannels(newID) > 0 else {
            teardownUnitLocked()
            notifyEnded("Default microphone disconnected")
            return
        }
        if newID == activeDeviceID {
            return
        }
        do {
            try openDevice(newID)
        } catch {
            teardownUnitLocked()
            notifyEnded(error.localizedDescription)
        }
    }

    private func handleDeviceAliveChanged(deviceID: AudioDeviceID) {
        guard !isStopped(), deviceID == activeDeviceID else { return }
        if !coreAudioDeviceIsAlive(deviceID) {
            if targetUID == nil {
                handleDefaultDeviceChanged()
            } else {
                teardownUnitLocked()
                notifyEnded("Microphone disconnected")
            }
        }
    }
}

private func ensureMicAuthorization() -> String? {
    let status = AVCaptureDevice.authorizationStatus(for: .audio)
    switch status {
    case .authorized:
        return nil
    case .denied, .restricted:
        return "Microphone access was not granted; allow it in System Settings > Privacy & Security > Microphone"
    case .notDetermined:
        let sem = DispatchSemaphore(value: 0)
        var granted = false
        AVCaptureDevice.requestAccess(for: .audio) { ok in
            granted = ok
            sem.signal()
        }
        if sem.wait(timeout: .now() + 60.0) == .timedOut {
            return "Timed out waiting for microphone permission"
        }
        return granted
            ? nil
            : "Microphone access was not granted; allow it in System Settings > Privacy & Security > Microphone"
    @unknown default:
        return "Microphone access is unavailable"
    }
}

@_cdecl("obs_mac_mic_start")
public func obs_mac_mic_start(
    _ deviceUid: UnsafePointer<CChar>?,
    _ ctx: UnsafeMutableRawPointer?,
    _ onSamples: ObsMacAudioSamplesCb?,
    _ onEnded: (@convention(c) (UnsafeMutableRawPointer?, UnsafePointer<CChar>?) -> Void)?,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> UnsafeMutableRawPointer? {
    guard let onSamples else {
        obsMacSetError(errOut, "Missing audio sample callback")
        return nil
    }
    if let authError = ensureMicAuthorization() {
        obsMacSetError(errOut, authError)
        return nil
    }
    let uid: String?
    if let deviceUid {
        let s = String(cString: deviceUid)
        uid = s.isEmpty ? nil : s
    } else {
        uid = nil
    }

    let capture = ObsMacMicCapture(
        targetUID: uid,
        ctx: ctx,
        onSamples: onSamples,
        onEnded: onEnded
    )
    do {
        try capture.start()
        return Unmanaged.passRetained(capture).toOpaque()
    } catch {
        obsMacSetError(errOut, error.localizedDescription)
        return nil
    }
}

@_cdecl("obs_mac_mic_stop")
public func obs_mac_mic_stop(_ handle: UnsafeMutableRawPointer?) {
    guard let handle else { return }
    let capture = Unmanaged<ObsMacMicCapture>.fromOpaque(handle).takeUnretainedValue()
    capture.stop()
}

@_cdecl("obs_mac_mic_destroy")
public func obs_mac_mic_destroy(_ handle: UnsafeMutableRawPointer?) {
    guard let handle else { return }
    Unmanaged<ObsMacMicCapture>.fromOpaque(handle).release()
}

// MARK: - ScreenCaptureKit System / Application Audio Capture

private final class ObsMacSCAudioCapture: NSObject, SCStreamDelegate, SCStreamOutput {
    private let mode: Int32
    private let targetPid: UInt32
    private let ctx: UnsafeMutableRawPointer?
    private let onSamples: ObsMacAudioSamplesCb
    private let onEnded: AudioCamStreamEndedCb?

    private let audioQueue = DispatchQueue(label: "obs.mac.sc.audio")
    private let videoQueue = DispatchQueue(label: "obs.mac.sc.audio.dummyvideo")
    private let lock = NSLock()
    private var stopped = false
    private var endedSent = false

    private var stream: SCStream?
    private var resampler: StereoResampler?
    private var ablStorage: UnsafeMutableRawPointer?
    private var ablStorageBytes: Int = 0

    init(
        mode: Int32,
        targetPid: UInt32,
        ctx: UnsafeMutableRawPointer?,
        onSamples: @escaping ObsMacAudioSamplesCb,
        onEnded: AudioCamStreamEndedCb?
    ) {
        self.mode = mode
        self.targetPid = targetPid
        self.ctx = ctx
        self.onSamples = onSamples
        self.onEnded = onEnded
        super.init()
    }

    deinit {
        if let ablStorage {
            ablStorage.deallocate()
        }
    }

    func start() throws {
        let sem = DispatchSemaphore(value: 0)
        var fetchedContent: SCShareableContent?
        var fetchError: Error?

        DispatchQueue.global(qos: .userInitiated).async {
            SCShareableContent.getExcludingDesktopWindows(false, onScreenWindowsOnly: false) { content, error in
                fetchedContent = content
                fetchError = error
                sem.signal()
            }
        }

        if sem.wait(timeout: .now() + 5.0) == .timedOut {
            throw NSError(
                domain: "ObsLiteAudio",
                code: -10,
                userInfo: [NSLocalizedDescriptionKey: "Timed out querying ScreenCaptureKit content"]
            )
        }
        if let fetchError {
            throw fetchError
        }
        guard let content = fetchedContent else {
            throw NSError(
                domain: "ObsLiteAudio",
                code: -11,
                userInfo: [NSLocalizedDescriptionKey: "ScreenCaptureKit returned no shareable content"]
            )
        }

        let mainDisplayID = CGMainDisplayID()
        guard let display = content.displays.first(where: { $0.displayID == mainDisplayID }) ?? content.displays.first else {
            throw NSError(
                domain: "ObsLiteAudio",
                code: -12,
                userInfo: [NSLocalizedDescriptionKey: "No display available for ScreenCaptureKit audio capture"]
            )
        }

        let myPid = getpid()
        let ownApp = content.applications.first(where: { $0.processID == myPid })

        let filter: SCContentFilter
        switch mode {
        case 0:
            let excluding = ownApp.map { [$0] } ?? []
            filter = SCContentFilter(display: display, excludingApplications: excluding, exceptingWindows: [])
        case 1, 2:
            guard let targetApp = content.applications.first(where: { $0.processID == pid_t(targetPid) }) else {
                throw NSError(
                    domain: "ObsLiteAudio",
                    code: -13,
                    userInfo: [NSLocalizedDescriptionKey: "Target application (PID \(targetPid)) is not running"]
                )
            }
            let matchedApps: [SCRunningApplication]
            if !targetApp.bundleIdentifier.isEmpty {
                matchedApps = content.applications.filter { $0.bundleIdentifier == targetApp.bundleIdentifier }
            } else {
                matchedApps = [targetApp]
            }
            if mode == 1 {
                var excluding = matchedApps
                if let ownApp, !excluding.contains(where: { $0.processID == ownApp.processID }) {
                    excluding.append(ownApp)
                }
                filter = SCContentFilter(display: display, excludingApplications: excluding, exceptingWindows: [])
            } else {
                filter = SCContentFilter(display: display, including: matchedApps, exceptingWindows: [])
            }
        default:
            throw NSError(
                domain: "ObsLiteAudio",
                code: -14,
                userInfo: [NSLocalizedDescriptionKey: "Invalid ScreenCaptureKit audio mode \(mode)"]
            )
        }

        let config = SCStreamConfiguration()
        config.capturesAudio = true
        config.sampleRate = 48_000
        config.channelCount = 2
        config.excludesCurrentProcessAudio = true
        // Minimal dummy video configuration for macOS 13.0 compatibility.
        config.width = 2
        config.height = 2
        config.minimumFrameInterval = CMTime(value: 1, timescale: 1)
        config.showsCursor = false
        config.queueDepth = 2

        let stream = SCStream(filter: filter, configuration: config, delegate: self)
        do {
            try stream.addStreamOutput(self, type: .audio, sampleHandlerQueue: audioQueue)
            try stream.addStreamOutput(self, type: .screen, sampleHandlerQueue: videoQueue)
        } catch {
            lock.lock()
            stopped = true
            lock.unlock()
            audioQueue.sync {}
            videoQueue.sync {}
            throw error
        }

        let startSem = DispatchSemaphore(value: 0)
        var startError: Error?
        stream.startCapture { err in
            startError = err
            startSem.signal()
        }
        if startSem.wait(timeout: .now() + 5.0) == .timedOut {
            lock.lock()
            stopped = true
            lock.unlock()
            let stopSem = DispatchSemaphore(value: 0)
            stream.stopCapture { _ in
                stopSem.signal()
            }
            _ = stopSem.wait(timeout: .now() + 1.0)
            audioQueue.sync {}
            videoQueue.sync {}
            throw NSError(
                domain: "ObsLiteAudio",
                code: -15,
                userInfo: [NSLocalizedDescriptionKey: "Timed out starting ScreenCaptureKit audio capture"]
            )
        }
        if let startError {
            lock.lock()
            stopped = true
            lock.unlock()
            audioQueue.sync {}
            videoQueue.sync {}
            throw startError
        }

        self.stream = stream
    }

    func stop() {
        lock.lock()
        stopped = true
        let activeStream = stream
        stream = nil
        lock.unlock()

        if let activeStream {
            let sem = DispatchSemaphore(value: 0)
            activeStream.stopCapture { _ in
                sem.signal()
            }
            _ = sem.wait(timeout: .now() + 3.0)
        }

        audioQueue.sync {}
        videoQueue.sync {}
    }

    private func isStopped() -> Bool {
        lock.lock()
        let s = stopped
        lock.unlock()
        return s
    }

    private func notifyEnded(_ message: String) {
        lock.lock()
        defer { lock.unlock() }
        if stopped || endedSent {
            return
        }
        endedSent = true

        if let onEnded {
            message.withCString { ptr in
                onEnded(ctx, ptr)
            }
        }
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        // Discard dummy 2x2 1fps video frames required on macOS 13.0.
        guard type == .audio else { return }
        guard !isStopped() else { return }
        guard CMSampleBufferDataIsReady(sampleBuffer) else { return }

        let numSamples = CMSampleBufferGetNumSamples(sampleBuffer)
        guard numSamples > 0 else { return }

        guard let fmtDesc = CMSampleBufferGetFormatDescription(sampleBuffer),
              let asbdPtr = CMAudioFormatDescriptionGetStreamBasicDescription(fmtDesc)
        else {
            return
        }
        let asbd = asbdPtr.pointee

        var neededSize = 0
        let sizeStatus = CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
            sampleBuffer,
            bufferListSizeNeededOut: &neededSize,
            bufferListOut: nil,
            bufferListSize: 0,
            blockBufferAllocator: nil,
            blockBufferMemoryAllocator: nil,
            flags: kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment,
            blockBufferOut: nil
        )
        guard sizeStatus == noErr, neededSize >= MemoryLayout<AudioBufferList>.size else { return }

        if ablStorage == nil || ablStorageBytes < neededSize {
            ablStorage?.deallocate()
            ablStorage = UnsafeMutableRawPointer.allocate(
                byteCount: neededSize,
                alignment: MemoryLayout<AudioBufferList>.alignment
            )
            ablStorageBytes = neededSize
        }
        guard let ablRaw = ablStorage else { return }

        var blockBuffer: CMBlockBuffer?
        let ablPtr = ablRaw.assumingMemoryBound(to: AudioBufferList.self)
        let listStatus = CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
            sampleBuffer,
            bufferListSizeNeededOut: nil,
            bufferListOut: ablPtr,
            bufferListSize: neededSize,
            blockBufferAllocator: nil,
            blockBufferMemoryAllocator: nil,
            flags: kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment,
            blockBufferOut: &blockBuffer
        )
        guard listStatus == noErr, blockBuffer != nil else { return }

        do {
            if let resampler {
                try resampler.updateFormat(asbd)
            } else {
                resampler = try StereoResampler(format: asbd)
            }
        } catch {
            return
        }

        let abl = UnsafeMutableAudioBufferListPointer(ablPtr)
        withExtendedLifetime(blockBuffer) {
            resampler?.process(abl: abl, frameCount: numSamples) { ptr, count in
                if !self.isStopped() {
                    self.onSamples(self.ctx, ptr, count)
                }
            }
        }
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        let message = error.localizedDescription
        audioQueue.async { [weak self] in
            self?.notifyEnded(message)
        }
    }
}

@_cdecl("obs_mac_sc_audio_start")
public func obs_mac_sc_audio_start(
    _ mode: Int32,
    _ targetPid: UInt32,
    _ ctx: UnsafeMutableRawPointer?,
    _ onSamples: ObsMacAudioSamplesCb?,
    _ onEnded: (@convention(c) (UnsafeMutableRawPointer?, UnsafePointer<CChar>?) -> Void)?,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> UnsafeMutableRawPointer? {
    guard let onSamples else {
        obsMacSetError(errOut, "Missing audio sample callback")
        return nil
    }
    let capture = ObsMacSCAudioCapture(
        mode: mode,
        targetPid: targetPid,
        ctx: ctx,
        onSamples: onSamples,
        onEnded: onEnded
    )
    do {
        try capture.start()
        return Unmanaged.passRetained(capture).toOpaque()
    } catch {
        obsMacSetError(errOut, error.localizedDescription)
        return nil
    }
}

@_cdecl("obs_mac_sc_audio_stop")
public func obs_mac_sc_audio_stop(_ handle: UnsafeMutableRawPointer?) {
    guard let handle else { return }
    let capture = Unmanaged<ObsMacSCAudioCapture>.fromOpaque(handle).takeUnretainedValue()
    capture.stop()
}

@_cdecl("obs_mac_sc_audio_destroy")
public func obs_mac_sc_audio_destroy(_ handle: UnsafeMutableRawPointer?) {
    guard let handle else { return }
    Unmanaged<ObsMacSCAudioCapture>.fromOpaque(handle).release()
}

// MARK: - AVFoundation Camera Enumeration & Capture

private func discoverVideoDevices() -> [AVCaptureDevice] {
    let deviceTypes: [AVCaptureDevice.DeviceType]
    if #available(macOS 14.0, *) {
        deviceTypes = [.builtInWideAngleCamera, .external]
    } else {
        deviceTypes = [.builtInWideAngleCamera, .externalUnknown]
    }
    let session = AVCaptureDevice.DiscoverySession(
        deviceTypes: deviceTypes,
        mediaType: .video,
        position: .unspecified
    )
    return session.devices
}

@_cdecl("obs_mac_list_cameras")
public func obs_mac_list_cameras(
    _ ctx: UnsafeMutableRawPointer?,
    _ cb: ObsMacCameraCb?
) {
    guard let cb else { return }
    for device in discoverVideoDevices() {
        device.uniqueID.withCString { idPtr in
            device.localizedName.withCString { namePtr in
                cb(ctx, idPtr, namePtr)
            }
        }
    }
}

private final class ObsMacCameraCapture: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate {
    private let uniqueID: String
    private let ctx: UnsafeMutableRawPointer?
    private let onOpened: ObsMacCameraOpenedCb?
    private let onFrame: AudioCamVideoFrameCb
    private let onEnded: AudioCamStreamEndedCb?

    private let sessionQueue = DispatchQueue(label: "obs.mac.camera.session")
    private let sampleQueue = DispatchQueue(label: "obs.mac.camera.sample")
    private lazy var observerQueue: OperationQueue = {
        let q = OperationQueue()
        q.underlyingQueue = sessionQueue
        q.maxConcurrentOperationCount = 1
        return q
    }()
    private let lock = NSLock()
    private var stopped = false
    private var endedSent = false

    private let session = AVCaptureSession()
    private var observers: [NSObjectProtocol] = []

    init(
        uniqueID: String,
        ctx: UnsafeMutableRawPointer?,
        onOpened: ObsMacCameraOpenedCb?,
        onFrame: @escaping AudioCamVideoFrameCb,
        onEnded: AudioCamStreamEndedCb?
    ) {
        self.uniqueID = uniqueID
        self.ctx = ctx
        self.onOpened = onOpened
        self.onFrame = onFrame
        self.onEnded = onEnded
        super.init()
    }

    deinit {
        removeObservers()
    }

    func start() throws {
        let authError = authorizeCamera()
        onOpened?(ctx)
        if let authError {
            throw NSError(
                domain: "ObsLiteCamera",
                code: -20,
                userInfo: [NSLocalizedDescriptionKey: authError]
            )
        }

        let devices = discoverVideoDevices()
        let device: AVCaptureDevice?
        if uniqueID.isEmpty {
            device = AVCaptureDevice.default(for: .video) ?? devices.first
        } else {
            device = devices.first(where: { $0.uniqueID == uniqueID }) ?? AVCaptureDevice(uniqueID: uniqueID)
        }

        guard let device else {
            throw NSError(
                domain: "ObsLiteCamera",
                code: -21,
                userInfo: [NSLocalizedDescriptionKey: "camera not found"]
            )
        }

        let input = try AVCaptureDeviceInput(device: device)
        let output = AVCaptureVideoDataOutput()
        output.videoSettings = [
            kCVPixelBufferPixelFormatTypeKey as String: Int(kCVPixelFormatType_32BGRA)
        ]
        output.alwaysDiscardsLateVideoFrames = true
        output.setSampleBufferDelegate(self, queue: sampleQueue)

        var configError: Error?
        sessionQueue.sync {
            session.beginConfiguration()
            if session.canAddInput(input) {
                session.addInput(input)
            } else {
                configError = NSError(
                    domain: "ObsLiteCamera",
                    code: -22,
                    userInfo: [NSLocalizedDescriptionKey: "Could not add camera input"]
                )
            }
            if configError == nil {
                if session.canAddOutput(output) {
                    session.addOutput(output)
                } else {
                    configError = NSError(
                        domain: "ObsLiteCamera",
                        code: -23,
                        userInfo: [NSLocalizedDescriptionKey: "Could not add camera output"]
                    )
                }
            }
            session.commitConfiguration()
            if configError == nil {
                // Configure device format after sessionPreset / addInput so .high does not override it.
                configureBestFormat(for: device)
            }
        }

        if let configError {
            lock.lock()
            stopped = true
            lock.unlock()
            sessionQueue.sync {}
            sampleQueue.sync {}
            throw configError
        }

        installObservers(for: device)

        var startFailed = false
        sessionQueue.sync {
            self.session.startRunning()
            startFailed = !self.session.isRunning
        }

        if startFailed {
            lock.lock()
            stopped = true
            lock.unlock()
            removeObservers()
            sessionQueue.sync {}
            sampleQueue.sync {}
            throw NSError(
                domain: "ObsLiteCamera",
                code: -24,
                userInfo: [NSLocalizedDescriptionKey: "Could not start camera capture session"]
            )
        }
    }

    func stop() {
        lock.lock()
        stopped = true
        lock.unlock()

        removeObservers()

        sessionQueue.sync {
            if self.session.isRunning {
                self.session.stopRunning()
            }
        }
        sampleQueue.sync {}
    }

    private func isStopped() -> Bool {
        lock.lock()
        let s = stopped
        lock.unlock()
        return s
    }

    private func notifyEnded(_ message: String) {
        lock.lock()
        defer { lock.unlock() }
        if stopped || endedSent {
            return
        }
        endedSent = true

        if let onEnded {
            message.withCString { ptr in
                onEnded(ctx, ptr)
            }
        }
    }

    private func authorizeCamera() -> String? {
        let status = AVCaptureDevice.authorizationStatus(for: .video)
        switch status {
        case .authorized:
            return nil
        case .denied, .restricted:
            return "camera access was not granted; choose the camera again, or allow it in the system's privacy settings"
        case .notDetermined:
            let sem = DispatchSemaphore(value: 0)
            var granted = false
            AVCaptureDevice.requestAccess(for: .video) { ok in
                granted = ok
                sem.signal()
            }
            if sem.wait(timeout: .now() + 60.0) == .timedOut {
                return "camera access was not granted; choose the camera again, or allow it in the system's privacy settings"
            }
            return granted
                ? nil
                : "camera access was not granted; choose the camera again, or allow it in the system's privacy settings"
        @unknown default:
            return "camera access was not granted; choose the camera again, or allow it in the system's privacy settings"
        }
    }

    private func configureBestFormat(for device: AVCaptureDevice) {
        var bestFormat: AVCaptureDevice.Format?
        var bestRange: AVFrameRateRange?
        var bestScore: (Bool, UInt64, UInt64)?

        for format in device.formats {
            let dims = CMVideoFormatDescriptionGetDimensions(format.formatDescription)
            let w = Int(dims.width)
            let h = Int(dims.height)
            guard w > 0, h > 0, w <= 1280 else { continue }

            for range in format.videoSupportedFrameRateRanges {
                let fps = range.maxFrameRate
                let score = (fps >= 25.0, UInt64(w) * UInt64(h), UInt64(max(0.0, fps) * 1000.0))
                let better: Bool
                if let current = bestScore {
                    if score.0 != current.0 {
                        better = score.0
                    } else if score.1 != current.1 {
                        better = score.1 > current.1
                    } else {
                        better = score.2 > current.2
                    }
                } else {
                    better = true
                }
                if better {
                    bestScore = score
                    bestFormat = format
                    bestRange = range
                }
            }
        }

        guard let bestFormat else { return }
        do {
            try device.lockForConfiguration()
            defer { device.unlockForConfiguration() }
            device.activeFormat = bestFormat
            if let bestRange {
                let minDur = bestRange.minFrameDuration
                let maxDur = bestRange.maxFrameDuration
                if minDur.isValid && maxDur.isValid && CMTimeCompare(minDur, maxDur) <= 0 {
                    if CMTimeCompare(device.activeVideoMaxFrameDuration, minDur) < 0 {
                        device.activeVideoMaxFrameDuration = maxDur
                    }
                    device.activeVideoMinFrameDuration = minDur
                }
            }
        } catch {
            // Best-effort format selection; keep device default format on configuration lock error.
        }
    }

    private func installObservers(for device: AVCaptureDevice) {
        let nc = NotificationCenter.default
        let discObs = nc.addObserver(
            forName: .AVCaptureDeviceWasDisconnected,
            object: device,
            queue: observerQueue
        ) { [weak self] _ in
            self?.notifyEnded("Camera disconnected")
        }
        let errObs = nc.addObserver(
            forName: .AVCaptureSessionRuntimeError,
            object: session,
            queue: observerQueue
        ) { [weak self] note in
            let err = note.userInfo?[AVCaptureSessionErrorKey] as? NSError
            self?.notifyEnded(err?.localizedDescription ?? "Camera session error")
        }
        observers = [discObs, errObs]
    }

    private func removeObservers() {
        let nc = NotificationCenter.default
        for obs in observers {
            nc.removeObserver(obs)
        }
        observers.removeAll()
    }

    func captureOutput(
        _ output: AVCaptureOutput,
        didOutput sampleBuffer: CMSampleBuffer,
        from connection: AVCaptureConnection
    ) {
        guard !isStopped() else { return }
        guard let pixelBuffer = CMSampleBufferGetImageBuffer(sampleBuffer) else { return }
        guard CVPixelBufferGetPixelFormatType(pixelBuffer) == kCVPixelFormatType_32BGRA else { return }
        guard CVPixelBufferLockBaseAddress(pixelBuffer, .readOnly) == kCVReturnSuccess else { return }
        defer { CVPixelBufferUnlockBaseAddress(pixelBuffer, .readOnly) }

        guard let baseAddress = CVPixelBufferGetBaseAddress(pixelBuffer) else { return }
        let width = CVPixelBufferGetWidth(pixelBuffer)
        let height = CVPixelBufferGetHeight(pixelBuffer)
        let bytesPerRow = CVPixelBufferGetBytesPerRow(pixelBuffer)
        guard width > 0, height > 0, bytesPerRow >= width * 4 else { return }

        onFrame(
            ctx,
            baseAddress.assumingMemoryBound(to: UInt8.self),
            bytesPerRow,
            UInt32(width),
            UInt32(height)
        )
    }
}

@_cdecl("obs_mac_camera_start")
public func obs_mac_camera_start(
    _ uniqueId: UnsafePointer<CChar>?,
    _ ctx: UnsafeMutableRawPointer?,
    _ onOpened: ObsMacCameraOpenedCb?,
    _ onFrame: (@convention(c) (UnsafeMutableRawPointer?, UnsafePointer<UInt8>?, Int, UInt32, UInt32) -> Void)?,
    _ onEnded: (@convention(c) (UnsafeMutableRawPointer?, UnsafePointer<CChar>?) -> Void)?,
    _ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?
) -> UnsafeMutableRawPointer? {
    guard let onFrame else {
        onOpened?(ctx)
        obsMacSetError(errOut, "Missing camera frame callback")
        return nil
    }
    let idStr = uniqueId.map { String(cString: $0) } ?? ""
    let capture = ObsMacCameraCapture(
        uniqueID: idStr,
        ctx: ctx,
        onOpened: onOpened,
        onFrame: onFrame,
        onEnded: onEnded
    )
    do {
        try capture.start()
        return Unmanaged.passRetained(capture).toOpaque()
    } catch {
        obsMacSetError(errOut, error.localizedDescription)
        return nil
    }
}

@_cdecl("obs_mac_camera_stop")
public func obs_mac_camera_stop(_ handle: UnsafeMutableRawPointer?) {
    guard let handle else { return }
    let capture = Unmanaged<ObsMacCameraCapture>.fromOpaque(handle).takeUnretainedValue()
    capture.stop()
}

@_cdecl("obs_mac_camera_destroy")
public func obs_mac_camera_destroy(_ handle: UnsafeMutableRawPointer?) {
    guard let handle else { return }
    Unmanaged<ObsMacCameraCapture>.fromOpaque(handle).release()
}

