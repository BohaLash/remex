//! Prints the scopes of a file: `scopes <packages folder> <syntax path> <file>`.
use remex_config::Packages;
use remex_syntax::{Parser, SyntaxSet, scope_string};
use std::{path::Path, sync::Arc};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let packages = Arc::new(Packages::load(None, Path::new("/nonexistent"), Path::new(&a[1]), &[]));
    let set = Arc::new(SyntaxSet::load(packages, vec![]));
    let text = std::fs::read_to_string(&a[3]).unwrap();
    for (line, spans) in text.split_inclusive('\n').zip(Parser::new(set).parse_text(&a[2], &text)) {
        let mut at = 0;
        for s in spans {
            println!("{:30} {}", format!("{:?}", &line[at..s.end as usize]), scope_string(s.scopes));
            at = s.end as usize;
        }
    }
}
