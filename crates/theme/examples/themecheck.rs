//! Loads every theme and color scheme below a packages directory and prints
//! how much of each was understood: `themecheck <installed> <loose>`.

use remex_config::{Map, Packages, Settings};
use remex_theme::{ColorScheme, Theme};
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let packages = Packages::load(None, Path::new(&args[0]), Path::new(&args[1]), &[]);
    let mut vars = remex_theme::Vars::new();
    for ext in ["sublime-color-scheme", "tmTheme"] {
        for path in packages.with_extension(ext) {
            match ColorScheme::load(&packages, &path) {
                Some(s) => {
                    println!("{path}: bg {} fg {}", s.background().to_hex(), s.foreground().to_hex());
                    vars = s.vars().clone();
                }
                None => println!("{path}: FAILED"),
            }
        }
    }
    for path in packages.with_extension("sublime-theme") {
        let settings = Settings::new(vec![Map::new().into()]);
        match Theme::load(&packages, &path, &settings, &vars) {
            Some(t) => {
                let (rules, unresolved) = t.stats();
                println!("{path}: {rules} rules, {unresolved} unresolved");
            }
            None => println!("{path}: FAILED"),
        }
    }
}
