/// 解析 .cin 輸入法碼表
///
/// .cin 格式由三個區塊組成：
///   1. Header：% 開頭的指令（ename, cname, selkey, maxkey …）
///   2. Keyname：按鍵 → 字根顯示名稱
///   3. Chardef：按鍵序列 → 候選字（同一序列可出現多次，代表多個候選）

#[derive(Debug, Default)]
pub struct CinTable {
    /// 英文名稱（%ename）
    pub ename: Option<String>,
    /// 中文名稱（%cname）
    pub cname: Option<String>,
    /// 選字鍵順序，index 0 = 第一個選字鍵
    /// 注意：空白鍵不在這裡，由 framework 的 sidecar 控制
    pub selkey: Vec<char>,
    /// 最大碼長（%maxkey），預設 0 表示未設定
    pub maxkey: usize,
    /// 空白鍵行為 hint（%space_style）
    pub space_style: Option<u8>,
    /// keyname：單一字元按鍵 → 顯示用字根名稱
    pub keyname: std::collections::HashMap<char, String>,
    /// chardef trie 根節點
    pub trie: TrieNode,
}

/// Trie 節點，每個節點代表一個按鍵序列的前綴
#[derive(Debug, Default)]
pub struct TrieNode {
    /// 子節點：下一個按鍵字元 → 子 TrieNode
    pub children: std::collections::HashMap<char, TrieNode>,
    /// 這個前綴對應的候選字列表（按 .cin 中出現順序）
    pub candidates: Vec<String>,
}

impl TrieNode {
    /// 插入一筆 key sequence → 候選字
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

    /// 查詢某個 key sequence 的候選字（完整比對）
    pub fn get(&self, keys: &[char]) -> &[String] {
        if keys.is_empty() {
            return &self.candidates;
        }
        match self.children.get(&keys[0]) {
            Some(child) => child.get(&keys[1..]),
            None => &[],
        }
    }

    /// 這個 key sequence 是否存在更長的前綴（即有子節點）
    /// 用來判斷歧義：有候選字 AND 有更長前綴 → 等待使用者繼續輸入或按空白確認
    pub fn has_longer_prefix(&self, keys: &[char]) -> bool {
        if keys.is_empty() {
            return !self.children.is_empty();
        }
        match self.children.get(&keys[0]) {
            Some(child) => child.has_longer_prefix(&keys[1..]),
            None => false,
        }
    }

    /// 查詢某個 key sequence 是否為有效前綴（不需要有候選字，只要有子節點就算）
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

/// 解析錯誤
#[derive(Debug)]
pub enum ParseError {
    /// 格式錯誤，附上行號和說明
    InvalidFormat(usize, String),
    /// chardef 區塊格式錯誤
    InvalidChardef(usize, String),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::InvalidFormat(line, msg) => write!(f, "第 {} 行格式錯誤：{}", line, msg),
            ParseError::InvalidChardef(line, msg) => {
                write!(f, "第 {} 行 chardef 錯誤：{}", line, msg)
            }
        }
    }
}

/// 解析 .cin 文字內容，回傳 CinTable
pub fn parse(input: &str) -> Result<CinTable, ParseError> {
    let mut table = CinTable::default();

    // 正規化換行（Windows CRLF → LF）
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

        // 移除行尾空白
        let line = raw_line.trim_end();

        // 空行跳過
        if line.is_empty() {
            continue;
        }

        // chardef 區塊內不允許 # 註解（.cin 規範）
        // header / keyname 區塊允許 # 開頭的行
        if section != Section::Chardef && line.starts_with('#') {
            continue;
        }

        // 區塊切換指令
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
        // header 區塊裡有非 % 開頭的非空行，忽略
        return Ok(());
    }

    // 切出指令名稱和值（以第一個空白分隔）
    let (directive, rest) = match line.find(char::is_whitespace) {
        Some(pos) => (&line[..pos], line[pos..].trim()),
        None => (line, ""),
    };

    match directive {
        "%ename" => table.ename = Some(rest.to_string()),
        "%cname" | "%tcname" => {
            // %tcname 是繁體中文名稱，優先使用
            if table.cname.is_none() || directive == "%tcname" {
                table.cname = Some(rest.to_string());
            }
        }
        "%selkey" => {
            table.selkey = rest.chars().collect();
        }
        "%maxkey" => {
            table.maxkey = rest.parse::<usize>().unwrap_or(0);
        }
        "%space_style" => {
            table.space_style = rest.parse::<u8>().ok();
        }
        // 其他指令（%gen_inp, %encoding, %keep_key_case…）暫時忽略
        _ => {}
    }

    Ok(())
}

