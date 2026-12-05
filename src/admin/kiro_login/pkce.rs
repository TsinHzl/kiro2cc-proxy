// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! PKCE 生成：verifier / challenge / state。
//!
//! 未引入 CSPRNG crate，改为拼接多个 `Uuid::new_v4()` 的 16 字节得到 32 字节熵
//! （verifier 要求 43–128 字符的 base64url，32 字节编码后为 43 字符）。

use base64::Engine;
use sha2::{Digest, Sha256};

/// PKCE 三元组（Debug 脱敏，避免 verifier / state 落入日志）
#[derive(Clone)]
pub(crate) struct PkcePair {
    /// 授权码校验串（base64url，无 padding，43 字符）
    pub(crate) verifier: String,
    /// verifier 的 SHA-256 摘要（base64url，无 padding）
    pub(crate) challenge: String,
    /// CSRF 防护用的随机 state
    pub(crate) state: String,
}

impl std::fmt::Debug for PkcePair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PkcePair")
            .field("verifier", &"[REDACTED]")
            .field("challenge", &self.challenge)
            .field("state", &"[REDACTED]")
            .finish()
    }
}

/// base64url 无 padding 编码
pub(crate) fn base64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// verifier 的 SHA-256 摘要，base64url 编码
pub(crate) fn code_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    base64url(&digest)
}

/// 拼接两个 UUID v4 的 16 字节得到 32 字节随机量
fn random_32_bytes() -> [u8; 32] {
    let mut out = [0u8; 32];
    out[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    out[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    out
}

/// 生成一组 PKCE 参数
pub(crate) fn generate_pkce() -> PkcePair {
    let verifier = base64url(&random_32_bytes());
    let challenge = code_challenge(&verifier);
    let state = base64url(uuid::Uuid::new_v4().as_bytes());
    PkcePair {
        verifier,
        challenge,
        state,
    }
}
