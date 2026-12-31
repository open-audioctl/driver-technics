//! RFC 2617 MD5 HTTP Digest challenge parsing and header construction for Panasonic SDM.

use std::fmt::Write as _;

use openssl::hash::{MessageDigest, hash};

use crate::firmware::FirmwareError;

/// Parse `realm` and `nonce` from a `WWW-Authenticate: Digest ...` header.
///
/// # Errors
///
/// Returns [`FirmwareError::Protocol`] if either parameter is absent.
pub fn parse_digest_challenge(header: &str) -> Result<(String, String), FirmwareError> {
    let extract = |key: &str| -> Option<String> {
        let needle = format!("{key}=\"");
        let start = header.find(&needle)? + needle.len();
        let end = header[start..].find('"')?;
        Some(header[start..start + end].to_owned())
    };
    let realm = extract("realm")
        .ok_or_else(|| FirmwareError::Protocol("digest challenge missing realm".to_owned()))?;
    let nonce = extract("nonce")
        .ok_or_else(|| FirmwareError::Protocol("digest challenge missing nonce".to_owned()))?;
    Ok((realm, nonce))
}

/// Encode bytes as lowercase hex.
#[must_use]
pub fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Compute lowercase hex MD5 digest.
///
/// # Errors
///
/// Returns [`FirmwareError::Protocol`] on crypto failure.
pub fn md5_hex(data: &[u8]) -> Result<String, FirmwareError> {
    let d = hash(MessageDigest::md5(), data)
        .map_err(|e| FirmwareError::Protocol(format!("MD5 failed: {e}")))?;
    Ok(hex_lower(&d))
}

/// Compute an RFC 2617 MD5 HTTP Digest `Authorization` header (no `qop`, matching Panasonic SDM).
///
/// # Errors
///
/// Returns [`FirmwareError::Protocol`] if OpenSSL MD5 fails.
pub fn build_digest_header(
    username: &str,
    password: &str,
    realm: &str,
    nonce: &str,
    method: &str,
    uri: &str,
) -> Result<String, FirmwareError> {
    let ha1 = md5_hex(format!("{username}:{realm}:{password}").as_bytes())?;
    let ha2 = md5_hex(format!("{method}:{uri}").as_bytes())?;
    let resp = md5_hex(format!("{ha1}:{nonce}:{ha2}").as_bytes())?;
    Ok(format!(
        "Digest username=\"{username}\", realm=\"{realm}\", nonce=\"{nonce}\", uri=\"{uri}\", response=\"{resp}\""
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_rfc2617_digest_challenge_and_header() {
        let (realm, nonce) =
            parse_digest_challenge(r#"Digest realm="SDM", nonce="0123456789abcdef""#)
                .expect("challenge");
        assert_eq!(realm, "SDM");
        assert_eq!(nonce, "0123456789abcdef");

        let hdr = build_digest_header("user", "pass", &realm, &nonce, "GET", "/pinfo/EAH-AZ100/")
            .expect("digest");
        assert!(hdr.starts_with("Digest username=\"user\", realm=\"SDM\""));
    }
}
