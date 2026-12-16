import Cocoa

class SetupWindowController: NSWindowController, NSTableViewDataSource, NSTableViewDelegate {
    static let shared = SetupWindowController()

    private var tableView = NSTableView()
    private var scrollView = NSScrollView()
    private var addBtn = NSButton()
    private var removeBtn = NSButton()
    private var statusLabel = NSTextField(labelWithString: "")

    private var entries: [EngineEntryJSON] = []

    convenience init() {
        let win = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 480, height: 320),
            styleMask: [.titled, .closable, .resizable],
            backing: .buffered,
            defer: false
        )
        win.title = "虎崎輸入法 Setup"
        win.center()
        self.init(window: win)
        buildUI()
    }

    // MARK: - UI

    private func buildUI() {
        guard let content = window?.contentView else { return }

        let title = NSTextField(labelWithString: "Input Method Engines")
        title.font = .boldSystemFont(ofSize: 14)
        title.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(title)

        let cinCol = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("cin"))
        cinCol.title = ".cin file"
        cinCol.width = 160

        let tomlCol = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("toml"))
        tomlCol.title = ".toml file"
        tomlCol.width = 140

        let nameCol = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("name"))
        nameCol.title = "Name"
        nameCol.width = 100

        tableView.addTableColumn(cinCol)
        tableView.addTableColumn(tomlCol)
        tableView.addTableColumn(nameCol)
        tableView.dataSource = self
        tableView.delegate = self
        tableView.allowsMultipleSelection = false

        scrollView.documentView = tableView
        scrollView.hasVerticalScroller = true
        scrollView.borderType = .bezelBorder
        scrollView.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(scrollView)

        addBtn.title = "Add Engine…"
        addBtn.bezelStyle = .rounded
        addBtn.target = self
        addBtn.action = #selector(addEngine)
        addBtn.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(addBtn)

        removeBtn.title = "Remove"
        removeBtn.bezelStyle = .rounded
        removeBtn.target = self
        removeBtn.action = #selector(removeEngine)
        removeBtn.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(removeBtn)

        let doneBtn = NSButton(frame: .zero)
        doneBtn.title = "Done"
        doneBtn.bezelStyle = .rounded
        doneBtn.keyEquivalent = "\r"
        doneBtn.target = self
        doneBtn.action = #selector(done)
        doneBtn.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(doneBtn)

        statusLabel.translatesAutoresizingMaskIntoConstraints = false
        statusLabel.textColor = .secondaryLabelColor
        statusLabel.font = .systemFont(ofSize: 11)
        content.addSubview(statusLabel)

        NSLayoutConstraint.activate([
            title.topAnchor.constraint(equalTo: content.topAnchor, constant: 16),
            title.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 16),

            scrollView.topAnchor.constraint(equalTo: title.bottomAnchor, constant: 10),
            scrollView.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 16),
            scrollView.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -16),
            scrollView.bottomAnchor.constraint(equalTo: addBtn.topAnchor, constant: -12),

            addBtn.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 16),
            addBtn.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -16),

            removeBtn.leadingAnchor.constraint(equalTo: addBtn.trailingAnchor, constant: 8),
            removeBtn.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -16),

            statusLabel.leadingAnchor.constraint(equalTo: removeBtn.trailingAnchor, constant: 12),
            statusLabel.centerYAnchor.constraint(equalTo: addBtn.centerYAnchor),
            statusLabel.trailingAnchor.constraint(lessThanOrEqualTo: doneBtn.leadingAnchor, constant: -8),

            doneBtn.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -16),
            doneBtn.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -16),
        ])

        reloadEntries()
    }

    // MARK: - Data

    private func reloadEntries() {
        entries = EngineManager.shared.loadEngineEntries(from: EngineManager.supportDir())
        tableView.reloadData()
        updateStatus()
    }

    private func saveEntries() {
        EngineManager.shared.saveEngineEntries(entries)
        EngineManager.shared.load()
        updateStatus()
    }

    private func updateStatus() {
        if entries.isEmpty {
            statusLabel.stringValue = "No engines — add a .cin file to get started."
            statusLabel.textColor = .secondaryLabelColor
        } else {
            statusLabel.stringValue = "\(entries.count) engine(s) ready. Use Ctrl+Shift to switch."
            statusLabel.textColor = .systemGreen
        }
    }

    // MARK: - Actions

    @objc private func addEngine() {
        let panel = NSOpenPanel()
        panel.message = "Select a .cin file"
        panel.allowsMultipleSelection = false
        guard panel.runModal() == .OK, let src = panel.url else { return }

        let dir = EngineManager.supportDir()
        let cinFilename = src.lastPathComponent
        let dest = dir.appendingPathComponent(cinFilename)

        do {
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            if FileManager.default.fileExists(atPath: dest.path) {
                try FileManager.default.removeItem(at: dest)
            }
            try FileManager.default.copyItem(at: src, to: dest)
        } catch {
            showError("Failed to copy \(cinFilename): \(error.localizedDescription)")
            return
        }

        // Extract cname from .cin for the name field
        let cinContent = (try? String(contentsOf: dest, encoding: .utf8)) ?? ""
        let name = extractCname(from: cinContent)

        // Auto-import matching .toml if it exists alongside the .cin
        let tomlFilename = (cinFilename as NSString).deletingPathExtension + ".toml"
        let tomlSrc = src.deletingLastPathComponent().appendingPathComponent(tomlFilename)
        var tomlEntry: String? = nil
        if FileManager.default.fileExists(atPath: tomlSrc.path) {
            let tomlDest = dir.appendingPathComponent(tomlFilename)
            if (try? FileManager.default.copyItem(at: tomlSrc, to: tomlDest)) != nil {
                tomlEntry = tomlFilename
            }
        }

        entries.append(EngineEntryJSON(cin: cinFilename, toml: tomlEntry, name: name))
        saveEntries()
        tableView.reloadData()
    }

    @objc private func removeEngine() {
        let row = tableView.selectedRow
        guard row >= 0, row < entries.count else { return }
        entries.remove(at: row)
        saveEntries()
        tableView.reloadData()
    }

    @objc private func done() { window?.close() }

    // MARK: - NSTableViewDataSource / Delegate

    func numberOfRows(in tableView: NSTableView) -> Int { entries.count }

    func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int) -> NSView? {
        let entry = entries[row]
        let text: String
        switch tableColumn?.identifier.rawValue {
        case "cin":  text = entry.cin
        case "toml": text = entry.toml ?? "—"
        case "name": text = entry.name ?? "—"
        default:     text = ""
        }
        let cell = NSTextField(labelWithString: text)
        cell.lineBreakMode = .byTruncatingMiddle
        return cell
    }

    // MARK: - Helpers

    private func extractCname(from cin: String) -> String? {
        for line in cin.components(separatedBy: .newlines) {
            let t = line.trimmingCharacters(in: .whitespaces)
            if t.hasPrefix("%tcname") || t.hasPrefix("%cname") {
                let parts = t.components(separatedBy: .whitespaces)
                if parts.count >= 2 { return parts.dropFirst().joined(separator: " ") }
            }
        }
        return nil
    }

    private func showError(_ message: String) {
        let alert = NSAlert()
        alert.messageText = "Error"
        alert.informativeText = message
        alert.runModal()
    }
}
