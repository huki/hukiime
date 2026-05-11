package com.hukiime.ime

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import kotlin.math.abs

class CandidateBarView(context: Context, private val onSelectIndex: (Int) -> Unit) : View(context) {

    private var allCandidates: List<String> = emptyList()
    private var currentPage = 0
    private val pageSize = 10

    private val totalPages get() = (allCandidates.size + pageSize - 1) / pageSize
    private val pageCandidates get() = allCandidates.drop(currentPage * pageSize).take(pageSize)

    private val candPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textSize = 42f
        color = Color.parseColor("#212121")
        textAlign = Paint.Align.CENTER
    }
    private val divPaint = Paint().apply { color = Color.parseColor("#B0BEC5") }
    private val arrowPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textSize = 36f
        color = Color.parseColor("#90A4AE")
        textAlign = Paint.Align.CENTER
    }
    private val pagePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textSize = 22f
        color = Color.parseColor("#AAAAAA")
        textAlign = Paint.Align.RIGHT
    }
    private val barHeight = 80

    val page get() = currentPage

    fun setCandidates(list: List<String>) {
        allCandidates = list
        currentPage = 0
        visibility = if (list.isEmpty()) GONE else VISIBLE
        requestLayout()
        invalidate()
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        setMeasuredDimension(
            MeasureSpec.getSize(widthMeasureSpec),
            if (allCandidates.isEmpty()) 0 else barHeight,
        )
    }

    override fun onDraw(canvas: Canvas) {
        if (allCandidates.isEmpty()) return
        val cands = pageCandidates
        canvas.drawColor(Color.parseColor("#F5F5F5"))

        val slotWidth = width.toFloat() / cands.size.coerceAtMost(pageSize)
        for ((i, cand) in cands.withIndex()) {
            val cx = slotWidth * i + slotWidth / 2
            val textY = barHeight / 2f - (candPaint.descent() + candPaint.ascent()) / 2
            canvas.drawText(cand, cx, textY, candPaint)
            if (i > 0) canvas.drawLine(slotWidth * i, 10f, slotWidth * i, barHeight - 10f, divPaint)
        }

        // page arrows
        val arrowY = barHeight / 2f - (arrowPaint.descent() + arrowPaint.ascent()) / 2
        if (currentPage > 0)
            canvas.drawText("◀", 28f, arrowY, arrowPaint)
        if (currentPage < totalPages - 1)
            canvas.drawText("▶", width - 12f, arrowY, arrowPaint)

        // page indicator when multi-page
        if (totalPages > 1) {
            val label = "${currentPage + 1}/$totalPages"
            canvas.drawText(label, width.toFloat() - 4f, barHeight - 6f, pagePaint)
        }
    }

    // --- touch: tap to select, swipe to change page ---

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
                if (abs(dx) > width * 0.20f && abs(dx) > abs(dy) * 1.5f) {
                    // horizontal swipe → change page
                    if (dx < 0 && currentPage < totalPages - 1) {
                        currentPage++
                        performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                        invalidate()
                    } else if (dx > 0 && currentPage > 0) {
                        currentPage--
                        performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                        invalidate()
                    }
                } else if (abs(dx) < width * 0.08f) {
                    // tap → select candidate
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
