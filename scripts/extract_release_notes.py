#!/usr/bin/env python3
"""从 src/admin/changelog_data.rs 提取指定版本的更新日志，输出为 Markdown。

用于 GitHub Actions 发布流程：release body 的「更新内容」部分直接复用
Admin UI 的 changelog 数据，避免两处维护。

用法：
    python3 scripts/extract_release_notes.py --version 3.6.3
失败（找不到版本 / 解析异常 / 条目数不一致）时退出码非零，让发布流程失败，
而不是发出空 notes 或缺条目的 notes。
"""

import argparse
import json
import re
import sys
from pathlib import Path

GROUP_TITLES = {
    "feat_group": ("新功能", "New Features"),
    "improve_group": ("优化", "Improvements"),
    "fix_group": ("修复", "Fixes"),
}

BILINGUAL_RE = re.compile(
    r'Bilingual::new\(\s*"((?:[^"\\]|\\.)*)"\s*,\s*"((?:[^"\\]|\\.)*)"\s*,?\s*\)',
    re.S,
)

RAW_STRING_RE = re.compile(r'(?:br|r)(#*)"')


def _json_escape_codepoint(codepoint: int) -> str:
    """把码点编码为 JSON 转义（BMP 之外使用 surrogate pair）。"""
    if codepoint <= 0xFFFF:
        return f"\\u{codepoint:04x}"
    codepoint -= 0x10000
    high = 0xD800 + (codepoint >> 10)
    low = 0xDC00 + (codepoint & 0x3FF)
    return f"\\u{high:04x}\\u{low:04x}"


def decode_rust_string(raw: str) -> str:
    """解码 Rust 字符串字面量内容；先归一化 Rust 特有转义，再交给 JSON 解码器。"""
    raw = re.sub(
        r"\\u\{([0-9a-fA-F]{1,6})\}",
        lambda match: _json_escape_codepoint(int(match.group(1), 16)),
        raw,
    )
    raw = re.sub(r"\\x([0-9a-fA-F]{2})", lambda match: f"\\u00{match.group(1)}", raw)
    raw = raw.replace("\\'", "'").replace("\\0", "\\u0000")
    try:
        return json.loads(f'"{raw}"')
    except json.JSONDecodeError as exc:
        raise ValueError(f"无法解码字符串字面量: {raw[:60]!r}") from exc


def _skip_quoted(source: str, index: int, quote: str) -> int:
    """index 指向起始引号，返回结束引号之后的位置；未闭合时抛错。"""
    index += 1
    while index < len(source):
        char = source[index]
        if char == "\\":
            index += 2
            continue
        if char == quote:
            return index + 1
        index += 1
    raise ValueError("字符串字面量未闭合")


def _skip_line_comment(source: str, index: int) -> int:
    """index 指向 `//`，返回行尾之后的位置。"""
    newline = source.find("\n", index)
    return len(source) if newline < 0 else newline + 1


def _skip_block_comment(source: str, index: int) -> int:
    """index 指向 `/*`，返回匹配 `*/` 之后的位置；支持嵌套，未闭合时抛错。"""
    depth = 1
    index += 2
    while index < len(source):
        if source.startswith("/*", index):
            depth += 1
            index += 2
        elif source.startswith("*/", index):
            depth -= 1
            index += 2
            if depth == 0:
                return index
        else:
            index += 1
    raise ValueError("块注释未闭合")


def _skip_raw_string(source: str, index: int):
    """index 处若是 raw string 起始，返回结束后位置；否则返回 None。"""
    match = RAW_STRING_RE.match(source, index)
    if not match:
        return None
    hashes = match.group(1)
    end = source.find('"' + hashes, match.end())
    if end < 0:
        raise ValueError("raw string 字面量未闭合")
    return end + 1 + len(hashes)


def _skip_char_literal(source: str, index: int) -> int:
    """index 指向单引号：字符字面量整体跳过，否则按单个引号跳过（如生命周期）。"""
    cursor = index + 1
    if cursor >= len(source):
        return index + 1
    if source[cursor] == "\\":
        cursor += 1
        while cursor < len(source) and source[cursor] != "'":
            cursor += 1
        return min(cursor + 1, len(source))
    if cursor + 1 < len(source) and source[cursor + 1] == "'":
        return cursor + 2
    return index + 1


