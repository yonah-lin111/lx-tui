//! 行首树形分支与箭头前缀悬挂缩进单测。

use crate::ui::markdown_render::{
    CodeLineKind, MdLine, display_width, render, render_wrapped, render_wrapped_code_blocks,
};
use crate::ui::style;

use super::{parse_tree_hang_prefix, starts_with_tree_or_arrow};

/// 将渲染行展开为含 `indent` 前导空格的可视字符串（便于核对视觉列对齐）。
fn visual_lines(lines: &[MdLine]) -> Vec<String> {
    lines
        .iter()
        .map(|line| format!("{}{}", " ".repeat(usize::from(line.indent)), line.text()))
        .collect()
}

#[test]
fn parse_recognizes_tree_branches_arrows_and_nested_stems() {
    // 1. 顶层 `├─>`：续行保留等宽 `│` 竖干。
    let p = parse_tree_hang_prefix("  ├─> branch body").expect("tee arrow");
    assert_eq!(p.raw_prefix, "  ├─> ");
    assert_eq!(p.body, "branch body");
    assert_eq!(p.hang_width, 6);
    assert_eq!(p.cont_prefix.as_deref(), Some("  │   "));
    assert_eq!(display_width(p.cont_prefix.as_deref().unwrap()), 6);

    // 2. 顶层 `└─>`：无竖干，纯空白缩进（`cont_prefix` 为 `None`）。
    let p = parse_tree_hang_prefix("  └─> final branch").expect("corner arrow");
    assert_eq!(p.raw_prefix, "  └─> ");
    assert_eq!(p.body, "final branch");
    assert_eq!(p.hang_width, 6);
    assert_eq!(p.cont_prefix, None);

    // 3. 无箭头树枝与多 `─` 变体（`├─`、`└─`、`├──>`、`└─── `）。
    let p = parse_tree_hang_prefix("├──> wide tee").expect("wide tee");
    assert_eq!(p.hang_width, 5);
    assert_eq!(p.cont_prefix.as_deref(), Some("│    "));

    let p = parse_tree_hang_prefix("├─ plain tee").expect("plain tee");
    assert_eq!(p.hang_width, 3);
    assert_eq!(p.cont_prefix.as_deref(), Some("│  "));

    let p = parse_tree_hang_prefix("└─── plain corner").expect("wide corner");
    assert_eq!(p.hang_width, 5);
    assert_eq!(p.cont_prefix, None);

    // 4. 多层嵌套外层 `│  ` 竖干 + 内层 `└─>` / `├─>` / `->`。
    let p = parse_tree_hang_prefix("  │  ├─> nested tee").expect("nested tee");
    assert_eq!(p.raw_prefix, "  │  ├─> ");
    assert_eq!(p.hang_width, 9);
    assert_eq!(p.cont_prefix.as_deref(), Some("  │  │   "));

    let p = parse_tree_hang_prefix("  │ └─> nested corner").expect("nested corner");
    assert_eq!(p.raw_prefix, "  │ └─> ");
    assert_eq!(p.hang_width, 8);
    assert_eq!(p.cont_prefix.as_deref(), Some("  │     "));

    let p = parse_tree_hang_prefix("  │ -> nested arrow").expect("nested arrow");
    assert_eq!(p.raw_prefix, "  │ -> ");
    assert_eq!(p.hang_width, 7);
    assert_eq!(p.cont_prefix.as_deref(), Some("  │    "));

    // 5. 顶层箭头前缀（`-> ` 与 `→ `）。
    let p = parse_tree_hang_prefix("  -> arrow item").expect("ascii arrow");
    assert_eq!(p.raw_prefix, "  -> ");
    assert_eq!(p.body, "arrow item");
    assert_eq!(p.hang_width, 5);
    assert_eq!(p.cont_prefix, None);

    let p = parse_tree_hang_prefix("→ unicode arrow").expect("unicode arrow");
    assert_eq!(p.raw_prefix, "→ ");
    assert_eq!(p.body, "unicode arrow");
    assert_eq!(p.hang_width, 2);
    assert_eq!(p.cont_prefix, None);
}

