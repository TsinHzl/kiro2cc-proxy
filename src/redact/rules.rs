//! 内置脱敏规则：正则 + 可选校验函数；分「机密」「个人信息」两类开关。
//! 边界一律用 ASCII 的 `(?-u:\b)`，保证中文紧邻的值也能命中。

use regex::Regex;

use super::Scope;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Category {
    Secret,
    Personal,
}

pub(super) struct Rule {
    kind: &'static str,
    category: Category,
    re: Regex,
    group: usize,
    check: Option<fn(&str) -> bool>,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Hit {
    pub start: usize,
    pub end: usize,
    pub kind: &'static str,
}

fn rule(
    kind: &'static str,
    category: Category,
    pattern: &str,
    group: usize,
    check: Option<fn(&str) -> bool>,
) -> Result<Rule, regex::Error> {
    Ok(Rule {
        kind,
        category,
        re: Regex::new(pattern)?,
        group,
        check,
    })
}

const PRIVATE_KEY: &str =
    r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]+?-----END [A-Z ]*PRIVATE KEY-----";
const API_KEY: &str = r"(?-u:\b)(?:sk-[A-Za-z0-9_\-]{20,}|gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{50,}|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_\-]{35}|xox[abprs]-[A-Za-z0-9\-]{10,}|hf_[A-Za-z0-9]{30,})";
const JWT: &str = r"(?-u:\b)eyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}";
const BEARER: &str = r"(?i)(?-u:\b)bearer[ \t]+([A-Za-z0-9\-._~+/]{20,}=*)";
const SECRET: &str = r#"(?i)(?-u:\b)[a-z0-9_\-]*(?:password|passwd|pwd|secret|token|api[_\-]?key)[a-z0-9_\-]*["']?[ \t]*[:=][ \t]*["']?([^\s"',;]{8,})"#;
const URL_PASSWORD: &str = r"://[^\s:/@]+:([^\s@/]{3,})@";
const EMAIL: &str =
    r"(?-u:\b)[A-Za-z0-9._%+\-]+@[A-Za-z0-9\-]+(?:\.[A-Za-z0-9\-]+)*\.[A-Za-z]{2,}(?-u:\b)";
const ID_CARD: &str = r"(?-u:\b)[1-9][0-9]{5}(?:19|20)[0-9]{2}(?:0[1-9]|1[0-2])(?:0[1-9]|[12][0-9]|3[01])[0-9]{3}[0-9Xx](?-u:\b)";
const BANK_CARD: &str = r"(?-u:\b)[0-9]{15,19}(?-u:\b)";

pub(super) fn builtin() -> Result<Vec<Rule>, regex::Error> {
    use Category::{Personal, Secret};
    Ok(vec![
        rule("PRIVATE_KEY", Secret, PRIVATE_KEY, 0, None)?,
        rule("API_KEY", Secret, API_KEY, 0, None)?,
        rule("TOKEN", Secret, JWT, 0, None)?,
        rule("TOKEN", Secret, BEARER, 1, None)?,
        rule("SECRET", Secret, SECRET, 1, Some(looks_like_secret))?,
        rule("PASSWORD", Secret, URL_PASSWORD, 1, Some(not_placeholder))?,
        rule("EMAIL", Personal, EMAIL, 0, Some(real_email))?,
        rule("ID_CARD", Personal, ID_CARD, 0, Some(chinese_id))?,
        rule("BANK_CARD", Personal, BANK_CARD, 0, Some(luhn))?,
    ])
}

pub(super) fn find(rules: &[Rule], text: &str, scope: Scope) -> Vec<Hit> {
    let mut hits = Vec::new();
    for rule in rules {
        let on = match rule.category {
            Category::Secret => scope.secrets,
            Category::Personal => scope.personal,
        };
        if !on {
            continue;
        }
        for caps in rule.re.captures_iter(text) {
            let Some(m) = caps.get(rule.group) else {
                continue;
            };
            if rule.check.is_some_and(|f| !f(m.as_str())) {
                continue;
            }
            hits.push(Hit {
                start: m.start(),
                end: m.end(),
                kind: rule.kind,
            });
        }
    }
    hits
}

fn not_placeholder(v: &str) -> bool {
    !v.starts_with("{{")
}

/// 赋值右侧必须含数字或符号，且不含代码特征字符，避免把 `token = mgr.refresh()` 当机密。
fn looks_like_secret(v: &str) -> bool {
    !v.contains(['(', ')', '{', '}', '<', '>', '$'])
        && v.bytes()
            .any(|b| b.is_ascii_digit() || b"!@#%^&*+~".contains(&b))
}

fn real_email(v: &str) -> bool {
    let domain = v.rsplit('@').next().unwrap_or("").to_ascii_lowercase();
    domain.split('.').next() != Some("example") && !v.eq_ignore_ascii_case("noreply@anthropic.com")
}

fn luhn(v: &str) -> bool {
    let sum: u32 = v
        .bytes()
        .rev()
        .enumerate()
        .map(|(i, b)| {
            let d = u32::from(b - b'0');
            if i % 2 == 1 {
                if d * 2 > 9 { d * 2 - 9 } else { d * 2 }
            } else {
                d
            }
        })
        .sum();
    sum.is_multiple_of(10)
}

fn chinese_id(v: &str) -> bool {
    const WEIGHTS: [u32; 17] = [7, 9, 10, 5, 8, 4, 2, 1, 6, 3, 7, 9, 10, 5, 8, 4, 2];
    const CHECK: &[u8; 11] = b"10X98765432";
    let b = v.as_bytes();
    if b.len() != 18 {
        return false;
    }
    let sum: u32 = b[..17]
        .iter()
        .zip(WEIGHTS)
        .map(|(c, w)| u32::from(c - b'0') * w)
        .sum();
    CHECK[(sum % 11) as usize] == b[17].to_ascii_uppercase()
}
