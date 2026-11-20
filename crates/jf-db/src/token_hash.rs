//! `token_hash`: how device tokens are stored (M1 review, D).

use sha2::Digest;
use sha2::Sha256;

/// SHA-256 of a device token's UTF-8 bytes (the `devices.token_hash`
/// column; migration 0008 computes the same for existing rows).
#[must_use]
pub fn token_hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_vector() {
        let hash = token_hash("abc");
        assert_eq!(
            hash[..4],
            [0xba, 0x78, 0x16, 0xbf],
            "SHA-256 of \"abc\" starts ba7816bf"
        );
    }
}
