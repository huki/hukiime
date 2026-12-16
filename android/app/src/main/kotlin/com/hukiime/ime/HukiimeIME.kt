package com.hukiime.ime

import android.content.res.Configuration
import android.inputmethodservice.InputMethodService
import android.os.SystemClock
import android.util.Log
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import java.io.File

class HukiimeIME : InputMethodService() {

    private var engine: RustEngine? = null
    private var chineseMode = false
    private var keyboardView: DayiKeyboardView? = null
    private var hardKeyboardConnected = false
    private var keyLabels: Map<Char, String> = emptyMap()
    private var imeName: String = ""
    private var preeditText: String = ""
    private var shiftAlone = false
    // Hot reload tracking: record the loaded table files and their source mtime;
    // on focus, use the mtime fast-check to decide whether to re-read the file
    private var loadedCin = ""
    private var loadedToml = ""
    private var loadedCinMtime = 0L
    private var loadedTomlMtime = 0L
    private val shiftedSymbols = setOf(
        '!', '@', '#', '$', '%', '^', '&', '*', '(', ')',
        '_', '+', '~', '{', '}', '|', ':', '"', '<', '>', '?'
    )

    override fun onCreate() {
        super.onCreate()
        tryLoadEngine()
    }

    private fun tryLoadEngine() {
        val cinFile = File(filesDir, "input.cin")
        if (!cinFile.exists()) {
            // Auto-import from the app's external files dir.
            // On Android TV (no file picker) adb-push the files here:
            //   /sdcard/Android/data/com.hukiime.ime/files/input.cin
            // This per-app dir needs no storage permission on any API level,
            // so it keeps working where the legacy /sdcard auto-import died (API 33+).
            val extDir = getExternalFilesDir(null)
            if (extDir != null) {
                val extCin = File(extDir, "input.cin")
                if (extCin.exists()) {
                    extCin.copyTo(cinFile, overwrite = true)
                    val extToml = File(extDir, "input.toml")
                    if (extToml.exists()) extToml.copyTo(File(filesDir, "input.toml"), overwrite = true)
                }
            }
        }
        if (!cinFile.exists()) return
        val cin = cinFile.readText()
        val tomlFile = File(filesDir, "input.toml")
        val toml = if (tomlFile.exists()) tomlFile.readText() else DEFAULT_TOML
        val eng = rustEngineOrNull(cin, toml)
        if (eng == null) return
        engine = eng
        loadedCin = cin
        loadedToml = toml
        loadedCinMtime = cinFile.lastModified()
        loadedTomlMtime = tomlFile.lastModified()
        chineseMode = eng.defaultChinese()
        keyLabels = buildKeyLabels(eng)
        imeName = extractCinName(cin)
        keyboardView?.setImeName(imeName)
    }

    /** Create the native engine; any error (.so not loaded, parse failure, ...) returns null (no crash). */
    private fun rustEngineOrNull(cin: String, toml: String): RustEngine? =
        try {
            RustEngine(cin, toml)
        } catch (t: Throwable) {
            Log.w(TAG, "failed to init RustEngine", t)
            null
        }

    // extractCinName / resolveSelkey / counterRotateNavKey(rotation, keyCode) are
    // pure helpers; they live in the companion object below (internal: unit-test seam).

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

    // Always show the input view (compact when physical keyboard connected) so the
    // embedded candidate bar is always available, regardless of Android/OEM policy
    // for the separate candidates view (which Samsung suppresses on One UI 7+).
    override fun onEvaluateInputViewShown(): Boolean = true

    override fun onCreateInputView(): View {
        val hasHW = hasHardwareKeyboard()
        hardKeyboardConnected = hasHW
        val view = DayiKeyboardView(this,
            onKey = { key -> handleKey(key) },
            onImportCin = { launchSetup() },
        )
        view.onCandidateSelect = { idx -> handleCandidateSelect(idx) }
        view.setKeyLabels(keyLabels)
        view.setImeName(imeName)
        view.setPhysicalKeyboardMode(hasHW)
        view.updateChineseMode(chineseMode)
        keyboardView = view
        view.setEngineReady(engine != null)
        return view
    }

