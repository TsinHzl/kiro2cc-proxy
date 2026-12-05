// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 门户 URL 拼装与回调 URL 解析单测。

use super::super::KiroLoginError;
use super::super::social::{build_portal_url, parse_callback_url};

#[test]
fn portal_url_has_expected_prefix_and_query_order() {
    let url = build_portal_url("CH", "ST", "http://127.0.0.1:3128");
    assert!(url.starts_with("https://app.kiro.dev/signin?"));
    let query = url.split_once('?').unwrap().1;
    let keys: Vec<&str> = query
        .split('&')
        .filter_map(|pair| pair.split_once('=').map(|(k, _)| k))
        .collect();
    assert_eq!(
        keys,
        vec![
            "code_challenge",
            "code_challenge_method",
            "redirect_from",
            "redirect_uri",
            "state"
        ]
    );
    assert!(query.contains("code_challenge_method=S256"));
    assert!(query.contains("redirect_from=KiroIDE"));
    // redirect_uri 必须编码
    assert!(query.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A3128"));
}

#[test]
fn parse_valid_callback() {
    let params =
        parse_callback_url("http://127.0.0.1:3128/oauth/callback?code=C1&state=S1").unwrap();
    assert_eq!(params.code, "C1");
    assert_eq!(params.state, "S1");
    assert_eq!(params.path, "/oauth/callback");
    assert_eq!(params.login_option, None);
}

#[test]
fn parse_callback_with_login_option() {
    let params = parse_callback_url(
        "http://127.0.0.1:3128/oauth/callback?code=C&state=S&login_option=github",
    )
    .unwrap();
    assert_eq!(params.login_option.as_deref(), Some("github"));
}

#[test]
fn parse_signin_callback_path_is_accepted() {
    let params =
        parse_callback_url("http://127.0.0.1:3128/signin/callback?code=C&state=S").unwrap();
    assert_eq!(params.path, "/signin/callback");
}

#[test]
fn parse_rejects_unknown_path() {
    let err = parse_callback_url("http://127.0.0.1:3128/other?code=C&state=S").unwrap_err();
    assert!(matches!(err, KiroLoginError::Invalid(_)));
}

#[test]
fn parse_rejects_missing_code() {
    let err = parse_callback_url("http://127.0.0.1:3128/oauth/callback?state=S").unwrap_err();
    assert!(matches!(err, KiroLoginError::Invalid(msg) if msg.contains("缺少 code")));
}

#[test]
fn parse_rejects_error_param() {
    let err =
        parse_callback_url("http://127.0.0.1:3128/oauth/callback?error=access_denied&state=S")
            .unwrap_err();
    assert!(matches!(err, KiroLoginError::Invalid(msg) if msg.contains("access_denied")));
}

#[test]
fn parse_rejects_empty_input() {
    assert!(matches!(
        parse_callback_url("   "),
        Err(KiroLoginError::Invalid(_))
    ));
    assert!(matches!(
        parse_callback_url("not-a-url"),
        Err(KiroLoginError::Invalid(_))
    ));
}

#[test]
fn parse_decodes_url_encoded_values() {
    let params =
        parse_callback_url("http://127.0.0.1:3128/oauth/callback?code=a%2Bb%20c&state=s%2F1")
            .unwrap();
    assert_eq!(params.code, "a+b c");
    assert_eq!(params.state, "s/1");
}
