//! A program that speaks X11 by hand.
#![allow(dead_code)]

use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::{Duration, timeout};
use tty_x11::{Cookie, Server};

pub const PROTOCOL: &[u8] = b"MIT-MAGIC-COOKIE-1";
pub const STRING: u32 = 31;

pub trait Pipe: AsyncRead + AsyncWrite + Unpin {}
impl<T: AsyncRead + AsyncWrite + Unpin> Pipe for T {}

pub struct Program {
    pub pipe: Box<dyn Pipe>,
    pub window: u32,
    pub root: u32,
}

impl Program {
    pub async fn open(server: &Arc<Server>) -> Program {
        let (pipe, cookie) = server.clone().open().await.unwrap();
        Program::greet(pipe, cookie).await
    }

    pub async fn greet(mut pipe: impl Pipe + 'static, cookie: Cookie) -> Program {
        let mut hello = vec![b'l', 0, 11, 0, 0, 0, 18, 0, 16, 0, 0, 0];
        hello.extend_from_slice(PROTOCOL);
        hello.extend_from_slice(&[0; 2]);
        hello.extend_from_slice(&cookie);
        pipe.write_all(&hello).await.unwrap();
        let mut head = [0; 8];
        pipe.read_exact(&mut head).await.unwrap();
        assert_eq!(head[0], 1, "let in");
        let mut rest = vec![0; usize::from(u16::from_le_bytes([head[6], head[7]])) * 4];
        pipe.read_exact(&mut rest).await.unwrap();
        let vendor = usize::from(u16::from_le_bytes([rest[16], rest[17]]));
        let screen = 32 + vendor.next_multiple_of(4) + 8 * usize::from(rest[21]);
        let mut program = Program {
            pipe: Box::new(pipe),
            window: number(&rest, 4) + 1,
            root: number(&rest, screen),
        };
        let (window, root) = (program.window, program.root);
        // Of 9 by 9 points, that hears of changed properties and keys.
        let place = [0, 9 | 9 << 16, 1 << 16];
        let begin = [window, root, place[0], place[1], place[2], 0, 1 << 11];
        program
            .say(1, 0, &[&begin[..], &[1 | 1 << 22]].concat())
            .await;
        program.say(8, 0, &[window]).await;
        program
    }

    pub async fn say(&mut self, what: u8, detail: u8, words: &[u32]) {
        let mut request = vec![what, detail];
        request.extend_from_slice(&(words.len() as u16 + 1).to_le_bytes());
        request.extend(words.iter().flat_map(|w| w.to_le_bytes()));
        self.pipe.write_all(&request).await.unwrap();
    }

    /// The next answer or error, or the next event of one kind.
    pub async fn hear(&mut self, event: u8) -> Vec<u8> {
        let wait = async {
            loop {
                let mut answer = vec![0; 32];
                self.pipe.read_exact(&mut answer).await.unwrap();
                if answer[0] == 1 {
                    let more = number(&answer, 4) as usize * 4;
                    answer.resize(32 + more, 0);
                    self.pipe.read_exact(&mut answer[32..]).await.unwrap();
                }
                let kind = answer[0] & 0x7f;
                if kind == event || (event < 2 && kind < 2) {
                    return answer;
                }
            }
        };
        timeout(Duration::from_secs(10), wait).await.unwrap()
    }

    pub async fn ask(&mut self, what: u8, detail: u8, words: &[u32]) -> Vec<u8> {
        self.say(what, detail, words).await;
        self.hear(1).await
    }

    pub async fn name(&mut self, what: u8, name: &str) -> Vec<u8> {
        let mut bytes = name.as_bytes().to_vec();
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        let mut words = vec![name.len() as u32];
        words.extend(bytes.chunks(4).map(|c| number(c, 0)));
        self.ask(what, 0, &words).await
    }

    pub async fn atom(&mut self, name: &str) -> u32 {
        number(&self.name(16, name).await, 8)
    }

    pub async fn write(&mut self, window: u32, property: u32, text: [u8; 4]) {
        let text = u32::from_le_bytes(text);
        self.say(18, 0, &[window, property, STRING, 8, 4, text])
            .await;
    }

    pub async fn read(&mut self, window: u32, property: u32) -> Vec<u8> {
        let answer = self.ask(20, 0, &[window, property, 0, 0, 100]).await;
        assert_eq!(answer[0], 1);
        answer[32..].to_vec()
    }

    pub async fn owner(&mut self, selection: u32) -> u32 {
        number(&self.ask(23, 0, &[selection]).await, 8)
    }
}

pub fn number(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}
