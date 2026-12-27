//! Read-only access to zip archives (`.sublime-package`), and to the packs of
//! files inside of the app, which are smaller.

use std::borrow::Cow;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::Mutex;

enum Data {
    File(File, u64),
    Memory(Cow<'static, [u8]>),
}

struct Entry {
    name: String,
    offset: u64,
    packed: usize,
    size: usize,
    kind: Kind,
}

enum Kind {
    Stored,
    Deflated,
    /// A part of a block of a pack: where it starts, and the size of the block.
    Part(usize, usize),
}

pub struct Zip {
    data: Data,
    entries: Vec<Entry>,
    /// The last block that was read and where it is: files that are read one
    /// after the other are often in the same.
    last: Mutex<(u64, Vec<u8>)>,
}

fn u16_at(b: &[u8], i: usize) -> usize {
    b.get(i..i + 2).map_or(0, |s| u16::from_le_bytes([s[0], s[1]]) as usize)
}

fn u32_at(b: &[u8], i: usize) -> usize {
    b.get(i..i + 4).map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize)
}

impl Zip {
    pub fn open(path: &Path) -> Option<Zip> {
        let file = File::open(path).ok()?;
        let len = file.metadata().ok()?.len();
        let data = Data::File(file, len);
        if Self::read_at(&data, 0, 4)? == PACK { Zip::unpack(data) } else { Zip::index(data) }
    }

    /// A file in the folder `Resources` of the app that this program is in.
    pub fn of_app(name: &str) -> Option<Zip> {
        let program = std::env::current_exe().and_then(|p| p.canonicalize()).ok()?;
        Zip::open(&program.parent()?.parent()?.join("Resources").join(name))
    }

    /// A zip archive, or what `pack` made.
    pub fn from_static(bytes: &'static [u8]) -> Option<Zip> {
        Zip::from_memory(bytes.into())
    }

    pub fn from_memory(bytes: Cow<'static, [u8]>) -> Option<Zip> {
        let is_pack = bytes.starts_with(PACK);
        let data = Data::Memory(bytes);
        if is_pack { Zip::unpack(data) } else { Zip::index(data) }
    }

    fn new(data: Data, entries: Vec<Entry>) -> Zip {
        Zip { data, entries, last: Mutex::default() }
    }

    fn unpack(data: Data) -> Option<Zip> {
        let size = u32_at(&Self::read_at(&data, 4, 4)?, 0);
        let index = 8 + size;
        let list = miniz_oxide::inflate::decompress_to_vec(&Self::read_at(&data, 8, size)?).ok()?;
        let count = u32_at(&list, 0);
        // Offset, packed size, size, and how much of it is known already.
        let mut blocks = Vec::with_capacity(count);
        let mut offset = index;
        for b in list.get(4..4 + count * 8)?.chunks(8) {
            blocks.push((offset, u32_at(b, 0), u32_at(b, 4), 0));
            offset += u32_at(b, 0);
        }
        let mut entries = Vec::new();
        let mut rest = &list[4 + count * 8..];
        while let Some(end) = rest.iter().skip(6).position(|&b| b == 0) {
            let size = u32_at(rest, 2);
            let block = blocks.get_mut(u16_at(rest, 0))?;
            let kind = Kind::Part(block.3, block.2);
            let name = String::from_utf8(rest[6..6 + end].to_vec()).ok()?;
            entries.push(Entry { name, offset: block.0 as u64, packed: block.1, size, kind });
            block.3 += size;
            rest = &rest[7 + end..];
        }
        Some(Zip::new(data, entries))
    }

    fn read_at(data: &Data, offset: u64, len: usize) -> Option<Vec<u8>> {
        match data {
            Data::Memory(b) => b.get(offset as usize..offset as usize + len).map(<[u8]>::to_vec),
            Data::File(f, size) => {
                if offset + len as u64 > *size {
                    return None;
                }
                let mut buf = vec![0; len];
                f.read_exact_at(&mut buf, offset).ok()?;
                Some(buf)
            }
        }
    }

    fn index(data: Data) -> Option<Zip> {
        let len = match &data {
            Data::File(_, n) => *n,
            Data::Memory(b) => b.len() as u64,
        };
        // Archives rarely have comments, so try a short tail first.
        let mut found = None;
        for tail in [1024u64, 66_000] {
            let tail = tail.min(len);
            let end = Self::read_at(&data, len - tail, tail as usize)?;
            if let Some(i) = end.windows(4).rposition(|w| w == b"PK\x05\x06") {
                found = Some((u16_at(&end, i + 10), u32_at(&end, i + 12), u32_at(&end, i + 16)));
                break;
            }
        }
        let (count, size, offset) = found?;
        let dir = Self::read_at(&data, offset as u64, size)?;
        let mut entries = Vec::with_capacity(count);
        let mut p = 0;
        while dir.get(p..p + 4) == Some(b"PK\x01\x02") {
            let (n, extra, comment) = (u16_at(&dir, p + 28), u16_at(&dir, p + 30), u16_at(&dir, p + 32));
            let name = String::from_utf8_lossy(dir.get(p + 46..p + 46 + n)?).into_owned();
            // Never trust names that would escape the package folder.
            if !name.ends_with('/') && !name.starts_with('/') && !name.split('/').any(|c| c == "..") {
                entries.push(Entry {
                    name,
                    offset: u32_at(&dir, p + 42) as u64,
                    packed: u32_at(&dir, p + 20),
                    size: u32_at(&dir, p + 24),
                    kind: if u16_at(&dir, p + 10) == 8 { Kind::Deflated } else { Kind::Stored },
                });
            }
            p += 46 + n + extra + comment;
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Some(Zip::new(data, entries))
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|e| e.name.as_str())
    }