    override fun onStartInput(info: EditorInfo?, restarting: Boolean) {
        super.onStartInput(info, restarting)
        if (engine == null) tryLoadEngine()
        tryDetectReload()
        engine?.reset()
        preeditText = ""
        keyboardView?.setEngineReady(engine != null)
    }

    /** Hot reload (on every focus gain): .cin/.toml updated externally takes effect without an IME restart.
     *  mtime fast check (skip if unchanged, no file read); on rebuild failure (parse error) keep the old
     *  engine and old table. */
    private fun tryDetectReload() {
        val cinFile = File(filesDir, "input.cin")
        if (!cinFile.exists()) return
        if (cinFile.lastModified() == loadedCinMtime &&
            File(filesDir, "input.toml").lastModified() == loadedTomlMtime) return
        val cin = cinFile.readText()
        val tomlFile = File(filesDir, "input.toml")
        val toml = if (tomlFile.exists()) tomlFile.readText() else DEFAULT_TOML
        if (cin == loadedCin && toml == loadedToml) return
        val eng = engine ?: return
        if (eng.rebuild(cin, toml)) {
            loadedCin = cin
            loadedToml = toml
            loadedCinMtime = cinFile.lastModified()
            loadedTomlMtime = tomlFile.lastModified()
            chineseMode = eng.defaultChinese()
            keyLabels = buildKeyLabels(eng)
            imeName = extractCinName(cin)
            keyboardView?.setImeName(imeName)
            keyboardView?.setKeyLabels(keyLabels)
            keyboardView?.updateChineseMode(chineseMode)
        } else {
            Log.e(TAG, "hot reload failed (parse error); keeping previous table")
        }
    }

