import Cocoa
import InputMethodKit

class AppDelegate: NSObject, NSApplicationDelegate {
    var server: IMKServer!
    var statusItem: NSStatusItem?

    func applicationDidFinishLaunching(_ notification: Notification) {
        guard
            let name = Bundle.main.infoDictionary?["InputMethodConnectionName"] as? String,
            let bundleId = Bundle.main.bundleIdentifier
        else { fatalError("hukiime: missing IMKit plist keys") }

        server = IMKServer(name: name, bundleIdentifier: bundleId)
        NSLog("hukiime: IMKServer started (%@)", name)

        registerInputSource()
        setupStatusItem()

        EngineManager.shared.load()
        if EngineManager.shared.slots.isEmpty {
            showSetupWindow()
        }
    }

    // MARK: - Engine loading (called from controllers)

    static func loadEngine() -> RustEngine? {
        return EngineManager.shared.current?.engine
    }

    // MARK: - Status item (menu bar)

    func setupStatusItem() {
        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        updateStatusItem(chinese: false)
    }

    func updateStatusItem(chinese: Bool, slot: EngineSlot? = nil) {
        guard let btn = statusItem?.button else { return }
        if !chinese {
            btn.image = nil
            btn.title = "EN"
            return
        }
        let s = slot ?? EngineManager.shared.current
        if let s = s, let img = EngineManager.shared.icon(for: s) {
            img.size = NSSize(width: 18, height: 18)
            btn.image = img
            btn.title = ""
        } else {
            btn.image = nil
            btn.title = s?.engine.imeName.isEmpty == false ? s!.engine.imeName : "中"
        }
    }

    // MARK: - Input source registration

    private func registerInputSource() {
        let url = Bundle.main.bundleURL as CFURL
        let err = TISRegisterInputSource(url)
        NSLog("hukiime: TISRegisterInputSource → %d", err)

        let bundleId = Bundle.main.bundleIdentifier! as CFString
        let query = [kTISPropertyBundleID as String: bundleId] as CFDictionary
        let sources = TISCreateInputSourceList(query, true)?.takeRetainedValue() as? [TISInputSource]
        NSLog("hukiime: TIS sources found: %d", sources?.count ?? 0)
    }

    // MARK: - Setup

    func showSetupWindow() {
        SetupWindowController.shared.showWindow(nil)
        NSApp.activate(ignoringOtherApps: true)
    }
}