def _skip_non_code(source: str, index: int):
    """index 处若是注释 / 字符串 / raw string / 字符字面量，返回结束位置；否则返回 None。"""
    if source.startswith("//", index):
        return _skip_line_comment(source, index)
    if source.startswith("/*", index):
        return _skip_block_comment(source, index)
    raw_end = _skip_raw_string(source, index)
    if raw_end is not None:
        return raw_end
    char = source[index]
    if char == '"':
        return _skip_quoted(source, index, '"')
    if char == "'":
        return _skip_char_literal(source, index)
    return None


def extract_version_block(source: str, version: str) -> str:
    """定位 `version: "<version>".to_string()` 所属的 ReleaseNote 块。"""
    marker = f'version: "{version}".to_string()'
    start = source.find(marker)
    if start < 0:
        raise ValueError(f"changelog_data.rs 中找不到版本 {version}")
    block_start = source.rfind("ReleaseNote {", 0, start)
    if block_start < 0:
        raise ValueError(f"版本 {version} 前找不到 ReleaseNote 块起点")
    depth = 0
    index = source.index("{", block_start)
    while index < len(source):
        skipped = _skip_non_code(source, index)
        if skipped is not None:
            index = skipped
            continue
        char = source[index]
        if char == "{":
            depth += 1
        elif char == "}":
            depth -= 1
            if depth == 0:
                return source[block_start : index + 1]
        index += 1
    raise ValueError(f"版本 {version} 的 ReleaseNote 块未闭合")


def _balanced_segment(source: str, start: int, open_char: str, close_char: str) -> str:
    """从 start 处的 open_char 开始，返回含匹配 close_char 的完整子串。"""
    depth = 0
    index = start
    while index < len(source):
        skipped = _skip_non_code(source, index)
        if skipped is not None:
            index = skipped
            continue
        char = source[index]
        if char == open_char:
            depth += 1
        elif char == close_char:
            depth -= 1
            if depth == 0:
                return source[start : index + 1]
        index += 1
    raise ValueError(f"未找到匹配的 {close_char}")


def extract_groups(block: str):
    """按出现顺序提取 (group 函数名, [(中文, 英文), ...])。"""
    positions = []
    for name in GROUP_TITLES:
        for match in re.finditer(rf"{name}\(vec!\[", block):
            positions.append((match.start(), name))
    positions.sort()
    groups = []
    for pos, name in positions:
        bracket = block.index("[", pos)
        segment = _balanced_segment(block, bracket, "[", "]")
        items = [
            (decode_rust_string(zh), decode_rust_string(en))
            for zh, en in BILINGUAL_RE.findall(segment)
        ]
        declared = segment.count("Bilingual::new(")
        if len(items) != declared:
            raise ValueError(
                f"{name}: 源码有 {declared} 条 Bilingual::new，仅解析出 {len(items)} 条"
            )
        if items:
            groups.append((name, items))
    return groups


def render_markdown(version: str, groups) -> str:
    lines = [f"## 更新内容 / What's Changed in v{version}", ""]
    for name, items in groups:
        zh_title, en_title = GROUP_TITLES[name]
        lines.append(f"### {zh_title} / {en_title}")
        lines.append("")
        for zh, en in items:
            lines.append(f"- {zh}  ")
            lines.append(f"  {en}")
        lines.append("")
    return "\n".join(lines).rstrip() + "\n"


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--version", required=True, help="版本号，可带前导 v")
    parser.add_argument("--file", default="src/admin/changelog_data.rs")
    args = parser.parse_args()
    version = args.version.lstrip("v")
    source = Path(args.file).read_text(encoding="utf-8")
    try:
        block = extract_version_block(source, version)
        groups = extract_groups(block)
        if not groups:
            raise ValueError(f"版本 {version} 没有可提取的更新条目")
        sys.stdout.write(render_markdown(version, groups))
    except ValueError as exc:
        print(f"::error::{exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
