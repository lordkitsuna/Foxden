use super::*;

const HASH: &str = "62FBA410AFCA5B4475F35137AB2E8596B127E4D927BA23F6CC05C067E897042D";

/// Jellyfin `PasswordHashTests.ToString_Roundtrip_Success`.
#[test]
fn round_trips() {
    for text in [
        "$PBKDF2".to_owned(),
        format!("$PBKDF2${HASH}"),
        format!("$PBKDF2$69F420${HASH}"),
        format!("$PBKDF2$iterations=1000${HASH}"),
        format!("$PBKDF2$iterations=1000,m=120${HASH}"),
        format!("$PBKDF2$iterations=1000,m=120$69F420${HASH}"),
        "$PBKDF2$iterations=1000,m=120".to_owned(),
    ] {
        assert_eq!(PasswordHash::parse(&text).unwrap().to_string(), text);
    }
}

/// Jellyfin `PasswordHashTests.Parse_InvalidString_ThrowsFormatException`.
#[test]
fn rejects_invalid_strings() {
    for text in [
        "$".to_owned(),
        "$$".to_owned(),
        "PBKDF2$".to_owned(),
        format!("$PBKDF2$${HASH}"),
        format!("$PBKDF2$iterations=1000$${HASH}"),
        "$PBKDF2$iterations=1000$69F420$".to_owned(),
        format!("$PBKDF2$=${HASH}"),
        format!("$PBKDF2$=1000${HASH}"),
        format!("$PBKDF2$iterations=${HASH}"),
        format!("$PBKDF2$iterations=1000${HASH}$"),
        format!("$PBKDF2$iterations=1000$69F420${HASH}$"),
        format!("$PBKDF2$iterations=1000$69F420${HASH}$anotherone"),
        format!("$PBKDF2$iterations=1000$invalidstalt${HASH}"),
        "$PBKDF2$iterations=1000$69F420$invalid hash".to_owned(),
        "$PBKDF2$69F420$".to_owned(),
    ] {
        assert!(PasswordHash::parse(&text).is_err(), "{text}");
    }
}

#[test]
fn parses_parts() {
    let hash =
        PasswordHash::parse(&format!("$PBKDF2-SHA512$iterations=1000$69f420${HASH}")).unwrap();
    assert_eq!(hash.id, "PBKDF2-SHA512");
    assert_eq!(
        hash.parameters,
        [("iterations".to_owned(), "1000".to_owned())]
    );
    assert_eq!(hash.salt, [0x69, 0xf4, 0x20], "lower-case hex is accepted");
    assert_eq!(hash.hash.len(), 32);
}

#[test]
fn created_hashes_verify() {
    let hash = PasswordHash::create_pbkdf2_sha512("hunter2", b"0123456789abcdef", 1000);
    assert!(hash.verify("hunter2").unwrap());
    assert!(!hash.verify("hunter3").unwrap());
    let text = hash.to_string();
    assert!(text.starts_with("$PBKDF2-SHA512$iterations=1000$30313233"));
    assert!(
        PasswordHash::parse(&text)
            .unwrap()
            .verify("hunter2")
            .unwrap()
    );
    assert!(hash.needs_rehash(), "1000 iterations is below the default");
}

#[test]
fn new_hashes_are_argon2id() {
    let hash = PasswordHash::create("correct horse");
    assert_eq!(hash.id, "ARGON2ID");
    assert_eq!(hash.salt.len(), 16);
    assert_eq!(hash.hash.len(), 32);
    assert!(!hash.needs_rehash());
    assert!(hash.verify("correct horse").unwrap());
    assert!(!hash.verify("correct horsf").unwrap());
    let text = hash.to_string();
    assert!(text.starts_with("$ARGON2ID$m=19456,t=2,p=1$"), "{text}");
    let parsed = PasswordHash::parse(&text).unwrap();
    assert!(parsed.verify("correct horse").unwrap(), "round trip");
}

#[test]
fn jellyfin_default_hashes_are_rehashed() {
    let jellyfin = PasswordHash::create_pbkdf2_sha512("pw", b"0123456789abcdef", 210_000);
    assert!(
        jellyfin.verify("pw").unwrap(),
        "imported hashes still verify"
    );
    assert!(jellyfin.needs_rehash(), "and move to Argon2id on login");
    let weaker = PasswordHash {
        parameters: vec![
            ("m".to_owned(), "8192".to_owned()),
            ("t".to_owned(), "2".to_owned()),
            ("p".to_owned(), "1".to_owned()),
        ],
        ..PasswordHash::create("pw")
    };
    assert!(weaker.needs_rehash(), "other Argon2id costs");
}

/// The costs come from the stored string: a hash computed directly with
/// them verifies; missing costs are an error.
#[test]
fn argon2id_parameters_are_read_from_the_string() {
    let text = "$ARGON2ID$m=8,t=1,p=1$73616c7473616c74$00";
    let mut parsed = PasswordHash::parse(text).unwrap();
    let mut out = vec![0_u8; 32];
    argon2::Argon2::new(
        argon2::Algorithm::Argon2id,
        argon2::Version::V0x13,
        argon2::Params::new(8, 1, 1, Some(32)).unwrap(),
    )
    .hash_password_into(b"pw", b"saltsalt", &mut out)
    .unwrap();
    parsed.hash = out;
    assert!(parsed.verify("pw").unwrap());
    let broken = PasswordHash {
        parameters: vec![("m".to_owned(), "8".to_owned())],
        ..parsed
    };
    assert!(broken.verify("pw").is_err(), "missing t and p");
}

#[test]
fn legacy_sha1_hashes_verify() {
    let mut out = vec![0_u8; 32];
    pbkdf2_hmac::<Sha1>(b"secret", b"salt", 1000, &mut out);
    let legacy = PasswordHash {
        id: "PBKDF2".to_owned(),
        parameters: vec![("iterations".to_owned(), "1000".to_owned())],
        salt: b"salt".to_vec(),
        hash: out,
    };
    assert!(legacy.verify("secret").unwrap());
    assert!(legacy.needs_rehash());
    let unknown = PasswordHash {
        id: "SHA1".to_owned(),
        ..legacy
    };
    assert!(matches!(
        unknown.verify("secret"),
        Err(PasswordHashError::UnsupportedMethod(_))
    ));
}

/// A known PBKDF2-HMAC-SHA512 vector (RFC 6070 style inputs, SHA-512 output
/// as commonly published): "password"/"salt", 1 iteration.
#[test]
fn matches_a_known_vector() {
    let hash = PasswordHash::create_pbkdf2_sha512("password", b"salt", 1);
    assert_eq!(
        hex::encode(&hash.hash[..16]),
        "867f70cf1ade02cff3752599a3a53dc4"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hashing_runs_a_bounded_number_at_once() {
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;

    // Other tests may hash meanwhile: they only take permits away.
    let limit = super::hashing_limit();
    let running = Arc::new(AtomicUsize::new(0));
    let most = Arc::new(AtomicUsize::new(0));
    let mut tasks = Vec::new();
    for _ in 0..limit * 3 {
        let running = Arc::clone(&running);
        let most = Arc::clone(&most);
        tasks.push(tokio::spawn(super::off_thread(move || {
            let now = running.fetch_add(1, Ordering::SeqCst) + 1;
            most.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(20));
            running.fetch_sub(1, Ordering::SeqCst);
        })));
    }
    for task in tasks {
        task.await.expect("joined").expect("ran");
    }
    let most = most.load(Ordering::SeqCst);
    assert!(most <= limit, "{most} at once, {limit} allowed");
    assert!(most > 1, "they do run side by side");
}
