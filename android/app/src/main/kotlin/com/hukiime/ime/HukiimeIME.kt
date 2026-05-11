package com.hukiime.ime

import android.inputmethodservice.InputMethodService
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import java.io.File

class HukiimeIME : InputMethodService() {

    private var engine: RustEngine? = null
    private var chineseMode = false
    private var keyboardView: DayiKeyboardView? = null
    private var keyLabels: Map<Char, String> = emptyMap()
    private var preeditText: String = ""

    override fun onCreate() {
        super.onCreate()
        tryLoadEngine()
    }

    private fun tryLoadEngine() {
        val cinFile = File(filesDir, "input.cin")
        if (!cinFile.exists()) return
        val cin = cinFile.readText()
        val tomlFile = File(filesDir, "input.toml")
        val toml = if (tomlFile.exists()) tomlFile.readText() else DEFAULT_TOML
        engine = RustEngine(cin, toml)
        keyLabels = buildKeyLabels(engine!!)
    }

    private fun buildKeyLabels(eng: RustEngine): Map<Char, String> {
        val labels = mutableMapOf<Char, String>()
        for (ch in 'a'..'z') {
            val first = when (val out = eng.processKey(ch)) {
                is EngineOutput.Commit -> out.text
                is EngineOutput.Candidates -> out.list.firstOrNull()
                is EngineOutput.CommitAndCompose -> out.text
                is EngineOutput.Preedit -> {
                    // Ambiguous state: space reveals candidates without committing
                    when (val out2 = eng.processKey(' ')) {
                        is EngineOutput.Candidates -> out2.list.firstOrNull()
                        is EngineOutput.Commit -> out2.text
                        else -> null
                    }
                }
                else -> null
            }
            if (!first.isNullOrEmpty()) labels[ch] = first
            eng.reset()
        }
        return labels
    }

    override fun onCreateInputView(): View {
        val view = DayiKeyboardView(this,
            onKey = { key -> handleKey(key) },
            onImportCin = { launchSetup() },
        )
        view.onCandidateSelect = { idx -> handleCandidateSelect(idx) }
        view.setKeyLabels(keyLabels)
        keyboardView = view
        view.setEngineReady(engine != null)
        return view
    }

    override fun onStartInput(info: EditorInfo?, restarting: Boolean) {
        super.onStartInput(info, restarting)
        if (engine == null) tryLoadEngine()
        engine?.reset()
        preeditText = ""
        keyboardView?.setEngineReady(engine != null)
    }

    private fun launchSetup() {
        val intent = android.content.Intent(this, SetupActivity::class.java).apply {
            addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        startActivity(intent)
    }

    private fun handleCandidateSelect(absIndex: Int) {
        val eng = engine ?: return
        val all = eng.candidates()
        if (absIndex !in all.indices) return
        currentInputConnection?.commitText(all[absIndex], 1)
        clearPreedit()
        eng.reset()
        keyboardView?.updateCandidates(emptyList())
    }

    private fun handleKey(key: Char) {
        val eng = engine ?: return

        when {
            key == DayiKeyboardView.KEY_MODE_TOGGLE -> {
                chineseMode = !chineseMode
                eng.reset()
                keyboardView?.updateChineseMode(chineseMode)
                clearPreedit()
                return
            }
            key == '\t' -> {
                sendDownUpKeyEvents(KeyEvent.KEYCODE_TAB)
                return
            }
            key == '\b' -> {
                if (!chineseMode || preeditText.isEmpty()) {
                    sendDownUpKeyEvents(KeyEvent.KEYCODE_DEL)
                } else {
                    val output = eng.processKey('\b')
                    handleOutput(output)
                }
                return
            }
            !chineseMode -> {
                currentInputConnection?.commitText(key.toString(), 1)
                return
            }
        }

        // If candidates are showing, check if key is a selkey and commit page-aware
        val allCandidates = eng.candidates()
        if (allCandidates.isNotEmpty()) {
            val absIdx = resolveSelkey(eng, key, keyboardView?.candidatePage() ?: 0)
            if (absIdx != null) {
                handleCandidateSelect(absIdx)
                return
            }
        }

        // Space with no preedit = insert literal space
        if (key == ' ' && preeditText.isEmpty()) {
            currentInputConnection?.commitText(" ", 1)
            return
        }

        val output = eng.processKey(key)
        handleOutput(output)
        keyboardView?.updateCandidates(eng.candidates())
    }

    private fun resolveSelkey(eng: RustEngine, key: Char, page: Int): Int? {
        val selkeys = eng.selkeys()
        val relIdx = if (eng.spaceIsIndex0()) {
            when (key) {
                ' ' -> 0
                else -> selkeys.indexOf(key).takeIf { it >= 0 }?.plus(1)
            }
        } else {
            selkeys.indexOf(key).takeIf { it >= 0 }
        }
        return relIdx?.let { page * 10 + it }
    }

    private fun handleOutput(output: EngineOutput) {
        when (output) {
            is EngineOutput.Commit -> {
                currentInputConnection?.commitText(output.text, 1)
                clearPreedit()
                keyboardView?.updateCandidates(emptyList())
            }
            is EngineOutput.Preedit -> setPreedit(output.text)
            is EngineOutput.Candidates -> { /* bar updated by caller */ }
            is EngineOutput.CommitAndCompose -> {
                currentInputConnection?.commitText(output.text, 1)
                handleOutput(output.next)
            }
            is EngineOutput.Reset -> {
                clearPreedit()
                keyboardView?.updateCandidates(emptyList())
            }
            is EngineOutput.None -> {}
        }
    }

    private fun setPreedit(text: String) {
        preeditText = text
        currentInputConnection?.setComposingText(text, 1)
    }

    private fun clearPreedit() {
        preeditText = ""
        currentInputConnection?.finishComposingText()
    }

    override fun onDestroy() {
        engine?.destroy()
        super.onDestroy()
    }

    companion object {
        // Minimal fallback config used when the user has not imported a .toml.
        // All values here match standard Dayi 3-key behaviour.
        const val DEFAULT_TOML = """
[mode]
mode_key = "="

[selection]
selkeys = ["'", "[", "]", "-", "\\", "\"", "{", "}", "_"]
space_is_index0 = true

[commit]
auto_commit_single = true
auto_full_up = true

[switching]
style = "standalone"
toggle_key = "shift"
default_chinese = false
"""
    }
}
