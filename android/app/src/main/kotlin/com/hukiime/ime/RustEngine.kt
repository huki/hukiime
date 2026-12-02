package com.hukiime.ime

import org.json.JSONObject
import java.lang.ref.Cleaner
import java.lang.ref.Cleaner.Cleanable

class RustEngine(cinContent: String, tomlContent: String) : AutoCloseable {

    private val ptr: Long = create(cinContent, tomlContent)
    // Cleaner fallback: if the object is GC'ed without a manual close(), still release the Rust heap memory.
    // Holder pattern (Java's recommended approach): the clean thread reads the pointer value only through the
    // Holder's ptr, not by referencing this directly, avoiding a strong reference that delays collection;
    // release idempotency is guaranteed by the Rust-side FREED set.
    private val cleanerHolder = CleanerHolder(ptr)
    private val cleanable: Cleanable = Cleaner.create().register(this) { cleanerHolder.clean() }
    private var destroyed = false

    override fun close() {
        if (destroyed) return
        destroyed = true
        cleanable.clean()
    }

    fun processKey(key: Char): EngineOutput {
        val json = processKey(ptr, key.code.toChar()) ?: return EngineOutput.None
        return parseOutput(json)
    }

    fun preedit(): String = getPreedit(ptr) ?: ""

    fun candidates(): List<String> {
        val json = getCandidates(ptr) ?: return emptyList()
        return try {
            val arr = org.json.JSONArray(json)
            List(arr.length()) { arr.getString(it) }
        } catch (_: Exception) {
            emptyList()
        }
    }

    fun reset() = reset(ptr)

    fun selkeys(): String = getSelkeys(ptr) ?: "'[]\\-\"{}_ "

    fun spaceIsIndex0(): Boolean = spaceIsIndex0(ptr) != 0.toByte()

    fun defaultChinese(): Boolean = defaultChinese(ptr) != 0.toByte()

    /** Whether `key` extends the current buffer into a valid entry (B26/B27). */
    fun canExtend(key: Char): Boolean = canExtend(ptr, key) != 0.toByte()

    /** Hot reload: rebuild the engine in place (at the same pointer) with new .cin/.toml; on failure keep the
     *  old engine and return false. */
    fun rebuild(cin: String, toml: String): Boolean = rebuild(ptr, cin, toml) != 0.toByte()

    private external fun create(cin: String, toml: String): Long
    private external fun processKey(ptr: Long, key: Char): String?
    private external fun getPreedit(ptr: Long): String?
    private external fun getCandidates(ptr: Long): String?
    private external fun reset(ptr: Long)
    private external fun getSelkeys(ptr: Long): String?
    private external fun spaceIsIndex0(ptr: Long): Byte
    private external fun defaultChinese(ptr: Long): Byte
    private external fun canExtend(ptr: Long, key: Char): Byte
    private external fun rebuild(ptr: Long, cin: String, toml: String): Byte

    companion object {
        /** Parse one engine JSON output line (internal: unit-test seam; no instance state used). */
        internal fun parseOutput(json: String): EngineOutput {
            return try {
                val obj = JSONObject(json)
                when (obj.getString("type")) {
                    "commit" -> EngineOutput.Commit(obj.getString("text"))
                    "preedit" -> EngineOutput.Preedit(obj.getString("text"))
                    "candidates" -> {
                        val arr = obj.getJSONArray("candidates")
                        EngineOutput.Candidates(List(arr.length()) { arr.getString(it) })
                    }
                    "commit_and_compose" -> {
                        val text = obj.getString("text")
                        val next = parseOutput(obj.getJSONObject("next").toString())
                        EngineOutput.CommitAndCompose(text, next)
                    }
                    "reset" -> EngineOutput.Reset
                    else -> EngineOutput.None
                }
            } catch (_: Exception) {
                EngineOutput.None
            }
        }

        // static external: both the Cleaner thread and close() release through this, avoiding the Cleaner
        // action holding a strong reference to any RustEngine instance.
        private external fun destroyNative(ptr: Long)

        init {
            try {
                System.loadLibrary("hukiime_android")
            } catch (_: Throwable) {
                // Missing .so / ABI mismatch (e.g. x86_64 emulator without a prebuilt lib):
                // defer the failure to the first JNI call (UnsatisfiedLinkError); the IME side catches it and
                // stays in English pass-through mode, avoiding a crash in onCreate.
            }
        }
    }

    /** The Cleaner action only holds the Holder (not a RustEngine), avoiding a strong reference that delays
     *  engine collection. */
    private class CleanerHolder(val ptr: Long) {
        fun clean() {
            RustEngine.destroyNative(ptr)
        }
    }
}

sealed class EngineOutput {
    data class Commit(val text: String) : EngineOutput()
    data class Preedit(val text: String) : EngineOutput()
    data class Candidates(val list: List<String>) : EngineOutput()
    data class CommitAndCompose(val text: String, val next: EngineOutput) : EngineOutput()
    object Reset : EngineOutput()
    object None : EngineOutput()
}
