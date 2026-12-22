//! Prints YAML files as compact JSON, for comparison with other parsers.
fn main() {
    for path in std::env::args().skip(1) {
        let text = std::fs::read_to_string(&path).unwrap();
        match remex_config::yaml::parse(&text) {
            Ok(v) => println!("{}", remex_config::json::to_string(&v)),
            Err(e) => println!("\"{path}: {e}\""),
        }
    }
}
