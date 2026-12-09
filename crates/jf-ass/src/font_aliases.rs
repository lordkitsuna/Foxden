//! `FontAliases`: fontconfig's `<alias>` rules, so that a family a
//! script names resolves to the installed family fontconfig's match
//! (libass's) would give: `Arial` to a metric twin, a missing family to
//! the system's sans serif (ADR 0058). As in fontconfig, the rules run
//! in configuration order over a list of families that starts with the
//! named one and the sans serif fallback: each rule that finds its
//! family in the list puts its `<prefer>` families before it, its
//! `<accept>` families after it and its `<default>` families at the
//! end; the first installed family of the final list wins.

use std::path::Path;
use std::path::PathBuf;

use fontconfig_parser::FontConfig;

/// The generic family fontconfig gives families without one.
const FALLBACK: &str = "sans-serif";

/// Generic families (not given the fallback).
const GENERIC: [&str; 5] = ["sans-serif", "serif", "monospace", "cursive", "fantasy"];

/// One `<alias>` rule.
#[derive(Debug, Clone, Default)]
pub struct AliasRule {
    pub family: String,
    /// Put before the family.
    pub prefer: Vec<String>,
    /// Put after the family.
    pub accept: Vec<String>,
    /// Put at the end of the list.
    pub default: Vec<String>,
}

/// The alias rules in configuration order.
#[derive(Debug, Clone, Default)]
pub struct FontAliases {
    rules: Vec<AliasRule>,
}

impl FontAliases {
    /// The rules of the user's and the system's fontconfig files, found
    /// as fontconfig finds them; none when there are no files.
    pub fn from_system() -> Self {
        let mut config = FontConfig::default();
        if let Some(file) = std::env::var_os("FONTCONFIG_FILE") {
            drop(config.merge_config(Path::new(&file)));
        } else {
            let user = std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".config")));
            if let Some(user) = user {
                drop(config.merge_config(&user.join("fontconfig/fonts.conf")));
            }
            drop(config.merge_config(Path::new("/etc/fonts/fonts.conf")));
        }
        let mut aliases = Self::default();
        for alias in config.aliases {
            aliases.add(AliasRule {
                family: alias.alias,
                prefer: alias.prefer,
                accept: alias.accept,
                default: alias.default,
            });
        }
        aliases
    }

    /// Adds a rule after the ones before it.
    pub fn add(&mut self, rule: AliasRule) {
        self.rules.push(rule);
    }

    /// The installed family `family` resolves to, `installed` saying
    /// which are; `None` when none of its list is installed.
    pub fn resolve(&self, family: &str, installed: &dyn Fn(&str) -> bool) -> Option<String> {
        let mut list = vec![family.to_owned()];
        if !GENERIC
            .iter()
            .any(|generic| generic.eq_ignore_ascii_case(family))
        {
            list.push(FALLBACK.to_owned());
        }
        for rule in &self.rules {
            let Some(at) = list
                .iter()
                .position(|member| member.eq_ignore_ascii_case(&rule.family))
            else {
                continue;
            };
            list.splice(at + 1..at + 1, rule.accept.iter().cloned());
            list.splice(at..at, rule.prefer.iter().cloned());
            list.extend(rule.default.iter().cloned());
        }
        list.into_iter().find(|member| installed(member))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn aliases() -> FontAliases {
        let mut aliases = FontAliases::default();
        aliases.add(AliasRule {
            family: "Arial".to_owned(),
            accept: names(&["Liberation Sans"]),
            ..AliasRule::default()
        });
        // Runs before the next rule brings its family in: no effect.
        aliases.add(AliasRule {
            family: "DejaVu LGC Sans".to_owned(),
            accept: names(&["Open Sans"]),
            ..AliasRule::default()
        });
        aliases.add(AliasRule {
            family: "sans-serif".to_owned(),
            prefer: names(&["DejaVu LGC Sans"]),
            ..AliasRule::default()
        });
        aliases.add(AliasRule {
            family: "sans-serif".to_owned(),
            prefer: names(&["Noto Sans", "DejaVu Sans"]),
            ..AliasRule::default()
        });
        aliases
    }

    #[test]
    fn families_resolve_as_fontconfig_matches_them() {
        let installed = |family: &str| {
            ["Liberation Sans", "Noto Sans", "Open Sans", "Arial Black"].contains(&family)
        };
        let aliases = aliases();
        assert_eq!(
            aliases.resolve("Arial", &installed).as_deref(),
            Some("Liberation Sans"),
            "a metric alias"
        );
        assert_eq!(
            aliases.resolve("Arial Black", &installed).as_deref(),
            Some("Arial Black"),
            "an installed family is itself"
        );
        assert_eq!(
            aliases.resolve("Unknown Font", &installed).as_deref(),
            Some("Noto Sans"),
            "the first installed family of the list, rules seeing only what came before"
        );
        assert_eq!(
            aliases.resolve("Unknown", &|_: &str| false),
            None,
            "nothing installed"
        );
    }
}
