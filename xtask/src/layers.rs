//! `check-layers`: enforce the PLAN.md section 3.1 layer table.
//!
//! Dependencies only point down; no cycles. The allowed-dependency table is
//! derived strictly from the PLAN 3.1 table, with one explicit refinement:
//! the plan says `jf-model` is used only by `jf-api` and `jf-web`, so
//! `jf-server`'s "everything" excludes `jf-model`.

use cargo_metadata::{DependencyKind, Metadata, MetadataCommand};
use std::collections::BTreeSet;

/// (crate, layer, allowed internal deps). `xtask` is exempt and not listed.
const LAYERS: &[(&str, &str, &[&str])] = &[
    ("jf-model", "L0", &[]),
    ("jf-core", "L0", &[]),
    ("jf-naming", "L1", &["jf-core"]),
    ("jf-probe", "L1", &["jf-core"]),
    ("jf-images", "L1", &["jf-core"]),
    ("jf-placebo-sys", "L1", &[]),
    ("jf-gpu", "L1", &["jf-core", "jf-placebo-sys"]),
    ("jf-db", "L2", &["jf-core"]),
    (
        "jf-auth",
        "L3",
        &[
            "jf-core",
            "jf-naming",
            "jf-probe",
            "jf-images",
            "jf-placebo-sys",
            "jf-gpu",
            "jf-db",
        ],
    ),
    (
        "jf-library",
        "L3",
        &[
            "jf-core",
            "jf-naming",
            "jf-probe",
            "jf-images",
            "jf-placebo-sys",
            "jf-gpu",
            "jf-db",
            "jf-auth",
        ],
    ),
    (
        "jf-media",
        "L3",
        &[
            "jf-core",
            "jf-naming",
            "jf-probe",
            "jf-images",
            "jf-placebo-sys",
            "jf-gpu",
            "jf-db",
            "jf-auth",
            "jf-library",
        ],
    ),
    (
        "jf-providers",
        "L3",
        &[
            "jf-core",
            "jf-naming",
            "jf-probe",
            "jf-images",
            "jf-placebo-sys",
            "jf-gpu",
            "jf-db",
            "jf-auth",
            "jf-library",
            "jf-media",
        ],
    ),
    (
        "jf-api",
        "L4",
        &[
            "jf-model",
            "jf-core",
            "jf-naming",
            "jf-probe",
            "jf-images",
            "jf-placebo-sys",
            "jf-gpu",
            "jf-db",
            "jf-auth",
            "jf-library",
            "jf-media",
            "jf-providers",
        ],
    ),
    (
        "jf-server",
        "L5",
        &[
            // "everything" minus jf-model (plan: jf-model is only for
            // jf-api and jf-web).
            "jf-core",
            "jf-naming",
            "jf-probe",
            "jf-images",
            "jf-placebo-sys",
            "jf-gpu",
            "jf-db",
            "jf-auth",
            "jf-library",
            "jf-media",
            "jf-providers",
            "jf-api",
            "jf-web",
        ],
    ),
    ("jf-web", "web", &["jf-model"]),
];

#[derive(Debug)]
pub struct Violation {
    pub crate_name: String,
    pub dep: String,
    pub message: String,
}

/// Allowed internal deps for a crate, or None if it is not in the table.
fn allowed(crate_name: &str) -> Option<&'static [&'static str]> {
    LAYERS
        .iter()
        .find(|(name, _, _)| *name == crate_name)
        .map(|(_, _, deps)| *deps)
}

fn layer_of(crate_name: &str) -> Option<&'static str> {
    LAYERS
        .iter()
        .find(|(name, _, _)| *name == crate_name)
        .map(|(_, layer, _)| *layer)
}

/// Pure layer check. `graph` is (crate, internal deps). Returns all
/// violations: unknown crates and deps not allowed by the table.
pub fn check(graph: &[(String, Vec<String>)]) -> Vec<Violation> {
    let mut violations = Vec::new();
    for (name, deps) in graph {
        match allowed(name) {
            None => violations.push(Violation {
                crate_name: name.clone(),
                dep: String::new(),
                message: "not in layer table".to_string(),
            }),
            Some(allowed) => {
                let layer = layer_of(name).unwrap_or("-");
                for dep in deps {
                    if !allowed.contains(&dep.as_str()) {
                        violations.push(Violation {
                            crate_name: name.clone(),
                            dep: dep.clone(),
                            message: format!("not allowed (layer {layer})"),
                        });
                    }
                }
            }
        }
    }
    violations
}

