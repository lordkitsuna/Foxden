//! Codegen and helper commands (outside the layer model).
//!
//! Usage: `cargo xtask <check-layers|spec-report|gen-model> [args]`

mod gen_model;
mod layers;
mod spec_report;

use std::env;
use std::process;

use gen_model::Mode;

/// The exit code for a command's result, printing any error.
fn exit_code(result: anyhow::Result<i32>) -> i32 {
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error:#}");
            1
        }
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let argument = args.get(1).map(String::as_str);
    let code = match args.first().map(String::as_str) {
        Some("check-layers") => exit_code(layers::run()),
        Some("spec-report") => exit_code(spec_report::run(argument)),
        Some("gen-model") => {
            let mode = if argument == Some("--check") {
                Mode::Check
            } else {
                Mode::Write
            };
            exit_code(gen_model::run(mode))
        }
        _ => {
            eprintln!("usage: xtask <check-layers|spec-report|gen-model [--check]>");
            2
        }
    };
    process::exit(code);
}
