//! Read-only access to zip archives (`.sublime-package`).

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::Path;

enum Data {
    File(File, u64),
    Static(&'static [u8]),
}

struct Entry {
    name: String,
    offset: u64,
    packed: usize,
    size: usize,
    deflated: bool,
}

pub struct Zip {
    data: Data,
    entries: Vec<Entry>,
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
        Zip::index(Data::File(file, len))
    }

    pub fn from_static(bytes: &'static [u8]) -> Option<Zip> {
        Zip::index(Data::Static(bytes))
    }

    fn read_at(data: &Data, offset: u64, len: usize) -> Option<Vec<u8>> {
        match data {
            Data::Static(b) => b.get(offset as usize..offset as usize + len).map(<[u8]>::to_vec),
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
            Data::Static(b) => b.len() as u64,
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
                    deflated: u16_at(&dir, p + 10) == 8,
                });
            }
            p += 46 + n + extra + comment;
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Some(Zip { data, entries })
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|e| e.name.as_str())
    }

    pub fn contains(&self, name: &str) -> bool {
        self.find(name).is_some()
    }

    fn find(&self, name: &str) -> Option<&Entry> {
        self.entries.binary_search_by(|e| e.name.as_str().cmp(name)).ok().map(|i| &self.entries[i])
    }

    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        let e = self.find(name)?;
        let header = Self::read_at(&self.data, e.offset, 30)?;
        let start = e.offset + 30 + (u16_at(&header, 26) + u16_at(&header, 28)) as u64;
        let raw = Self::read_at(&self.data, start, e.packed)?;
        if e.deflated {
            miniz_oxide::inflate::decompress_to_vec_with_limit(&raw, e.size).ok()
        } else {
            Some(raw)
        }
    }
}

/// Writes a zip archive, used at build time to bundle the default packages.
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
