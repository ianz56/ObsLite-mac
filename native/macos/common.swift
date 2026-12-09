import Foundation

@_cdecl("obs_mac_free_string")
public func obs_mac_free_string(_ ptr: UnsafeMutablePointer<CChar>?) {
    if let ptr {
        free(ptr)
    }
}

@_cdecl("obs_mac_free_bytes")
public func obs_mac_free_bytes(_ ptr: UnsafeMutablePointer<UInt8>?) {
    if let ptr {
        free(ptr)
    }
}

func obsMacMakeCString(_ value: String) -> UnsafeMutablePointer<CChar>? {
    value.withCString { strdup($0) }
}

func obsMacSetError(_ errOut: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>?, _ message: String) {
    guard let errOut else { return }
    errOut.pointee = obsMacMakeCString(message)
}
