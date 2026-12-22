//! Reports JSON files that fail to parse.
fn main() {
    let (mut ok, mut bad) = (0, 0);
    for path in std::env::args().skip(1) {
        match remex_config::json::parse(&String::from_utf8_lossy(&std::fs::read(&path).unwrap())) {
            Ok(_) => ok += 1,
            Err(e) => {
                bad += 1;
                println!("{path}: {e}");
            }
        }
    }
    println!("{ok} ok, {bad} failed");
}
