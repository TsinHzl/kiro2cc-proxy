// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! PDF 文本提取（未压缩 Tj/TJ 文本对象）
//!
//! 单向识别未压缩的文本操作符。限制文档扫描量及单个字面量的内存占用。

use base64::Engine;

const MAX_PDF_LITERAL_BYTES: usize = 64 * 1024;
const MAX_PDF_SCAN_BYTES: usize = 16 * 1024 * 1024;

/// 提取简单文本型 PDF 中的文本。覆盖 hvoy 与常见探针使用的未压缩 Tj/TJ 文本对象。
pub(super) fn extract_pdf_text_from_base64(data: &str) -> Option<String> {
    // Check before decoding or scanning a potentially large data URL.
    if data.len() > MAX_PDF_SCAN_BYTES.div_ceil(3) * 4 + 1024 {
        return None;
    }
    let data = data
        .rsplit_once(',')
        .map(|(_, tail)| tail)
        .unwrap_or(data)
        .trim();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    extract_pdf_text_from_bytes(&bytes)
}

fn extract_pdf_text_from_bytes(bytes: &[u8]) -> Option<String> {
    if bytes.len() > MAX_PDF_SCAN_BYTES {
        return None;
    }

    let mut texts = String::new();
    let mut bare_content = ContentState::default();
    let mut document = bytes.trim_ascii_start().starts_with(b"%PDF-");
    let mut depth = 0usize;
    let mut length = None;
    let mut skip_stream = false;
    let mut previous: &[u8] = b"";
    let mut i = 0;
    while let Some(token) = next_pdf_token(bytes, &mut i) {
        let word = token.word();
        match word {
            b"<<" => {
                if depth == 0 {
                    length = None;
                    skip_stream = false;
                }
                depth += 1;
            }
            b">>" => depth = depth.saturating_sub(1),
            b"/Image" if depth == 1 && previous == b"/Subtype" => skip_stream = true,
            // `/Filter null` 等价于未设置过滤器，流内容仍是未压缩文本
            value if depth == 1 && previous == b"/Filter" => {
                skip_stream |= value != b"null";
            }
            value if depth == 1 && previous == b"/Length" => {
                // `/Length 7 0 R` 的 7 是对象编号而非字节数，按间接长度处理
                let mut peek = i;
                let indirect = matches!(next_pdf_token(bytes, &mut peek), Some(PdfToken::Word(w)) if w.iter().all(u8::is_ascii_digit))
                    && matches!(next_pdf_token(bytes, &mut peek), Some(PdfToken::Word(b"R")));
                length = if indirect {
                    None
                } else {
                    std::str::from_utf8(value)
                        .ok()
                        .and_then(|s| s.parse::<usize>().ok())
                };
            }
            b"endobj" => {
                length = None;
                skip_stream = false;
            }
            b"stream" if depth == 0 => {
                if !document {
                    texts.clear();
                    document = true;
                }
                let data = &bytes[i..];
                let data = data
                    .strip_prefix(b"\r\n")
                    .or_else(|| data.strip_prefix(b"\n"))
                    .or_else(|| data.strip_prefix(b"\r"))
                    .unwrap_or(data);
                let Some(end) = stream_end(data, length, skip_stream) else {
                    break;
                };
                if !skip_stream {
                    let mut content = ContentState::default();
                    let mut pos = 0;
                    while let Some(token) = next_pdf_token(&data[..end], &mut pos) {
                        content.consume(token, &data[..end], &mut pos, &mut texts);
                    }
                }
                i = bytes.len() - data.len() + end + b"endstream".len();
            }
            _ => {}
        }
        previous = word;
        if !document {
            bare_content.consume(token, bytes, &mut i, &mut texts);
        }
    }
    (!texts.is_empty()).then_some(texts)
}

// A direct /Length takes precedence over marker-like pixel or string data.
// Indirect lengths need an endstream fallback: text streams are tokenized so that an
// `endstream` inside a literal string is not taken as the terminator (no byte-search
// fallback if tokenizing fails, to keep total work linear), while skipped
// (binary/filtered) streams use a delimiter-bounded byte search.
fn stream_end(data: &[u8], length: Option<usize>, skipped: bool) -> Option<usize> {
    const END: &[u8] = b"endstream";
    if let Some(length) = length
        && let Some(tail) = data.get(length..)
    {
        let suffix = tail
            .strip_prefix(b"\r\n")
            .or_else(|| tail.strip_prefix(b"\n"))
            .or_else(|| tail.strip_prefix(b"\r"))
            .unwrap_or(tail);
        if suffix
            .strip_prefix(END)
            .is_some_and(|rest| rest.first().is_none_or(|&b| pdf_boundary(b)))
        {
            return Some(data.len() - suffix.len());
        }
    }
    if skipped {
        find_delimited_end(data, END)
    } else {
        // 词法扫描失败（如未闭合的字面量）时不再回退字节查找：失败的扫描会读到文档末尾，
        // 回退后游标只前进到当前流末尾，多个坏流会使累计扫描量平方增长。边界无法确认就停止提取。
        find_text_stream_end(data)
    }
}

