// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! PKCE 生成单测。

use super::super::pkce::{base64url, code_challenge, generate_pkce};

#[test]
fn verifier_length_within_rfc7636_range() {
    let pair = generate_pkce();
    let len = pair.verifier.chars().count();
    assert!(
        (43..=128).contains(&len),
        "verifier 长度应在 43–128 之间，实际 {len}"
    );
}

#[test]
fn challenge_matches_independent_sha256() {
    use base64::Engine;
    use sha2::{Digest, Sha256};

    let pair = generate_pkce();
    let expected = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(pair.verifier.as_bytes()));
    assert_eq!(pair.challenge, expected);
    assert_eq!(pair.challenge, code_challenge(&pair.verifier));
}

#[test]
fn consecutive_verifiers_differ() {
    let a = generate_pkce();
    let b = generate_pkce();
    assert_ne!(a.verifier, b.verifier);
    assert_ne!(a.state, b.state);
}

#[test]
fn base64url_has_no_padding() {
    let encoded = base64url(&[0u8; 32]);
    assert!(!encoded.contains('='));
    assert!(!encoded.contains('+'));
    assert!(!encoded.contains('/'));
}