    pub fn contains(&self, name: &str) -> bool {
        self.find(name).is_some()
    }

    /// How large a file says that it is.
    pub fn size(&self, name: &str) -> Option<usize> {
        self.find(name).map(|e| e.size)
    }

    fn find(&self, name: &str) -> Option<&Entry> {
        self.entries.binary_search_by(|e| e.name.as_str().cmp(name)).ok().map(|i| &self.entries[i])
    }

    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        let e = self.find(name)?;
        if let Kind::Part(start, whole) = e.kind {
            return self.part(e, start, whole);
        }
        let header = Self::read_at(&self.data, e.offset, 30)?;
        let start = e.offset + 30 + (u16_at(&header, 26) + u16_at(&header, 28)) as u64;
        let raw = Self::read_at(&self.data, start, e.packed)?;
        match e.kind {
            Kind::Deflated => miniz_oxide::inflate::decompress_to_vec_with_limit(&raw, e.size).ok(),
            _ => Some(raw),
        }
    }

    fn part(&self, e: &Entry, start: usize, whole: usize) -> Option<Vec<u8>> {
        let block = || {
            let raw = Self::read_at(&self.data, e.offset, e.packed)?;
            miniz_oxide::inflate::decompress_to_vec_with_limit(&raw, whole).ok()
        };
        if whole == e.size {
            return block();
        }
        let mut last = self.last.lock().unwrap();
        if last.0 != e.offset {
            *last = (e.offset, block()?);
        }
        last.1.get(start..start + e.size).map(<[u8]>::to_vec)
    }
}

const PACK: &[u8] = b"RPK1";
/// Smaller files are packed together, up to so many bytes.
const SMALL: usize = 4096;
const BLOCK: usize = 16384;

/// Saves a pack for the build script of a crate. It gets into the program, or
/// into the folder `REMEX_RESOURCES` if there is one: an app for two kinds of
/// processors has two programs, which share what is in its `Resources`.
pub fn save_pack(files: &[(String, Vec<u8>)], name: &str) {
    println!("cargo::rerun-if-env-changed=REMEX_RESOURCES");
    println!("cargo::rustc-check-cfg=cfg(packs_in_app)");
    let shared = std::env::var_os("REMEX_RESOURCES");
    if shared.is_some() {
        println!("cargo::rustc-cfg=packs_in_app");
    }
    let folder = shared.or_else(|| std::env::var_os("OUT_DIR")).expect("cargo sets OUT_DIR");
    std::fs::create_dir_all(&folder).expect("a folder for the pack");
    std::fs::write(Path::new(&folder).join(name), pack(files)).expect("the pack can be saved");
}

/// Packs files for `open` and `from_static`. Small files share blocks with
/// others of their kind, which makes them much smaller than in a zip.
pub fn pack(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut files: Vec<_> = files.iter().collect();
    files.sort();
    let mut blocks: Vec<Vec<u8>> = Vec::new();
    let mut open = std::collections::HashMap::new();
    let mut names = Vec::new();
    for (name, body) in files {
        let kind = name.rsplit('.').next();
        let shared = open.get(&kind).copied().filter(|&i: &usize| blocks[i].len() + body.len() <= BLOCK);
        let block = if body.len() < SMALL { shared } else { None }.unwrap_or_else(|| {
            blocks.push(Vec::new());
            blocks.len() - 1
        });
        if body.len() < SMALL {
            open.insert(kind, block);
        }
        blocks[block].extend(body);
        names.extend((block as u16).to_le_bytes());
        names.extend((body.len() as u32).to_le_bytes());
        names.extend(name.as_bytes());
        names.push(0);
    }
    let packed: Vec<_> = blocks.iter().map(|b| miniz_oxide::deflate::compress_to_vec(b, 10)).collect();
    let mut list = (blocks.len() as u32).to_le_bytes().to_vec();
    for (b, p) in blocks.iter().zip(&packed) {
        list.extend((p.len() as u32).to_le_bytes());
        list.extend((b.len() as u32).to_le_bytes());
    }
    list.extend(names);
    let list = miniz_oxide::deflate::compress_to_vec(&list, 10);
    let mut out = PACK.to_vec();
    out.extend((list.len() as u32).to_le_bytes());
    out.extend(list);
    out.extend(packed.concat());
    out
}

/// Writes a zip archive.
pub fn write(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut dir = Vec::new();
    for (name, body) in files {
        let packed = miniz_oxide::deflate::compress_to_vec(body, 9);
        let offset = out.len() as u32;
        let mut head = Vec::new();
        head.extend([20, 0, 0, 0, 8, 0, 0, 0, 0x21, 0]); // version, flags, deflate, time, date
        head.extend(crc32(body).to_le_bytes());
        head.extend((packed.len() as u32).to_le_bytes());
        head.extend((body.len() as u32).to_le_bytes());
        head.extend((name.len() as u16).to_le_bytes());
        head.extend([0, 0]);
        out.extend(b"PK\x03\x04");
        out.extend(&head);
        out.extend(name.as_bytes());
        out.extend(&packed);
        dir.extend(b"PK\x01\x02\x14\x00");
        dir.extend(&head);
        dir.extend([0; 10]); // comment length, disk, attributes
        dir.extend(offset.to_le_bytes());
        dir.extend(name.as_bytes());
    }
    let (count, start) = (files.len() as u16, out.len() as u32);
    out.extend(&dir);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend((dir.len() as u32).to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend([0, 0]);
    out
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |crc, &b| {
        (0..8).fold(crc ^ b as u32, |c, _| if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 })
    })
}