/// Workspace members with their internal (path) deps; normal and build deps
/// count, dev deps are ignored.
fn build_graph(meta: &Metadata) -> Result<Vec<(String, Vec<String>)>, anyhow::Error> {
    let members: BTreeSet<_> = meta.workspace_members.iter().collect();
    let mut graph = Vec::new();
    for package in &meta.packages {
        if !members.contains(&package.id) {
            continue;
        }
        // xtask is exempt from the layer model (helper tooling, outside
        // the crates/ tree).
        if package.name == "xtask" {
            continue;
        }
        let deps = package
            .dependencies
            .iter()
            .filter(|d| matches!(d.kind, DependencyKind::Normal | DependencyKind::Build))
            .filter(|d| d.path.is_some())
            .map(|d| d.name.clone())
            .collect();
        graph.push((package.name.to_string(), deps));
    }
    Ok(graph)
}

/// `xtask check-layers` entry point. Returns the process exit code.
pub fn run() -> Result<i32, anyhow::Error> {
    let meta = MetadataCommand::new().no_deps().exec()?;
    let graph = build_graph(&meta)?;
    let violations = check(&graph);
    if violations.is_empty() {
        println!("layers OK ({} crates)", graph.len());
        return Ok(0);
    }
    for v in &violations {
        if v.dep.is_empty() {
            println!("{}: {}", v.crate_name, v.message);
        } else {
            println!("{} -> {}: {}", v.crate_name, v.dep, v.message);
        }
    }
    Ok(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn crate_of(name: &str, deps: &[&str]) -> (String, Vec<String>) {
        (
            name.to_string(),
            deps.iter().map(|&d| d.to_string()).collect(),
        )
    }

    fn names(violations: &[Violation]) -> BTreeSet<String> {
        violations
            .iter()
            .map(|v| format!("{} -> {}", v.crate_name, v.dep))
            .collect()
    }

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|&s| s.to_string()).collect()
    }

    #[test]
    fn clean_graph_passes() {
        // xtask is exempt (registry deps only, no path deps), so a real
        // graph never lists it; it is not part of the check.
        let graph = vec![
            crate_of("jf-model", &[]),
            crate_of("jf-core", &[]),
            crate_of("jf-naming", &["jf-core"]),
            crate_of("jf-db", &["jf-core"]),
            crate_of("jf-auth", &["jf-core", "jf-db", "jf-naming"]),
            crate_of("jf-library", &["jf-core", "jf-db", "jf-auth"]),
            crate_of(
                "jf-api",
                &["jf-model", "jf-core", "jf-library", "jf-providers"],
            ),
            crate_of(
                "jf-server",
                &["jf-api", "jf-core", "jf-library", "jf-media"],
            ),
            crate_of("jf-web", &["jf-model"]),
        ];
        assert!(check(&graph).is_empty());
    }

    #[test]
    fn jf_core_to_jf_db_fails() {
        let graph = vec![crate_of("jf-core", &["jf-db"])];
        assert_eq!(names(&check(&graph)), set(&["jf-core -> jf-db"]));
    }

    #[test]
    fn jf_library_to_jf_model_fails() {
        let graph = vec![crate_of("jf-library", &["jf-model"])];
        assert_eq!(names(&check(&graph)), set(&["jf-library -> jf-model"]));
    }

    #[test]
    fn jf_auth_to_jf_media_fails_l3_order() {
        let graph = vec![crate_of("jf-auth", &["jf-media"])];
        assert_eq!(names(&check(&graph)), set(&["jf-auth -> jf-media"]));
    }

    #[test]
    fn unknown_crate_fails() {
        let graph = vec![crate_of("jf-unknown", &[])];
        let violations = check(&graph);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].crate_name, "jf-unknown");
        assert_eq!(violations[0].message, "not in layer table");
    }

    #[test]
    fn jf_api_to_everything_it_may_use_passes() {
        let deps = allowed("jf-api").expect("jf-api in table");
        let graph = vec![crate_of("jf-api", deps)];
        assert!(check(&graph).is_empty());
    }
}
