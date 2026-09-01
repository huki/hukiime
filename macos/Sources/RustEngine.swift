import Foundation

final class RustEngine {
    private let ptr: UnsafeMutableRawPointer
    let spaceIsIndex0: Bool
    let selkeys: [Character]
    let imeName: String

    init?(cinContent: String, tomlContent: String) {
        guard let p = cinContent.withCString({ cin in
            tomlContent.withCString { toml in hukiime_create(cin, toml) }
        }) else { return nil }
        ptr = p
        spaceIsIndex0 = hukiime_space_is_index0(p) != 0
        if let sk = hukiime_get_selkeys(p) {
            selkeys = Array(String(cString: sk))
            hukiime_free_string(sk)
        } else {
            selkeys = []
        }
        if let n = hukiime_get_ime_name(p) {
            imeName = String(cString: n)
            hukiime_free_string(n)
        } else {
            imeName = ""
        }
    }

    func processKey(_ scalar: Unicode.Scalar) -> ImeOutput {
        guard let raw = hukiime_process_key(ptr, scalar.value) else { return .none }
        defer { hukiime_free_string(raw) }
        return ImeOutput(json: String(cString: raw))
    }

    var preedit: String {
        guard let s = hukiime_get_preedit(ptr) else { return "" }
        defer { hukiime_free_string(s) }
        return String(cString: s)
    }

    var candidates: [String] {
        guard let s = hukiime_get_candidates(ptr) else { return [] }
        defer { hukiime_free_string(s) }
        let data = Data(String(cString: s).utf8)
        return (try? JSONDecoder().decode([String].self, from: data)) ?? []
    }

    func canExtend(_ scalar: Unicode.Scalar) -> Bool {
        hukiime_can_extend(ptr, scalar.value) != 0
    }

    func reset() { hukiime_reset(ptr) }

    deinit { hukiime_destroy(ptr) }
}
