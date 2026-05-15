import Cocoa
import InputMethodKit

class AppDelegate: NSObject, NSApplicationDelegate {
    var server: IMKServer!

    func applicationDidFinishLaunching(_ notification: Notification) {
        guard
            let name = Bundle.main.infoDictionary?["InputMethodConnectionName"] as? String,
            let bundleId = Bundle.main.bundleIdentifier
        else { fatalError("hukiime: missing IMKit plist keys") }

        server = IMKServer(name: name, bundleIdentifier: bundleId)
        NSLog("hukiime: IMKServer started (%@)", name)

        registerInputSource()

        if AppDelegate.loadEngine() == nil {
            showSetupWindow()
        }
    }

    // MARK: - Engine loading (shared helper called from controllers too)

    static func loadEngine() -> RustEngine? {
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first?
            .appendingPathComponent("Hukiime")
        guard
            let dir = support,
            let cin  = try? String(contentsOf: dir.appendingPathComponent("table.cin"),   encoding: .utf8),
            let toml = try? String(contentsOf: dir.appendingPathComponent("config.toml"), encoding: .utf8)
        else { return nil }
        return RustEngine(cinContent: cin, tomlContent: toml)
    }

    // MARK: - Input source registration

    private func registerInputSource() {
        let url = Bundle.main.bundleURL as CFURL
        let err = TISRegisterInputSource(url)
        NSLog("hukiime: TISRegisterInputSource → %d", err)

        // List what TIS can see after registration attempt
        let bundleId = Bundle.main.bundleIdentifier! as CFString
        let query = [kTISPropertyBundleID as String: bundleId] as CFDictionary
        let sources = TISCreateInputSourceList(query, true)?.takeRetainedValue() as? [TISInputSource]
        NSLog("hukiime: TIS sources found: %d", sources?.count ?? 0)
    }

    // MARK: - Setup

    private func showSetupWindow() {
        SetupWindowController.shared.showWindow(nil)
        NSApp.activate(ignoringOtherApps: true)
    }
}
