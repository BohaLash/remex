use crate::metrics::*;
use crate::rope::*;
use crate::save::*;
use crate::search::*;
use crate::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

/// Small deterministic generator, so failures are reproducible.
struct Rng(u64);
impl Rng {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("remex-text-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn compare(rope: &Rope, model: &[u8]) {
    rope.check();
    assert_eq!(rope.bytes(0..rope.len()), model);
    assert_eq!(rope.metrics(), Metrics::of(model));
}

fn random_edits(mut rope: Rope, mut model: Vec<u8>, rng: &mut Rng, n: usize) -> (Rope, Vec<u8>) {
    let words = ["a", "\n", "žluť", "hello world\n", "🦀", "", "\t\t"];
    for i in 0..n {
        let s = String::from_utf8(model.clone()).unwrap();
        let floor = |mut p: usize| {
            while !s.is_char_boundary(p) {
                p -= 1;
            }
            p
        };
        let a = floor(rng.next(model.len() + 1));
        let b = floor((a + rng.next(40)).min(model.len())).max(a);
        let text = words[rng.next(words.len())].repeat(1 + rng.next(3));
        rope.replace(a..b, text.as_bytes());
        model.splice(a..b, text.bytes());
        if i % 20 == 0 {
            compare(&rope, &model);
        }
    }
    compare(&rope, &model);
    (rope, model)
}

#[test]
fn random_edits_match_a_plain_vec() {
    let mut rng = Rng(42);
    let text = "fn main() {\n    println!(\"héllo\");\n}\n".repeat(3000);
    random_edits(Rope::from(text.as_str()), text.into_bytes(), &mut rng, 600);
    random_edits(Rope::new(), Vec::new(), &mut rng, 600);
}

#[test]
fn positions_round_trip() {
    let text = "one\ntwö\n\nthree 🦀 x\n".repeat(2000);
    let rope = Rope::from(text.as_str());
    let starts: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect();
    assert_eq!(rope.line_count(), starts.len());
    for (line, &s) in starts.iter().enumerate().step_by(7) {
        assert_eq!(rope.line_to_byte(line), s);
        assert_eq!(rope.byte_to_line(s), line);
        assert_eq!(rope.line_start(rope.line_end(s)), s);
    }
    for (ci, (bi, c)) in text.char_indices().enumerate().step_by(97) {
        assert_eq!(rope.char_to_byte(ci), bi);
        assert_eq!(rope.byte_to_char(bi), ci);
        assert_eq!(rope.char_at(bi), Some(c));
        assert_eq!(rope.prev_char(rope.next_char(bi)), bi);
    }
    assert_eq!(rope.char_to_byte(usize::MAX), text.len());
    assert_eq!(rope.line_to_byte(usize::MAX), text.len());
    // Near the last one, far from it, and before it.
    let places = Places::new(&rope);
    let chars: Vec<usize> = text.char_indices().map(|c| c.0).chain([text.len()]).collect();
    for i in (0..chars.len()).step_by(7).chain([3, 29000, 1, 1002, 1002, chars.len() - 1, usize::MAX, 5]) {
        let byte = *chars.get(i).unwrap_or(&text.len());
        assert_eq!(places.byte(i), byte);
        assert_eq!(places.char(byte), i.min(chars.len() - 1));
        assert_eq!(places.char(chars[i % 5000 + 900]), i % 5000 + 900);
    }
    for line in (0..starts.len()).step_by(3).chain([5, 900, 900, 8000, 2]) {
        assert_eq!(places.line(starts[line]), line);
    }
}

#[test]
fn snapshots_are_unaffected_by_edits() {
    let mut rope = Rope::from("hello world");
    let snapshot = rope.clone();
    let edit = rope.replace(0..5, b"bye");
    assert_eq!(snapshot.text(0..99), "hello world");
    assert_eq!(rope.text(0..99), "bye world");
    assert_eq!((edit.map(8, false), edit.map(2, false), edit.map(2, true)), (6, 0, 3));
}

#[test]
fn literal_search_crosses_leaves() {
    let mut text = "x".repeat(3 << 20);
    for at in [0, 16 * 1024 - 2, (1 << 20) - 3, (2 << 20) + 1, text.len() - 6] {
        text.replace_range(at..at + 6, "Needle");
    }
    let rope = Rope::from(text.as_str());
    let expected: Vec<usize> = text.match_indices("Needle").map(|m| m.0).collect();
    for (lit, case) in [("Needle", false), ("nEEDLE", true)] {
        let lit = Literal::new(lit, case);
        let mut found = Vec::new();
        lit.find_iter(&rope, 0..rope.len(), &mut |i| {
            found.push(i);
            true
        });
        assert_eq!(found, expected);
        assert_eq!(lit.rfind(&rope, 0..rope.len()), expected.last().copied());
        assert_eq!(lit.rfind(&rope, 0..expected[2] + 5), Some(expected[1]));
    }
    let mut n = 0;
    Literal::new("aa", false).find_iter(&Rope::from("aaaaa"), 0..5, &mut |_| {
        n += 1;
        true
    });
    assert_eq!(n, 2);
}

#[test]
fn encodings_round_trip() {
    for e in Encoding::ALL {
        let text = "caf\u{e9} \u{fc}\n";
        let mut bytes = e.bom().to_vec();
        bytes.extend(e.encode(text).unwrap());
        assert_eq!(e.decode(bytes.clone()), text.as_bytes(), "{}", e.name());
        if !e.bom().is_empty() {
            assert_eq!(Encoding::detect(&bytes, Encoding::Latin1), e);
        }
    }
    assert_eq!(Encoding::Latin1.encode("€"), None);
    assert_eq!(Encoding::Windows1252.encode("€"), Some(vec![0x80]));
    assert_eq!(encoding::normalize_newlines(b"a\r\nb\rc\n\r\n".to_vec()), b"a\nb\nc\n\n");
}

#[test]
fn disk_backed_rope_indexes_edits_and_saves() {
    let dir = dir("stream");
    let path = dir.join("big.txt");
    let text = "2026-01-01 some log line with žluťoučký text\n".repeat(60_000);
    std::fs::write(&path, &text).unwrap();
    let source = FileSource::open(&path).unwrap();
    let mut rope = Rope::from_file(source.clone());
    assert!(!rope.is_indexed());
    assert_eq!(rope.len(), text.len());

    let mut model = text.clone().into_bytes();
    // Edit before the index is ready, then apply it.
    for at in [2_000_000, 300_000, 46] {
        rope.replace(at..at + 3, b"EDIT\n");
        model.splice(at..at + 3, *b"EDIT\n");
    }
    let all = Mutex::new(HashMap::new());
    index_file(&source, &AtomicBool::new(false), &|m| all.lock().unwrap().extend(m));
    rope.apply_index(&all.into_inner().unwrap());
    assert!(rope.is_indexed());
    compare(&rope, &model);

    let stats = save_streaming(&rope, &path, &mut |_| true).unwrap();
    assert_eq!(stats.written + stats.reused, model.len());
    assert_eq!(std::fs::read(&path).unwrap(), model);
    // The original inode stays readable, so undo still works after a save.
    compare(&rope, &model);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "temporary file left behind");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn same_length_edits_reuse_the_original() {
    let dir = dir("clone");
    let path = dir.join("big.bin");
    std::fs::write(&path, vec![b'a'; 4 << 20]).unwrap();
    let mut rope = Rope::from_file(FileSource::open(&path).unwrap());
    rope.replace(1_000_000..1_000_003, b"xyz");
    let stats = save_streaming(&rope, &path, &mut |_| true).unwrap();
    if cfg!(target_os = "macos") {
        assert_eq!(stats.written, 3);
    }
    assert_eq!(&std::fs::read(&path).unwrap()[999_999..1_000_004], b"axyza");
    let err = save_streaming(&rope, &path, &mut |_| false).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::Interrupted);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn saving_refuses_to_lose_characters() {
    let dir = dir("lossy");
    let path = dir.join("a.txt");
    std::fs::write(&path, "old").unwrap();
    let rope = Rope::from("snowman ☃\n");
    assert!(save(&rope, &path, Encoding::Latin1, LineEnding::Unix, true).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"old");
    save(&rope, &path, Encoding::Utf8, LineEnding::Windows, true).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "snowman ☃\r\n");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn saving_keeps_what_belongs_to_a_file() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = dir("keeps");
    let (path, other) = (dir.join("a.txt"), dir.join("b.txt"));
    let text = |t: &str, path: &Path, atomic| {
        save(&Rope::from(t), path, Encoding::Utf8, LineEnding::Unix, atomic).unwrap();
    };
    let id = |p: &Path| std::fs::metadata(p).unwrap().ino();
    std::fs::write(&path, "a long first text").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
    let before = id(&path);
    text("short", &path, true);
    assert_ne!(id(&path), before);
    assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o640);
    // Both names keep the same text.
    std::fs::hard_link(&path, &other).unwrap();
    text("new", &path, true);
    assert_eq!(std::fs::read_to_string(&other).unwrap(), "new");
    std::fs::remove_file(&other).unwrap();
    let before = id(&path);
    text("newer", &path, false);
    assert_eq!(id(&path), before);
    let long = dir.join("n".repeat(250));
    text("x", &long, true);
    text("y", &long, true);
    assert_eq!(std::fs::read_to_string(&long).unwrap(), "y");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Searches in both directions, with line breaks that are rare or far apart.
