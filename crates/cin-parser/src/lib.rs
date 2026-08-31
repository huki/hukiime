/// Parse .cin input method table files.
///
/// The .cin format consists of three sections:
///   1. Header: directives starting with % (ename, cname, selkey, space_style, ...)
///   2. Keyname: key character → display name mapping
///   3. Chardef: key sequence → candidate characters (same sequence may appear
///      multiple times to provide multiple candidates)

#[derive(Debug, Default, Clone)]
pub struct CinTable {
    /// English name (%ename)
    pub ename: Option<String>,
    /// Chinese name (%cname)
    pub cname: Option<String>,
    /// Selection key order, index 0 = first selection key.
    /// Note: space key is not here; it is controlled by the sidecar config.
    pub selkey: Vec<char>,
    /// Space key behavior hint (%space_style)
    pub space_style: Option<u8>,
    /// keyname: single character key → display name for the root/component
    pub keyname: std::collections::HashMap<char, String>,
    /// chardef trie root node
    pub trie: TrieNode,
}

/// Trie node; each node represents the prefix of a key sequence.
#[derive(Debug, Default, Clone)]
pub struct TrieNode {
    /// Children: next key character → child TrieNode
    pub children: std::collections::HashMap<char, TrieNode>,
    /// Candidate list for this prefix (in order of appearance in the .cin file)
    pub candidates: Vec<String>,
}

impl TrieNode {
    /// Insert a key sequence → candidate mapping.
    pub fn insert(&mut self, keys: &[char], candidate: &str) {
        if keys.is_empty() {
            self.candidates.push(candidate.to_string());
            return;
        }
        self.children
            .entry(keys[0])
            .or_default()
            .insert(&keys[1..], candidate);
    }

    /// Look up candidates for a key sequence (exact match).
    pub fn get(&self, keys: &[char]) -> &[String] {
        if keys.is_empty() {
            return &self.candidates;
        }
        match self.children.get(&keys[0]) {
            Some(child) => child.get(&keys[1..]),
            None => &[],
        }
    }

    /// Returns true if there is a longer prefix beyond this key sequence (i.e. has children).
    /// Used for ambiguity detection: candidates exist AND longer prefix exists → wait for more
    /// input or space to confirm.
    pub fn has_longer_prefix(&self, keys: &[char]) -> bool {
        if keys.is_empty() {
            return !self.children.is_empty();
        }
        match self.children.get(&keys[0]) {
            Some(child) => child.has_longer_prefix(&keys[1..]),
            None => false,
        }
    }

    /// Returns true if this key sequence is a valid prefix (has candidates or children).
    pub fn is_valid_prefix(&self, keys: &[char]) -> bool {
        if keys.is_empty() {
            return !self.candidates.is_empty() || !self.children.is_empty();
        }
        match self.children.get(&keys[0]) {
            Some(child) => child.is_valid_prefix(&keys[1..]),
            None => false,
        }
    }
}

#[derive(Debug)]
pub enum ParseError {
    /// Malformed line: line number and description
    InvalidFormat(usize, String),
    /// Malformed chardef entry: line number and description
    InvalidChardef(usize, String),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::InvalidFormat(line, msg) => write!(f, "line {}: format error: {}", line, msg),
            ParseError::InvalidChardef(line, msg) => {
                write!(f, "line {}: chardef error: {}", line, msg)
            }
        }
    }
}

/// Parse a .cin file string and return a CinTable.
pub fn parse(input: &str) -> Result<CinTable, ParseError> {
    let mut table = CinTable::default();

    // Normalize line endings (Windows CRLF → LF)
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");

    #[derive(PartialEq)]
    enum Section {
        Header,
        Keyname,
        Chardef,
    }

    let mut section = Section::Header;

    for (line_idx, raw_line) in normalized.lines().enumerate() {
        let lineno = line_idx + 1;

        let line = raw_line.trim_end();

        if line.is_empty() {
            continue;
        }

        // # comments are allowed in header and keyname sections but not in chardef
        if section != Section::Chardef && line.starts_with('#') {
            continue;
        }

        // Section delimiters
        if line == "%keyname begin" {
            section = Section::Keyname;
            continue;
        }
        if line == "%keyname end" {
            section = Section::Header;
            continue;
        }
        if line == "%chardef begin" {
            section = Section::Chardef;
            continue;
        }
        if line == "%chardef end" {
            section = Section::Header;
            continue;
        }

        match section {
            Section::Header => parse_header_line(line, lineno, &mut table)?,
            Section::Keyname => parse_keyname_line(line, lineno, &mut table)?,
            Section::Chardef => parse_chardef_line(line, lineno, &mut table)?,
        }
    }

    Ok(table)
}

fn parse_header_line(line: &str, _lineno: usize, table: &mut CinTable) -> Result<(), ParseError> {
    if !line.starts_with('%') {
        // Non-% lines in the header section are ignored
        return Ok(());
    }

    // Split directive name and value on first whitespace
    let (directive, rest) = match line.find(char::is_whitespace) {
        Some(pos) => (&line[..pos], line[pos..].trim()),
        None => (line, ""),
    };

    match directive {
        "%ename" => table.ename = Some(rest.to_string()),
        "%cname" | "%tcname" => {
            // %tcname is the Traditional Chinese name and takes priority
            if table.cname.is_none() || directive == "%tcname" {
                table.cname = Some(rest.to_string());
            }
        }
        "%selkey" => {
            // Filter whitespace: a space in the selkey list would collide with
            // the space_is_index0 convention and the lone-Shift toggle sentinel.
            table.selkey = rest.chars().filter(|c| !c.is_whitespace()).collect();
        }
        "%space_style" => {
            table.space_style = rest.parse::<u8>().ok();
        }
        // Other directives (%gen_inp, %encoding, %keep_key_case, ...) are ignored
        _ => {}
    }

    Ok(())
}

