import InputMethodKit
import AppKit

@objc(HukiimeInputController)
class HukiimeInputController: IMKInputController {

    // One engine per controller (per text-input client). Engine state resets on window switch.
    private var engine: RustEngine?
    private var candidatesPanel: IMKCandidates!
    private var chineseMode = false
    private var composing = false
    // Shift tap detection: true from shift-down until another key is pressed or shift-up
    private var shiftDown = false

    override init!(server: IMKServer!, delegate: Any!, client: Any!) {
        super.init(server: server, delegate: delegate, client: client)
        candidatesPanel = IMKCandidates(
            server: server,
            panelType: kIMKSingleColumnScrollingCandidatePanel
        )
        engine = AppDelegate.loadEngine()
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
            .subtracting(.shift)  // ignore shift for this check
        // Ctrl / Option combos always pass through
        if mods.contains(.control) || mods.contains(.option) { return false }

        if !chineseMode { return false }

        guard let scalar = mappedScalar(event) else { return false }
        return handleEngineKey(scalar, client: sender)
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
            // Shift released without any other key → tap → toggle mode
            if !composing {
                toggleMode()
                return true
            }
        }
        return false
    }

    private func toggleMode() {
        chineseMode.toggle()
        if !chineseMode {
            hideCandidates()
            engine?.reset()
            composing = false
        }
        // Show a brief OSD (optional: just log for now)
        NSLog("hukiime: mode → %@", chineseMode ? "Chinese" : "English")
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
            currentCandidates = list
            setPreedit(engine?.preedit ?? "", client: client)
            candidatesPanel.update()
            candidatesPanel.show(kIMKLocateCandidatesAboveHint)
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

    private var currentCandidates: [String] = []

    override func candidates(_ sender: Any!) -> [Any]! {
        return currentCandidates
    }

    override func candidateSelected(_ candidateString: NSAttributedString!) {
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
    }

    // MARK: - Key mapping

    // Translates NSEvent keyCode + characters into a Unicode.Scalar for the engine.
    // Remaps macOS special keys to the chars the engine expects.
    private func mappedScalar(_ event: NSEvent) -> Unicode.Scalar? {
        switch event.keyCode {
        case 51: return Unicode.Scalar(0x08)   // Backspace → BS
        case 117: return Unicode.Scalar(0x7f)  // Forward Delete → DEL
        case 53: return Unicode.Scalar(0x1b)   // Escape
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
            // Commit raw buffer on focus loss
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
