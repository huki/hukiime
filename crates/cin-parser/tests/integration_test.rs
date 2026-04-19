use cin_parser::parse;
use std::fs;

#[test]
fn test_load_dayi3_cin() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/dayi3.cin"
    );
    let input = fs::read_to_string(path)
        .expect("找不到 dayi3.cin，請確認放在 tests/data/ 底下");

    let table = parse(&input).expect("解析失敗");

    // 基本 header 檢查
    println!("ename: {:?}", table.ename);
    println!("cname: {:?}", table.cname);
    println!("selkey: {:?}", table.selkey);
    println!("maxkey: {}", table.maxkey);

    // = 開頭的碼應該有 616 筆
    // 用 trie 走訪統計
    let extend_count = count_entries(&table.trie, &['=']);
    println!("= 開頭的碼表條目數：{}", extend_count);
    assert!(extend_count >= 600, "= 開頭的碼應該有 600+ 筆");

    // 驗證幾個關鍵碼
    assert!(!table.trie.get(&['=']).is_empty(),
        "= 單碼應有候選字");

    // =' 歧義邏輯
    let ep_keys = &['=', '\''];
    assert!(!table.trie.get(ep_keys).is_empty(),
        "=' 應有候選字（′）");
    assert!(table.trie.has_longer_prefix(ep_keys),
        "=' 應有更長前綴（=''）→ 歧義狀態");

    // ='' 三碼
    assert!(!table.trie.get(&['=', '\'', '\'']).is_empty(),
        "='' 應有候選字");

    println!("全部通過!");
}

/// 計算 trie 中以某個前綴開頭的所有候選字總數
fn count_entries(node: &cin_parser::TrieNode, prefix: &[char]) -> usize {
    // 先走到前綴的節點
    let mut current = node;
    for ch in prefix {
        match current.children.get(ch) {
            Some(child) => current = child,
            None => return 0,
        }
    }
    // 從這個節點開始，遞迴數所有 candidates
    count_all(current)
}

fn count_all(node: &cin_parser::TrieNode) -> usize {
    let mut total = node.candidates.len();
    for child in node.children.values() {
        total += count_all(child);
    }
    total
}