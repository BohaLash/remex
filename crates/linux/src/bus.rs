//! Talks to the desktop with D-Bus: its colors and fonts, its file dialogs, and
//! its file manager. This is the small part of the protocol that is needed, and
//! nothing here waits for an answer.

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Byte(u8),
    Bool(bool),
    Int(i64),
    Double(f64),
    /// Also paths of objects and signatures.
    Text(String),
    List(Vec<Value>),
    Struct(Vec<Value>),
    Entry(Box<(Value, Value)>),
    Variant(Box<Value>),
}

impl Value {
    pub fn text(&self) -> Option<&str> {
        match self {
            Value::Text(t) => Some(t),
            Value::Variant(v) => v.text(),
            _ => None,
        }
    }

    pub fn int(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Variant(v) => v.int(),
            _ => None,
        }
    }

    pub fn items(&self) -> &[Value] {
        match self {
            Value::List(l) | Value::Struct(l) => l,
            Value::Variant(v) => v.items(),
            _ => &[],
        }
    }

    /// The value of a key in a dictionary.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.items().iter().find_map(|e| match e {
            Value::Entry(e) if e.0.text() == Some(key) => Some(&e.1),
            _ => None,
        })
    }
}

/// Writes values as the protocol wants them.
#[derive(Default)]
pub struct Out(Vec<u8>);

impl Out {
    fn align(&mut self, to: usize) -> &mut Out {
        self.0.resize(self.0.len().next_multiple_of(to), 0);
        self
    }

    pub fn u32(&mut self, v: u32) -> &mut Out {
        self.align(4).0.extend(v.to_le_bytes());
        self
    }

    pub fn bool(&mut self, v: bool) -> &mut Out {
        self.u32(v as u32)
    }

    pub fn text(&mut self, v: &str) -> &mut Out {
        self.u32(v.len() as u32).0.extend(v.as_bytes());
        self.0.push(0);
        self
    }

    fn signature(&mut self, v: &str) -> &mut Out {
        self.0.push(v.len() as u8);
        self.0.extend(v.as_bytes());
        self.0.push(0);
        self
    }

    /// A list whose items are aligned to some bytes.
    pub fn list(&mut self, align: usize, fill: impl FnOnce(&mut Out)) -> &mut Out {
        let at = self.u32(0).0.len();
        let start = self.align(align).0.len();
        fill(self);
        let len = (self.0.len() - start) as u32;
        self.0[at - 4..at].copy_from_slice(&len.to_le_bytes());
        self
    }

    /// An entry of a dictionary with any values.
    pub fn entry(&mut self, key: &str, kind: &str, fill: impl FnOnce(&mut Out)) -> &mut Out {
        self.align(8).text(key).signature(kind);
        fill(self);
        self
    }
}

struct In<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl In<'_> {
    fn align(&mut self, to: usize) {
        self.at = self.at.next_multiple_of(to);
    }

    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let part = self.bytes.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(part)
    }

    fn number(&mut self, size: usize) -> Option<u64> {
        self.align(size);
        let mut all = [0; 8];
        all[..size].copy_from_slice(self.take(size)?);
        Some(u64::from_le_bytes(all))
    }

    fn string(&mut self, len: usize) -> Option<Value> {
        let text = String::from_utf8_lossy(self.take(len)?).into_owned();
        self.take(1)?;
        Some(Value::Text(text))
    }

    /// Reads one value and moves on in the signature.
    fn value(&mut self, kinds: &mut &[u8], depth: usize) -> Option<Value> {
        let (kind, rest) = kinds.split_first()?;
        *kinds = rest;
        if depth > 32 {
            return None;
        }
        Some(match kind {
            b'y' => Value::Byte(self.take(1)?[0]),
            b'b' => Value::Bool(self.number(4)? != 0),
            b'n' => Value::Int(self.number(2)? as i16 as i64),
            b'q' => Value::Int(self.number(2)? as i64),
            b'i' => Value::Int(self.number(4)? as i32 as i64),
            b'u' | b'h' => Value::Int(self.number(4)? as i64),
            b'x' | b't' => Value::Int(self.number(8)? as i64),
            b'd' => Value::Double(f64::from_bits(self.number(8)?)),
            b's' | b'o' => {
                let len = self.number(4)? as usize;
                self.string(len)?
            }
            b'g' => {
                let len = self.take(1)?[0] as usize;
                self.string(len)?
            }
            b'v' => {
                let len = self.take(1)?[0] as usize;
                let Value::Text(inner) = self.string(len)? else { return None };
                Value::Variant(Box::new(self.value(&mut inner.as_bytes(), depth + 1)?))
            }
            b'a' => {
                let len = self.number(4)? as usize;
                self.align(match kinds.first()? {
                    b'x' | b't' | b'd' | b'(' | b'{' => 8,
                    b'y' | b'g' | b'v' => 1,
                    b'n' | b'q' => 2,
                    _ => 4,
                });
                let (end, start) = (self.at.checked_add(len).filter(|e| *e <= self.bytes.len())?, *kinds);
                let mut all = vec![];
                while self.at < end {
                    let mut item = start;
                    all.push(self.value(&mut item, depth + 1)?);
                }
                skip(kinds)?;
                Value::List(all)
            }
            b'(' => {
                self.align(8);
                let mut all = vec![];
                while *kinds.first()? != b')' {
                    all.push(self.value(kinds, depth + 1)?);
                }
                *kinds = &kinds[1..];
                Value::Struct(all)
            }
            b'{' => {
                self.align(8);
                let e = (self.value(kinds, depth + 1)?, self.value(kinds, depth + 1)?);
                *kinds = kinds.strip_prefix(b"}")?;
                Value::Entry(Box::new(e))
            }
            _ => return None,
        })
    }
}

