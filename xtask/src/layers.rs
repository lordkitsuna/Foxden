//! `check-layers`: enforce the PLAN.md section 3.1 layer table.
//!
//! Dependencies only point down; no cycles. The allowed-dependency table is
//! derived strictly from the PLAN 3.1 table, with one explicit refinement:
//! the plan says `jf-model` is used only by `jf-api` and `jf-web`, so
//! `jf-server`'s "everything" excludes `jf-model`.

use std::collections::BTreeSet;

use cargo_metadata::DependencyKind;
use cargo_metadata::Metadata;
use cargo_metadata::MetadataCommand;

/// One row of the layer table.
struct Layer {
    /// Crate name.
    name: &'static str,
    /// Layer label (`L0`..`L5`, `web`).
    layer: &'static str,
    /// Internal crates it may depend on.
    allowed: &'static [&'static str],
}

/// Shorthand for a `LAYERS` row.
const fn row(name: &'static str, layer: &'static str, allowed: &'static [&'static str]) -> Layer {
    Layer {
        name,
        layer,
        allowed,
    }
}

/// The layer table. `xtask` is exempt and not listed.
const LAYERS: &[Layer] = &[
    // An example plugin: an outside program, using the public API only.
    row("example-notifier", "example", &[]),
    // Test support, used as dev-dependencies only.
    row("jf-test-database", "test", &["jf-test-database-macros"]),
    row("jf-test-database-macros", "test", &[]),
    row("jf-test-ldap", "test", &[]),
    row("jf-test-oidc", "test", &[]),
    row("jf-model", "L0", &[]),
    row("jf-core", "L0", &[]),
    row("jf-naming", "L1", &["jf-core"]),
    row("jf-probe", "L1", &["jf-core"]),
    row("jf-images", "L1", &["jf-core"]),
    row("jf-audio", "L1", &["jf-core"]),
    row("jf-sync-play", "L1", &["jf-core"]),
    row("jf-placebo-sys", "L1", &[]),
    row("jf-gpu", "L1", &["jf-core", "jf-placebo-sys"]),
    row("jf-ass", "L1", &[]),
    row("jf-db", "L2", &["jf-core"]),
    row(
        "jf-auth",
        "L3",
        &[
            "jf-core",
            "jf-naming",
            "jf-probe",
            "jf-images",
            "jf-audio",
            "jf-sync-play",
            "jf-placebo-sys",
            "jf-gpu",
            "jf-ass",
            "jf-db",
        ],
    ),
    row(
        "jf-library",
        "L3",
        &[
            "jf-core",
            "jf-naming",
            "jf-probe",
            "jf-images",
            "jf-audio",
            "jf-sync-play",
            "jf-placebo-sys",
            "jf-gpu",
            "jf-ass",
            "jf-db",
            "jf-auth",
        ],
    ),
    row(
        "jf-media",
        "L3",
        &[
            "jf-core",
            "jf-naming",
            "jf-probe",
            "jf-images",
            "jf-audio",
            "jf-sync-play",
            "jf-placebo-sys",
            "jf-gpu",
            "jf-ass",
            "jf-db",
            "jf-auth",
            "jf-library",
        ],
    ),
    row(
        "jf-providers",
        "L3",
        &[
            "jf-core",
            "jf-naming",
            "jf-probe",
            "jf-images",
            "jf-audio",
            "jf-sync-play",
            "jf-placebo-sys",
            "jf-gpu",
            "jf-ass",
            "jf-db",
            "jf-auth",
            "jf-library",
            "jf-media",
        ],
    ),
    row(
        "jf-import",
        "L3",
        &[
            "jf-core",
            "jf-naming",
            "jf-probe",
            "jf-images",
            "jf-audio",
            "jf-sync-play",
            "jf-placebo-sys",
            "jf-gpu",
            "jf-ass",
            "jf-db",
            "jf-auth",
            "jf-library",
            "jf-media",
            "jf-providers",
        ],
    ),
    row(
        "jf-api",
        "L4",
        &[
            "jf-model",
            "jf-core",
            "jf-naming",
            "jf-probe",
            "jf-images",
            "jf-audio",
            "jf-sync-play",
            "jf-placebo-sys",
            "jf-gpu",
            "jf-ass",
            "jf-db",
            "jf-auth",
            "jf-library",
            "jf-media",
            "jf-providers",
        ],
    ),
    row(
        "jf-server",
        "L5",
        &[
            // "everything" minus jf-model (plan: jf-model is only for
            // jf-api and jf-web).
            "jf-core",
            "jf-naming",
            "jf-probe",
            "jf-images",
            "jf-audio",
            "jf-sync-play",
            "jf-placebo-sys",
            "jf-gpu",
            "jf-ass",
            "jf-db",
            "jf-auth",
            "jf-library",
            "jf-media",
            "jf-providers",
            "jf-import",
            "jf-api",
            "jf-web",
        ],
    ),
    row("jf-web", "web", &["jf-model", "jf-ass"]),
];

