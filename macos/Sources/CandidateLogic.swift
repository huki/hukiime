import Foundation

// Pure candidate/paging math for the macOS adapter (unit-test seam).
// Mirrors the daemon (hukiime-socket server.rs, PAGE_SIZE = 10) and the
// Android CandidateBarView pageCount/pageSlice. No AppKit/IMKit here so the
// logic compiles and runs in the plain XCTest suite.
enum CandidateLogic {

    static let pageSize = 10

    /// Candidates shown on `page`; an out-of-range page gives [] (never a wrap).
    static func pageSlice(_ all: [String], page: Int) -> [String] {
        let start = page * pageSize
        guard start >= 0, start < all.count else { return [] }
        return Array(all[start..<min(start + pageSize, all.count)])
    }

    /// Page Down guard: is there a candidate after the end of the current page?
    static func canPageDown(count: Int, page: Int) -> Bool {
        (page + 1) * pageSize < count
    }

    /// Page Up guard.
    static func canPageUp(page: Int) -> Bool {
        page > 0
    }

    /// Mirror of sidecar::abs_index — selkey list index to candidate slot.
    static func selkeyRelIndex(selkeys: [Character], key: Character, spaceIsIndex0: Bool) -> Int? {
        if spaceIsIndex0, key == " " { return 0 }
        guard let i = selkeys.firstIndex(of: key) else { return nil }
        return spaceIsIndex0 ? i + 1 : i
    }

    /// Page-aware absolute candidate index.
    static func absIndex(page: Int, rel: Int) -> Int {
        page * pageSize + rel
    }
}