#[test]
fn parse_rejects_inline_arrows_empty_bodies_parallel_columns_and_box_borders() {
    // 行中箭头不应触发。
    assert_eq!(parse_tree_hang_prefix("A -> B"), None);
    assert_eq!(parse_tree_hang_prefix("step 1 → step 2"), None);
    // 缺少前缀后空格或正文为空。
    assert_eq!(parse_tree_hang_prefix("├─>"), None);
    assert_eq!(parse_tree_hang_prefix("  ├─>   "), None);
    assert_eq!(parse_tree_hang_prefix("├─>no_space"), None);
    assert_eq!(parse_tree_hang_prefix("->no_space"), None);
    assert_eq!(parse_tree_hang_prefix("→no_space"), None);
    assert_eq!(parse_tree_hang_prefix("  │"), None);
    // 横向多列并行分支。
    assert_eq!(parse_tree_hang_prefix("├───> C    └───> D"), None);
    assert_eq!(parse_tree_hang_prefix("├─> ┌──┐"), None);
    // 普通文本与水平框线。
    assert_eq!(parse_tree_hang_prefix("hello world"), None);
    assert_eq!(parse_tree_hang_prefix("┌──────┐"), None);
    assert_eq!(parse_tree_hang_prefix("└──────┘"), None);
    assert_eq!(parse_tree_hang_prefix("- bullet"), None);

    assert!(starts_with_tree_or_arrow("  -> foo"));
    assert!(starts_with_tree_or_arrow("  → foo"));
    assert!(starts_with_tree_or_arrow("  ├─> foo"));
    assert!(!starts_with_tree_or_arrow("A -> B"));
}

#[test]
fn paragraph_tree_and_arrow_lines_wrap_with_hanging_indent_and_vertical_stems() {
    let src = [
        "  ├─> [when valid] save state and emit Saved event downstream",
        "  └─> [when invalid] show error and keep dialog open",
        "  │ └─> step detail with long explanation text here",
        "  -> standalone arrow item wraps aligned to text start",
        "  → unicode arrow item wraps aligned to text start",
    ]
    .join("\n");

    let lines = render_wrapped(&src, 36);
    let vis = visual_lines(&lines);

    assert_eq!(
        vis,
        vec![
            "  ├─> [when valid] save state and",
            "  │   emit Saved event downstream",
            "  └─> [when invalid] show error and",
            "      keep dialog open",
            "  │ └─> step detail with long",
            "  │     explanation text here",
            "  -> standalone arrow item wraps",
            "     aligned to text start",
            "  → unicode arrow item wraps",
            "    aligned to text start",
        ]
    );

    // 续行补齐的 `│` 与前缀保持 `style::md_read_body()`。
    let cont_tee = &lines[1];
    assert_eq!(cont_tee.indent, 0);
    assert_eq!(cont_tee.spans[0].1, style::md_read_body());
    assert!(lines.iter().all(|l| l.width() <= 36));
}

#[test]
fn list_item_continuation_tree_and_arrow_lines_preserve_relative_indent_and_hang() {
    let src = [
        "- 主步骤",
        "  ├─> 列表内分支第一段内容较长触发自动软折行测试",
        "    -> 缩进两格的箭头续行内容较长触发自动软折行测试",
        "  └─ 列表内收尾分支内容较长触发自动软折行测试",
    ]
    .join("\n");

    let lines = render_wrapped(&src, 30);
    let vis = visual_lines(&lines);

    // 列表正文起始列为 2：
    // - `  ├─> ...` 在列 2 起始，hang = 4（`├─> `），续行在列 2 画 `│   `（正文对齐列 6）；
    // - `    -> ...` 额外相对缩进 extra = 2 → indent = 4，hang = 3（`-> `），续行对齐列 7；
    // - `  └─ ...` 在列 2 起始，hang = 3（`└─ `），续行纯空格对齐列 5。
    assert!(vis.iter().any(|s| s.starts_with("  ├─> ")), "{vis:#?}");
    assert!(vis.iter().any(|s| s.starts_with("  │   ")), "{vis:#?}");
    assert!(vis.iter().any(|s| s.starts_with("    -> ")), "{vis:#?}");
    assert!(
        vis.iter()
            .any(|s| s.starts_with("       ") && !s.trim().is_empty()),
        "列表内相对缩进箭头续行应精确对齐列 7：{vis:#?}"
    );
    assert!(vis.iter().any(|s| s.starts_with("  └─ ")), "{vis:#?}");
    assert!(
        vis.iter()
            .any(|s| s.starts_with("     ") && !s.starts_with("      ") && !s.trim().is_empty()),
        "列表内 `└─ ` 续行应纯空格对齐列 5：{vis:#?}"
    );
    assert!(lines.iter().all(|l| l.width() <= 30));
}

