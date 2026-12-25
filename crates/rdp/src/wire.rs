//! What Lux and the process with the desktop tell each other, over a pipe in each direction. Every
//! message has its length in front. That process shows what a server sends, so what comes from it
//! is read as carefully as if the server had written it.

use std::fmt;
use std::io::{self, Read, Write};

use zeroize::Zeroizing;

/// Bytes. The longest message has an address, a user, a password and a title.
const LONGEST: usize = 64 << 10;

/// Everything that is needed to connect.
#[derive(Clone, Default, PartialEq)]
pub struct Connect {
    /// The window to show the desktop in.
    pub parent: i64,
    /// In pixels.
    pub width: u32,
    pub height: u32,
    /// How large the display shows things, in percent.
    pub scale: u32,
    /// Behind the desktop, as red, green and blue.
    pub back: [u8; 3],
    pub address: String,
    pub port: u16,
    /// With its domain, as `DOMAIN\user` or `user@domain`, if it has one.
    pub user: String,
    pub password: Zeroizing<String>,
    /// What the computer is called, for its window in full screen.
    pub title: String,
    /// Whether what is copied here can be pasted there, and the other way round.
    pub clipboard: bool,
    /// The desktop keeps its size, and only the picture gets larger or smaller.
    pub scaled: bool,
}

/// Without the password, wherever it may be written to.
impl fmt::Debug for Connect {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("Connect")
            .field("address", &self.address)
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

/// From Lux to the desktop.
#[derive(Debug, PartialEq)]
pub enum Order {
    /// Comes first, and once.
    Connect(Box<Connect>),
    FullScreen,
    /// Gives the keyboard back to Lux.
    Release,
    /// Ctrl+Alt+Delete, which Windows here would keep for itself.
    Delete,
    /// Shows the picture as large as the window, and leaves the desktop's own size as it is.
    Scale,
    /// Gives the desktop the window's size, for which it may have to connect again.
    Match,
    /// The same, now and in any case, also when it looks right from here.
    Fit,
    /// To see whether it still listens.
    Ping,
    End,
}

/// From the desktop to Lux.
#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// There is a picture.
    Connected,
    /// Someone clicked into it.
    Clicked,
    /// Ctrl+Alt+Left or Right was pressed, to get out of it.
    Released,
    /// The desktop can't follow by itself, so the picture is scaled.
    Fixed,
    /// Connecting again did not give it the size. A new desktop would.
    Stuck,
    Pong,
    /// It is over, or it never began. Nothing but [`News::Gone`] follows.
    Ended(End),
    /// The process is gone, and with it its window. Always comes last. Lux says this itself.
    Gone,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct End {
    /// Windows' number for the reason, or 0.
    pub code: u32,
    /// What Windows says about it, in the user's language.
    pub words: String,
}

struct Sheet(Zeroizing<Vec<u8>>);

impl Sheet {
    fn new(kind: u8) -> Sheet {
        // As large as it can get, so that growing leaves no copy of a password behind.
        let mut bytes = Zeroizing::new(Vec::with_capacity(LONGEST + 4));
        bytes.extend([0, 0, 0, 0, kind]);
        Sheet(bytes)
    }

    fn number(mut self, number: i64) -> Sheet {
        self.0.extend(number.to_le_bytes());
        self
    }

    fn text(mut self, text: &str) -> io::Result<Sheet> {
        if self.0.len() + 8 + text.len() > LONGEST {
            return Err(io::Error::other("too long"));
        }
        self = self.number(text.len() as i64);
        self.0.extend(text.as_bytes());
        Ok(self)
    }

    fn send(mut self, to: &mut impl Write) -> io::Result<()> {
        let long = (self.0.len() - 4) as u32;
        self.0[..4].copy_from_slice(&long.to_le_bytes());
        to.write_all(&self.0)?;
        to.flush()
    }
}

struct Page {
    bytes: Zeroizing<Vec<u8>>,
    at: usize,
}

fn nonsense() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "a message that makes no sense")
}

impl Page {
    /// The next message and its kind. `None` when the other side is done.
    fn read(from: &mut impl Read) -> io::Result<Option<(u8, Page)>> {
        let mut long = [0; 4];
        match from.read_exact(&mut long) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(e) => return Err(e),
        }
        let long = u32::from_le_bytes(long) as usize;
        if long == 0 || long > LONGEST {
            return Err(nonsense());
        }
        let mut bytes = Zeroizing::new(vec![0; long]);
        from.read_exact(&mut bytes)?;
        Ok(Some((bytes[0], Page { bytes, at: 1 })))
    }

    fn take(&mut self, count: usize) -> io::Result<&[u8]> {
        let end = self.at.checked_add(count).ok_or_else(nonsense)?;
        let taken = self.bytes.get(self.at..end).ok_or_else(nonsense)?;
        self.at = end;
        Ok(taken)
    }

    fn number<T: TryFrom<i64>>(&mut self) -> io::Result<T> {
        let bytes = self.take(8)?.try_into().map_err(|_| nonsense())?;
        T::try_from(i64::from_le_bytes(bytes)).map_err(|_| nonsense())
    }

    fn text(&mut self) -> io::Result<String> {
        let long = self.number()?;
        let text = str::from_utf8(self.take(long)?).map_err(|_| nonsense())?;
        Ok(text.to_owned())
    }

    fn done<T>(self, value: T) -> io::Result<Option<T>> {
        match self.at == self.bytes.len() {
            true => Ok(Some(value)),
            false => Err(nonsense()),
        }
    }
}