/// 按 PDF 词法扫描未压缩文本流，跳过字面量字符串、注释与内联图像，返回 `endstream` 的偏移。
fn find_text_stream_end(data: &[u8]) -> Option<usize> {
    const END: &[u8] = b"endstream";
    let mut cursor = 0;
    while let Some(token) = next_pdf_token(data, &mut cursor) {
        match token.word() {
            END => return Some(cursor - END.len()),
            b"BI" => skip_inline_image(data, &mut cursor),
            _ => {}
        }
    }
    None
}

fn find_delimited_end(data: &[u8], marker: &[u8]) -> Option<usize> {
    data.windows(marker.len())
        .enumerate()
        .find_map(|(start, window)| {
            (window == marker
                && (start == 0 || pdf_space(data[start - 1]))
                && data
                    .get(start + marker.len())
                    .is_none_or(|&b| pdf_boundary(b)))
            .then_some(start)
        })
}

#[derive(Default)]
struct ContentState {
    pending: String,
    array: bool,
    array_closed: bool,
}

impl ContentState {
    fn consume(
        &mut self,
        token: PdfToken<'_>,
        bytes: &[u8],
        cursor: &mut usize,
        texts: &mut String,
    ) {
        match token {
            PdfToken::Literal(raw) => {
                if !self.array {
                    self.pending.clear();
                }
                self.array_closed = false;
                if let Some(raw) = raw {
                    append_text(&mut self.pending, decode_pdf_bytes(&raw).trim());
                }
            }
            PdfToken::Word(b"[") => {
                self.pending.clear();
                self.array = true;
                self.array_closed = false;
            }
            PdfToken::Word(b"]") => {
                self.array_closed = self.array;
                self.array = false;
            }
            PdfToken::Word(b"BI") => {
                skip_inline_image(bytes, cursor);
                *self = Self::default();
            }
            PdfToken::Word(operator) if !self.array => {
                if (self.array_closed && operator == b"TJ")
                    || (!self.array_closed && matches!(operator, b"Tj" | b"'" | b"\""))
                {
                    append_text(texts, &self.pending);
                }
                self.pending.clear();
                self.array_closed = false;
            }
            _ => {}
        }
    }
}

// Row boundaries in unfiltered images are byte-aligned, even for 1-bit masks.
// Use those dimensions before searching for EI, which may occur inside pixels.
fn skip_inline_image(bytes: &[u8], cursor: &mut usize) {
    let mut width = None;
    let mut height = None;
    let mut components = None;
    let mut bits = None;
    let mut filtered = false;
    let mut mask = false;
    let mut key: &[u8] = b"";
    while let Some(token) = next_pdf_token(bytes, cursor) {
        let word = token.word();
        if word == b"ID" {
            break;
        }
        let integer = || std::str::from_utf8(word).ok()?.parse::<usize>().ok();
        match key {
            b"/W" | b"/Width" => width = integer(),
            b"/H" | b"/Height" => height = integer(),
            b"/BPC" | b"/BitsPerComponent" => bits = integer(),
            b"/IM" | b"/ImageMask" => mask = word == b"true",
            b"/CS" | b"/ColorSpace" => {
                components = match word {
                    b"/G" | b"/DeviceGray" => Some(1),
                    b"/RGB" | b"/DeviceRGB" => Some(3),
                    b"/CMYK" | b"/DeviceCMYK" => Some(4),
                    _ => None,
                };
            }
            b"/F" | b"/Filter" => filtered = true,
            _ => {}
        }
        key = word;
    }
    if mask {
        components = Some(1);
        bits = Some(1);
    }

    let data = &bytes[*cursor..];
    let separator = if data.starts_with(b"\r\n") { 2 } else { 1 };
    let pixel_end = (|| {
        if filtered || !pdf_space(*data.first()?) {
            return None;
        }
        let row_bits = width?.checked_mul(components?)?.checked_mul(bits?)?;
        row_bits
            .div_ceil(8)
            .checked_mul(height?)?
            .checked_add(separator)
    })();
    let mut search = 0;
    if let Some(end) = pixel_end.filter(|&end| end < data.len()) {
        let suffix = &data[end..];
        let spaces = suffix.iter().take_while(|&&b| pdf_space(b)).count();
        let marker = &suffix[spaces..];
        if spaces > 0
            && marker
                .strip_prefix(b"EI")
                .is_some_and(|rest| rest.first().is_none_or(|&b| pdf_boundary(b)))
        {
            *cursor += end + spaces + 2;
            return;
        }
        search = end;
    }
    *cursor = find_delimited_end(&data[search..], b"EI")
        .map_or(bytes.len(), |pos| *cursor + search + pos + 2);
}