/// Moves on by one type in a signature.
fn skip(kinds: &mut &[u8]) -> Option<()> {
    let mut open = 0;
    loop {
        let (kind, rest) = kinds.split_first()?;
        *kinds = rest;
        match kind {
            b'(' | b'{' => open += 1,
            b')' | b'}' => open -= 1,
            b'a' => continue,
            _ => {}
        }
        if open == 0 {
            return Some(());
        }
    }
}

#[derive(Debug, Default)]
struct Message {
    /// 1 is a call, 2 an answer, 3 an error, and 4 a signal.
    kind: u8,
    path: String,
    member: String,
    reply_to: u32,
    body: Vec<Value>,
}

/// Reads a message and how long it is, once all of it is there.
fn parse(bytes: &[u8]) -> Option<(Message, usize)> {
    let mut r = In { bytes, at: 0 };
    let head = r.take(16)?.to_vec();
    let int = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]) as usize;
    let body = (16 + int(12)).next_multiple_of(8);
    let all = body + int(4);
    if bytes.len() < all {
        return None;
    }
    let mut m = Message { kind: head[1], ..Message::default() };
    r.at = 12;
    let mut signature = String::new();
    if let Some(fields) = r.value(&mut &b"a(yv)"[..], 0) {
        for f in fields.items() {
            let [Value::Byte(id), v] = f.items() else { continue };
            let text = || v.text().unwrap_or("").to_owned();
            match id {
                1 => m.path = text(),
                3 => m.member = text(),
                5 => m.reply_to = v.int().unwrap_or(0) as u32,
                8 => signature = text(),
                _ => {}
            }
        }
    }
    let mut r = In { bytes: &bytes[body..all], at: 0 };
    let mut kinds = signature.as_bytes();
    while !kinds.is_empty() {
        let Some(v) = r.value(&mut kinds, 0) else { break };
        m.body.push(v);
    }
    Some((m, all))
}

/// Gets the answer, or nothing if there was an error.
type Answered = Box<dyn FnOnce(&mut Bus, Option<Vec<Value>>)>;

/// What the desktop tells about its look.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    pub dark: Option<bool>,
    /// With their sizes, like `Cantarell 11`.
    pub font: Option<String>,
    pub mono: Option<String>,
    /// Like `appmenu:minimize,maximize,close`.
    pub buttons: Option<String>,
}

pub enum News {
    Look(Look),
    /// The answer to a file dialog. Without a list there are no such dialogs.
    Files(u32, Option<Vec<PathBuf>>),
}

