//! `check-layers`: enforce the docs/architecture.md section 3.1 layer table.
//!
//! Dependencies only point down; no cycles. The allowed-dependency table is
//! derived strictly from the docs/architecture.md section 3.1 table, with one explicit refinement:
//! the plan says `foxden-model` is used only by `foxden-api` and `foxden-web`, so
//! `foxden-server`'s "everything" excludes `foxden-model`.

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
    row(
        "foxden-test-database",
        "test",
        &["foxden-test-database-macros"],
    ),
    row("foxden-test-database-macros", "test", &[]),
    row("foxden-test-ldap", "test", &[]),
    row("foxden-test-oidc", "test", &[]),
    row("foxden-model", "L0", &[]),
    row("foxden-core", "L0", &[]),
    row("foxden-naming", "L1", &["foxden-core"]),
    row("foxden-probe", "L1", &["foxden-core"]),
    row("foxden-images", "L1", &["foxden-core"]),
    row("foxden-audio", "L1", &["foxden-core"]),
    row("foxden-sync-play", "L1", &["foxden-core"]),
    row("foxden-placebo-sys", "L1", &[]),
    row("foxden-gpu", "L1", &["foxden-core", "foxden-placebo-sys"]),
    row("foxden-ass", "L1", &[]),
    row("foxden-os", "L1", &[]),
    row("foxden-db", "L2", &["foxden-core"]),
    row(
        "foxden-auth",
        "L3",
        &[
            "foxden-core",
            "foxden-naming",
            "foxden-probe",
            "foxden-images",
            "foxden-audio",
            "foxden-sync-play",
            "foxden-placebo-sys",
            "foxden-gpu",
            "foxden-ass",
            "foxden-os",
            "foxden-db",
        ],
    ),
    row(
        "foxden-library",
        "L3",
        &[
            "foxden-core",
            "foxden-naming",
            "foxden-probe",
            "foxden-images",
            "foxden-audio",
            "foxden-sync-play",
            "foxden-placebo-sys",
            "foxden-gpu",
            "foxden-ass",
            "foxden-os",
            "foxden-db",
            "foxden-auth",
        ],
    ),
    row(
        "foxden-media",
        "L3",
        &[
            "foxden-core",
            "foxden-naming",
            "foxden-probe",
            "foxden-images",
            "foxden-audio",
            "foxden-sync-play",
            "foxden-placebo-sys",
            "foxden-gpu",
            "foxden-ass",
            "foxden-os",
            "foxden-db",
            "foxden-auth",
            "foxden-library",
        ],
    ),
    row(
        "foxden-providers",
        "L3",
        &[
            "foxden-core",
            "foxden-naming",
            "foxden-probe",
            "foxden-images",
            "foxden-audio",
            "foxden-sync-play",
            "foxden-placebo-sys",
            "foxden-gpu",
            "foxden-ass",
            "foxden-os",
            "foxden-db",
            "foxden-auth",
            "foxden-library",
            "foxden-media",
        ],
    ),
    row(
        "foxden-import",
        "L3",
        &[
            "foxden-core",
            "foxden-naming",
            "foxden-probe",
            "foxden-images",
            "foxden-audio",
            "foxden-sync-play",
            "foxden-placebo-sys",
            "foxden-gpu",
            "foxden-ass",
            "foxden-os",
            "foxden-db",
            "foxden-auth",
            "foxden-library",
            "foxden-media",
            "foxden-providers",
        ],
    ),
    row(
        "foxden-api",
        "L4",
        &[
            "foxden-model",
            "foxden-core",
            "foxden-naming",
            "foxden-probe",
            "foxden-images",
            "foxden-audio",
            "foxden-sync-play",
            "foxden-placebo-sys",
            "foxden-gpu",
            "foxden-ass",
            "foxden-os",
            "foxden-db",
            "foxden-auth",
            "foxden-library",
            "foxden-media",
            "foxden-providers",
        ],
    ),
    row(
        "foxden-server",
        "L5",
        &[
            // "everything" minus foxden-model (plan: foxden-model is only for
            // foxden-api and foxden-web).
            "foxden-core",
            "foxden-naming",
            "foxden-probe",
            "foxden-images",
            "foxden-audio",
            "foxden-sync-play",
            "foxden-placebo-sys",
            "foxden-gpu",
            "foxden-ass",
            "foxden-os",
            "foxden-db",
            "foxden-auth",
            "foxden-library",
            "foxden-media",
            "foxden-providers",
            "foxden-import",
            "foxden-api",
            "foxden-web",
        ],
    ),
    row("foxden-web", "web", &["foxden-model", "foxden-ass"]),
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
            crate_of("foxden-model", &[]),
            crate_of("foxden-core", &[]),
            crate_of("foxden-naming", &["foxden-core"]),
            crate_of("foxden-db", &["foxden-core"]),
            crate_of(
                "foxden-auth",
                &["foxden-core", "foxden-db", "foxden-naming"],
            ),
            crate_of(
                "foxden-library",
                &["foxden-core", "foxden-db", "foxden-auth"],
            ),
            crate_of(
                "foxden-api",
                &[
                    "foxden-model",
                    "foxden-core",
                    "foxden-library",
                    "foxden-providers",
                ],
            ),
            crate_of(
                "foxden-server",
                &[
                    "foxden-api",
                    "foxden-core",
                    "foxden-library",
                    "foxden-media",
                ],
            ),
            crate_of("foxden-web", &["foxden-model"]),
        ];
        assert!(check(&graph).is_empty());
    }

    #[test]
    fn foxden_core_to_jf_db_fails() {
        let graph = vec![crate_of("foxden-core", &["foxden-db"])];
        assert_eq!(names(&check(&graph)), set(&["foxden-core -> foxden-db"]));
    }

    #[test]
    fn foxden_library_to_jf_model_fails() {
        let graph = vec![crate_of("foxden-library", &["foxden-model"])];
        assert_eq!(
            names(&check(&graph)),
            set(&["foxden-library -> foxden-model"])
        );
    }

    #[test]
    fn foxden_auth_to_jf_media_fails_l3_order() {
        let graph = vec![crate_of("foxden-auth", &["foxden-media"])];
        assert_eq!(names(&check(&graph)), set(&["foxden-auth -> foxden-media"]));
    }

    #[test]
    fn unknown_crate_fails() {
        let graph = vec![crate_of("foxden-unknown", &[])];
        let violations = check(&graph);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].crate_name, "foxden-unknown");
        assert_eq!(violations[0].message, "not in layer table");
    }

    #[test]
    fn foxden_api_to_everything_it_may_use_passes() {
        let layer = layer_of("foxden-api").expect("foxden-api in table");
        let graph = vec![crate_of("foxden-api", layer.allowed)];
        assert!(check(&graph).is_empty());
    }
}
