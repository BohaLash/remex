//! Packs the Python files of the host into one archive.

use std::path::{Path, PathBuf};

fn collect(dir: &Path, rel: &str, out: &mut Vec<(String, Vec<u8>)>) {
    println!("cargo::rerun-if-changed={}", dir.display());
    for e in std::fs::read_dir(dir).expect("the folder can be read").flatten() {
        let path = format!("{rel}{}", e.file_name().to_string_lossy());
        if e.path().is_dir() {
            collect(&e.path(), &format!("{path}/"), out);
        } else if path.ends_with(".py") {
            println!("cargo::rerun-if-changed={}", e.path().display());
            out.push((path, std::fs::read(e.path()).expect("a readable file")));
        }
    }
}

fn main() {
    let mut files = vec![];
    collect(&Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("python"), "", &mut files);
    files.sort();
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::write(out.join("python.zip"), remex_config::zip::write(&files)).unwrap();
}
