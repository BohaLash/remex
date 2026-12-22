//! Random access to the original contents of a huge file.

use std::fs::File;
use std::io;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::Path;
use std::sync::{Arc, Mutex};

const CACHED_BLOCKS: usize = 64;
const MIN_BLOCK: usize = 256 * 1024;

/// A file read block by block through a small LRU cache.
///
/// Reads use `pread` rather than `mmap`: a file that is truncated by another
/// program then yields a short read instead of killing the process.
pub struct FileSource {
    file: File,
    len: usize,
    block: usize,
    cache: Mutex<Cache>,
}

struct Cache {
    /// Most recently used last.
    blocks: Vec<(usize, Arc<Vec<u8>>)>,
}

/// Identifies the on-disk state a buffer was read from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub len: u64,
    pub mtime: (i64, i64),
    pub inode: u64,
}

impl Stamp {
    pub fn of(meta: &std::fs::Metadata) -> Stamp {
        Stamp { len: meta.len(), mtime: (meta.mtime(), meta.mtime_nsec()), inode: meta.ino() }
    }

    pub fn read(path: &Path) -> io::Result<Stamp> {
        std::fs::metadata(path).map(|m| Stamp::of(&m))
    }
}

impl FileSource {
    pub fn open(path: &Path) -> io::Result<Arc<FileSource>> {
        let file = File::open(path)?;
        let len = file.metadata()?.len() as usize;
        // Keep the leaf count (and so the tree) bounded for enormous files.
        let block = (len >> 16).next_power_of_two().max(MIN_BLOCK);
        Ok(Arc::new(FileSource { file, len, block, cache: Mutex::new(Cache { blocks: Vec::new() }) }))
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn block_size(&self) -> usize {
        self.block
    }

    pub fn file(&self) -> &File {
        &self.file
    }

    /// Reads without touching the cache; used for sequential scans. Bytes that
    /// can no longer be read are returned as zeros so offsets stay valid.
    pub fn read_uncached(&self, offset: usize, buf: &mut [u8]) {
        let mut done = 0;
        while done < buf.len() {
            match self.file.read_at(&mut buf[done..], (offset + done) as u64) {
                Ok(0) => break,
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        buf[done..].fill(0);
    }

    /// Calls `f` with consecutive slices covering `offset..offset + len` until
    /// it returns `false`. Returns `false` if it was stopped.
    pub fn with_range(&self, offset: usize, len: usize, f: &mut dyn FnMut(&[u8]) -> bool) -> bool {
        let end = (offset + len).min(self.len);
        let mut pos = offset;
        while pos < end {
            let index = pos / self.block;
            let start = index * self.block;
            let data = self.block_at(index);
            let to = (end - start).min(data.len());
            if !f(&data[pos - start..to]) {
                return false;
            }
            pos = start + to;
        }
        true
    }

    fn block_at(&self, index: usize) -> Arc<Vec<u8>> {
        {
            let mut cache = self.cache.lock().unwrap();
            if let Some(i) = cache.blocks.iter().rposition(|(k, _)| *k == index) {
                let hit = cache.blocks.remove(i);
                let data = hit.1.clone();
                cache.blocks.push(hit);
                return data;
            }
        }
        let start = index * self.block;
        let mut buf = vec![0; self.block.min(self.len - start)];
        self.read_uncached(start, &mut buf);
        let data = Arc::new(buf);
        let mut cache = self.cache.lock().unwrap();
        if cache.blocks.len() >= CACHED_BLOCKS {
            cache.blocks.remove(0);
        }
        cache.blocks.push((index, data.clone()));
        data
    }
}
