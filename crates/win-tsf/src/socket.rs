// Synchronous TCP client to hukiimed (Windows side).
// Uses the same sentinel protocol as GTK3/Qt6/Wayland adapters.

use std::{
    io::{BufRead, BufReader, Write},
    net::TcpStream,
    time::Duration,
};

pub const PORT: u16 = 51423;

#[derive(Debug)]
pub enum Response {
    Commit { text: String },
    Preedit { text: String },
    ShowCandidates { candidates: Vec<String> },
    ModeChanged { chinese: bool },
    DeleteSurrounding { offset: i32, nchars: i32 },
    Reset,
    Config { selkeys: Vec<char>, space_is_index0: bool },
    None,
}

pub struct DaemonClient {
    writer: TcpStream,
    reader: BufReader<TcpStream>,
}

impl DaemonClient {
    pub fn connect() -> anyhow::Result<Self> {
        let addr = format!("127.0.0.1:{}", PORT);
        let stream = TcpStream::connect(&addr)?;
        // Long failsafe timeout — sentinel None terminates reads normally.
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let reader = BufReader::new(stream.try_clone()?);
        Ok(Self { writer: stream, reader })
    }

    fn send_raw(&mut self, json: &str) -> Vec<Response> {
        let msg = format!("{}\n", json);
        if self.writer.write_all(msg.as_bytes()).is_err() {
            return vec![];
        }
        let _ = self.writer.flush();
        let mut responses = Vec::new();
        loop {
            let mut line = String::new();
            match self.reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() { continue; }
                    match parse_response(trimmed) {
                        Response::None => break, // sentinel
                        resp => responses.push(resp),
                    }
                }
            }
        }
        responses
    }

    pub fn send_activate(&mut self) -> Vec<Response> {
        self.send_raw("{\"type\":\"activate\"}")
    }

    pub fn send_deactivate(&mut self) -> Vec<Response> {
        self.send_raw("{\"type\":\"deactivate\"}")
    }

    pub fn send_key(&mut self, key: char, shift: bool) -> Vec<Response> {
        let json = format!(
            "{{\"type\":\"key_event\",\"key\":\"\\u{:04x}\",\
             \"modifiers\":{{\"ctrl\":false,\"shift\":{},\"alt\":false}}}}",
            key as u32,
            if shift { "true" } else { "false" }
        );
        self.send_raw(&json)
    }

    pub fn send_page_up(&mut self) -> Vec<Response> {
        self.send_raw("{\"type\":\"page_up\"}")
    }

    pub fn send_page_down(&mut self) -> Vec<Response> {
        self.send_raw("{\"type\":\"page_down\"}")
    }
}

fn parse_response(json: &str) -> Response {
    if json.contains("\"type\":\"none\"") {
        return Response::None;
    }
    if json.contains("\"type\":\"commit\"") {
        if let Some(text) = extract_string(json, "\"text\":\"") {
            return Response::Commit { text };
        }
    }
    if json.contains("\"type\":\"preedit\"") {
        let text = extract_string(json, "\"text\":\"").unwrap_or_default();
        return Response::Preedit { text };
    }
    if json.contains("\"type\":\"reset\"") {
        return Response::Reset;
    }
    if json.contains("\"type\":\"mode_changed\"") {
        let chinese = json.contains("\"chinese\":true");
        return Response::ModeChanged { chinese };
    }
    if json.contains("\"type\":\"show_candidates\"") {
        let candidates = parse_candidates(json);
        return Response::ShowCandidates { candidates };
    }
    if json.contains("\"type\":\"delete_surrounding\"") {
        let offset = extract_i32(json, "\"offset\":").unwrap_or(-1);
        let nchars = extract_i32(json, "\"nchars\":").unwrap_or(1);
        return Response::DeleteSurrounding { offset, nchars };
    }
    if json.contains("\"type\":\"config\"") {
        let selkeys = parse_selkeys(json);
        let space_is_index0 = json.contains("\"space_is_index0\":true");
        return Response::Config { selkeys, space_is_index0 };
    }
    Response::None
}

fn extract_string(json: &str, prefix: &str) -> Option<String> {
    let start = json.find(prefix)? + prefix.len();
    let rest = &json[start..];
    let mut result = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        if c == '"' { break; }
        if c == '\\' {
            match chars.next()? {
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if let Ok(n) = u32::from_str_radix(&hex, 16) {
                        if let Some(ch) = char::from_u32(n) {
                            result.push(ch);
                        }
                    }
                }
                'n' => result.push('\n'),
                'r' => result.push('\r'),
                't' => result.push('\t'),
                c => result.push(c),
            }
        } else {
            result.push(c);
        }
    }
    Some(result)
}

fn extract_i32(json: &str, prefix: &str) -> Option<i32> {
    let start = json.find(prefix)? + prefix.len();
    let rest = &json[start..];
    let end = rest.find(|c: char| !c.is_ascii_digit() && c != '-').unwrap_or(rest.len());
    rest[..end].parse().ok()
}

fn parse_candidates(json: &str) -> Vec<String> {
    let mut result = Vec::new();
    let prefix = "\"candidates\":[";
    let start = match json.find(prefix) {
        Some(p) => p + prefix.len(),
        None => return result,
    };
    let rest = &json[start..];
    let end = rest.find(']').unwrap_or(rest.len());
    let inner = &rest[..end];
    let mut chars = inner.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c == '"' {
            chars.next();
            let mut s = String::new();
            loop {
                match chars.next() {
                    None | Some('"') => break,
                    Some('\\') => match chars.next() {
                        Some('u') => {
                            let hex: String = chars.by_ref().take(4).collect();
                            if let Ok(n) = u32::from_str_radix(&hex, 16) {
                                if let Some(ch) = char::from_u32(n) { s.push(ch); }
                            }
                        }
                        Some('n') => s.push('\n'),
                        Some('r') => s.push('\r'),
                        Some('t') => s.push('\t'),
                        Some(ch) => s.push(ch),
                        None => break,
                    },
                    Some(ch) => s.push(ch),
                }
            }
            result.push(s);
        } else {
            chars.next();
        }
    }
    result
}

fn parse_selkeys(json: &str) -> Vec<char> {
    let mut result = Vec::new();
    let start = match json.find("\"selkeys\":[") {
        Some(p) => p + 11,
        None => return result,
    };
    let rest = &json[start..];
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        if c == ']' { break; }
        if c == '"' {
            if let Some(ch) = chars.next() {
                if ch == '\\' {
                    if let Some(next) = chars.next() {
                        result.push(next);
                    }
                } else if ch != '"' {
                    result.push(ch);
                }
            }
        }
    }
    result
}
