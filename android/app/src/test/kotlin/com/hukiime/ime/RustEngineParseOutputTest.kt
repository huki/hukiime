package com.hukiime.ime

// Unit tests for the engine JSON output parser (RustEngine.parseOutput).
// JVM-only: no device, no JNI. The test classpath carries a REAL org.json
// (see app/build.gradle.kts) because android.jar stubs throw "Stub!".
// parseOutput is an internal companion function: it uses no instance state,
// so no RustEngine (and no native library) is ever created here.

import org.junit.Assert.assertEquals
import org.junit.Test

class RustEngineParseOutputTest {

    @Test
    fun commit() {
        assertEquals(
            EngineOutput.Commit("中文"),
            RustEngine.parseOutput("""{"type":"commit","text":"中文"}"""),
        )
    }

    @Test
    fun preedit() {
        assertEquals(
            EngineOutput.Preedit("=a"),
            RustEngine.parseOutput("""{"type":"preedit","text":"=a"}"""),
        )
    }

    @Test
    fun candidates() {
        assertEquals(
            EngineOutput.Candidates(listOf("ａ", "Ａ")),
            RustEngine.parseOutput("""{"type":"candidates","candidates":["ａ","Ａ"]}"""),
        )
    }

    @Test
    fun candidatesEmptyList() {
        assertEquals(
            EngineOutput.Candidates(emptyList()),
            RustEngine.parseOutput("""{"type":"candidates","candidates":[]}"""),
        )
    }

    // Implicit selection: CommitAndCompose carries a nested next output.
    @Test
    fun commitAndComposeNested() {
        assertEquals(
            EngineOutput.CommitAndCompose("區", EngineOutput.Preedit("=")),
            RustEngine.parseOutput(
                """{"type":"commit_and_compose","text":"區","next":{"type":"preedit","text":"="}}"""
            ),
        )
    }

    @Test
    fun reset() {
        assertEquals(EngineOutput.Reset, RustEngine.parseOutput("""{"type":"reset"}"""))
    }

    // Robustness contract: anything malformed or unknown degrades to None
    // (never an exception on the input thread).
    @Test
    fun unknownTypeIsNone() {
        assertEquals(EngineOutput.None, RustEngine.parseOutput("""{"type":"bogus"}"""))
    }

    @Test
    fun malformedJsonIsNone() {
        assertEquals(EngineOutput.None, RustEngine.parseOutput("not json at all"))
    }

    @Test
    fun missingTypeFieldIsNone() {
        assertEquals(EngineOutput.None, RustEngine.parseOutput("""{"text":"x"}"""))
    }

    // serde_json escapes '"' and '\' in every text value: the parser must hand
    // back the DECODED characters (B49/B50 family, Kotlin side via JSONObject).
    @Test
    fun escapedQuoteAndBackslash() {
        assertEquals(
            EngineOutput.Commit("\""),
            RustEngine.parseOutput("""{"type":"commit","text":"\""}"""),
        )
        assertEquals(
            EngineOutput.Commit("\\"),
            RustEngine.parseOutput("""{"type":"commit","text":"\\"}"""),
        )
    }
}