#[test]
fn unwrapped_fenced_flow_diagram_wraps_with_hang_and_keeps_raw_inline_syntax() {
    let src = [
        "```text",
        "Root",
        "├─> [branch] keep `raw` **markers** while wrapping across lines",
        "└─> [tail] also wraps cleanly under body column",
        "```",
    ]
    .join("\n");

    let lines = render_wrapped_code_blocks(&src, 36);
    assert!(lines.iter().all(|line| line.code.is_none()));
    let vis = visual_lines(&lines);
    assert_eq!(vis[0], "Root");
    assert!(vis[1].starts_with("├─> "), "{vis:#?}");
    assert!(vis[2].starts_with("│   "), "{vis:#?}");
    // 拆壳流图不做 Markdown 行内折叠，反引号与 `**` 必须原样保留。
    let joined = vis.join("\n");
    assert!(joined.contains("`raw`"), "{joined}");
    assert!(joined.contains("**markers**"), "{joined}");
    assert!(vis.iter().any(|s| s.starts_with("└─> ")), "{vis:#?}");
    assert!(
        vis.iter().any(
            |s| s.starts_with("    ") && s.trim_start().starts_with("under")
                || s.starts_with("    ") && s.contains("column")
        ),
        "{vis:#?}"
    );
    assert!(lines.iter().all(|l| l.width() <= 36));
}

#[test]
fn inline_code_bold_and_links_keep_exact_link_columns_across_cont_prefix_wraps() {
    let src = "  ├─> see `wrap.rs` and **bold** then [Official Documentation Guide](https://example.com/docs) for details";
    let lines = render_wrapped(src, 26);

    assert!(lines.len() >= 3, "应折为多行：{lines:#?}");
    // 首行行内代码与加粗样式正常折叠并保留样式。
    assert!(
        lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .any(|(t, s)| t == "wrap.rs" && *s == style::md_read_inline_code()),
        "行内代码应高亮：{lines:#?}"
    );
    assert!(
        lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .any(|(t, s)| t == "bold" && *s == style::md_read_strong()),
        "加粗样式应生效：{lines:#?}"
    );

    // 校验每条含链接的行：`MdLinkSpan` 列区间必须与该行 `text()` 中对应字符精确对齐。
    let link_lines: Vec<&MdLine> = lines.iter().filter(|l| !l.links.is_empty()).collect();
    assert!(
        link_lines.len() >= 2,
        "链接跨折行时首尾两行都应携带精确超链接区间：{lines:#?}"
    );
    let mut matched_text = String::new();
    for line in link_lines {
        assert_eq!(line.indent, 0);
        assert!(
            line.text().starts_with("  │   ") || line.text().starts_with("  ├─> "),
            "链接所在行应带前缀或竖干：{line:?}"
        );
        for link in &line.links {
            assert_eq!(link.url, "https://example.com/docs");
            let slice = slice_display_cols(&line.text(), link.start_col, link.end_col);
            matched_text.push_str(&slice);
        }
    }
    assert_eq!(
        matched_text.replace(' ', ""),
        "OfficialDocumentationGuide",
        "跨行链接列区间切片拼接必须准确覆盖链接文字"
    );
}

#[test]
fn box_frames_fenced_code_blocks_and_inline_arrows_are_not_affected() {
    // 1. 闭合框图保持原有框图样式与无悬挂。
    let boxed = "┌──────────┐\n│ hello    │\n└──────────┘";
    let box_lines = render(boxed);
    assert!(
        box_lines
            .iter()
            .all(|l| l.hang == 0 && l.cont_prefix.is_none())
    );

    // 2. 真实围栏代码块里的 `├─>` / `-> ` 保持代码块原样。
    let code =
        "```rust\n// ├─> branch comment that is very long and wraps in code block\nlet x = 1;\n```";
    let code_lines = render_wrapped_code_blocks(code, 32);
    let body_lines: Vec<&MdLine> = code_lines
        .iter()
        .filter(|l| matches!(l.code, Some(CodeLineKind::Body { .. })))
        .collect();
    assert!(body_lines.len() >= 2, "{code_lines:#?}");
    assert!(
        body_lines.iter().all(|l| l.cont_prefix.is_none()),
        "代码块正文不得附加树形续干"
    );

    // 3. 行内 `A -> B` 不产生悬挂缩进。
    let inline_arrow = "Stage A -> Stage B -> Stage C with long trailing explanation text";
    let arrow_lines = render_wrapped(inline_arrow, 28);
    assert!(arrow_lines.len() >= 2);
    assert!(
        arrow_lines
            .iter()
            .all(|l| l.indent == 0 && l.cont_prefix.is_none()),
        "行中箭头不得触发悬挂缩进：{arrow_lines:#?}"
    );
}