pub struct Bus {
    stream: UnixStream,
    input: Vec<u8>,
    output: Vec<u8>,
    /// Before the messages there are some lines of text.
    greeted: bool,
    serial: u32,
    name: String,
    calls: HashMap<u32, Answered>,
    /// Paths of dialogs that are open, and their numbers.
    dialogs: HashMap<String, u32>,
    last_dialog: u32,
    look: Look,
    news: Vec<News>,
}

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const SETTINGS: &str = "org.freedesktop.portal.Settings";
const APPEARANCE: &str = "org.freedesktop.appearance";
const INTERFACE: &str = "org.gnome.desktop.interface";
const WINDOWS: &str = "org.gnome.desktop.wm.preferences";

/// Where the bus of the user is.
fn address() -> Option<UnixStream> {
    let list = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok().filter(|a| !a.is_empty());
    let list = list.or_else(|| Some(format!("unix:path={}/bus", std::env::var("XDG_RUNTIME_DIR").ok()?)))?;
    list.split(';').find_map(|a| {
        let mut parts = a.strip_prefix("unix:")?.split(',').filter_map(|p| p.split_once('='));
        let (kind, value) = parts.find(|(k, _)| matches!(*k, "path" | "abstract"))?;
        let value = remex_config::percent_decode(value);
        let address = match kind {
            "path" => SocketAddr::from_pathname(value).ok()?,
            _ => SocketAddr::from_abstract_name(value).ok()?,
        };
        UnixStream::connect_addr(&address).ok()
    })
}

impl Bus {
    pub fn new() -> Option<Bus> {
        let stream = address()?;
        stream.set_nonblocking(true).ok()?;
        // Safety: this only asks about the process.
        let user = unsafe { libc::getuid() }.to_string();
        let hex: String = user.bytes().map(|b| format!("{b:02x}")).collect();
        let mut bus = Bus {
            stream,
            input: vec![],
            output: format!("\0AUTH EXTERNAL {hex}\r\nBEGIN\r\n").into_bytes(),
            greeted: false,
            serial: 0,
            name: String::new(),
            calls: HashMap::new(),
            dialogs: HashMap::new(),
            last_dialog: 0,
            look: Look::default(),
            news: vec![],
        };
        let me = "org.freedesktop.DBus";
        bus.call(
            me,
            "/org/freedesktop/DBus",
            me,
            "Hello",
            "",
            |_| (),
            |bus, answer| {
                let name = answer.and_then(|a| Some(a.first()?.text()?.to_owned()));
                bus.name = name.unwrap_or_default();
            },
        );
        bus.listen(&format!("type='signal',interface='{SETTINGS}',member='SettingChanged'"));
        bus.listen("type='signal',interface='org.freedesktop.portal.Request',member='Response'");
        let ask = |o: &mut Out| {
            o.list(4, |o| {
                [APPEARANCE, INTERFACE, WINDOWS].iter().for_each(|n| {
                    o.text(n);
                })
            });
        };
        bus.call(PORTAL, PORTAL_PATH, SETTINGS, "ReadAll", "as", ask, |bus, answer| {
            for space in answer.iter().flatten().flat_map(Value::items) {
                let Value::Entry(e) = space else { continue };
                for one in e.1.items() {
                    let Value::Entry(v) = one else { continue };
                    bus.learn(e.0.text().unwrap_or(""), v.0.text().unwrap_or(""), &v.1);
                }
            }
            bus.news.push(News::Look(bus.look.clone()));
        });
        Some(bus)
    }

    pub fn fd(&self) -> RawFd {
        self.stream.as_raw_fd()
    }

    fn learn(&mut self, space: &str, key: &str, v: &Value) {
        let text = || v.text().filter(|t| !t.is_empty()).map(str::to_owned);
        match (space, key) {
            (APPEARANCE, "color-scheme") => self.look.dark = v.int().map(|i| i == 1),
            (INTERFACE, "font-name") => self.look.font = text(),
            (INTERFACE, "monospace-font-name") => self.look.mono = text(),
            (WINDOWS, "button-layout") => self.look.buttons = v.text().map(str::to_owned),
            _ => {}
        }
    }