    private fun launchSetup() {
        val intent = android.content.Intent(this, SetupActivity::class.java).apply {
            addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        startActivity(intent)
    }

    private fun updateCandidates(list: List<String>) {
        keyboardView?.updateCandidates(list)
    }

    private fun handleCandidateSelect(absIndex: Int) {
        val eng = engine ?: return
        val all = eng.candidates()
        if (absIndex !in all.indices) return
        currentInputConnection?.commitText(all[absIndex], 1)
        clearPreedit()
        eng.reset()
        updateCandidates(emptyList())
    }

    private fun handleKey(key: Char) {
        val eng = engine ?: return

        when {
            key == DayiKeyboardView.KEY_MODE_TOGGLE -> {
                chineseMode = !chineseMode
                eng.reset()
                keyboardView?.updateChineseMode(chineseMode)
                clearPreedit()
                updateCandidates(emptyList())
                return
            }
            key == '\t' -> {
                sendDownUpKeyEvents(KeyEvent.KEYCODE_TAB)
                return
            }
            key == '\n' -> {
                if (preeditText.isNotEmpty()) {
                    currentInputConnection?.commitText(preeditText, 1)
                    clearPreedit()
                    engine?.reset()
                } else if (eng.candidates().isNotEmpty()) {
                    // Ambiguous state: candidates showing but no preedit set — let engine handle Enter
                    val output = eng.processKey('\n')
                    handleOutput(output)
                    updateCandidates(eng.candidates())
                }
                sendDownUpKeyEvents(KeyEvent.KEYCODE_ENTER)
                return
            }
            key == '\b' -> {
                if (!chineseMode || (preeditText.isEmpty() && eng.candidates().isEmpty())) {
                    sendDownUpKeyEvents(KeyEvent.KEYCODE_DEL)
                } else {
                    val output = eng.processKey('\b')
                    handleOutput(output)
                    updateCandidates(eng.candidates())
                }
                return
            }
            !chineseMode -> {
                currentInputConnection?.commitText(key.toString(), 1)
                return
            }
        }

        // Uppercase letters and shifted symbols bypass engine in Chinese mode
        if (key.isUpperCase() || key in shiftedSymbols) {
            clearPreedit()
            eng.reset()
            updateCandidates(emptyList())
            currentInputConnection?.commitText(key.toString(), 1)
            return
        }

        // B26/B27: a key that extends the buffer into a valid entry must go
        // to the engine (extension wins over selection, parity with daemon);
        // otherwise, with candidates showing, treat selkey as a page-aware pick.
        val allCandidates = eng.candidates()
        if (allCandidates.isNotEmpty() && !eng.canExtend(key)) {
            val page = keyboardView?.candidatePage() ?: 0
            val absIdx = resolveSelkey(eng.selkeys(), eng.spaceIsIndex0(), key, page)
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
        updateCandidates(eng.candidates())
    }

    private fun handleOutput(output: EngineOutput) {
        when (output) {
            is EngineOutput.Commit -> {
                currentInputConnection?.commitText(output.text, 1)
                clearPreedit()
                updateCandidates(emptyList())
            }
            is EngineOutput.Preedit -> setPreedit(output.text)
            is EngineOutput.Candidates -> {
                // Always sync preedit with the engine's current buffer keynames.
                // Ambiguous state returns Candidates directly without a prior Preedit output,
                // so preedit would otherwise stay blank or stale.
                val p = engine?.preedit() ?: ""
                if (p != preeditText) {
                    if (p.isEmpty()) clearPreedit() else setPreedit(p)
                }
            }
            is EngineOutput.CommitAndCompose -> {
                currentInputConnection?.commitText(output.text, 1)
                handleOutput(output.next)
            }
            is EngineOutput.Reset -> {
                clearPreedit()
                updateCandidates(emptyList())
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

    @Suppress("DEPRECATION")
    private fun counterRotateNavKey(keyCode: Int): Int = counterRotateNavKey(
        (getSystemService(WINDOW_SERVICE) as android.view.WindowManager).defaultDisplay.rotation,
        keyCode,
    )

    private fun hasHardwareKeyboard(): Boolean {
        val cfg = resources.configuration
        return cfg.keyboard == Configuration.KEYBOARD_QWERTY &&
               cfg.hardKeyboardHidden == Configuration.HARDKEYBOARDHIDDEN_NO
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        val hasHW = newConfig.keyboard == Configuration.KEYBOARD_QWERTY &&
                    newConfig.hardKeyboardHidden == Configuration.HARDKEYBOARDHIDDEN_NO
        hardKeyboardConnected = hasHW
        keyboardView?.setPhysicalKeyboardMode(hasHW)
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        if (event.deviceId == KeyCharacterMap.VIRTUAL_KEYBOARD) return super.onKeyDown(keyCode, event)

        if (keyCode == KeyEvent.KEYCODE_SHIFT_LEFT || keyCode == KeyEvent.KEYCODE_SHIFT_RIGHT) {
            if (event.repeatCount == 0) shiftAlone = true
            return true
        }
        shiftAlone = false

        if (event.isCtrlPressed && keyCode == KeyEvent.KEYCODE_SPACE) {
            handleKey(DayiKeyboardView.KEY_MODE_TOGGLE)
            return true
        }

        when (keyCode) {
            KeyEvent.KEYCODE_DEL -> { handleKey('\b'); return true }
            KeyEvent.KEYCODE_ENTER -> { handleKey('\n'); return true }
            KeyEvent.KEYCODE_TAB -> { handleKey('\t'); return true }
            KeyEvent.KEYCODE_ESCAPE -> {
                engine?.reset(); clearPreedit(); updateCandidates(emptyList()); return true
            }
            KeyEvent.KEYCODE_PAGE_UP -> {
                keyboardView?.candidateBar()?.prevPage(); return true
            }
            KeyEvent.KEYCODE_PAGE_DOWN -> {
                keyboardView?.candidateBar()?.nextPage(); return true
            }
        }

        // Navigation keys: forward to input field when not composing
        // Strip scrcpy HID metaState; counter-rotate DPAD keycodes for display rotation.
        if (keyCode in NAV_KEYCODES && preeditText.isEmpty()) {
            val metaState = if (event.isShiftPressed) KeyEvent.META_SHIFT_ON else 0
            val adjusted = counterRotateNavKey(keyCode)
            val now = SystemClock.uptimeMillis()
            currentInputConnection?.sendKeyEvent(KeyEvent(now, now, KeyEvent.ACTION_DOWN, adjusted, 0, metaState))
            currentInputConnection?.sendKeyEvent(KeyEvent(now, now, KeyEvent.ACTION_UP,   adjusted, 0, metaState))
            return true
        }

        val ch = event.getUnicodeChar(event.metaState)
        if (ch == 0) return super.onKeyDown(keyCode, event)
        handleKey(ch.toChar())
        return true
    }

    override fun onKeyUp(keyCode: Int, event: KeyEvent): Boolean {
        if (event.deviceId == KeyCharacterMap.VIRTUAL_KEYBOARD) return super.onKeyUp(keyCode, event)
        if ((keyCode == KeyEvent.KEYCODE_SHIFT_LEFT || keyCode == KeyEvent.KEYCODE_SHIFT_RIGHT) &&
            shiftAlone && !event.isCtrlPressed && !event.isAltPressed) {
            shiftAlone = false
            handleKey(DayiKeyboardView.KEY_MODE_TOGGLE)
            return true
        }
        return super.onKeyUp(keyCode, event)
    }

    override fun onDestroy() {
        engine?.close()
        super.onDestroy()
    }

    companion object {
        private const val TAG = "HukiimeIME"

        /** IME name from the .cin header: %tcname wins, else first %cname, else %ename;
         *  the header scan stops at %chardef begin. (internal: unit-test seam) */
        internal fun extractCinName(cin: String): String {
            var cname = ""
            var ename = ""
            for (line in cin.lineSequence()) {
                val t = line.trim()
                when {
                    t.startsWith("%tcname ") -> return t.substringAfter(" ").trim()
                    t.startsWith("%cname ") && cname.isEmpty() -> cname = t.substringAfter(" ").trim()
                    t.startsWith("%ename ") && ename.isEmpty() -> ename = t.substringAfter(" ").trim()
                    t == "%chardef begin" -> break
                }
            }
            return cname.ifEmpty { ename }
        }

        /** Page-aware selkey -> absolute candidate index.
         *  Mirror of sidecar::abs_index (Kotlin cannot share the Rust helper); B11/B26/B27.
         *  (internal: unit-test seam) */
        internal fun resolveSelkey(selkeys: String, spaceIsIndex0: Boolean, key: Char, page: Int): Int? {
            val relIdx = if (spaceIsIndex0) {
                when (key) {
                    ' ' -> 0
                    else -> selkeys.indexOf(key).takeIf { it >= 0 }?.plus(1)
                }
            } else {
                selkeys.indexOf(key).takeIf { it >= 0 }
            }
            return relIdx?.let { page * 10 + it }
        }

        /** DPAD counter-rotation in landscape (see 8.3): Android applies its own
         *  rotation, so ROTATION_90/270 mappings are the inverse of what you expect.
         *  (internal: unit-test seam) */
        internal fun counterRotateNavKey(rotation: Int, keyCode: Int): Int {
            return when (rotation) {
                android.view.Surface.ROTATION_90 -> when (keyCode) {
                    KeyEvent.KEYCODE_DPAD_LEFT  -> KeyEvent.KEYCODE_DPAD_UP
                    KeyEvent.KEYCODE_DPAD_RIGHT -> KeyEvent.KEYCODE_DPAD_DOWN
                    KeyEvent.KEYCODE_DPAD_UP    -> KeyEvent.KEYCODE_DPAD_RIGHT
                    KeyEvent.KEYCODE_DPAD_DOWN  -> KeyEvent.KEYCODE_DPAD_LEFT
                    else -> keyCode
                }
                android.view.Surface.ROTATION_270 -> when (keyCode) {
                    KeyEvent.KEYCODE_DPAD_LEFT  -> KeyEvent.KEYCODE_DPAD_DOWN
                    KeyEvent.KEYCODE_DPAD_RIGHT -> KeyEvent.KEYCODE_DPAD_UP
                    KeyEvent.KEYCODE_DPAD_UP    -> KeyEvent.KEYCODE_DPAD_LEFT
                    KeyEvent.KEYCODE_DPAD_DOWN  -> KeyEvent.KEYCODE_DPAD_RIGHT
                    else -> keyCode
                }
                else -> keyCode
            }
        }

        private val NAV_KEYCODES = setOf(
            KeyEvent.KEYCODE_DPAD_LEFT,  KeyEvent.KEYCODE_DPAD_RIGHT,
            KeyEvent.KEYCODE_DPAD_UP,    KeyEvent.KEYCODE_DPAD_DOWN,
            KeyEvent.KEYCODE_MOVE_HOME,  KeyEvent.KEYCODE_MOVE_END,
            KeyEvent.KEYCODE_FORWARD_DEL,
        )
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
default_chinese = true
"""
    }
}
