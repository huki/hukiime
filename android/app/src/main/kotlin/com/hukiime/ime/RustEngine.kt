package com.hukiime.ime

import org.json.JSONObject

class RustEngine(cinContent: String, tomlContent: String) {

    private val ptr: Long = create(cinContent, tomlContent)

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

    fun destroy() = destroy(ptr)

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
    private external fun destroy(ptr: Long)

    companion object {
        init {
            System.loadLibrary("hukiime_android")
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