    fn listen(&mut self, rule: &str) {
        let me = "org.freedesktop.DBus";
        self.call(
            me,
            "/org/freedesktop/DBus",
            me,
            "AddMatch",
            "s",
            |o| {
                o.text(rule);
            },
            |_, _| (),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn call(
        &mut self,
        to: &str,
        path: &str,
        interface: &str,
        member: &str,
        signature: &str,
        fill: impl FnOnce(&mut Out),
        done: impl FnOnce(&mut Bus, Option<Vec<Value>>) + 'static,
    ) {
        let mut body = Out::default();
        fill(&mut body);
        self.serial += 1;
        let mut m = Out(vec![b'l', 1, 0, 1]);
        m.u32(body.0.len() as u32).u32(self.serial);
        m.list(8, |m| {
            let mut field = |id: u8, kind: &str, v: &str| {
                m.align(8).0.push(id);
                m.signature(kind);
                if kind == "g" {
                    m.signature(v)
                } else {
                    m.text(v)
                };
            };
            field(1, "o", path);
            field(2, "s", interface);
            field(3, "s", member);
            field(6, "s", to);
            if !signature.is_empty() {
                field(8, "g", signature);
            }
        });
        m.align(8).0.extend(body.0);
        self.output.extend(m.0);
        self.calls.insert(self.serial, Box::new(done));
        self.write();
    }

    fn write(&mut self) {
        while !self.output.is_empty() {
            match self.stream.write(&self.output) {
                Ok(n) => drop(self.output.drain(..n)),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                // The rest goes with the next answer that comes.
                Err(_) => return,
            }
        }
    }

    /// Takes what came. Returns whether the bus is still there.
    pub fn read(&mut self) -> bool {
        let mut part = [0; 8192];
        let open = loop {
            match self.stream.read(&mut part) {
                Ok(0) => break false,
                Ok(n) => self.input.extend(&part[..n]),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => break e.kind() == ErrorKind::WouldBlock,
            }
        };
        self.write();
        if !self.greeted {
            let Some(end) = self.input.windows(2).position(|w| w == b"\r\n") else { return open };
            if !self.input.starts_with(b"OK") {
                return false;
            }
            self.input.drain(..end + 2);
            self.greeted = true;
        }
        while let Some((m, len)) = parse(&self.input) {
            self.input.drain(..len);
            self.handle(m);
        }
        if !open {
            // Nobody will answer anymore.
            let dialogs = std::mem::take(&mut self.dialogs);
            self.news.extend(dialogs.into_values().map(|id| News::Files(id, Some(vec![]))));
            for (_, done) in std::mem::take(&mut self.calls) {
                done(self, None);
            }
        }
        open
    }

    pub fn news(&mut self) -> Vec<News> {
        std::mem::take(&mut self.news)
    }

    fn handle(&mut self, m: Message) {
        match (m.kind, &m.member[..]) {
            (2 | 3, _) => {
                if let Some(done) = self.calls.remove(&m.reply_to) {
                    done(self, (m.kind == 2).then_some(m.body));
                }
            }
            (4, "SettingChanged") => {
                let [space, key, value] = &m.body[..] else { return };
                let was = self.look.clone();
                self.learn(space.text().unwrap_or(""), key.text().unwrap_or(""), value);
                if self.look != was {
                    self.news.push(News::Look(self.look.clone()));
                }
            }
            (4, "Response") => {
                let Some(id) = self.dialogs.remove(&m.path) else { return };
                let uris = m.body.get(1).and_then(|r| r.get("uris")).map_or(&[][..], Value::items);
                let files = uris.iter().filter_map(|u| remex_config::path_of_url(u.text()?)).collect();
                self.news.push(News::Files(id, Some(files)));
            }
            _ => {}
        }
    }

    /// Opens a dialog to choose files, and returns its number.
    pub fn choose(&mut self, parent: &str, title: &str, d: &Choice) -> u32 {
        self.last_dialog += 1;
        let id = self.last_dialog;
        let token = format!("remex{}_{id}", std::process::id());
        let caller = self.name.trim_start_matches(':').replace('.', "_");
        let path = format!("{PORTAL_PATH}/request/{caller}/{token}");
        self.dialogs.insert(path.clone(), id);
        let folder = |o: &mut Out, f: &Path| {
            o.list(1, |o| {
                o.0.extend(f.as_os_str().as_bytes());
                o.0.push(0);
            });
        };
        let fill = |o: &mut Out| {
            o.text(parent).text(title).list(8, |o| {
                o.entry("handle_token", "s", |o| {
                    o.text(&token);
                });
                match d {
                    Choice::Open { folders, multiple, directory } => {
                        o.entry("multiple", "b", |o| {
                            o.bool(*multiple);
                        });
                        o.entry("directory", "b", |o| {
                            o.bool(*folders);
                        });
                        if let Some(d) = directory {
                            o.entry("current_folder", "ay", |o| folder(o, d));
                        }
                    }
                    Choice::Save { directory, name } => {
                        if !name.is_empty() {
                            o.entry("current_name", "s", |o| {
                                o.text(name);
                            });
                        }
                        if let Some(d) = directory {
                            o.entry("current_folder", "ay", |o| folder(o, d));
                        }
                    }
                }
            });
        };
        let member = if matches!(d, Choice::Open { .. }) { "OpenFile" } else { "SaveFile" };
        let interface = "org.freedesktop.portal.FileChooser";
        self.call(PORTAL, PORTAL_PATH, interface, member, "ssa{sv}", fill, move |bus, answer| {
            match answer.and_then(|a| Some(a.first()?.text()?.to_owned())) {
                // Old portals choose the path on their own.
                Some(p) if p != path => {
                    bus.dialogs.remove(&path);
                    bus.dialogs.insert(p, id);
                }
                Some(_) => {}
                None => {
                    bus.dialogs.remove(&path);
                    bus.news.push(News::Files(id, None));
                }
            }
        });
        id
    }

    /// Shows a file in the file manager. Without one that can, its folder is
    /// opened.
    pub fn reveal(&mut self, path: &Path, token: Option<String>, otherwise: impl FnOnce() + 'static) {
        let (to, uri) = ("org.freedesktop.FileManager1", remex_config::file_url(path));
        let fill = |o: &mut Out| {
            o.list(4, |o| {
                o.text(&uri);
            })
            .text(&token.unwrap_or_default());
        };
        self.call(to, "/org/freedesktop/FileManager1", to, "ShowItems", "ass", fill, |_, answer| {
            if answer.is_none() {
                otherwise();
            }
        });
    }
}

/// What to choose in a dialog.
#[derive(Clone, Debug, PartialEq)]
pub enum Choice {
    Open { folders: bool, multiple: bool, directory: Option<PathBuf> },
    Save { directory: Option<PathBuf>, name: String },
}

/// Splits the name of a font as the desktop gives it from its size, without
/// words for the usual style.
pub fn font_name(all: &str) -> &str {
    let name = all.rsplit_once(' ').filter(|(_, s)| s.parse::<f32>().is_ok()).map_or(all, |(n, _)| n);
    name.strip_suffix(" Regular").unwrap_or(name).trim_end_matches([',', ' '])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_come_back() {
        let mut o = Out::default();
        o.u32(7).text("ab").list(8, |o| {
            o.entry("x", "u", |o| {
                o.u32(5);
            });
            o.entry("list", "as", |o| {
                o.list(4, |o| {
                    o.text("p").text("q");
                });
            });
            o.entry("empty", "a{sv}", |o| {
                o.list(8, |_| ());
            });
        });
        o.bool(true);
        let mut kinds = &b"usa{sv}b"[..];
        let mut r = In { bytes: &o.0, at: 0 };
        let mut all = vec![];
        while !kinds.is_empty() {
            all.push(r.value(&mut kinds, 0).unwrap());
        }
        assert_eq!((all[0].int(), all[1].text(), &all[3]), (Some(7), Some("ab"), &Value::Bool(true)));
        assert_eq!(all[2].get("x").and_then(Value::int), Some(5));
        let list: Vec<_> = all[2].get("list").unwrap().items().iter().filter_map(Value::text).collect();
        assert_eq!(list, ["p", "q"]);
        assert_eq!((all[2].get("empty").unwrap().items().len(), r.at), (0, o.0.len()));
        // Broken input ends reading, and does not break the program.
        for n in 0..o.0.len() {
            let mut r = In { bytes: &o.0[..n], at: 0 };
            let mut kinds = &b"usa{sv}b"[..];
            while !kinds.is_empty() && r.value(&mut kinds, 0).is_some() {}
        }
    }

    #[test]
    fn names_of_fonts() {
        for (all, name) in
            [("Cantarell 11", "Cantarell"), ("Noto Sans, 10", "Noto Sans"), ("Inter Regular 10.5", "Inter")]
        {
            assert_eq!(font_name(all), name);
        }
    }
}