#[test]
fn narrow_width_falls_back_without_vertical_single_column_wrapping() {
    // 前缀 `      ├─> ` 宽 10 列，在宽度 12 时 `0 + 10 + 4 = 14 > 12`，触发退避保护：
    // 续行不再强制缩进 10 列（否则每行只剩 2 列），而是回退到 `indent = 0` 且不绘制 `cont_prefix`。
    let src = "      ├─> abcdefghijklmnop";
    let narrow = render_wrapped(src, 12);
    assert!(narrow.len() >= 2, "{narrow:#?}");
    assert_eq!(narrow[1].indent, 0, "极窄屏续行应退避悬挂缩进：{narrow:#?}");
    assert!(
        !narrow[1].text().contains('│'),
        "极窄屏退避时不得再绘制 `cont_prefix` 竖干：{narrow:#?}"
    );
    assert!(
        narrow[1].width() >= 4,
        "退避后续行正文应恢复合理列宽：{narrow:#?}"
    );
    assert!(narrow.iter().all(|l| l.width() <= 12));

    // 宽度刚好满足 `hang + MIN_HANG_BODY_WIDTH`（10 + 4 = 14）时恢复悬挂缩进与竖干。
    let ok = render_wrapped(src, 14);
    assert!(ok.len() >= 2, "{ok:#?}");
    assert!(
        ok[1].text().starts_with("      │   "),
        "宽度刚好够 4 列正文时应启用续干：{ok:#?}"
    );
    assert!(ok.iter().all(|l| l.width() <= 14));
}

#[test]
fn multi_segment_link_at_continuation_start_stays_aligned() {
    // 续行起始即落入链接区间时，前缀插在最前面、不与带下划线链接样式合并，且列偏移精确。
    let src = "├─> intro [https://example.com/very/long/path](https://example.com/very/long/path)";
    let lines = render_wrapped(src, 24);
    assert!(lines.len() >= 2, "{lines:#?}");
    let cont = &lines[1];
    assert!(cont.text().starts_with("│   "), "{cont:?}");
    assert_eq!(cont.spans[0].0, "│   ");
    assert_eq!(cont.spans[0].1, style::md_read_body());
    assert!(!cont.links.is_empty(), "{cont:?}");
    assert_eq!(cont.links[0].start_col, 4);
    let sliced = slice_display_cols(&cont.text(), cont.links[0].start_col, cont.links[0].end_col);
    assert!(
        !sliced.contains('│') && !sliced.starts_with(' '),
        "{sliced:?}"
    );
}

#[test]
fn multi_stem_tree_and_piped_arrow_are_not_hijacked_as_box_frames() {
    let src = "│  │  ├─> multi stem branch with `code` wrapping cleanly";
    let lines = render_wrapped(src, 28);
    assert!(lines.len() >= 2, "{lines:#?}");
    assert!(
        lines[1].text().starts_with("│  │  │   "),
        "多层竖干不应被框图拦截：{lines:#?}"
    );

    let piped = "│ -> grep foo | bar baz qux wrap\n│ -> grep two | three four five";
    let piped_lines = render_wrapped(piped, 22);
    assert!(piped_lines.len() >= 4, "{piped_lines:#?}");
    assert!(
        piped_lines[1].text().starts_with("│    "),
        "含管道符的单层竖干箭头行不应被框图块拦截：{piped_lines:#?}"
    );
}

fn slice_display_cols(text: &str, start_col: u16, end_col: u16) -> String {
    let mut out = String::new();
    let mut col = 0u16;
    for ch in text.chars() {
        let w = u16::try_from(display_width(&ch.to_string())).unwrap_or(1);
        if col >= start_col && col < end_col {
            out.push(ch);
        }
        col = col.saturating_add(w);
    }
    out
}
