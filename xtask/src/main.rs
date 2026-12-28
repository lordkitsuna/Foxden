//! Codegen and helper commands (outside the layer model).
//!
//! Usage: `cargo xtask <check-layers|spec-report|gen-model|api-coverage|foxden-openapi|codec-status|web-build|web-check> [args]`

mod api_coverage;
mod codec_status;
mod foxden_openapi;
mod gen_model;
mod layers;
mod named_test;
mod spec_report;
mod web_build;
mod web_check;

use std::env;
use std::process;

use gen_model::Mode;

/// `--check` compares; anything else writes.
fn mode(argument: Option<&str>) -> Mode {
    if argument == Some("--check") {
        Mode::Check
    } else {
        Mode::Write
    }
}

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
        Some("gen-model") => exit_code(gen_model::run(mode(argument))),
        Some("api-coverage") => exit_code(api_coverage::run(mode(argument))),
        Some("foxden-openapi") => exit_code(foxden_openapi::run(mode(argument))),
        Some("codec-status") => exit_code(codec_status::run(mode(argument))),
        Some("web-build") => {
            let profile = if argument == Some("--dev") {
                web_build::Profile::Dev
            } else {
                web_build::Profile::Release
            };
            exit_code(web_build::run(profile))
        }
        Some("web-check") => exit_code(web_check::run(&args[1..])),
        _ => {
            eprintln!(
                "usage: xtask <check-layers|spec-report|gen-model [--check]|api-coverage [--check]|foxden-openapi [--check]|codec-status [--check]|web-build [--dev]|web-check [name...]>"
            );
            2
        }
    };
    process::exit(code);
}
