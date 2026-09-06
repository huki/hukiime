import InputMethodKit
import AppKit

@objc(HukiimeInputController)
class HukiimeInputController: IMKInputController {

    private var candidatesPanel: IMKCandidates!
    private var chineseMode = false
    private var composing = false
    private var shiftDown = false

    // Current engine slot (points into EngineManager.shared)
    private var engine: RustEngine? { EngineManager.shared.current?.engine }

    override init!(server: IMKServer!, delegate: Any!, client: Any!) {
        super.init(server: server, delegate: delegate, client: client)
        candidatesPanel = IMKCandidates(
            server: server,
            panelType: kIMKSingleColumnScrollingCandidatePanel
        )
    }

    // Tell IMKit we also want flagsChanged events (for Shift tap detection)
    override func recognizedEvents(_ sender: Any!) -> Int {
        let mask: NSEvent.EventTypeMask = [.keyDown, .flagsChanged]
        return Int(mask.rawValue)
    }

    override func handle(_ event: NSEvent!, client sender: Any!) -> Bool {
        if event.type == .flagsChanged { return handleFlagsChanged(event) }
        guard event.type == .keyDown else { return false }

        // Any key while shift is physically held → not a tap
        if event.modifierFlags.contains(.shift) { shiftDown = false }

        let mods = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
            .subtracting(.shift)

        // Ctrl+Shift → cycle to next engine
        if mods.contains(.control) && event.modifierFlags.contains(.shift) {
            switchToNextEngine(client: sender)
            return true
        }

        // Ctrl / Option combos always pass through
        if mods.contains(.control) || mods.contains(.option) { return false }

        if !chineseMode { return false }

        // PgUp/PgDn: page through candidates
        if composing {
            switch event.keyCode {
            case 116: // Page Up
                if currentPage > 0 {
                    isChangingPage = true
                    currentPage -= 1
                    updateCandidatesPage()
                    candidatesPanel.update()
                    isChangingPage = false
                }
                return true
            case 121: // Page Down
                if (currentPage + 1) * pageSize < allCandidates.count {
                    isChangingPage = true
                    currentPage += 1
                    updateCandidatesPage()
                    candidatesPanel.update()
                    isChangingPage = false
                }
                return true
            default: break
            }
        }

        guard let scalar = mappedScalar(event) else { return false }

        // BS when not composing: pass through
        if !composing, scalar.value == 0x08 { return false }

        // On page 2+: handle selkey/space directly (engine only knows page-0 indices).
        // But if the key can extend the current buffer it must go to the engine,
        // otherwise extendable keys (e.g. second `-` of `=-`) get hijacked into a
        // stale candidate commit — same class as Android B26/B27.
        if currentPage > 0, let eng = engine, !allCandidates.isEmpty {
            let ch = Character(scalar)
            if !eng.canExtend(scalar) {
                if scalar.value == 0x20 && eng.spaceIsIndex0 {
                    // Out-of-range space: consume, commit nothing (B3 parity)
                    let absIdx = currentPage * pageSize
                    if absIdx < allCandidates.count {
                        let word = allCandidates[absIdx]
                        clearPreedit(client: sender); hideCandidates()
                        commit(word, client: sender)
                        eng.reset(); composing = false
                    }
                    return true
                }
                if let selIdx = eng.selkeys.firstIndex(of: ch) {
                    // Out-of-range selkey: consume, commit nothing (B3 parity)
                    let relIdx = eng.spaceIsIndex0 ? selIdx + 1 : selIdx
                    let absIdx = currentPage * pageSize + relIdx
                    if absIdx < allCandidates.count {
                        let word = allCandidates[absIdx]
                        clearPreedit(client: sender); hideCandidates()
                        commit(word, client: sender)
                        eng.reset(); composing = false
                    }
                    return true
                }
            }
        }

        return handleEngineKey(scalar, client: sender)
    }

    // MARK: - IMKit Menu (system input source menu)