impl Order {
    pub fn send(&self, to: &mut impl Write) -> io::Result<()> {
        let sheet = match self {
            Order::Connect(c) => {
                let [red, green, blue] = c.back;
                Sheet::new(0)
                    .number(c.parent)
                    .number(c.width.into())
                    .number(c.height.into())
                    .number(c.scale.into())
                    .number(red.into())
                    .number(green.into())
                    .number(blue.into())
                    .text(&c.address)?
                    .number(c.port.into())
                    .text(&c.user)?
                    .text(&c.password)?
                    .text(&c.title)?
                    .number(c.clipboard.into())
                    .number(c.scaled.into())
            }
            Order::FullScreen => Sheet::new(1),
            Order::Delete => Sheet::new(2),
            Order::Ping => Sheet::new(3),
            Order::End => Sheet::new(4),
            Order::Release => Sheet::new(5),
            Order::Scale => Sheet::new(6),
            Order::Match => Sheet::new(7),
            Order::Fit => Sheet::new(8),
        };
        sheet.send(to)
    }

    pub fn read(from: &mut impl Read) -> io::Result<Option<Order>> {
        let Some((kind, mut page)) = Page::read(from)? else {
            return Ok(None);
        };
        let order = match kind {
            // The fields are read in the order they are written here.
            0 => Order::Connect(Box::new(Connect {
                parent: page.number()?,
                width: page.number()?,
                height: page.number()?,
                scale: page.number()?,
                back: [page.number()?, page.number()?, page.number()?],
                address: page.text()?,
                port: page.number()?,
                user: page.text()?,
                password: page.text()?.into(),
                title: page.text()?,
                clipboard: page.number::<u8>()? == 1,
                scaled: page.number::<u8>()? == 1,
            })),
            1 => Order::FullScreen,
            2 => Order::Delete,
            3 => Order::Ping,
            4 => Order::End,
            5 => Order::Release,
            6 => Order::Scale,
            7 => Order::Match,
            8 => Order::Fit,
            _ => return Err(nonsense()),
        };
        page.done(order)
    }
}

impl News {
    pub fn send(&self, to: &mut impl Write) -> io::Result<()> {
        let sheet = match self {
            News::Connected => Sheet::new(0),
            News::Clicked => Sheet::new(1),
            News::Released => Sheet::new(2),
            News::Pong => Sheet::new(3),
            News::Ended(end) => Sheet::new(4).number(end.code.into()).text(&end.words)?,
            News::Fixed => Sheet::new(5),
            News::Stuck => Sheet::new(6),
            News::Gone => return Ok(()),
        };
        sheet.send(to)
    }

    pub fn read(from: &mut impl Read) -> io::Result<Option<News>> {
        let Some((kind, mut page)) = Page::read(from)? else {
            return Ok(None);
        };
        let news = match kind {
            0 => News::Connected,
            1 => News::Clicked,
            2 => News::Released,
            3 => News::Pong,
            4 => News::Ended(End {
                code: page.number()?,
                words: page.text()?,
            }),
            5 => News::Fixed,
            6 => News::Stuck,
            _ => return Err(nonsense()),
        };
        page.done(news)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connect() -> Connect {
        Connect {
            parent: -7,
            width: 1280,
            height: 720,
            scale: 150,
            back: [1, 2, 255],
            address: "2001:db8::1".into(),
            port: 3390,
            user: r"WORK\änne".into(),
            password: "pä ss\n\"word".to_owned().into(),
            title: "Büro".into(),
            clipboard: true,
            scaled: true,
        }
    }

    #[test]
    fn what_is_sent_arrives() {
        let orders = [
            Order::Connect(Box::new(connect())),
            Order::FullScreen,
            Order::Release,
            Order::Scale,
            Order::Match,
            Order::Fit,
            Order::Delete,
            Order::Ping,
            Order::End,
        ];
        let mut pipe = Vec::new();
        orders.iter().for_each(|o| o.send(&mut pipe).unwrap());
        let mut from = pipe.as_slice();
        for order in orders {
            assert_eq!(Order::read(&mut from).unwrap(), Some(order));
        }
        assert_eq!(Order::read(&mut from).unwrap(), None);

        let news = [
            News::Connected,
            News::Clicked,
            News::Fixed,
            News::Stuck,
            News::Released,
            News::Pong,
            News::Ended(End {
                code: 2055,
                words: "Nö.".into(),
            }),
        ];
        let mut pipe = Vec::new();
        news.iter().for_each(|n| n.send(&mut pipe).unwrap());
        let mut from = pipe.as_slice();
        for news in news {
            assert_eq!(News::read(&mut from).unwrap(), Some(news));
        }
    }

    #[test]
    fn nonsense_is_refused() {
        let news = |bytes: &[u8]| News::read(&mut &*bytes);
        // Too long, empty, of no known kind, cut off, and with something left over.
        assert!(news(&[255, 255, 255, 255, 0]).is_err());
        assert!(news(&[0, 0, 0, 0]).is_err());
        assert!(news(&[1, 0, 0, 0, 99]).is_err());
        assert!(news(&[2, 0, 0, 0, 0]).is_err());
        assert!(news(&[2, 0, 0, 0, 0, 0]).is_err());
        // A text that claims to be longer than the message, or less than nothing.
        for long in [1000i64, i64::MAX, -1] {
            let mut bytes = vec![17, 0, 0, 0, 4];
            bytes.extend(0i64.to_le_bytes());
            bytes.extend(long.to_le_bytes());
            assert!(news(&bytes).is_err());
        }
        let mut long = connect();
        long.title = "x".repeat(LONGEST);
        assert!(
            Order::Connect(Box::new(long))
                .send(&mut Vec::new())
                .is_err()
        );
    }

    #[test]
    fn the_password_is_not_written_out() {
        let to = Connect {
            password: "hunter2".to_owned().into(),
            ..Connect::default()
        };
        let order = Order::Connect(Box::new(to));
        assert!(!format!("{order:?}").contains("hunter2"));
    }
}