fn parse_keyname_line(line: &str, lineno: usize, table: &mut CinTable) -> Result<(), ParseError> {
    // 格式：<單一字元> <顯示名稱>
    let mut parts = line.splitn(2, char::is_whitespace);
    let key_str = parts.next().unwrap_or("").trim();
    let name = parts.next().unwrap_or("").trim();

    if key_str.is_empty() || name.is_empty() {
        return Err(ParseError::InvalidFormat(
            lineno,
            format!("keyname 格式應為 '<按鍵> <名稱>'，實際：'{}'", line),
        ));
    }

    let mut chars = key_str.chars();
    let key_char = chars.next().unwrap();
    // key 應該是單一字元
    if chars.next().is_some() {
        return Err(ParseError::InvalidFormat(
            lineno,
            format!("keyname 的按鍵應為單一字元，實際：'{}'", key_str),
        ));
    }

    table.keyname.insert(key_char, name.to_string());
    Ok(())
}

fn parse_chardef_line(line: &str, lineno: usize, table: &mut CinTable) -> Result<(), ParseError> {
    // 格式：<按鍵序列> <候選字>（以第一個空白或 tab 分隔）
    let sep_pos = line.find(|c: char| c == ' ' || c == '\t').ok_or_else(|| {
        ParseError::InvalidChardef(
            lineno,
            format!("chardef 格式應為 '<碼> <字>'，實際：'{}'", line),
        )
    })?;

    let keys_str = &line[..sep_pos];
    let candidate = line[sep_pos..].trim();

    if keys_str.is_empty() {
        return Err(ParseError::InvalidChardef(
            lineno,
            "碼序列不可為空".to_string(),
        ));
    }
    if candidate.is_empty() {
        return Err(ParseError::InvalidChardef(
            lineno,
            "候選字不可為空".to_string(),
        ));
    }

    let keys: Vec<char> = keys_str.chars().collect();
    table.trie.insert(&keys, candidate);

    Ok(())
}

// ── 測試 ────────────────────────────────────────────────────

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
        // = 單碼，一個候選
        let cands = table.trie.get(&['=']);
        assert_eq!(cands, &["區"]);
    }

    #[test]
    fn test_chardef_multiple() {
        let table = parse(SAMPLE).unwrap();
        // =a 有兩個候選（ａ 和 Ａ）
        let cands = table.trie.get(&['=', 'a']);
        assert_eq!(cands, &["ａ", "Ａ"]);
    }

    #[test]
    fn test_has_longer_prefix_ambiguous() {
        let table = parse(SAMPLE).unwrap();
        // =' 有候選（′），且有更長前綴（=''）→ 歧義
        let keys = &['=', '\''];
        assert!(!table.trie.get(keys).is_empty(), "=' 應有候選字");
        assert!(table.trie.has_longer_prefix(keys), "=' 應有更長前綴");
    }

    #[test]
    fn test_has_longer_prefix_no_ambiguity() {
        let table = parse(SAMPLE).unwrap();
        // =aa 有候選（ㄅ ㄆ），但沒有更長前綴 → 無歧義，直接顯示候選窗
        let keys = &['=', 'a', 'a'];
        assert!(!table.trie.get(keys).is_empty(), "=aa 應有候選字");
        assert!(!table.trie.has_longer_prefix(keys), "=aa 不應有更長前綴");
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
        let input = "# 這是註解\n%ename test\n%chardef begin\na 字\n%chardef end\n";
        let table = parse(input).unwrap();
        assert_eq!(table.ename.as_deref(), Some("test"));
    }
}