/// A workspace crate and its internal (path) dependencies.
#[derive(Debug)]
pub struct CrateDeps {
    /// Crate name.
    pub name: String,
    /// Names of the workspace crates it depends on.
    pub deps: Vec<String>,
}

/// A crate that breaks the layer table.
#[derive(Debug)]
pub struct Violation {
    /// The offending crate.
    pub crate_name: String,
    /// The disallowed dependency; `None` when the crate itself is unknown.
    pub dep: Option<String>,
    /// What is wrong.
    pub message: String,
}

/// The table row for a crate, or `None` if it is not in the table.
fn layer_of(crate_name: &str) -> Option<&'static Layer> {
    LAYERS.iter().find(|layer| layer.name == crate_name)
}

/// Pure layer check. Returns all violations: unknown crates and deps not
/// allowed by the table.
pub fn check(graph: &[CrateDeps]) -> Vec<Violation> {
    let mut violations = Vec::new();
    for member in graph {
        let Some(layer) = layer_of(&member.name) else {
            violations.push(Violation {
                crate_name: member.name.clone(),
                dep: None,
                message: "not in layer table".to_owned(),
            });
            continue;
        };
        for dep in &member.deps {
            if !layer.allowed.contains(&dep.as_str()) {
                violations.push(Violation {
                    crate_name: member.name.clone(),
                    dep: Some(dep.clone()),
                    message: format!("not allowed (layer {})", layer.layer),
                });
            }
        }
    }
    violations
}

/// Workspace members with their internal (path) deps; normal and build deps
/// count, dev deps are ignored.
fn build_graph(metadata: &Metadata) -> Vec<CrateDeps> {
    let members: BTreeSet<_> = metadata.workspace_members.iter().collect();
    let mut graph = Vec::new();
    for package in &metadata.packages {
        if !members.contains(&package.id) {
            continue;
        }
        // xtask is exempt from the layer model (helper tooling, outside
        // the crates/ tree).
        if package.name == "xtask" {
            continue;
        }
        let mut deps = Vec::new();
        for dependency in &package.dependencies {
            let counts = matches!(
                dependency.kind,
                DependencyKind::Normal | DependencyKind::Build
            );
            if counts && dependency.path.is_some() {
                deps.push(dependency.name.clone());
            }
        }
        graph.push(CrateDeps {
            name: package.name.to_string(),
            deps,
        });
    }
    graph
}

/// `xtask check-layers` entry point. Returns the process exit code.
pub fn run() -> anyhow::Result<i32> {
    let metadata = MetadataCommand::new().no_deps().exec()?;
    let graph = build_graph(&metadata);
    let violations = check(&graph);
    if violations.is_empty() {
        println!("layers OK ({} crates)", graph.len());
        return Ok(0);
    }
    for violation in &violations {
        match &violation.dep {
            None => println!("{}: {}", violation.crate_name, violation.message),
            Some(dep) => println!("{} -> {dep}: {}", violation.crate_name, violation.message),
        }
    }
    Ok(1)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn crate_of(name: &str, deps: &[&str]) -> CrateDeps {
        CrateDeps {
            name: name.to_owned(),
            deps: deps.iter().map(|&dep| dep.to_owned()).collect(),
        }
    }

    fn names(violations: &[Violation]) -> BTreeSet<String> {
        violations
            .iter()
            .map(|violation| {
                let dep = violation.dep.as_deref().unwrap_or("");
                format!("{} -> {dep}", violation.crate_name)
            })
            .collect()
    }

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|&item| item.to_owned()).collect()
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
        let layer = layer_of("jf-api").expect("jf-api in table");
        let graph = vec![crate_of("jf-api", layer.allowed)];
        assert!(check(&graph).is_empty());
    }
}
