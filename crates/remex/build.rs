//! Packs the default packages into one archive, with an index of the syntaxes
//! so that they do not have to be read at launch.

use remex_syntax::{SyntaxInfo, index_to_json};
use std::path::{Path, PathBuf};

fn collect(dir: &Path, rel: &str, out: &mut Vec<(String, PathBuf)>) {
    println!("cargo::rerun-if-changed={}", dir.display());
    for e in std::fs::read_dir(dir).expect("packages can be read").flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == "COMMIT" {
            continue;
        }
        let path = if rel.is_empty() { name } else { format!("{rel}/{name}") };
        if e.path().is_dir() { collect(&e.path(), &path, out) } else { out.push((path, e.path())) }
    }
}

fn main() {
    let root = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../packages");
    let mut files = vec![];
    for part in ["vendor", "core"] {
        collect(&root.join(part), "", &mut files);
    }
    files.sort();
    let files: Vec<(String, Vec<u8>)> =
        files.into_iter().map(|(name, path)| (name, std::fs::read(path).expect("a readable file"))).collect();
    let is_syntax = |n: &str| n.ends_with(".sublime-syntax") || n.ends_with(".tmLanguage");
    let infos: Vec<SyntaxInfo> = (files.iter().filter(|f| is_syntax(&f.0)))
        .filter_map(|(name, body)| {
            SyntaxInfo::read(&format!("Packages/{name}"), &String::from_utf8_lossy(body))
        })
        .collect();
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let index = [("syntaxes.json".to_owned(), index_to_json(&infos).into_bytes())];
    std::fs::write(out.join("syntaxes.pack"), remex_config::zip::pack(&index)).unwrap();
    remex_config::zip::save_pack(&files, "packages.pack");
}
