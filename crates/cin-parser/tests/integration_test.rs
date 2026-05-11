use cin_parser::parse;
use std::fs;

#[test]
fn test_load_dayi3_cin() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/dayi3.cin");
    let input = fs::read_to_string(path).expect("dayi3.cin not found; expected at tests/data/");

    let table = parse(&input).expect("parse failed");

    println!("ename: {:?}", table.ename);
    println!("cname: {:?}", table.cname);
    println!("selkey: {:?}", table.selkey);
    println!("maxkey: {}", table.maxkey);

    let extend_count = count_entries(&table.trie, &['=']);
    println!("extend-mode entries: {}", extend_count);
    assert!(extend_count >= 600, "expected 600+ entries starting with '='");

    assert!(!table.trie.get(&['=']).is_empty(), "'=' alone should have candidates");

    let ep_keys = &['=', '\''];
    assert!(!table.trie.get(ep_keys).is_empty(), "=' should have candidates");
    assert!(
        table.trie.has_longer_prefix(ep_keys),
        "=' should have a longer prefix (ambiguous state)"
    );

    assert!(
        !table.trie.get(&['=', '\'', '\'']).is_empty(),
        "='' should have candidates"
    );
}

/// Count total trie entries under a given prefix.
fn count_entries(node: &cin_parser::TrieNode, prefix: &[char]) -> usize {
    let mut current = node;
    for ch in prefix {
        match current.children.get(ch) {
            Some(child) => current = child,
            None => return 0,
        }
    }
    count_all(current)
}

fn count_all(node: &cin_parser::TrieNode) -> usize {
    let mut total = node.candidates.len();
    for child in node.children.values() {
        total += count_all(child);
    }
    total
}