enum PdfToken<'a> {
    Word(&'a [u8]),
    Literal(Option<Vec<u8>>),
}

impl<'a> PdfToken<'a> {
    fn word(&self) -> &'a [u8] {
        match self {
            Self::Word(word) => word,
            Self::Literal(_) => b"",
        }
    }
}

fn next_pdf_token<'a>(bytes: &'a [u8], i: &mut usize) -> Option<PdfToken<'a>> {
    while let Some(&b) = bytes.get(*i) {
        let start = *i;
        *i += 1;
        match b {
            b if pdf_space(b) => continue,
            b'%' => {
                while *i < bytes.len() && !matches!(bytes[*i], b'\r' | b'\n') {
                    *i += 1;
                }
                continue;
            }
            b'(' => return Some(PdfToken::Literal(parse_pdf_literal_string(bytes, i))),
            b'<' | b'>' if bytes.get(*i) == Some(&b) => *i += 1,
            b'<' => {
                while *i < bytes.len() && bytes[*i] != b'>' {
                    *i += 1;
                }
                *i += usize::from(*i < bytes.len());
            }
            b if b == b'/' || !pdf_boundary(b) => {
                while *i < bytes.len() && !pdf_boundary(bytes[*i]) {
                    *i += 1;
                }
            }
            _ => {}
        }
        return Some(PdfToken::Word(&bytes[start..*i]));
    }
    None
}

fn append_text(output: &mut String, text: &str) {
    if !text.is_empty() {
        if !output.is_empty() {
            output.push('\n');
        }
        output.push_str(text);
    }
}

fn pdf_space(b: u8) -> bool {
    matches!(b, 0 | b'\t' | b'\n' | 0x0c | b'\r' | b' ')
}

fn pdf_boundary(b: u8) -> bool {
    pdf_space(b) || b"()<>[]{}/%".contains(&b)
}

/// 将 PDF 字面量字节按 UTF-16BE (BOM) → UTF-8 → Latin-1 顺序无损解码
fn decode_pdf_bytes(raw: &[u8]) -> String {
    if raw.len() >= 2 && raw[0] == 0xFE && raw[1] == 0xFF {
        let u16s: Vec<u16> = raw[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_be_bytes(pair))
            .collect();
        return String::from_utf16_lossy(&u16s);
    }
    if let Ok(s) = std::str::from_utf8(raw) {
        return s.to_string();
    }
    raw.iter().map(|&b| b as char).collect()
}

