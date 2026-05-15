import Cocoa

/// Minimal setup window: lets the user import dayi3.cin and dayi3.toml
/// into ~/Library/Application Support/Hukiime/.
class SetupWindowController: NSWindowController {
    static let shared = SetupWindowController()

    private var cinLabel  = NSTextField(labelWithString: ".cin:  not imported")
    private var tomlLabel = NSTextField(labelWithString: ".toml: not imported")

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

    private var statusLabel = NSTextField(labelWithString: "")
    private var doneBtn: NSButton!

    private func buildUI() {
        guard let content = window?.contentView else { return }

        let title = NSTextField(labelWithString: "Import input method data files")
        title.font = .boldSystemFont(ofSize: 14)
        title.frame = NSRect(x: 20, y: 180, width: 360, height: 24)
        content.addSubview(title)

        cinLabel.frame  = NSRect(x: 20, y: 145, width: 360, height: 20)
        tomlLabel.frame = NSRect(x: 20, y: 120, width: 360, height: 20)
        content.addSubview(cinLabel)
        content.addSubview(tomlLabel)

        let cinBtn = makeButton("Import .cin file…", y: 82, action: #selector(importCin))
        let tomlBtn = makeButton("Import .toml file…", y: 50, action: #selector(importToml))
        content.addSubview(cinBtn)
        content.addSubview(tomlBtn)

        statusLabel.frame = NSRect(x: 20, y: 20, width: 260, height: 20)
        statusLabel.textColor = .secondaryLabelColor
        statusLabel.font = .systemFont(ofSize: 12)
        content.addSubview(statusLabel)

        doneBtn = NSButton(frame: NSRect(x: 290, y: 16, width: 90, height: 28))
        doneBtn.title = "Done"
        doneBtn.bezelStyle = .rounded
        doneBtn.keyEquivalent = "\r"
        doneBtn.target = self
        doneBtn.action = #selector(done)
        content.addSubview(doneBtn)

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

    @objc private func importCin()  { importFile(dest: "table.cin",  ext: "cin",  label: cinLabel) }
    @objc private func importToml() { importFile(dest: "config.toml", ext: "toml", label: tomlLabel) }
    @objc private func done() { window?.close() }

    private func importFile(dest destName: String, ext: String, label: NSTextField) {
        let panel = NSOpenPanel()
        panel.message = "Select your .\(ext) file"
        guard panel.runModal() == .OK, let src = panel.url else { return }
        let dest = supportDir().appendingPathComponent(destName)
        do {
            try FileManager.default.createDirectory(at: supportDir(), withIntermediateDirectories: true)
            if FileManager.default.fileExists(atPath: dest.path) {
                try FileManager.default.removeItem(at: dest)
            }
            try FileManager.default.copyItem(at: src, to: dest)
            label.stringValue = ".\(ext): ✓  \(src.lastPathComponent)"
        } catch {
            label.stringValue = ".\(ext): error – \(error.localizedDescription)"
        }
        refreshLabels()
    }

    private func refreshLabels() {
        let dir = supportDir()
        let hasCin  = FileManager.default.fileExists(atPath: dir.appendingPathComponent("table.cin").path)
        let hasToml = FileManager.default.fileExists(atPath: dir.appendingPathComponent("config.toml").path)
        if !hasCin  { cinLabel.stringValue  = ".cin:  not imported" }
        if !hasToml { tomlLabel.stringValue = ".toml: not imported" }
        if hasCin && hasToml {
            statusLabel.stringValue = "Ready. Please relaunch the input method."
            statusLabel.textColor = .systemGreen
        } else {
            statusLabel.stringValue = "Import both files to get started."
            statusLabel.textColor = .secondaryLabelColor
        }
    }

    private func supportDir() -> URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Hukiime")
    }
}
