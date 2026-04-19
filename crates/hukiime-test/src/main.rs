use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use hukiime_socket::{ClientMessage, ServerMessage, Modifiers, socket_path};

struct TestClient {
    writer: UnixStream,
    reader: BufReader<UnixStream>,
}

impl TestClient {
    fn connect() -> Self {
        let path = socket_path();
        let stream = UnixStream::connect(&path)
            .expect("無法連線到 hukiiimed");
        stream.set_read_timeout(Some(std::time::Duration::from_millis(300))).unwrap();
        let reader = BufReader::new(stream.try_clone().unwrap());
        Self { writer: stream, reader }
    }

    fn send(&mut self, msg: ClientMessage) -> Vec<ServerMessage> {
        let json = serde_json::to_string(&msg).unwrap();
        eprintln!("→ {}", json);
        writeln!(self.writer, "{}", json).unwrap();
        self.writer.flush().unwrap();

        let mut responses = Vec::new();
        loop {
            let mut line = String::new();
            match self.reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() { continue; }
                    match serde_json::from_str::<ServerMessage>(trimmed) {
                        Ok(resp) => {
                            eprintln!("← {:?}", resp);
                            responses.push(resp);
                        }
                        Err(e) => eprintln!("解析失敗：{e}：{trimmed}"),
                    }
                }
                Err(_) => break,
            }
        }
        responses
    }

    fn press(&mut self, ch: char) -> Vec<ServerMessage> {
        self.send(ClientMessage::KeyEvent {
            key: ch,
            modifiers: Modifiers::default(),
        })
    }

    fn activate(&mut self) {
    // 先清空可能殘留的回應
    self.flush_pending();
    self.send(ClientMessage::Activate);
}

fn flush_pending(&mut self) {
    // 設短 timeout 把殘留的都讀掉
    self.writer.set_read_timeout(Some(std::time::Duration::from_millis(50))).unwrap();
    loop {
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    eprintln!("(flush) {}", trimmed);
                }
            }
        }
    }
    self.writer.set_read_timeout(Some(std::time::Duration::from_millis(300))).unwrap();
}
}

fn main() {
    let mut c = TestClient::connect();
    println!("=== 連線成功 ===\n");

    c.activate();

    println!("--- 測試 1：= 單碼歧義 ---");
    c.press('=');

    println!("\n--- 測試 2：=a 兩個候選 ---");
    c.activate();
    c.press('=');
    c.press('a');

    println!("\n--- 測試 3：=aa 多候選 ---");
    c.activate();
    c.press('=');
    c.press('a');
    c.press('a');

    println!("\n--- 測試 4：backspace 退碼 ---");
    c.activate();
    c.press('=');
    c.press('a');
    c.press('a');
    c.press('\x08');
    c.press('\x08');
    c.press('\x08');

    println!("\n--- 測試 5：ESC 清空 ---");
    c.activate();
    c.press('=');
    c.press('a');
    c.press('\x1b');

    println!("\n--- 測試 6：=' 歧義 + 空白確認 ---");
    c.activate();
    c.press('=');
    c.press('\'');
    c.press(' ');
    c.press(' ');

    println!("\n--- 測試 7：='' 唯一候選 ---");
    c.activate();
    c.press('=');
    c.press('\'');
    c.press('\'');

    println!("\n--- 測試 8：Shift 切換英文 ---");
    c.activate();
    c.send(ClientMessage::KeyEvent {
        key: '\x00',
        modifiers: Modifiers { shift: true, ..Default::default() },
    });
    c.press('h');
    c.press('i');
    c.press('\x08');

    println!("\n--- 測試 9：隱含選字 pd空白+a ---");
    c.activate();
    c.press('p');
    c.press('d');
    c.press(' ');
    c.press('a');

    println!("\n--- 測試 10：b. 歧義 + selkey ---");
    c.activate();
    c.press('b');
    c.press('.');
    c.press(' ');
    c.press('\'');

    println!("\n--- 測試 11：0b. 三碼 + selkey ' ---");
    c.activate();
    c.press('0');
    c.press('b');
    c.press('.');
    c.press('\'');

    println!("\n--- 測試 12：打「陳念鈞」---");
c.activate();

// 陳：pd + 空白選第一個
c.press('p');
c.press('d');
c.press(' ');   // ShowCandidates ["陳","阳"]
c.press(' ');   // 空白選 index 0 → Commit "陳"

// 念：abz，三碼滿直接看有幾個候選
c.press('a');
c.press('b');
c.press('z');   // 應該是唯一候選或多候選

// 鈞：0b. + ' 選 index 1
c.press('0');
c.press('b');
c.press('.');   // ShowCandidates ["釣","鈞","钓","钧"]
c.press('\'');  // 選 index 1 → Commit "鈞"
    println!("\n=== 測試完成 ===");
}