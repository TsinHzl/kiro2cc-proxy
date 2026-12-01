#!/usr/bin/env python3
"""extract_release_notes.py 的单元测试（标准库 unittest，无第三方依赖）。

运行：python3 scripts/test_extract_release_notes.py
"""

import importlib.util
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("extract_release_notes.py")
SPEC = importlib.util.spec_from_file_location("extract_release_notes", SCRIPT)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)

FIXTURE = r'''
pub fn build_release_notes() -> Vec<ReleaseNote> {
    let mut notes = vec![
        ReleaseNote {
            version: "9.9.9".to_string(),
            is_latest: false,
            groups: vec![
                fix_group(vec![Bilingual::new(
                    "修复 } 注释场景",
                    "Fixed the } comment case",
                )]),
                feat_group(vec![
                    Bilingual::new("新增 \u{4E2D}\x41 转义", "Added \u{4E2D} escapes"),
                    Bilingual::new("第二条", "Second item"),
                ]),
                improve_group(vec![Bilingual::new("优化项", "Improvement")]),
            ],
        },
        ReleaseNote {
            version: "9.9.8".to_string(),
            is_latest: false,
            groups: vec![fix_group(vec![Bilingual::new("旧版本", "Old version")])],
        },
    ];
    notes
}
'''

TRICKY_FIXTURE = r'''
ReleaseNote {
    version: "9.9.7".to_string(),
    // 行注释里的未配对右括号 } 不应影响扫描
    is_latest: false,
    /* 块注释里的 { 与 } 也不应影响 */
    marker: '{',
    raw: r#"raw " } { string"#,
    groups: vec![fix_group(vec![Bilingual::new(
        "含注释与字面量 }",
        "With comments and literals }",
    )])],
}
'''


class ExtractVersionBlockTests(unittest.TestCase):
    def test_block_stops_at_matching_brace(self):
        block = MODULE.extract_version_block(FIXTURE, "9.9.9")
        self.assertIn('version: "9.9.9"', block)
        self.assertNotIn("9.9.8", block)

    def test_missing_version_raises(self):
        with self.assertRaises(ValueError):
            MODULE.extract_version_block(FIXTURE, "0.0.0")

    def test_comments_and_literals_do_not_break_scanning(self):
        block = MODULE.extract_version_block(TRICKY_FIXTURE, "9.9.7")
        self.assertIn("含注释与字面量", block)


class ExtractGroupsTests(unittest.TestCase):
    def test_groups_keep_source_order(self):
        block = MODULE.extract_version_block(FIXTURE, "9.9.9")
        groups = MODULE.extract_groups(block)
        self.assertEqual(
            [name for name, _ in groups],
            ["fix_group", "feat_group", "improve_group"],
        )
        self.assertEqual(groups[1][1][1], ("第二条", "Second item"))

    def test_rust_escapes_are_decoded(self):
        block = MODULE.extract_version_block(FIXTURE, "9.9.9")
        groups = MODULE.extract_groups(block)
        self.assertEqual(groups[1][1][0][0], "新增 中A 转义")

    def test_unparsed_item_raises(self):
        block = "fix_group(vec![Bilingual::new(ZH_CONST, EN_CONST)])"
        with self.assertRaises(ValueError):
            MODULE.extract_groups(block)


class MainTests(unittest.TestCase):
    def test_fixture_renders_end_to_end(self):
        with tempfile.NamedTemporaryFile(
            "w", suffix=".rs", delete=False, encoding="utf-8"
        ) as handle:
            handle.write(FIXTURE)
            fixture_path = handle.name
        try:
            result = subprocess.run(
                [sys.executable, str(SCRIPT), "--version", "v9.9.9", "--file", fixture_path],
                capture_output=True,
                text=True,
            )
        finally:
            Path(fixture_path).unlink()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("## 更新内容 / What's Changed in v9.9.9", result.stdout)
        self.assertIn("### 修复 / Fixes", result.stdout)

    def test_missing_version_exits_nonzero(self):
        result = subprocess.run(
            [sys.executable, str(SCRIPT), "--version", "0.0.0"],
            capture_output=True,
            text=True,
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("::error::", result.stderr)


if __name__ == "__main__":
    unittest.main()
