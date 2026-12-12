#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // `orbital --selftest <out-file>`: headless check of the packaged speech engine (used by CI).
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--selftest") {
        let out = args.get(i + 1).cloned().unwrap_or_else(|| "orbital-selftest.txt".into());
        std::process::exit(orbital_lib::selftest(&out));
    }
    orbital_lib::run()
}
