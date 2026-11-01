//! Codegen and helper commands (outside the layer model).
//!
//! Usage: `cargo xtask <check-layers|spec-report> [spec.json]`

mod layers;
mod spec_report;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        Some("check-layers") => match layers::run() {
            Ok(code) => code,
            Err(err) => {
                eprintln!("error: {err:#}");
                1
            }
        },
        Some("spec-report") => match spec_report::run(args.get(1).map(String::as_str)) {
            Ok(code) => code,
            Err(err) => {
                eprintln!("error: {err:#}");
                1
            }
        },
        _ => {
            eprintln!("usage: xtask <check-layers|spec-report> [spec.json]");
            2
        }
    };
    std::process::exit(code);
}
