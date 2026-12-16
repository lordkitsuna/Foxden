//! Finds the system's libplacebo with pkg-config and generates bindings
//! against its headers (ADR 0042): libplacebo's structures change between
//! API versions, so the bindings must match the library being linked.

use std::env;
use std::fs;
use std::path::PathBuf;

/// The oldest libplacebo whose API we use.
const MINIMUM_VERSION: &str = "7.349";

fn main() {
    println!("cargo:rerun-if-changed=wrapper.h");
    let library = pkg_config::Config::new()
        .atleast_version(MINIMUM_VERSION)
        .probe("libplacebo")
        .unwrap_or_else(|error| {
            panic!(
                "libplacebo {MINIMUM_VERSION} or newer with its headers is needed for the GPU \
                 pipeline (or build without the `vulkan` feature): {error}"
            )
        });
    let mut builder = bindgen::Builder::default()
        .header("wrapper.h")
        .allowlist_function("pl_.*")
        .allowlist_type("pl_.*")
        .allowlist_var("pl_.*|PL_.*")
        // Newtypes, not Rust enums: a C value outside the listed ones
        // (flags, a newer library) must not be undefined behaviour.
        .default_enum_style(bindgen::EnumVariation::NewType {
            is_bitfield: false,
            is_global: false,
        })
        .derive_default(true)
        .layout_tests(false)
        .generate_comments(false)
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()));
    for include in &library.include_paths {
        builder = builder.clang_arg(format!("-I{}", include.display()));
    }
    let bindings = builder
        .generate()
        .expect("bindgen reads the libplacebo headers (needs libclang)");
    let mut text = bindings.to_string();
    // `pl_log_create` is a macro naming a symbol per API version, so that
    // linking against another version fails; bindgen sees the real name.
    let api_version = api_version(&text);
    text.push_str(&format!(
        "\npub use self::pl_log_create_{api_version} as pl_log_create;\n"
    ));
    let output = PathBuf::from(env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    fs::write(output.join("bindings.rs"), text).expect("OUT_DIR is writable");
}

/// `PL_API_VER` from the generated constants.
fn api_version(bindings: &str) -> u32 {
    for line in bindings.lines() {
        if let Some(rest) = line.trim().strip_prefix("pub const PL_API_VER: u32 = ") {
            return rest
                .trim_end_matches(';')
                .parse()
                .expect("PL_API_VER is a number");
        }
    }
    panic!("the libplacebo headers define PL_API_VER");
}
