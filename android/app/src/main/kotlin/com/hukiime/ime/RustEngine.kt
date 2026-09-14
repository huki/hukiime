package com.hukiime.ime

import org.json.JSONObject
import java.lang.ref.Cleaner
import java.lang.ref.Cleaner.Cleanable

class RustEngine(cinContent: String, tomlContent: String) : AutoCloseable {

    private val ptr: Long = create(cinContent, tomlContent)
    // Cleaner 兜底：物件被 GC 回收而未手動 close 時，仍釋放 Rust 堆記憶體。
    // Holder 模式（Java 官方建議）：clean 執行緒只經 Holder 的 ptr 讀指標值，
    // 不直接引用 this，避免強引用延遲回收；釋放冪等由 Rust 端 FREED 保證。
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

    /** 熱重載：以新的 .cin/.toml 在原指標位置重建引擎；失敗保留舊引擎並回傳 false。 */
    fun rebuild(cin: String, toml: String): Boolean = rebuild(ptr, cin, toml) != 0.toByte()

    private fun parseOutput(json: String): EngineOutput {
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
        // static external：Cleaner 執行緒與 close() 都經此釋放，
        // 避免 Cleaner action 持有任何 RustEngine 實例的強引用。
        private external fun destroyNative(ptr: Long)

        init {
            try {
                System.loadLibrary("hukiime_android")
            } catch (_: Throwable) {
                // .so 缺失/ABI 不匹配（如 x86_64 模擬器未預編譯）：
                // 延遲失敗到首次 JNI 呼叫（UnsatisfiedLinkError），
                // IME 端 try/catch 住後維持英文直輸模式，避免 onCreate 即崩潰。
            }
        }
    }

    /** Cleaner action 只持有 Holder（不引用 RustEngine），避免強引用延遲引擎回收。 */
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
