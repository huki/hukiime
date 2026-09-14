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
            .expect("failed to connect to hukiimed");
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
                Ok(ServerMessage::Reply) => { /* batch marker — skip, keep reading */ }
                Ok(resp) => {
                    eprintln!("← {:?}", resp);
                    responses.push(resp);
                }
                Err(e) => eprintln!("parse error: {e}: {trimmed}"),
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
        self.flush_pending();
        self.send(ClientMessage::Activate);
    }

    fn flush_pending(&mut self) {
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
    println!("=== connected ===\n");

    c.activate();

    println!("--- test 1: = single key ambiguity ---");
    c.press('=');

    println!("\n--- test 2: =a two candidates ---");
    c.activate();
    c.press('=');
    c.press('a');

    println!("\n--- test 3: =aa multiple candidates ---");
    c.activate();
    c.press('=');
    c.press('a');
    c.press('a');

    println!("\n--- test 4: backspace ---");
    c.activate();
    c.press('=');
    c.press('a');
    c.press('a');
    c.press('\x08');
    c.press('\x08');
    c.press('\x08');

    println!("\n--- test 5: ESC clears buffer ---");
    c.activate();
    c.press('=');
    c.press('a');
    c.press('\x1b');

    println!("\n--- test 6: =' ambiguous + space confirm ---");
    c.activate();
    c.press('=');
    c.press('\'');
    c.press(' ');
    c.press(' ');

    println!("\n--- test 7: ='' single candidate ---");
    c.activate();
    c.press('=');
    c.press('\'');
    c.press('\'');

    println!("\n--- test 8: Shift toggle to English ---");
    c.activate();
    c.send(ClientMessage::KeyEvent {
        key: '\x00',
        modifiers: Modifiers { shift: true, ..Default::default() },
    });
    c.press('h');
    c.press('i');
    c.press('\x08');

    println!("\n--- test 9: implicit selection pd+space+a ---");
    c.activate();
    c.press('p');
    c.press('d');
    c.press(' ');
    c.press('a');

    println!("\n--- test 10: b. ambiguous + selkey ---");
    c.activate();
    c.press('b');
    c.press('.');
    c.press(' ');
    c.press('\'');

    println!("\n--- test 11: 0b. three keys + selkey ' ---");
    c.activate();
    c.press('0');
    c.press('b');
    c.press('.');
    c.press('\'');

    println!("\n--- test 12: three-character sequence ---");
    c.activate();

    // first char: p+d, space to open candidates, space to select index 0
    c.press('p');
    c.press('d');
    c.press(' ');   // ShowCandidates ["陳","阳"]
    c.press(' ');   // select index 0

    // second char: a+b+z, three-key sequence → auto-commit
    c.press('a');
    c.press('b');
    c.press('z');

    // third char: 0+b+., then ' to select index 1
    c.press('0');
    c.press('b');
    c.press('.');   // ShowCandidates ["釣","鈞","钓","钧"]
    c.press('\'');  // select index 1

    println!("\n=== tests done ===");
}