#[test]
fn bytes_are_found_from_anywhere() {
    let find = |rope: &Rope, model: &[u8], rng: &mut Rng| {
        let near = |b: u8| model.iter().enumerate().filter(move |x| *x.1 == b).map(|x| x.0);
        let mut places = vec![0, 1, model.len(), model.len() + 9];
        places.extend((0..200).map(|_| rng.next(model.len() + 1)));
        // At, before and behind each of them.
        places.extend(near(b'\n').take(50).flat_map(|i| [i.saturating_sub(1), i, i + 1, i + 2]));
        for byte in *b"\nz" {
            let all: Vec<usize> = near(byte).collect();
            for &at in &places {
                let next = all.partition_point(|i| *i < at);
                assert_eq!(rope.find_byte(byte, at), all.get(next).copied(), "{byte} from {at}");
                let last = next.checked_sub(1).map(|i| all[i]);
                assert_eq!(rope.rfind_byte(byte, at), last, "{byte} before {at}");
            }
        }
    };
    let mut rng = Rng(9);
    let far = |n: usize| "word 🦀 ".repeat(20_000) + &"\n".repeat(n);
    for text in ["", "\n", "z", &far(0), &far(1), &(far(2) + &far(0) + "z\n"), &"a\nz\n".repeat(9000)] {
        let (rope, model) = (Rope::from(text), text.as_bytes().to_vec());
        find(&rope, &model, &mut rng);
        let (rope, model) = random_edits(rope, model, &mut rng, 60);
        find(&rope, &model, &mut rng);
    }
    // A file on the disk, of which the number of line breaks is only a guess at first.
    let path = dir("find").join("long.txt");
    let text = "one long line žluť ".repeat(150_000) + "\nz" + &"another one ".repeat(20);
    std::fs::write(&path, &text).unwrap();
    let source = FileSource::open(&path).unwrap();
    let (mut rope, mut model) = (Rope::from_file(source.clone()), text.into_bytes());
    assert!(!rope.is_indexed() && rope.line_count() != 2, "the guess has to be wrong here");
    find(&rope, &model, &mut rng);
    rope.replace(700_000..700_003, b"\n\n");
    model.splice(700_000..700_003, *b"\n\n");
    find(&rope, &model, &mut rng);
    let all = Mutex::new(HashMap::new());
    index_file(&source, &AtomicBool::new(false), &|m| all.lock().unwrap().extend(m));
    rope.apply_index(&all.into_inner().unwrap());
    assert!(rope.is_indexed());
    find(&rope, &model, &mut rng);
}
