package com.hukiime.ime

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.RectF
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup

class DayiKeyboardView(
    context: Context,
    private val onKey: (Char) -> Unit,
    private val onImportCin: () -> Unit,
) : ViewGroup(context) {

    companion object {
        const val KEY_MODE_TOGGLE = ''  // sentinel for 中/EN button
        const val KEY_SHIFT = ''       // sentinel for Shift button
        const val KEY_TAB   = '\t'           // Tab
        const val KEY_ENTER = '\n'           // Enter
        const val KEY_SYM   = ''       // sentinel for SYM/ABC toggle
    }

    var onCandidateSelect: ((Int) -> Unit)? = null
    private val candidateBar = CandidateBarView(context) { idx -> onCandidateSelect?.invoke(idx) }

    private var chineseMode = false
    private var engineReady = false
    private var physicalKeyboardMode = false
    private var keyLabels: Map<Char, String> = emptyMap()
    private var imeName: String = ""
    private var symPage = false
    private var symAutoSwitchedToEn = false

    private enum class ShiftState { OFF, ONCE, LOCK }
    private var shiftState = ShiftState.OFF

    private val shiftOn get() = shiftState != ShiftState.OFF

    data class KeyDef(
        val label: String,
        val char: Char,
        val widthWeight: Float = 1f,
        val sub: String = "",   // radical hint shown small
    )

    private fun buildLayout(): List<List<KeyDef>> = listOf(
        // number row: 1–0
        listOf(
            KeyDef(keyLabel('1'), '1'), KeyDef(keyLabel('2'), '2'), KeyDef(keyLabel('3'), '3'), KeyDef(keyLabel('4'), '4'),
            KeyDef(keyLabel('5'), '5'), KeyDef(keyLabel('6'), '6'), KeyDef(keyLabel('7'), '7'), KeyDef(keyLabel('8'), '8'),
            KeyDef(keyLabel('9'), '9'), KeyDef(keyLabel('0'), '0'),
        ),
        // QWERTY row: q–p
        listOf(
            KeyDef(keyLabel('q'), 'q', sub = keySub('q')),
            KeyDef(keyLabel('w'), 'w', sub = keySub('w')),
            KeyDef(keyLabel('e'), 'e', sub = keySub('e')),
            KeyDef(keyLabel('r'), 'r', sub = keySub('r')),
            KeyDef(keyLabel('t'), 't', sub = keySub('t')),
            KeyDef(keyLabel('y'), 'y', sub = keySub('y')),
            KeyDef(keyLabel('u'), 'u', sub = keySub('u')),
            KeyDef(keyLabel('i'), 'i', sub = keySub('i')),
            KeyDef(keyLabel('o'), 'o', sub = keySub('o')),
            KeyDef(keyLabel('p'), 'p', sub = keySub('p')),
        ),
        // home row: a–l ;
        listOf(
            KeyDef(keyLabel('a'), 'a', sub = keySub('a')),
            KeyDef(keyLabel('s'), 's', sub = keySub('s')),
            KeyDef(keyLabel('d'), 'd', sub = keySub('d')),
            KeyDef(keyLabel('f'), 'f', sub = keySub('f')),
            KeyDef(keyLabel('g'), 'g', sub = keySub('g')),
            KeyDef(keyLabel('h'), 'h', sub = keySub('h')),
            KeyDef(keyLabel('j'), 'j', sub = keySub('j')),
            KeyDef(keyLabel('k'), 'k', sub = keySub('k')),
            KeyDef(keyLabel('l'), 'l', sub = keySub('l')),
            KeyDef(keyLabel(';'), ';'),
        ),
        // bottom row: z–/
        listOf(
            KeyDef(keyLabel('z'), 'z', sub = keySub('z')),
            KeyDef(keyLabel('x'), 'x', sub = keySub('x')),
            KeyDef(keyLabel('c'), 'c', sub = keySub('c')),
            KeyDef(keyLabel('v'), 'v', sub = keySub('v')),
            KeyDef(keyLabel('b'), 'b', sub = keySub('b')),
            KeyDef(keyLabel('n'), 'n', sub = keySub('n')),
            KeyDef(keyLabel('m'), 'm', sub = keySub('m')),
            KeyDef(keyLabel(','), ','), KeyDef(keyLabel('.'), '.'), KeyDef(keyLabel('/'), '/'),
        ),
        listOf(
            KeyDef("1/2", KEY_SYM, 1.5f),
            KeyDef(if (chineseMode) "中" else "EN", KEY_MODE_TOGGLE, 1.5f),
            KeyDef("⇧", KEY_SHIFT, 1.5f),
            KeyDef(if (chineseMode && imeName.isNotEmpty() && !shiftOn) imeName else "", ' ', 4f),
            KeyDef("⌫", '\b', 1.5f),
            KeyDef("↵", KEY_ENTER, 1.5f),
        ),
    )

    private fun buildSymLayout(): List<List<KeyDef>> = listOf(
        listOf(
            KeyDef("1", '1'), KeyDef("2", '2'), KeyDef("3", '3'), KeyDef("4", '4'),
            KeyDef("5", '5'), KeyDef("6", '6'), KeyDef("7", '7'), KeyDef("8", '8'),
            KeyDef("9", '9'), KeyDef("0", '0'),
        ),
        listOf(
            KeyDef("!", '!'), KeyDef("@", '@'), KeyDef("#", '#'), KeyDef("$", '$'),
            KeyDef("%", '%'), KeyDef("^", '^'), KeyDef("&", '&'), KeyDef("*", '*'),
            KeyDef("(", '('), KeyDef(")", ')'),
        ),
        listOf(
            KeyDef("-", '-'), KeyDef("=", '='), KeyDef("'", '\''), KeyDef("\"", '"'),
            KeyDef("`", '`'), KeyDef("~", '~'), KeyDef("[", '['), KeyDef("]", ']'),
            KeyDef("\\", '\\'), KeyDef("/", '/'),
        ),
        listOf(
            KeyDef("_", '_'), KeyDef("+", '+'), KeyDef(";", ';'), KeyDef(":", ':'),
            KeyDef("<", '<'), KeyDef(">", '>'), KeyDef("{", '{'), KeyDef("}", '}'),
            KeyDef("|", '|'), KeyDef("?", '?'),
        ),
        // 2/2 和 ⌫+↵ 合計寬度相同，空白佔中間
        listOf(
            KeyDef("2/2", KEY_SYM, 2f),
            KeyDef("", ' ', 6f),
            KeyDef("⌫", '\b', 1f),
            KeyDef("↵", KEY_ENTER, 1f),
        ),
    )

    private fun applyShift(c: Char): Char = when (c) {
        in 'a'..'z' -> c.uppercaseChar()
        '1' -> '!'; '2' -> '@'; '3' -> '#'; '4' -> '$'; '5' -> '%'
        '6' -> '^'; '7' -> '&'; '8' -> '*'; '9' -> '('; '0' -> ')'
        '-' -> '_'; '=' -> '+'; '`' -> '~'
        '[' -> '{'; ']' -> '}'; '\\' -> '|'
        ';' -> ':'; '\'' -> '"'
        ',' -> '<'; '.' -> '>'; '/' -> '?'
        else -> c
    }

    private fun keyLabel(c: Char) = if (shiftOn) applyShift(c).toString() else c.toString()
    private fun keySub(c: Char) = if (chineseMode && !shiftOn) keyLabels[c] ?: "" else ""

    init {
        addView(candidateBar)
        setWillNotDraw(false)
        candidateBar.onModeToggle = { onKey(KEY_MODE_TOGGLE) }
    }

    fun updateCandidates(list: List<String>) = candidateBar.setCandidates(list)
    fun candidatePage(): Int = candidateBar.page
    fun candidateBar(): CandidateBarView = candidateBar

    fun updateChineseMode(chinese: Boolean) {
        chineseMode = chinese
        candidateBar.setChineseMode(chinese)
        invalidate()
    }

    fun setEngineReady(ready: Boolean) {
        engineReady = ready
        invalidate()
    }

    fun setKeyLabels(labels: Map<Char, String>) {
        keyLabels = labels
        invalidate()
    }

    fun setImeName(name: String) {
        imeName = name
        candidateBar.setImeName(name)
        invalidate()
    }

    fun setPhysicalKeyboardMode(enabled: Boolean) {
        physicalKeyboardMode = enabled
        candidateBar.setPhysicalKeyboardMode(enabled)
        requestLayout()
        invalidate()
    }

    // --- drawing ---

    private val dp by lazy { resources.displayMetrics.density }

    private val mainPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.parseColor("#212121")
        textAlign = Paint.Align.CENTER
    }
    private val subPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.parseColor("#888888")
        textAlign = Paint.Align.RIGHT
    }
    private val bgPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val shadowPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.parseColor("#BBBBBB")
    }
    private val promptPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textSize = 40f
        color = Color.parseColor("#546E7A")
        textAlign = Paint.Align.CENTER
    }
    private val promptSmallPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textSize = 30f
        color = Color.parseColor("#90A4AE")
        textAlign = Paint.Align.CENTER
    }
    private val importBtnPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.parseColor("#1565C0")
    }
    private val importBtnTextPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textSize = 38f
        color = Color.WHITE
        textAlign = Paint.Align.CENTER
    }
    private val keyRect = RectF()
    private val shadowRect = RectF()
    private var importBtnRect = RectF()

    override fun onDraw(canvas: Canvas) {
        if (!engineReady) {
            drawImportPrompt(canvas)
            return
        }
        if (physicalKeyboardMode) return
        canvas.drawColor(Color.parseColor("#D1D5DB"))

        val rows = if (symPage) buildSymLayout() else buildLayout()
        val keyboardTop = candidateBar.measuredHeight.toFloat()
        val rowHeight = (height - keyboardTop) / rows.size
        val radius = 5f * dp
        val pad = 3f * dp
        val shadowOffset = 2f * dp

        for ((rowIdx, row) in rows.withIndex()) {
            val totalWeight = row.sumOf { it.widthWeight.toDouble() }.toFloat()
            var x = 0f
            val y = keyboardTop + rowIdx * rowHeight

            for (key in row) {
                val keyWidth = width * key.widthWeight / totalWeight

                shadowRect.set(x + pad, y + pad + shadowOffset, x + keyWidth - pad, y + rowHeight - pad + shadowOffset)
                canvas.drawRoundRect(shadowRect, radius, radius, shadowPaint)

                bgPaint.color = when (key.char) {
                    KEY_MODE_TOGGLE -> Color.parseColor("#8899AA")
                    KEY_SYM        -> if (symPage) Color.parseColor("#4A90D9") else Color.parseColor("#8899AA")
                    KEY_TAB        -> Color.parseColor("#8899AA")
                    '\b'           -> Color.parseColor("#8899AA")
                    KEY_ENTER      -> Color.parseColor("#558B2F")
                    KEY_SHIFT      -> when (shiftState) {
                        ShiftState.ONCE -> Color.parseColor("#4A90D9")
                        ShiftState.LOCK -> Color.parseColor("#2E7D32")
                        ShiftState.OFF  -> Color.parseColor("#8899AA")
                    }
                    else -> Color.WHITE
                }
                keyRect.set(x + pad, y + pad, x + keyWidth - pad, y + rowHeight - pad)
                canvas.drawRoundRect(keyRect, radius, radius, bgPaint)

                val cx = keyRect.centerX()
                val cy = keyRect.centerY()

                if (key.sub.isNotEmpty()) {
                    mainPaint.textSize = rowHeight * 0.44f
                    subPaint.textSize = rowHeight * 0.20f
                    val letterCenterY = cy - (mainPaint.descent() + mainPaint.ascent()) / 2
                    val labelY = letterCenterY - rowHeight * 0.08f
                    mainPaint.color = Color.parseColor("#1A1A1A")
                    canvas.drawText(key.label, cx, labelY, mainPaint)
                    val subX = keyRect.right - 4f * dp
                    val subY = keyRect.bottom - 4f * dp
                    subPaint.color = Color.parseColor("#777777")
                    canvas.drawText(key.sub, subX, subY, subPaint)
                } else {
                    val isFuncKey = key.char == KEY_MODE_TOGGLE || key.char == '\b' ||
                        key.char == KEY_SHIFT || key.char == KEY_TAB ||
                        key.char == KEY_ENTER || key.char == KEY_SYM
                    mainPaint.textSize = when {
                        isFuncKey       -> rowHeight * 0.38f
                        key.char == ' ' -> rowHeight * 0.28f
                        else            -> rowHeight * 0.40f
                    }
                    mainPaint.color = if (isFuncKey) Color.WHITE else Color.parseColor("#1A1A1A")
                    val label = when (key.char) {
                        KEY_MODE_TOGGLE -> if (chineseMode) "中" else "EN"
                        else -> key.label
                    }
                    val labelY = cy - (mainPaint.descent() + mainPaint.ascent()) / 2
                    canvas.drawText(label, cx, labelY, mainPaint)
                }

                x += keyWidth
            }
        }
    }

    private fun drawImportPrompt(canvas: Canvas) {
        canvas.drawColor(Color.parseColor("#ECEFF1"))
        val cx = width / 2f
        canvas.drawText("請匯入 .cin 輸入法表格", cx, height * 0.35f, promptPaint)
        canvas.drawText("點選下方按鈕選擇檔案", cx, height * 0.35f + 48f, promptSmallPaint)
        val bw = width * 0.6f
        val bh = 90f
        val bx = cx - bw / 2
        val by = height * 0.55f
        importBtnRect.set(bx, by, bx + bw, by + bh)
        canvas.drawRoundRect(importBtnRect, 12f, 12f, importBtnPaint)
        canvas.drawText("匯入 .cin", cx,
            by + bh / 2 - (importBtnTextPaint.descent() + importBtnTextPaint.ascent()) / 2,
            importBtnTextPaint)
    }


    // --- touch ---

    private var touchDownTime = 0L
    private var touchDownX = 0f
    private var touchDownY = 0f
    private val longPressMs = 400L

    override fun onTouchEvent(event: MotionEvent): Boolean {
        when (event.action) {
            MotionEvent.ACTION_DOWN -> {
                touchDownTime = event.eventTime
                touchDownX = event.x
                touchDownY = event.y
            }
            MotionEvent.ACTION_UP -> {
                val isLongPress = event.eventTime - touchDownTime >= longPressMs
                performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)

                if (!engineReady) {
                    if (importBtnRect.contains(touchDownX, touchDownY)) onImportCin()
                    return true
                }

                if (physicalKeyboardMode) {
                    if (touchDownY > candidateBar.measuredHeight) onKey(KEY_MODE_TOGGLE)
                    return true
                }

                val rows = if (symPage) buildSymLayout() else buildLayout()
                val keyboardTop = candidateBar.measuredHeight.toFloat()
                val rowHeight = (height - keyboardTop) / rows.size
                val touchY = touchDownY - keyboardTop
                val rowIdx = (touchY / rowHeight).toInt().coerceIn(0, rows.size - 1)
                val row = rows[rowIdx]
                val totalWeight = row.sumOf { it.widthWeight.toDouble() }.toFloat()
                var x = 0f
                for (key in row) {
                    val keyWidth = width * key.widthWeight / totalWeight
                    if (touchDownX in x..(x + keyWidth)) {
                        when (key.char) {
                            KEY_SYM -> {
                                if (!symPage) {
                                    if (chineseMode) {
                                        symAutoSwitchedToEn = true
                                        onKey(KEY_MODE_TOGGLE)
                                    }
                                    symPage = true
                                } else {
                                    symPage = false
                                    if (symAutoSwitchedToEn) {
                                        symAutoSwitchedToEn = false
                                        onKey(KEY_MODE_TOGGLE)
                                    }
                                }
                                invalidate()
                            }
                            KEY_SHIFT -> {
                                shiftState = if (isLongPress) {
                                    ShiftState.LOCK
                                } else when (shiftState) {
                                    ShiftState.OFF  -> ShiftState.ONCE
                                    ShiftState.ONCE -> ShiftState.OFF
                                    ShiftState.LOCK -> ShiftState.OFF
                                }
                                invalidate()
                            }
                            else -> {
                                if (symPage) {
                                    onKey(key.char)
                                } else {
                                    val isFuncKey = key.char == KEY_MODE_TOGGLE || key.char == '\b' ||
                                        key.char == KEY_TAB || key.char == KEY_ENTER || key.char == ' '
                                    val ch = if (shiftOn && !isFuncKey) {
                                        if (shiftState == ShiftState.ONCE) {
                                            shiftState = ShiftState.OFF
                                            invalidate()
                                        }
                                        applyShift(key.char)
                                    } else {
                                        key.char
                                    }
                                    onKey(ch)
                                }
                            }
                        }
                        break
                    }
                    x += keyWidth
                }
            }
        }
        return true
    }

    // --- layout ---

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val w = MeasureSpec.getSize(widthMeasureSpec)
        val screenHeight = resources.displayMetrics.heightPixels
        val isLandscape = resources.configuration.orientation ==
            android.content.res.Configuration.ORIENTATION_LANDSCAPE
        val fraction = if (isLandscape) 0.58f else 0.35f
        val rowHeight = (screenHeight * fraction / 6).toInt()
        candidateBar.measure(
            MeasureSpec.makeMeasureSpec(w, MeasureSpec.EXACTLY),
            MeasureSpec.makeMeasureSpec(rowHeight, MeasureSpec.EXACTLY),
        )
        val totalHeight = if (physicalKeyboardMode) rowHeight else rowHeight * 6
        setMeasuredDimension(w, totalHeight)
    }

    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        candidateBar.layout(0, 0, r - l, candidateBar.measuredHeight)
    }
}
