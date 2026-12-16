import Foundation
import AppKit

// ── EngineSlot ────────────────────────────────────────────────────────────

struct EngineSlot {
    let engine: RustEngine
    let cinFilename: String   // relative filename, e.g. "dayi3.cin"
    let iconName: String?     // stem for icon lookup, e.g. "dayi3"
}

// ── Codable for engines.toml JSON ────────────────────────────────────────

struct EngineEntryJSON: Codable {
    var cin: String
    var toml: String?
    var name: String?
}

// ── EngineManager ─────────────────────────────────────────────────────────

final class EngineManager {

    static let shared = EngineManager()

    private(set) var slots: [EngineSlot] = []
    private(set) var currentIndex: Int = 0

    var current: EngineSlot? { slots.isEmpty ? nil : slots[currentIndex] }

    private init() {}

    // MARK: - Loading

    func load() {
        let dir = supportDir()
        slots = []
        currentIndex = 0

        // Try engines.toml first
        let entries = loadEngineEntries(from: dir)
        if !entries.isEmpty {
            for entry in entries {
                if let slot = makeSlot(entry: entry, dir: dir) {
                    slots.append(slot)
                }
            }
            if !slots.isEmpty { return }
        }

        // Fallback: legacy table.cin + config.toml
        if let slot = makeLegacySlot(dir: dir) {
            slots = [slot]
        }
    }

    // MARK: - Switching

    func selectIndex(_ idx: Int) {
        guard idx < slots.count else { return }
        if idx != currentIndex { current?.engine.reset() }
        currentIndex = idx
    }

    @discardableResult
    func nextEngine() -> EngineSlot? {
        guard slots.count > 1 else { return current }
        current?.engine.reset()
        currentIndex = (currentIndex + 1) % slots.count
        return current
    }

    // MARK: - engines.toml read/write via Rust FFI

    func loadEngineEntries(from dir: URL) -> [EngineEntryJSON] {
        guard let raw = dir.path.withCString({ hukiime_load_engines_json($0) }) else { return [] }
        defer { hukiime_free_string(raw) }
        let data = Data(String(cString: raw).utf8)
        return (try? JSONDecoder().decode([EngineEntryJSON].self, from: data)) ?? []
    }

    func saveEngineEntries(_ entries: [EngineEntryJSON]) {
        guard let json = try? JSONEncoder().encode(entries),
              let jsonStr = String(data: json, encoding: .utf8) else { return }
        let dir = supportDir()
        dir.path.withCString { dirPtr in
            jsonStr.withCString { jsonPtr in
                _ = hukiime_save_engines_json(dirPtr, jsonPtr)
            }
        }
    }

    // MARK: - Engine construction

    private func makeSlot(entry: EngineEntryJSON, dir: URL) -> EngineSlot? {
        let cinURL = dir.appendingPathComponent(entry.cin)
        guard let cin = try? String(contentsOf: cinURL, encoding: .utf8) else { return nil }

        let toml: String
        if let tomlFile = entry.toml {
            toml = (try? String(contentsOf: dir.appendingPathComponent(tomlFile), encoding: .utf8)) ?? ""
        } else {
            toml = ""
        }

        guard let engine = RustEngine(cinContent: cin, tomlContent: toml) else { return nil }
        let iconName = entry.cin.replacingOccurrences(of: ".cin", with: "")
        return EngineSlot(engine: engine, cinFilename: entry.cin, iconName: iconName)
    }

    private func makeLegacySlot(dir: URL) -> EngineSlot? {
        guard
            let cin  = try? String(contentsOf: dir.appendingPathComponent("table.cin"),   encoding: .utf8),
            let toml = try? String(contentsOf: dir.appendingPathComponent("config.toml"), encoding: .utf8),
            let engine = RustEngine(cinContent: cin, tomlContent: toml)
        else { return nil }
        return EngineSlot(engine: engine, cinFilename: "table.cin", iconName: nil)
    }

    // MARK: - Icon lookup

    func icon(for slot: EngineSlot) -> NSImage? {
        guard let stem = slot.iconName else { return nil }
        let iconURL = supportDir().appendingPathComponent("icons").appendingPathComponent("\(stem).png")
        guard FileManager.default.fileExists(atPath: iconURL.path) else { return nil }
        return NSImage(contentsOf: iconURL)
    }

    // MARK: - Support directory

    static func supportDir() -> URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Hukiime")
    }

    func supportDir() -> URL { EngineManager.supportDir() }
}
