import Cocoa

/// Minimal setup window: lets the user import dayi3.cin and dayi3.toml
/// into ~/Library/Application Support/Hukiime/.
class SetupWindowController: NSWindowController {
    static let shared = SetupWindowController()

    private var cinLabel  = NSTextField(labelWithString: "dayi3.cin:  not imported")
    private var tomlLabel = NSTextField(labelWithString: "dayi3.toml: not imported")

    convenience init() {
        let win = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 400, height: 220),
            styleMask: [.titled, .closable],
            backing: .buffered,
            defer: false
        )
        win.title = "虎崎輸入法 Setup"
        win.center()
        self.init(window: win)
        buildUI()
    }

    private func buildUI() {
        guard let content = window?.contentView else { return }

        let title = NSTextField(labelWithString: "Import input method data files")
        title.font = .boldSystemFont(ofSize: 14)
        title.frame = NSRect(x: 20, y: 170, width: 360, height: 24)
        content.addSubview(title)

        cinLabel.frame  = NSRect(x: 20, y: 130, width: 360, height: 20)
        tomlLabel.frame = NSRect(x: 20, y: 105, width: 360, height: 20)
        content.addSubview(cinLabel)
        content.addSubview(tomlLabel)

        let cinBtn = makeButton("Import dayi3.cin…", y: 65, action: #selector(importCin))
        let tomlBtn = makeButton("Import dayi3.toml…", y: 35, action: #selector(importToml))
        content.addSubview(cinBtn)
        content.addSubview(tomlBtn)

        refreshLabels()
    }

    private func makeButton(_ title: String, y: CGFloat, action: Selector) -> NSButton {
        let btn = NSButton(frame: NSRect(x: 20, y: y, width: 200, height: 28))
        btn.title = title
        btn.bezelStyle = .rounded
        btn.target = self
        btn.action = action
        return btn
    }

    @objc private func importCin() { importFile(name: "dayi3.cin", label: cinLabel) }
    @objc private func importToml() { importFile(name: "dayi3.toml", label: tomlLabel) }

    private func importFile(name: String, label: NSTextField) {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.plainText]
        panel.message = "Select \(name)"
        guard panel.runModal() == .OK, let src = panel.url else { return }
        let dest = supportDir().appendingPathComponent(name)
        do {
            try FileManager.default.createDirectory(at: supportDir(), withIntermediateDirectories: true)
            if FileManager.default.fileExists(atPath: dest.path) {
                try FileManager.default.removeItem(at: dest)
            }
            try FileManager.default.copyItem(at: src, to: dest)
            label.stringValue = "\(name): ✓ imported"
        } catch {
            label.stringValue = "\(name): error – \(error.localizedDescription)"
        }
    }

    private func refreshLabels() {
        let dir = supportDir()
        let hasCin  = FileManager.default.fileExists(atPath: dir.appendingPathComponent("dayi3.cin").path)
        let hasToml = FileManager.default.fileExists(atPath: dir.appendingPathComponent("dayi3.toml").path)
        cinLabel.stringValue  = "dayi3.cin:  \(hasCin  ? "✓ imported" : "not imported")"
        tomlLabel.stringValue = "dayi3.toml: \(hasToml ? "✓ imported" : "not imported")"
    }

    private func supportDir() -> URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Hukiime")
    }
}
