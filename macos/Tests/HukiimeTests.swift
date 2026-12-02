import XCTest

// Unit tests for the two Foundation-only source files:
//   ImeOutput        — engine JSON output parser (macOS side, B49/B50 family)
//   CandidateLogic   — paging + selkey math (daemon PAGE_SIZE=10 parity)
// Run with `make test` on a Mac (no IMKInputController here: IMKit needs a
// running input-method context, so the controller wiring is not unit-testable).

final class ImeOutputTests: XCTestCase {

    func testCommit() {
        XCTAssertEqual(ImeOutput(json: #"{"type":"commit","text":"中文"}"#), .commit("中文"))
    }

    func testPreedit() {
        XCTAssertEqual(ImeOutput(json: #"{"type":"preedit","text":"=a"}"#), .preedit("=a"))
    }

    func testCandidates() {
        XCTAssertEqual(
            ImeOutput(json: #"{"type":"candidates","candidates":["ａ","Ａ"]}"#),
            .candidates(["ａ", "Ａ"]))
    }

    func testCommitAndComposeNested() {
        // Implicit selection: commit + a nested next output.
        XCTAssertEqual(
            ImeOutput(json: #"{"type":"commit_and_compose","text":"區","next":{"type":"preedit","text":"="}}"#),
            .commitAndCompose("區", .preedit("=")))
    }

    func testCommitAndComposeWithoutNextDegradesToCommit() {
        XCTAssertEqual(
            ImeOutput(json: #"{"type":"commit_and_compose","text":"區"}"#),
            .commit("區"))
    }

    func testReset() {
        XCTAssertEqual(ImeOutput(json: #"{"type":"reset"}"#), .reset)
    }

    // Robustness contract: malformed / unknown input degrades to .none
    // (never a crash on the input path).
    func testMalformedIsNone() {
        XCTAssertEqual(ImeOutput(json: "not json"), .none)
        XCTAssertEqual(ImeOutput(json: ""), .none)
        XCTAssertEqual(ImeOutput(json: #"{"text":"no type"}"#), .none)
        XCTAssertEqual(ImeOutput(json: #"{"type":"bogus"}"#), .none)
        XCTAssertEqual(ImeOutput(json: "[1,2]"), .none)
    }

    // Missing sub-fields fall back to empty, not .none (matches the Kotlin side).
    func testMissingTextFieldIsEmpty() {
        XCTAssertEqual(ImeOutput(json: #"{"type":"commit"}"#), .commit(""))
        XCTAssertEqual(ImeOutput(json: #"{"type":"preedit"}"#), .preedit(""))
        XCTAssertEqual(ImeOutput(json: #"{"type":"candidates"}"#), .candidates([]))
    }

    // serde_json escapes '"' and '\' in every text value: JSONSerialization
    // must hand back the DECODED characters (B49/B50 family, macOS side).
    func testEscapedQuoteAndBackslashDecode() {
        XCTAssertEqual(
            ImeOutput(json: "{\"type\":\"commit\",\"text\":\"\\\"\"}"),
            .commit("\""))
        XCTAssertEqual(
            ImeOutput(json: "{\"type\":\"commit\",\"text\":\"\\\\\"}"),
            .commit("\\"))
    }
}

final class CandidateLogicTests: XCTestCase {

    // The Dayi selkey list, in daemon order.
    private let selkeys = Array("'[]-\\\"{}_ ")

    func testPageSliceMatchesDaemonPages() {
        let all = (1...11).map(String.init)
        XCTAssertEqual(CandidateLogic.pageSlice(all, page: 0), (1...10).map(String.init))
        XCTAssertEqual(CandidateLogic.pageSlice(all, page: 1), ["11"])
        // Out-of-range page: empty, never a wrap-around to page 0.
        XCTAssertEqual(CandidateLogic.pageSlice(all, page: 2), [])
        XCTAssertEqual(CandidateLogic.pageSlice([], page: 0), [])
    }

    func testPagingGuards() {
        XCTAssertFalse(CandidateLogic.canPageUp(page: 0))
        XCTAssertTrue(CandidateLogic.canPageUp(page: 1))
        // 11 candidates: page 0 → page 1 exists; page 1 → no further page.
        XCTAssertTrue(CandidateLogic.canPageDown(count: 11, page: 0))
        XCTAssertFalse(CandidateLogic.canPageDown(count: 11, page: 1))
        XCTAssertFalse(CandidateLogic.canPageDown(count: 10, page: 0))
    }

    func testSelkeyRelIndexSpaceIsIndex0() {
        XCTAssertEqual(CandidateLogic.selkeyRelIndex(selkeys: selkeys, key: " ", spaceIsIndex0: true), 0)
        XCTAssertEqual(CandidateLogic.selkeyRelIndex(selkeys: selkeys, key: "'", spaceIsIndex0: true), 1)
        XCTAssertEqual(CandidateLogic.selkeyRelIndex(selkeys: selkeys, key: "[", spaceIsIndex0: true), 2)
        XCTAssertEqual(CandidateLogic.selkeyRelIndex(selkeys: selkeys, key: "]", spaceIsIndex0: true), 3)
        XCTAssertEqual(CandidateLogic.selkeyRelIndex(selkeys: selkeys, key: "-", spaceIsIndex0: true), 4)
        XCTAssertEqual(CandidateLogic.selkeyRelIndex(selkeys: selkeys, key: "_", spaceIsIndex0: true), 9)
    }

    func testSelkeyRelIndexWithoutSpaceIndex0() {
        // Real tables: %selkey has no space (B19 strips whitespace).
        let noSpace = "'[]-\\\"{}_"
        XCTAssertNil(CandidateLogic.selkeyRelIndex(selkeys: noSpace, key: " ", spaceIsIndex0: false))
        XCTAssertEqual(CandidateLogic.selkeyRelIndex(selkeys: noSpace, key: "'", spaceIsIndex0: false), 0)
        XCTAssertEqual(CandidateLogic.selkeyRelIndex(selkeys: noSpace, key: "_", spaceIsIndex0: false), 8)
    }

    // Characterization (same pin as the Android suite): IF a selkey list ever
    // contains a space while spaceIsIndex0=false, the space is an ordinary
    // selkey at its literal index (9). No real table reaches this (B19 strips
    // whitespace from %selkey; the macOS nil-fallback is []), pinned so a
    // future change here is deliberate.
    func testTrailingSpaceIsLiteralSelkeyWhenNoSpaceIndex0() {
        XCTAssertEqual(CandidateLogic.selkeyRelIndex(selkeys: selkeys, key: " ", spaceIsIndex0: false), 9)
    }

    func testNonSelkeyIsNil() {
        // B26/B27/B37*: extendable keys never reach selection — the caller
        // checks canExtend first. Here: a plain root key is not a selector.
        XCTAssertNil(CandidateLogic.selkeyRelIndex(selkeys: selkeys, key: "h", spaceIsIndex0: true))
        XCTAssertNil(CandidateLogic.selkeyRelIndex(selkeys: selkeys, key: "=", spaceIsIndex0: true))
    }

    func testAbsIndexCarriesPageOffset() {
        XCTAssertEqual(CandidateLogic.absIndex(page: 0, rel: 0), 0)
        XCTAssertEqual(CandidateLogic.absIndex(page: 1, rel: 0), 10)
        XCTAssertEqual(CandidateLogic.absIndex(page: 1, rel: 1), 11)
        XCTAssertEqual(CandidateLogic.absIndex(page: 2, rel: 4), 24)
    }
}
