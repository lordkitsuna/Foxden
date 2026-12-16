//! P19.3b: `LdapDirectory` against an in-process directory.

use foxden_auth::DirectoryError;
use foxden_auth::LdapDirectory;
use foxden_core::LdapSettings;
use foxden_test_ldap::Directory;
use foxden_test_ldap::Entry;

const SEARCHER: &str = "cn=search,dc=example";

fn directory() -> Directory {
    Directory {
        entries: vec![
            Entry::new(SEARCHER, "search-pw", &[]),
            Entry::new(
                "uid=gina,ou=people,dc=example",
                "gina-pw",
                &[
                    ("uid", "gina"),
                    ("entryUUID", "5b6f1c2e-0000-4000-8000-000000000001"),
                    ("memberOf", "cn=media,ou=groups,dc=example"),
                ],
            ),
            Entry::new(
                "uid=twin,ou=people,dc=example",
                "a",
                &[("uid", "twin"), ("entryUUID", "t1")],
            ),
            Entry::new(
                "uid=twin,ou=staff,dc=example",
                "b",
                &[("uid", "twin"), ("entryUUID", "t2")],
            ),
            Entry::new(
                "uid=ghost,ou=people,dc=example",
                "ghost-pw",
                &[("uid", "ghost")],
            ),
            Entry::new(
                "uid=trio,ou=a,dc=example",
                "a",
                &[("uid", "trio"), ("entryUUID", "r1")],
            ),
            Entry::new(
                "uid=trio,ou=b,dc=example",
                "b",
                &[("uid", "trio"), ("entryUUID", "r2")],
            ),
            Entry::new(
                "uid=trio,ou=c,dc=example",
                "c",
                &[("uid", "trio"), ("entryUUID", "r3")],
            ),
            Entry::new(
                "cn=nameless,dc=example",
                "n",
                &[("cn", "nameless"), ("entryUUID", "n1")],
            ),
        ],
        anonymous_search: false,
        size_limit: 2,
    }
}

fn settings(url: &str) -> LdapSettings {
    LdapSettings {
        url: url.to_owned(),
        allow_plaintext: true,
        bind_dn: SEARCHER.to_owned(),
        base_dn: "dc=example".to_owned(),
        ..LdapSettings::default()
    }
}

#[tokio::test]
async fn the_directory_checks_the_password() {
    let served = directory().serve().await;
    let settings = settings(&served.url);
    let ldap = LdapDirectory::new(&settings, Some("search-pw"));
    let entry = ldap
        .authenticate("gina", "gina-pw")
        .await
        .expect("vouched for");
    assert_eq!(entry.dn, "uid=gina,ou=people,dc=example");
    assert_eq!(entry.subject, "5b6f1c2e-0000-4000-8000-000000000001");
    assert_eq!(entry.username, "gina");
    assert_eq!(entry.groups, ["cn=media,ou=groups,dc=example"]);
    let before = served.binds.lock().expect("binds").len();
    let empty = ldap.authenticate("gina", "").await;
    assert!(matches!(empty, Err(DirectoryError::Refused)), "{empty:?}");
    let after = served.binds.lock().expect("binds").len();
    assert_eq!(
        before, after,
        "an empty password never reaches the directory"
    );
    // Two entries, and three (the server's sizeLimitExceeded).
    for (name, password) in [
        ("gina", "wrong"),
        ("nobody", "x"),
        ("twin", "a"),
        ("trio", "a"),
    ] {
        let refused = ldap.authenticate(name, password).await;
        assert!(
            matches!(refused, Err(DirectoryError::Refused)),
            "{name}: {refused:?}"
        );
    }
    let missing = ldap.authenticate("ghost", "ghost-pw").await;
    assert!(
        matches!(missing, Err(DirectoryError::Unavailable(_))),
        "no subject: {missing:?}"
    );
}

#[tokio::test]
async fn names_are_escaped_and_the_search_account_is_needed() {
    let served = directory().serve().await;
    let settings = settings(&served.url);
    let ldap = LdapDirectory::new(&settings, Some("search-pw"));
    let injected = ldap.authenticate("*)(uid=*", "x").await;
    assert!(
        matches!(injected, Err(DirectoryError::Refused)),
        "{injected:?}"
    );
    let searched = format!("{:?}", served.searches.lock().expect("searches").last());
    assert!(
        searched.contains(r"*)(uid=*"),
        "the name is one value: {searched}"
    );
    assert!(!searched.contains("Or"), "{searched}");
    let wrong = LdapDirectory::new(&settings, Some("not-it"));
    let refused = wrong.authenticate("gina", "gina-pw").await;
    assert!(
        matches!(refused, Err(DirectoryError::Unavailable(_))),
        "{refused:?}"
    );
    let without = LdapDirectory::new(&settings, None);
    let refused = without.authenticate("gina", "gina-pw").await;
    assert!(
        matches!(refused, Err(DirectoryError::Unavailable(_))),
        "{refused:?}"
    );
    let unreachable = LdapSettings {
        url: "ldap://127.0.0.1:1".to_owned(),
        ..settings.clone()
    };
    let down = LdapDirectory::new(&unreachable, Some("search-pw"))
        .authenticate("gina", "gina-pw")
        .await;
    assert!(
        matches!(down, Err(DirectoryError::Unavailable(_))),
        "{down:?}"
    );
}

#[tokio::test]
async fn entries_need_a_name_and_the_allowed_group() {
    let served = directory().serve().await;
    let mut settings = settings(&served.url);
    settings.user_filter = "(|(uid={username})(cn={username}))".to_owned();
    let ldap = LdapDirectory::new(&settings, Some("search-pw"));
    let nameless = ldap.authenticate("nameless", "n").await;
    assert!(
        matches!(nameless, Err(DirectoryError::Unavailable(_))),
        "no uid: {nameless:?}"
    );
    settings.allowed_group = "CN=media,ou=groups,dc=example".to_owned();
    let ldap = LdapDirectory::new(&settings, Some("search-pw"));
    assert!(
        ldap.authenticate("gina", "gina-pw").await.is_ok(),
        "a member (any case)"
    );
    settings.allowed_group = "cn=admins,ou=groups,dc=example".to_owned();
    let ldap = LdapDirectory::new(&settings, Some("search-pw"));
    let outsider = ldap.authenticate("gina", "gina-pw").await;
    assert!(
        matches!(outsider, Err(DirectoryError::Refused)),
        "{outsider:?}"
    );
}
