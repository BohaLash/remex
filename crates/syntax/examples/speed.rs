//! Times the parser: `speed <packages folder> <rounds> [<syntax path>=<file>]...`.
//!
//! Without files it takes all `syntax_test_*` of the packages. Prints a
//! fingerprint of the scopes for each file, so that two versions of the
//! parser can be compared, and the fastest of the rounds.

use remex_config::Packages;
use remex_syntax::{Parser, SyntaxSet, scope_string};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let packages = Arc::new(Packages::load(None, Path::new("/nonexistent"), Path::new(&args[0]), &[]));
    let rounds: usize = args[1].parse().expect("a number of rounds");
    let set = Arc::new(SyntaxSet::load(packages.clone(), vec![]));
    let mut files: Vec<(String, String, String)> = Vec::new();
    for a in &args[2..] {
        let (syntax, file) = a.split_once('=').expect("<syntax path>=<file>");
        files.push((syntax.to_owned(), file.to_owned(), std::fs::read_to_string(file).unwrap()));
    }
    if files.is_empty() {
        for path in packages.find(|f| f.rsplit('/').next().unwrap().starts_with("syntax_test")) {
            let Some(text) = packages.read_text(&path) else { continue };
            let Some(name) = text.lines().next().and_then(|l| l.split('"').nth(1)) else { continue };
            let found =
                set.syntaxes().iter().find(|s| s.path == name || s.path.ends_with(&format!("/{name}")));
            let Some(syntax) = found.map(|s| s.path.clone()) else { continue };
            files.push((syntax, path, text));
        }
    }
    let (mut total, mut bytes) = (Duration::ZERO, 0);
    for (syntax, name, text) in &files {
        let mut best = Duration::MAX;
        let mut spans = Vec::new();
        for _ in 0..rounds {
            let start = Instant::now();
            spans = Parser::new(set.clone()).parse_text(syntax, text);
            best = best.min(start.elapsed());
        }
        let mut h = DefaultHasher::new();
        for line in &spans {
            line.iter().for_each(|s| (s.end, scope_string(s.scopes)).hash(&mut h));
            line.len().hash(&mut h);
        }
        println!("{:016x} {name}", h.finish());
        eprintln!("{:8.2} ms {name}", best.as_secs_f64() * 1e3);
        total += best;
        bytes += text.len();
    }
    let seconds = total.as_secs_f64();
    eprintln!("{} files, {:.0} ms, {:.2} MB/s", files.len(), seconds * 1e3, bytes as f64 / 1e6 / seconds);
}