    @objc override func menu() -> NSMenu! {
        let menu = NSMenu()

        // Mode
        let modeTitle = chineseMode ? "中文" : "English"
        let modeItem = NSMenuItem(title: modeTitle, action: #selector(toggleModeFromMenu), keyEquivalent: "")
        modeItem.target = self
        menu.addItem(modeItem)

        menu.addItem(.separator())

        // Engine list
        for (i, slot) in EngineManager.shared.slots.enumerated() {
            let name = slot.engine.imeName.isEmpty ? slot.cinFilename : slot.engine.imeName
            let item = NSMenuItem(title: name, action: #selector(selectEngine(_:)), keyEquivalent: "")
            item.target = self
            item.tag = i
            item.state = (i == EngineManager.shared.currentIndex) ? .on : .off
            menu.addItem(item)
        }

        menu.addItem(.separator())

        // Setup
        let setupItem = NSMenuItem(title: "開啟設定…", action: #selector(showPreferences(_:)), keyEquivalent: "")
        setupItem.target = self
        menu.addItem(setupItem)

        return menu
    }

    @objc func toggleModeFromMenu() {
        toggleMode()
    }

    @objc func selectEngine(_ sender: NSMenuItem) {
        let idx = sender.tag
        guard idx != EngineManager.shared.currentIndex else { return }
        if composing, let c = client() {
            let raw = engine?.preedit ?? ""
            if !raw.isEmpty { commit(raw, client: c) }
            clearPreedit(client: c)
        }
        hideCandidates()
        composing = false
        EngineManager.shared.selectIndex(idx)
    }

    @objc override func showPreferences(_ sender: Any!) {
        (NSApp.delegate as? AppDelegate)?.showSetupWindow()
    }

    // MARK: - Engine switching

    private func switchToNextEngine(client: Any!) {
        if composing, let c = client {
            let raw = engine?.preedit ?? ""
            if !raw.isEmpty { commit(raw, client: c) }
            clearPreedit(client: c)
        }
        hideCandidates()
        composing = false

        _ = EngineManager.shared.nextEngine()
    }

    // MARK: - Shift tap

    private func handleFlagsChanged(_ event: NSEvent) -> Bool {
        let mods = event.modifierFlags
        let onlyShift = mods.contains(.shift)
            && !mods.contains(.control)
            && !mods.contains(.option)
            && !mods.contains(.command)

        if onlyShift {
            shiftDown = true
        } else if shiftDown {
            shiftDown = false
            if composing, let client = client() {
                clearPreedit(client: client)
            }
            toggleMode()
            return true
        }
        return false
    }

    private func toggleMode() {
        chineseMode = !chineseMode
        if !chineseMode {
            hideCandidates()
            engine?.reset()
            composing = false
        }
    }

    // MARK: - Key → engine

    private func handleEngineKey(_ scalar: Unicode.Scalar, client: Any!) -> Bool {
        guard let engine else { return false }
        let output = engine.processKey(scalar)
        return applyOutput(output, client: client)
    }

    @discardableResult
    private func applyOutput(_ output: ImeOutput, client: Any!) -> Bool {
        switch output {
        case .none:
            return false
        case .reset:
            clearPreedit(client: client)
            hideCandidates()
            composing = false
            return true
        case .preedit(let text):
            setPreedit(text, client: client)
            hideCandidates()
            composing = true
            return true
        case .candidates(let list):
            allCandidates = list
            currentPage = 0
            updateCandidatesPage()
            setPreedit(engine?.preedit ?? "", client: client)
            isChangingPage = true
            candidatesPanel.update()
            candidatesPanel.show(kIMKLocateCandidatesAboveHint)
            isChangingPage = false
            composing = true
            return true
        case .commit(let text):
            clearPreedit(client: client)
            hideCandidates()
            commit(text, client: client)
            composing = false
            return true
        case .commitAndCompose(let text, let next):
            clearPreedit(client: client)
            hideCandidates()
            commit(text, client: client)
            applyOutput(next, client: client)
            return true
        }
    }

    // MARK: - IMKCandidates delegate

    private var allCandidates: [String] = []
    private var currentCandidates: [String] = []
    private var currentPage: Int = 0
    private let pageSize = 10
    private var isChangingPage = false

    private func updateCandidatesPage() {
        let start = currentPage * pageSize
        let end = min(start + pageSize, allCandidates.count)
        currentCandidates = start < end ? Array(allCandidates[start..<end]) : []
    }

    override func candidates(_ sender: Any!) -> [Any]! {
        return currentCandidates
    }

    override func candidateSelected(_ candidateString: NSAttributedString!) {
        guard !isChangingPage else { return }
        guard let client = client() else { return }
        clearPreedit(client: client)
        hideCandidates()
        commit(candidateString.string, client: client)
        engine?.reset()
        composing = false
    }

    override func candidateSelectionChanged(_ candidateString: NSAttributedString!) {}

    // MARK: - Text client helpers

    private let noRange = NSRange(location: NSNotFound, length: NSNotFound)

    private func commit(_ text: String, client: Any!) {
        (client as AnyObject).insertText!(text, replacementRange: noRange)
    }

    private func setPreedit(_ text: String, client: Any!) {
        let attrs = mark(forStyle: kTSMHiliteSelectedRawText, at: noRange) as? [NSAttributedString.Key: Any] ?? [:]
        let attributed = NSAttributedString(string: text, attributes: attrs)
        (client as AnyObject).setMarkedText!(attributed, selectionRange: NSRange(location: text.count, length: 0), replacementRange: noRange)
    }

    private func clearPreedit(client: Any!) {
        (client as AnyObject).setMarkedText!("", selectionRange: NSRange(location: 0, length: 0), replacementRange: noRange)
    }

    private func hideCandidates() {
        candidatesPanel.hide()
        currentCandidates = []
        allCandidates = []
        currentPage = 0
    }

    // MARK: - Key mapping

    private func mappedScalar(_ event: NSEvent) -> Unicode.Scalar? {
        switch event.keyCode {
        case 51: return Unicode.Scalar(0x08)     // Backspace → BS
        case 117: return Unicode.Scalar(0x7f)    // Forward Delete → DEL
        case 53: return Unicode.Scalar(0x1b)     // Escape
        case 36, 76: return Unicode.Scalar(0x0a) // Return / Numpad Enter → LF
        default:
            return event.characters?.unicodeScalars.first
        }
    }

    // MARK: - Activation

    override func activateServer(_ sender: Any!) {
        super.activateServer(sender)
    }

    override func deactivateServer(_ sender: Any!) {
        if composing, let client = sender {
            let raw = engine?.preedit ?? ""
            if !raw.isEmpty { commit(raw, client: client) }
            clearPreedit(client: client)
        }
        hideCandidates()
        engine?.reset()
        composing = false
        super.deactivateServer(sender)
    }
}
