//! converter 测试（自 tests.rs 拆分，纯代码搬移）
#![cfg(test)]

use super::super::pdf::extract_pdf_text_from_base64;

#[test]
fn test_extract_pdf_text_from_simple_tj_pdf() {
    use base64::Engine as _;

    let pdf = "%PDF-1.4\n1 0 obj\n<<>>\nendobj\nstream\nBT /F1 14 Tf 10 20 Td (hvoyabcd) Tj ET\nendstream\n%%EOF";
    let data = base64::engine::general_purpose::STANDARD.encode(pdf);

    assert_eq!(
        extract_pdf_text_from_base64(&data),
        Some("hvoyabcd".to_string())
    );
}

#[test]
fn test_extract_pdf_text_non_ascii_no_panic() {
    use base64::Engine as _;

    // 回归：'(' 字面量串内含多字节 UTF-8，lookahead 切片旧实现按字符串字节
    // 切片可能落在字符中间 panic，新实现按字节数组匹配 ASCII，应安全
    let pdf = "stream\nBT (你好世界测试内容) Tj ET\nendstream";
    let data = base64::engine::general_purpose::STANDARD.encode(pdf);
    // 不校验具体返回值，只要求不 panic
    let _ = extract_pdf_text_from_base64(&data);
}

fn pdf_text(pdf: &str) -> Option<String> {
    use base64::Engine as _;
    extract_pdf_text_from_base64(&base64::engine::general_purpose::STANDARD.encode(pdf))
}

#[test]
fn test_extract_pdf_text_filter_null_is_uncompressed() {
    // `/Filter null` 等价于未设置过滤器，正文应可提取
    let pdf = "%PDF-1.4\n1 0 obj\n<< /Length 13 /Filter null >>\nstream\nBT (OK) Tj ET\nendstream\nendobj\n%%EOF";
    assert_eq!(pdf_text(pdf), Some("OK".to_string()));
}

#[test]
fn test_extract_pdf_text_real_filter_is_still_skipped() {
    let pdf = "%PDF-1.4\n1 0 obj\n<< /Length 13 /Filter /FlateDecode >>\nstream\nBT (OK) Tj ET\nendstream\nendobj\n%%EOF";
    assert_eq!(pdf_text(pdf), None);
    let pdf = "%PDF-1.4\n1 0 obj\n<< /Length 13 /Filter [/FlateDecode] >>\nstream\nBT (OK) Tj ET\nendstream\nendobj\n%%EOF";
    assert_eq!(pdf_text(pdf), None);
}

#[test]
fn test_extract_pdf_text_indirect_length_ignores_endstream_in_literal() {
    // 间接长度的对象编号不能当作字节数，字面量内的 endstream 不是流终止符
    let pdf = "%PDF-1.4\n1 0 obj\n<< /Length 7 0 R >>\nstream\nBT /F1 12 Tf (before endstream after) Tj ET\nendstream\nendobj\n7 0 obj\n44\nendobj\n%%EOF";
    assert_eq!(pdf_text(pdf), Some("before endstream after".to_string()));

    let pdf = "%PDF-1.4\n1 0 obj\n<< /Length 2 0 R >>\nstream\nBT (before\nendstream\nafter) Tj ET\nendstream\nendobj\n2 0 obj\n40\nendobj\n%%EOF";
    assert_eq!(pdf_text(pdf), Some("before\nendstream\nafter".to_string()));
}

#[test]
fn test_extract_pdf_text_indirect_length_multiple_streams() {
    let pdf = "%PDF-1.4\n1 0 obj\n<< /Length 5 0 R >>\nstream\nBT (one) Tj ET\nendstream\nendobj\n2 0 obj\n<< /Length 6 0 R >>\nstream\nBT (two) Tj ET\nendstream\nendobj\n%%EOF";
    assert_eq!(pdf_text(pdf), Some("one\ntwo".to_string()));
}

#[test]
fn test_extract_pdf_text_unterminated_literal_stops_without_byte_fallback() {
    // 间接长度的文本流含未闭合字面量：边界无法确认，停止提取并保留此前已提取的文本，
    // 不回退字节查找（否则多个坏流会让累计扫描量平方增长）
    let good = "1 0 obj\n<< /Length 9 0 R >>\nstream\nBT (kept) Tj ET\nendstream\nendobj\n";
    let bad = "2 0 obj\n<< /Length 9 0 R >>\nstream\nBT (broken Tj ET\nendstream\nendobj\n";
    let pdf = format!("%PDF-1.4\n{good}{}%%EOF", bad.repeat(2000));
    assert_eq!(pdf_text(&pdf), Some("kept".to_string()));
}
