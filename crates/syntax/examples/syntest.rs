//! Runs Sublime `syntax_test_*` files:
//! `syntest <packages folder> [filter] [--verbose]`.
//!
//! Files are checked on several threads, and a file that takes longer than
//! `FILE_LIMIT` is reported as a failure instead of blocking the run.

use remex_config::Packages;
use remex_syntax::{Parser, Selector, SyntaxSet, scope_names, scope_string};
use std::fmt::Write;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const FILE_LIMIT: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Report {
    checks: usize,
    errors: usize,
    bytes: usize,
    took: Duration,
    timed_out: bool,
    log: String,
}

fn check(set: &Arc<SyntaxSet>, packages: &Packages, path: &str, verbose: bool) -> Option<Report> {
    let text = packages.read_text(path)?;
    let (token, rest) = text.lines().next()?.split_once("SYNTAX TEST")?;
    let token = token.trim();
    let syntax = rest.split('"').nth(1).unwrap_or("");
    let syntax = if syntax.starts_with("Packages/") {
        syntax.to_owned()
    } else {
        set.syntaxes().iter().find(|s| s.path.ends_with(&format!("/{syntax}")))?.path.clone()
    };

    // Parse on a thread of its own, so that a hang can be abandoned.
    let (tx, rx) = mpsc::channel();
    let (job_set, job_text) = (set.clone(), text.clone());
    std::thread::spawn(move || {
        let started = Instant::now();
        let spans = Parser::new(job_set).parse_text(&syntax, &job_text);
        let _ = tx.send((spans, started.elapsed()));
    });
    let Ok((spans, took)) = rx.recv_timeout(FILE_LIMIT) else {
        return Some(Report { timed_out: true, ..Default::default() });
    };
    let mut log = String::new();
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let (mut checks, mut errors) = (0, 0);
    let mut target = 0;
    for (n, line) in lines.iter().enumerate() {
        let body = line.trim_start();
        let indent = line.len() - body.len();
        let test = body.strip_prefix(token).and_then(|r| {
            let r_trim = r.trim_start();
            let at = line.len() - r_trim.len();
            if let Some(sel) = r_trim.strip_prefix("<-") {
                // `<-` tests the column of the comment token.
                let len = 1 + sel.bytes().take_while(|&b| b == b'-').count();
                return Some((indent, len, &sel[len - 1..]));
            }
            let n = r_trim.bytes().take_while(|&b| b == b'^').count();
            (n > 0).then(|| (at, n, &r_trim[n..]))
        });
        let Some((col, len, sel)) = test else {
            let symbol = body.strip_prefix(token).is_some_and(|r| r.trim_start().starts_with('@'));
            if !symbol {
                target = n;
            }
            continue;
        };
        let mut sel = sel.trim_end();
        for close in ["\\", "-->", "*/", "*)", "#}", "%>", "?>"] {
            sel = sel.strip_suffix(close).unwrap_or(sel).trim_end();
        }
        let selector = Selector::new(sel);
        // Columns count characters, spans count bytes.
        let t = lines[target];
        let offsets: Vec<usize> = t.char_indices().map(|c| c.0).collect();
        let start_char = line[..col].chars().count();
        for c in start_char..start_char + len {
            checks += 1;
            // Columns past the end continue on the following line.
            let (line_no, at) = match offsets.get(c) {
                Some(&at) => (target, at),
                None => (target + 1, 0),
            };
            let on_line = spans.get(line_no).map_or(&[][..], Vec::as_slice);
            let scopes = on_line.iter().find(|s| s.end as usize > at).map(|s| s.scopes).unwrap_or_default();
            if !selector.matches_names(&scope_names(scopes)) {
                errors += 1;
                if verbose {
                    writeln!(log, "{path}:{}:{}: {sel}\n    got {}", target + 1, c + 1, scope_string(scopes))
                        .unwrap();
                    break;
                }
            }
        }
    }
    Some(Report { checks, errors, bytes: text.len(), took, timed_out: false, log })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let verbose = args.iter().any(|a| a == "--verbose");
    let mut args = args.iter().filter(|a| !a.starts_with("--"));
    let root = args.next().expect("usage: syntest <packages folder> [filter]");
    let filter = args.next().cloned().unwrap_or_default();
    let packages = Arc::new(Packages::load(None, Path::new("/nonexistent"), Path::new(root), &[]));
    let started = Instant::now();
    let set = Arc::new(SyntaxSet::load(packages.clone(), vec![]));
    eprintln!("indexed {} syntaxes in {:?}", set.syntaxes().len(), started.elapsed());

    let mut tests = packages.find(|f| f.rsplit('/').next().unwrap().starts_with("syntax_test"));
    tests.retain(|p| p.contains(&filter));
    let next = AtomicUsize::new(0);
    // Leave cores free for the rest of the system.
    let threads = std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).max(1));
    let (tx, rx) = mpsc::channel();
    std::thread::scope(|s| {
        for _ in 0..threads {
            let (tx, next, tests, set, packages) = (tx.clone(), &next, &tests, &set, &packages);
            s.spawn(move || {
                while let Some(path) = tests.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Some(r) = check(set, packages, path, verbose) {
                        tx.send((path, r)).unwrap();
                    }
                }
            });
        }
        drop(tx);
    });
    let mut sum = Report::default();
    let (mut bad_files, mut hangs) = (0, 0);
    for (path, r) in rx {
        print!("{}", r.log);
        if r.timed_out {
            hangs += 1;
            println!("TIMED OUT after {FILE_LIMIT:?}  {path}");
        } else if r.errors > 0 || !filter.is_empty() {
            println!("{:6} of {:6} failed  {:>9.1?}  {path}", r.errors, r.checks, r.took);
        }
        bad_files += (r.errors > 0 || r.timed_out) as usize;
        sum.checks += r.checks;
        sum.errors += r.errors;
        sum.bytes += r.bytes;
        sum.took += r.took;
    }
    println!(
        "{} files, {bad_files} with failures, {hangs} timed out; {} of {} checks failed; {:.1} MB/s per thread",
        tests.len(),
        sum.errors,
        sum.checks,
        sum.bytes as f64 / 1e6 / sum.took.as_secs_f64()
    );
    // Abandoned threads must not keep the process alive.
    std::process::exit((bad_files > 0) as i32);
}