fn parse_keyname_line(line: &str, lineno: usize, table: &mut CinTable) -> Result<(), ParseError> {
    // Format: <single char> <display name>
    let mut parts = line.splitn(2, char::is_whitespace);
    let key_str = parts.next().unwrap_or("").trim();
    let name = parts.next().unwrap_or("").trim();

    if key_str.is_empty() || name.is_empty() {
        return Err(ParseError::InvalidFormat(
            lineno,
            format!("keyname expected '<key> <name>', got: '{}'", line),
        ));
    }

    let mut chars = key_str.chars();
    let key_char = chars.next().unwrap();
    // Key must be a single character
    if chars.next().is_some() {
        return Err(ParseError::InvalidFormat(
            lineno,
            format!("keyname key must be a single character, got: '{}'", key_str),
        ));
    }

    table.keyname.insert(key_char, name.to_string());
    Ok(())
}

fn parse_chardef_line(line: &str, lineno: usize, table: &mut CinTable) -> Result<(), ParseError> {
    // Format: <key sequence> <candidate> (separated by first space or tab)
    let sep_pos = line.find(|c: char| c == ' ' || c == '\t').ok_or_else(|| {
        ParseError::InvalidChardef(
            lineno,
            format!("chardef expected '<keys> <char>', got: '{}'", line),
        )
    })?;

    let keys_str = &line[..sep_pos];
    let candidate = line[sep_pos..].trim();

    if keys_str.is_empty() {
        return Err(ParseError::InvalidChardef(
            lineno,
            "key sequence must not be empty".to_string(),
        ));
    }
    if candidate.is_empty() {
        return Err(ParseError::InvalidChardef(
            lineno,
            "candidate must not be empty".to_string(),
        ));
    }

    let keys: Vec<char> = keys_str.chars().collect();
    table.trie.insert(&keys, candidate);

    Ok(())
}

// ── Tests ────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"%gen_inp
%ename dayi3
%cname 易(3)
%selkey '[]-\"{}_
%space_style 1

%keyname begin
a 人
d 日
z 心
= 區
%keyname end

%chardef begin
= 區
=' ′
='' "
=a ａ
=a Ａ
=aa ㄅ
=aa ㄆ
%chardef end
"#;

    #[test]
    fn test_header() {
        let table = parse(SAMPLE).unwrap();
        assert_eq!(table.ename.as_deref(), Some("dayi3"));
        assert_eq!(table.cname.as_deref(), Some("易(3)"));
        assert_eq!(
            table.selkey,
            vec!['\'', '[', ']', '-', '\\', '"', '{', '}', '_']
        );
        assert_eq!(table.space_style, Some(1));
    }

    #[test]
    fn test_keyname() {
        let table = parse(SAMPLE).unwrap();
        assert_eq!(table.keyname.get(&'a').map(|s| s.as_str()), Some("人"));
        assert_eq!(table.keyname.get(&'d').map(|s| s.as_str()), Some("日"));
        assert_eq!(table.keyname.get(&'z').map(|s| s.as_str()), Some("心"));
    }

    #[test]
    fn test_chardef_single() {
        let table = parse(SAMPLE).unwrap();
        let cands = table.trie.get(&['=']);
        assert_eq!(cands, &["區"]);
    }

    #[test]
    fn test_chardef_multiple() {
        let table = parse(SAMPLE).unwrap();
        // =a has two candidates (ａ and Ａ)
        let cands = table.trie.get(&['=', 'a']);
        assert_eq!(cands, &["ａ", "Ａ"]);
    }

    #[test]
    fn test_has_longer_prefix_ambiguous() {
        let table = parse(SAMPLE).unwrap();
        // =' has a candidate (′) AND a longer prefix (='') → ambiguous
        let keys = &['=', '\''];
        assert!(!table.trie.get(keys).is_empty(), "=' should have candidates");
        assert!(table.trie.has_longer_prefix(keys), "=' should have a longer prefix");
    }

    #[test]
    fn test_has_longer_prefix_no_ambiguity() {
        let table = parse(SAMPLE).unwrap();
        // =aa has candidates (ㄅ ㄆ) and no longer prefix → unambiguous, show candidate window
        let keys = &['=', 'a', 'a'];
        assert!(!table.trie.get(keys).is_empty(), "=aa should have candidates");
        assert!(!table.trie.has_longer_prefix(keys), "=aa should not have a longer prefix");
    }

    #[test]
    fn test_crlf_normalization() {
        let input = "%ename test\r\n%cname 測試\r\n%chardef begin\r\na 字\r\n%chardef end\r\n";
        let table = parse(input).unwrap();
        assert_eq!(table.ename.as_deref(), Some("test"));
        assert_eq!(table.trie.get(&['a']), &["字"]);
    }

    #[test]
    fn test_comment_ignored_in_header() {
        let input = "# this is a comment\n%ename test\n%chardef begin\na 字\n%chardef end\n";
        let table = parse(input).unwrap();
        assert_eq!(table.ename.as_deref(), Some("test"));
    }

    #[test]
    fn test_selkey_filters_whitespace() {
        // A stray space (or tab) in the %selkey value must not become a selkey.
        let input = "%ename t\n%selkey ' [ ] a\tb\n%chardef begin\na 字\n%chardef end\n";
        let table = parse(input).unwrap();
        assert_eq!(table.selkey, vec!['\'', '[', ']', 'a', 'b']);
    }
}