// cursor points just after '('. Even for oversized literals, consume through
// the matching ')' (or EOF) before returning to the token scanner.
fn parse_pdf_literal_string(bytes: &[u8], cursor: &mut usize) -> Option<Vec<u8>> {
    let start = *cursor;
    let limit = bytes.len();
    let mut out = Vec::new();
    let mut depth: usize = 1;
    let mut i = start;
    while i < limit {
        if i - start >= MAX_PDF_LITERAL_BYTES {
            // Once too long, only track nesting and escapes, without allocating.
            match bytes[i] {
                b'\\' => i += usize::from(i + 1 < limit),
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        *cursor = i + 1;
                        return None;
                    }
                }
                _ => {}
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'\\' => {
                i += 1;
                if i >= limit {
                    break;
                }
                match bytes[i] {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'b' => out.push(0x08),
                    b'f' => out.push(0x0C),
                    b'(' => out.push(b'('),
                    b')' => out.push(b')'),
                    b'\\' => out.push(b'\\'),
                    b'\r' => {
                        if i + 1 < limit && bytes[i + 1] == b'\n' {
                            i += 1;
                        }
                    }
                    b'\n' => {}
                    c if (b'0'..=b'7').contains(&c) => {
                        let mut val = (c - b'0') as u16;
                        for _ in 0..2 {
                            if i + 1 < limit && (b'0'..=b'7').contains(&bytes[i + 1]) {
                                i += 1;
                                val = val * 8 + (bytes[i] - b'0') as u16;
                            } else {
                                break;
                            }
                        }
                        out.push((val & 0xFF) as u8);
                    }
                    other => out.push(other),
                }
            }
            b'(' => {
                depth += 1;
                out.push(b'(');
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    *cursor = i + 1;
                    return Some(out);
                }
                out.push(b')');
            }
            other => out.push(other),
        }
        i += 1;
    }

    *cursor = limit;
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_comments_and_exact_text_operator_tokens() {
        let pdf = b"% comment (\r\n(OK) Tj (two) '%comment\r(three)\0\"\x0c[(four) -20 (five)]TJ/ignored (no) /Tj (no) Tjunk";
        assert_eq!(
            extract_pdf_text_from_bytes(pdf).as_deref(),
            Some("OK\ntwo\nthree\nfour\nfive")
        );
    }

    #[test]
    fn decodes_utf16_and_nested_and_escaped_parentheses() {
        let pdf = b"(\xfe\xff\x4f\x60\x59\x7d) Tj (a(b)\\(c\\)) Tj";
        assert_eq!(
            extract_pdf_text_from_bytes(pdf).as_deref(),
            Some("你好\na(b)(c)")
        );
    }

    #[test]
    fn image_xobject_preceding_page_content_does_not_capture_text() {
        use std::io::Write;

        let content = "q 20 0 0 20 0 0 cm /Im1 Do Q\nBT /F1 12 Tf 20 40 Td (OK) Tj ET";
        let page_stream = format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        );
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /XObject << /Im1 4 0 R >> /Font << /F1 5 0 R >> >> /Contents 6 0 R >>",
            "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 1 >>\nstream\n[\nendstream",
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
            &page_stream,
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            writeln!(pdf, "{} 0 obj\n{object}\nendobj", i + 1).unwrap();
        }
        let xref = pdf.len();
        let size = objects.len() + 1;
        writeln!(pdf, "xref\n0 {size}\n0000000000 65535 f ").unwrap();
        for offset in offsets {
            writeln!(pdf, "{offset:010} 00000 n ").unwrap();
        }
        writeln!(
            pdf,
            "trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF"
        )
        .unwrap();
        assert_eq!(extract_pdf_text_from_bytes(&pdf).as_deref(), Some("OK"));
    }

    #[test]
    fn skips_inline_image_bytes_before_text() {
        let pdf = b"stream\nBI /W 11 /H 1 /CS /G /BPC 8 ID (fake) Tj [ EI BT (OK) Tj ET\nendstream";
        assert_eq!(extract_pdf_text_from_bytes(pdf).as_deref(), Some("OK"));
    }

    #[test]
    fn inline_image_pixels_can_contain_an_ei_token_and_text_operator() {
        let pixels = format!("{:<24}", " EI (fake) Tj [");
        for dictionary in [
            "/W 24 /H 1 /CS /G /BPC 8",
            "/Width 8 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8",
            "/W 3 /H 2 /CS /CMYK /BPC 8",
            "/W 31 /H 6 /IM true",
        ] {
            let content = format!("BI {dictionary} ID\r\n{pixels} EI BT (OK) Tj ET");
            assert_eq!(
                extract_pdf_text_from_bytes(content.as_bytes()).as_deref(),
                Some("OK"),
                "{dictionary}"
            );
        }
    }

    #[test]
    fn image_stream_is_opaque_and_text_operands_stay_in_their_stream() {
        let image = b"(fake) Tj\nendstream\n(other) Tj";
        let pdf = format!(
            "<< /Subtype/Image /Length {} >>\nstream\n{}\nendstream\nendobj\n\
            stream\n(dangling)\nendstream\nstream\nTj [(unclosed)\nendstream\nstream\n(OK) Tj\nendstream",
            image.len(),
            std::str::from_utf8(image).unwrap()
        );
        assert_eq!(
            extract_pdf_text_from_bytes(pdf.as_bytes()).as_deref(),
            Some("OK")
        );
    }

    #[test]
    fn oversized_literals_resume_at_their_end_and_document_work_is_bounded() {
        let mut pdf = vec![b'('; MAX_PDF_LITERAL_BYTES + 1];
        pdf.extend(std::iter::repeat_n(b')', pdf.len()));
        pdf.extend_from_slice(b" Tj (valid) Tj");
        assert_eq!(extract_pdf_text_from_bytes(&pdf).as_deref(), Some("valid"));
        pdf.resize(MAX_PDF_SCAN_BYTES + 1, b' ');
        assert!(extract_pdf_text_from_bytes(&pdf).is_none());
    }
}
