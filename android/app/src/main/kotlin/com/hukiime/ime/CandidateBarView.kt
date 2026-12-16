package com.hukiime.ime

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.RectF
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import kotlin.math.abs

class CandidateBarView(context: Context, private val onSelectIndex: (Int) -> Unit) : View(context) {

    private var allCandidates: List<String> = emptyList()
    private var currentPage = 0
    private val pageSize = 10

    private val totalPages get() = pageCount(allCandidates.size, pageSize)
    private val pageCandidates get() = pageSlice(allCandidates, currentPage, pageSize)

    internal companion object {
        /** Candidate paging math (PAGE_SIZE = 10, parity with the daemon): page count ceil. */
        fun pageCount(size: Int, pageSize: Int) = (size + pageSize - 1) / pageSize

        /** Candidates shown on `page` (drop/take keeps an out-of-range page empty). */
        fun pageSlice(list: List<String>, page: Int, pageSize: Int) =
            list.drop(page * pageSize).take(pageSize)
    }

    // physical keyboard mode state
    private var physicalKeyboardMode = false
    private var chineseMode = false
    private var imeName = ""
    var onModeToggle: (() -> Unit)? = null

    private val candPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.parseColor("#212121")
        textAlign = Paint.Align.CENTER
    }
    private val divPaint = Paint().apply { color = Color.parseColor("#B0BEC5") }
    private val arrowPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.parseColor("#90A4AE")
        textAlign = Paint.Align.CENTER
    }
    private val pagePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.parseColor("#AAAAAA")
        textAlign = Paint.Align.RIGHT
    }
    private val dp by lazy { resources.displayMetrics.density }
    private val modeBgPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val modeLabelPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.WHITE
        textAlign = Paint.Align.CENTER
    }
    private val namePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.parseColor("#37474F")
        textAlign = Paint.Align.CENTER
    }
    private val modeRect = RectF()

    val page get() = currentPage

    fun setCandidates(list: List<String>) {
        allCandidates = list
        currentPage = 0
        invalidate()
    }

    fun prevPage() {
        if (currentPage > 0) { currentPage--; invalidate() }
    }

    fun nextPage() {
        if (currentPage < totalPages - 1) { currentPage++; invalidate() }
    }

    fun setPhysicalKeyboardMode(enabled: Boolean) { physicalKeyboardMode = enabled; invalidate() }
    fun setChineseMode(chinese: Boolean) { chineseMode = chinese; invalidate() }
    fun setImeName(name: String) { imeName = name; invalidate() }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val h = if (MeasureSpec.getMode(heightMeasureSpec) == MeasureSpec.EXACTLY)
            MeasureSpec.getSize(heightMeasureSpec)
        else
            (resources.displayMetrics.heightPixels * 0.35f / 6).toInt()
        setMeasuredDimension(MeasureSpec.getSize(widthMeasureSpec), h)
    }

    override fun onDraw(canvas: Canvas) {
        canvas.drawColor(if (physicalKeyboardMode) Color.parseColor("#D1D5DB") else Color.parseColor("#F5F5F5"))
        if (physicalKeyboardMode) {
            drawPhysical(canvas)
            return
        }
        drawNormal(canvas)
    }

    private fun modeButtonWidth(): Float {
        val pad = 3f * dp
        modeLabelPaint.textSize = height * 0.24f
        return modeLabelPaint.measureText("EN") + height * 0.30f + pad * 2
    }

    private fun nameWidth(): Float {
        if (!chineseMode || imeName.isEmpty()) return 0f
        namePaint.textSize = height * 0.20f
        return namePaint.measureText(imeName) + height * 0.13f
    }

    private fun prefixWidth() = modeButtonWidth() + nameWidth()

    private fun drawPhysical(canvas: Canvas) {
        val h = height.toFloat()
        val pad = 3f * dp
        val radius = 5f * dp
        val modeW = modeButtonWidth()

        // mode button: rounded rect (same style as compact mode bar)
        modeBgPaint.color = if (chineseMode) Color.parseColor("#546E7A") else Color.parseColor("#8899AA")
        modeRect.set(pad, pad, modeW - pad, h - pad)
        canvas.drawRoundRect(modeRect, radius, radius, modeBgPaint)

        modeLabelPaint.textSize = h * 0.24f
        val labelY = h / 2f - (modeLabelPaint.descent() + modeLabelPaint.ascent()) / 2
        canvas.drawText(if (chineseMode) "中" else "EN", modeRect.centerX(), labelY, modeLabelPaint)

        var contentStart = modeW

        // IME name (chinese mode only)
        if (chineseMode && imeName.isNotEmpty()) {
            val nw = nameWidth()
            namePaint.textSize = h * 0.20f
            canvas.drawText(imeName, modeW + nw / 2, labelY, namePaint)
            contentStart = modeW + nw
        }
        canvas.drawLine(contentStart, pad, contentStart, h - pad, divPaint)

        // candidates
        val cands = pageCandidates
        if (cands.isEmpty()) return

        val area = width - contentStart
        if (area <= 0) return
        val slotW = area / cands.size.coerceAtMost(pageSize)
        candPaint.textSize = h * 0.58f
        arrowPaint.textSize = h * 0.48f
        pagePaint.textSize = h * 0.28f

        for ((i, cand) in cands.withIndex()) {
            val cx = contentStart + slotW * i + slotW / 2
            val textY = h / 2f - (candPaint.descent() + candPaint.ascent()) / 2
            canvas.drawText(cand, cx, textY, candPaint)
            if (i > 0) canvas.drawLine(contentStart + slotW * i, pad, contentStart + slotW * i, h - pad, divPaint)
        }

        val arrowY = h / 2f - (arrowPaint.descent() + arrowPaint.ascent()) / 2
        if (currentPage > 0) canvas.drawText("◀", contentStart + 28f, arrowY, arrowPaint)
        if (currentPage < totalPages - 1) canvas.drawText("▶", width - 12f, arrowY, arrowPaint)
        if (totalPages > 1) canvas.drawText("${currentPage + 1}/$totalPages", width.toFloat() - 4f, h - 6f, pagePaint)
    }

    private fun drawNormal(canvas: Canvas) {
        if (allCandidates.isEmpty()) return
        val cands = pageCandidates

        candPaint.textSize = height * 0.58f
        arrowPaint.textSize = height * 0.48f
        pagePaint.textSize = height * 0.28f

        val slotWidth = width.toFloat() / cands.size.coerceAtMost(pageSize)
        for ((i, cand) in cands.withIndex()) {
            val cx = slotWidth * i + slotWidth / 2
            val textY = height / 2f - (candPaint.descent() + candPaint.ascent()) / 2
            canvas.drawText(cand, cx, textY, candPaint)
            if (i > 0) canvas.drawLine(slotWidth * i, 10f, slotWidth * i, height - 10f, divPaint)
        }

        val arrowY = height / 2f - (arrowPaint.descent() + arrowPaint.ascent()) / 2
        if (currentPage > 0) canvas.drawText("◀", 28f, arrowY, arrowPaint)
        if (currentPage < totalPages - 1) canvas.drawText("▶", width - 12f, arrowY, arrowPaint)
        if (totalPages > 1) canvas.drawText("${currentPage + 1}/$totalPages", width.toFloat() - 4f, height - 6f, pagePaint)
    }

    // --- touch ---

    private var downX = 0f
    private var downY = 0f

    override fun onTouchEvent(event: MotionEvent): Boolean {
        when (event.action) {
            MotionEvent.ACTION_DOWN -> {
                downX = event.x
                downY = event.y
            }
            MotionEvent.ACTION_UP -> {
                val dx = event.x - downX
                val dy = event.y - downY

                if (physicalKeyboardMode) {
                    if (abs(dx) < width * 0.08f) {
                        performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                        if (downX < modeButtonWidth()) {
                            onModeToggle?.invoke()
                        } else {
                            val prefix = prefixWidth()
                            if (downX >= prefix) {
                                val cands = pageCandidates
                                if (cands.isEmpty()) return true
                                val area = width - prefix
                                val slotW = area / cands.size.coerceAtMost(pageSize)
                                val relIdx = ((downX - prefix) / slotW).toInt().coerceIn(0, cands.size - 1)
                                onSelectIndex(currentPage * pageSize + relIdx)
                            }
                        }
                    } else if (abs(dx) > width * 0.20f && abs(dx) > abs(dy) * 1.5f) {
                        if (dx < 0 && currentPage < totalPages - 1) {
                            currentPage++; performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP); invalidate()
                        } else if (dx > 0 && currentPage > 0) {
                            currentPage--; performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP); invalidate()
                        }
                    }
                    return true
                }

                if (abs(dx) > width * 0.20f && abs(dx) > abs(dy) * 1.5f) {
                    if (dx < 0 && currentPage < totalPages - 1) {
                        currentPage++; performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP); invalidate()
                    } else if (dx > 0 && currentPage > 0) {
                        currentPage--; performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP); invalidate()
                    }
                } else if (abs(dx) < width * 0.08f) {
                    val cands = pageCandidates
                    if (cands.isEmpty()) return true
                    val slotWidth = width.toFloat() / cands.size.coerceAtMost(pageSize)
                    val relIdx = (event.x / slotWidth).toInt().coerceIn(0, cands.size - 1)
                    performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                    onSelectIndex(currentPage * pageSize + relIdx)
                }
            }
        }
        return true
    }
}
