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
    let hash = PasswordHash::create_with("hunter2", b"0123456789abcdef", 1000);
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
fn default_hash_has_jellyfin_parameters() {
    let hash = PasswordHash::create("correct horse");
    assert_eq!(hash.salt.len(), 16);
    assert!(hash.salt.iter().all(|byte| *byte != 0));
    assert_eq!(hash.hash.len(), 64);
    assert!(!hash.needs_rehash());
    assert!(hash.verify("correct horse").unwrap());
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
    let hash = PasswordHash::create_with("password", b"salt", 1);
    assert_eq!(
        hex::encode(&hash.hash[..16]),
        "867f70cf1ade02cff3752599a3a53dc4"
    );
}
