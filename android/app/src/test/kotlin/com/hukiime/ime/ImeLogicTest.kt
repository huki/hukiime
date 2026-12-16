package com.hukiime.ime

// Unit tests for the pure decision helpers of the Android adapter:
//   HukiimeIME.resolveSelkey        — page-aware selkey -> absolute index (B11/B26/B27)
//   HukiimeIME.extractCinName       — IME name from the .cin header (8.3)
//   HukiimeIME.counterRotateNavKey  — landscape DPAD counter-rotation (8.3)
//   CandidateBarView.pageCount/pageSlice — candidate paging math (PAGE_SIZE = 10)
// JVM-only: the helpers are internal companion functions, so no service,
// no View and no native library is instantiated.

import android.view.KeyEvent
import android.view.Surface
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ImeLogicTest {

    // The Dayi selkey string, in daemon order (index 0 = ' for selkey 1).
    private val selkeys = "'[]-\\\"{}_ "

    // ── resolveSelkey: mirror of sidecar::abs_index ───────────────────────

    @Test
    fun spaceIsIndex0SpaceIsCandidateZero() {
        assertEquals(0, HukiimeIME.resolveSelkey(selkeys, true, ' ', 0))
    }

    @Test
    fun spaceIsIndex0SelkeysShiftUpByOne() {
        assertEquals(1, HukiimeIME.resolveSelkey(selkeys, true, '\'', 0))
        assertEquals(2, HukiimeIME.resolveSelkey(selkeys, true, '[', 0))
        assertEquals(3, HukiimeIME.resolveSelkey(selkeys, true, ']', 0))
        assertEquals(4, HukiimeIME.resolveSelkey(selkeys, true, '-', 0))
        assertEquals(9, HukiimeIME.resolveSelkey(selkeys, true, '_', 0))
    }

    @Test
    fun noSpaceIndex0SpaceIsNotASpecialKey() {
        // Real tables: %selkey has no space (B19 strips whitespace), so with
        // spaceIsIndex0=false space is not a selector at all.
        val noSpace = "'[]-\\\"{}_"
        assertNull(HukiimeIME.resolveSelkey(noSpace, false, ' ', 0))
        assertEquals(0, HukiimeIME.resolveSelkey(noSpace, false, '\'', 0))
        assertEquals(8, HukiimeIME.resolveSelkey(noSpace, false, '_', 0))
    }

    // Characterization: the RustEngine.getSelkeys FALLBACK string ends with a
    // space. With spaceIsIndex0=false that trailing space is an ordinary selkey
    // at its literal index (9). No real table reaches this (B19), pinned so a
    // future change here is deliberate.
    @Test
    fun fallbackStringTrailingSpaceIsLiteralSelkey() {
        assertEquals(9, HukiimeIME.resolveSelkey(selkeys, false, ' ', 0))
    }

    @Test
    fun nonSelkeyIsNull() {
        // B26/B27: a root key (extendable or not) is not a selection here;
        // the caller sends extendable keys to the engine BEFORE reaching this.
        assertNull(HukiimeIME.resolveSelkey(selkeys, true, 'h', 0))
        assertNull(HukiimeIME.resolveSelkey(selkeys, true, '=', 0))
    }

    // B27 area: the absolute index carries the page offset (page * 10 + rel).
    @Test
    fun pageOffsetApplied() {
        assertEquals(10, HukiimeIME.resolveSelkey(selkeys, true, ' ', 1))
        assertEquals(11, HukiimeIME.resolveSelkey(selkeys, true, '\'', 1))
        assertEquals(24, HukiimeIME.resolveSelkey(selkeys, true, '-', 2))
        assertEquals(20, HukiimeIME.resolveSelkey(selkeys, false, '\'', 2))
    }

    // ── extractCinName: %tcname > %cname > %ename, stops at %chardef begin ─

    @Test
    fun cinNamePrecedence() {
        val cin = """
            %ename EnglishName
            %cname 虎崎輸入法
            %tcname 大易三碼
            %endname ignored
        """.trimIndent()
        // %tcname wins even when it comes last in the header block.
        assertEquals("大易三碼", HukiimeIME.extractCinName(cin))
    }

    @Test
    fun cinNameFallbackToCnameThenEname() {
        assertEquals("虎崎", HukiimeIME.extractCinName("%cname 虎崎\n%ename X"))
        assertEquals("Dayi", HukiimeIME.extractCinName("%ename Dayi"))
        assertEquals("", HukiimeIME.extractCinName("%selkey '[]-"))
    }

    @Test
    fun cinNameHeaderStopsAtChardef() {
        // A %cname INSIDE the chardef table must not become the IME name.
        val cin = "%ename En\n%chardef begin\n%cname late\n"
        assertEquals("En", HukiimeIME.extractCinName(cin))
    }

    // ── counterRotateNavKey: 8.3 landscape DPAD inverse mapping ───────────

    @Test
    fun rotation0And180PassThrough() {
        assertEquals(KeyEvent.KEYCODE_DPAD_LEFT, HukiimeIME.counterRotateNavKey(Surface.ROTATION_0, KeyEvent.KEYCODE_DPAD_LEFT))
        assertEquals(KeyEvent.KEYCODE_DPAD_LEFT, HukiimeIME.counterRotateNavKey(Surface.ROTATION_180, KeyEvent.KEYCODE_DPAD_LEFT))
    }

    @Test
    fun rotation90MapsInverse() {
        assertEquals(KeyEvent.KEYCODE_DPAD_UP, HukiimeIME.counterRotateNavKey(Surface.ROTATION_90, KeyEvent.KEYCODE_DPAD_LEFT))
        assertEquals(KeyEvent.KEYCODE_DPAD_DOWN, HukiimeIME.counterRotateNavKey(Surface.ROTATION_90, KeyEvent.KEYCODE_DPAD_RIGHT))
        assertEquals(KeyEvent.KEYCODE_DPAD_RIGHT, HukiimeIME.counterRotateNavKey(Surface.ROTATION_90, KeyEvent.KEYCODE_DPAD_UP))
        assertEquals(KeyEvent.KEYCODE_DPAD_LEFT, HukiimeIME.counterRotateNavKey(Surface.ROTATION_90, KeyEvent.KEYCODE_DPAD_DOWN))
    }

    @Test
    fun rotation270MapsInverse() {
        assertEquals(KeyEvent.KEYCODE_DPAD_DOWN, HukiimeIME.counterRotateNavKey(Surface.ROTATION_270, KeyEvent.KEYCODE_DPAD_LEFT))
        assertEquals(KeyEvent.KEYCODE_DPAD_UP, HukiimeIME.counterRotateNavKey(Surface.ROTATION_270, KeyEvent.KEYCODE_DPAD_RIGHT))
        assertEquals(KeyEvent.KEYCODE_DPAD_LEFT, HukiimeIME.counterRotateNavKey(Surface.ROTATION_270, KeyEvent.KEYCODE_DPAD_UP))
        assertEquals(KeyEvent.KEYCODE_DPAD_RIGHT, HukiimeIME.counterRotateNavKey(Surface.ROTATION_270, KeyEvent.KEYCODE_DPAD_DOWN))
    }

    @Test
    fun rotationKeepsNonDpadKeys() {
        assertEquals(KeyEvent.KEYCODE_MOVE_HOME, HukiimeIME.counterRotateNavKey(Surface.ROTATION_90, KeyEvent.KEYCODE_MOVE_HOME))
    }

    // ── CandidateBarView paging math (PAGE_SIZE = 10) ─────────────────────

    @Test
    fun pageCountRoundsUp() {
        assertEquals(0, CandidateBarView.pageCount(0, 10))
        assertEquals(1, CandidateBarView.pageCount(1, 10))
        assertEquals(1, CandidateBarView.pageCount(10, 10))
        assertEquals(2, CandidateBarView.pageCount(11, 10))
        assertEquals(3, CandidateBarView.pageCount(21, 10))
    }

    @Test
    fun pageSliceMatchesDaemonPages() {
        val all = (1..11).map(Int::toString)
        assertEquals((1..10).map(Int::toString), CandidateBarView.pageSlice(all, 0, 10))
        assertEquals(listOf("11"), CandidateBarView.pageSlice(all, 1, 10))
        // Out-of-range page: empty, never a wrap-around to page 0.
        assertEquals(emptyList<String>(), CandidateBarView.pageSlice(all, 2, 10))
        assertEquals(emptyList<String>(), CandidateBarView.pageSlice(emptyList(), 0, 10))
    }
}
