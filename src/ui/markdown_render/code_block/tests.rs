use unicode_width::UnicodeWidthChar;

use crate::ui::markdown_render::{
    CodeLineKind, DEFAULT_CODE_LANG, MdLine, extract_code_block, render_wrapped,
    render_wrapped_code_blocks, render_wrapped_literal_rules, render_wrapped_spaced,
};
use crate::ui::{style, text};

#[test]
fn fenced_code_block_renders_full_box_border_left_lang_right_copy_and_divider() {
    let src = "```rust\nfn main() {\n    println!(\"hi\");\n}\n```";
    let lines = render_wrapped_code_blocks(src, 30);
    assert_eq!(lines.len(), 7, "顶边 + 头部 + 分割线 + 3 行正文 + 底边");

    // 第 0 行：顶边框 `┌───...───┐`，总宽 30 列，样式 md_read_rule。
    assert_eq!(lines[0].code, Some(CodeLineKind::TopBorder));
    assert_eq!(
        lines[0].text(),
        format!(
            "{}{}{}",
            text::CODE_BLOCK_TOP_LEFT,
            text::CODE_BLOCK_HORIZONTAL.repeat(28),
            text::CODE_BLOCK_TOP_RIGHT
        )
    );
    assert_eq!(lines[0].width(), 30);
    assert_eq!(lines[0].spans[0].1, style::md_read_rule());

    // 第 1 行：`┃ rust                   [c] ┃`，语言最左、复制按钮最右、左右 1 列内边距。
    assert_eq!(
        lines[1].code,
        Some(CodeLineKind::Header {
            block_index: 0,
            lang: "rust".to_string(),
            button_cols: (25, 28),
        })
    );
    assert_eq!(lines[1].width(), 30);
    assert_eq!(lines[1].text(), "┃ rust                   [c] ┃");
    assert_eq!(lines[1].spans[0], ("┃".to_string(), style::md_read_rule()));
    assert_eq!(lines[1].spans[1], (" ".to_string(), style::md_read_body()));
    assert_eq!(lines[1].spans[2], ("rust".to_string(), style::muted()));
    assert_eq!(lines[1].spans[3], (" ".repeat(19), style::md_read_body()));
    assert_eq!(
        lines[1].spans[4],
        (
            text::TEMPLATE_BUTTON_COPY.to_string(),
            style::template_button()
        )
    );
    assert_eq!(lines[1].spans[5], (" ".to_string(), style::md_read_body()));
    assert_eq!(lines[1].spans[6], ("┃".to_string(), style::md_read_rule()));

    // 第 2 行：头部下细分割线 `├───...───┤`。
    assert_eq!(lines[2].code, Some(CodeLineKind::Divider));
    assert_eq!(
        lines[2].text(),
        format!(
            "{}{}{}",
            text::CODE_BLOCK_DIVIDER_LEFT,
            text::CODE_BLOCK_DIVIDER_HORIZONTAL.repeat(28),
            text::CODE_BLOCK_DIVIDER_RIGHT
        )
    );
    assert_eq!(lines[2].width(), 30);

    // 第 3..=5 行：正文行 `┃ <code...> ┃`，右侧对齐填充空白，选区区间 [2, 28)。
    for (idx, expected) in [
        "┃ fn main() {                ┃",
        "┃     println!(\"hi\");        ┃",
        "┃ }                          ┃",
    ]
    .into_iter()
    .enumerate()
    {
        let line = &lines[3 + idx];
        assert_eq!(
            line.code,
            Some(CodeLineKind::Body {
                content_min_col: 2,
                content_max_col: 28,
            })
        );
        assert_eq!(line.width(), 30);
        assert_eq!(line.text(), expected);
        assert_eq!(line.spans[0], ("┃".to_string(), style::md_read_rule()));
        assert_eq!(
            line.spans.last().unwrap(),
            &("┃".to_string(), style::md_read_rule())
        );
    }

    // 第 6 行：底边框 `└───...───┘`。
    assert_eq!(lines[6].code, Some(CodeLineKind::BottomBorder));
    assert_eq!(
        lines[6].text(),
        format!(
            "{}{}{}",
            text::CODE_BLOCK_BOTTOM_LEFT,
            text::CODE_BLOCK_HORIZONTAL.repeat(28),
            text::CODE_BLOCK_BOTTOM_RIGHT
        )
    );
    assert_eq!(lines[6].width(), 30);
}

#[test]
fn empty_lang_and_indented_code_block_fallback_to_text_label() {
    let src = "```\nplain line\n```\n\n    indented line";
    let lines = render_wrapped_code_blocks(src, 24);
    let headers: Vec<&MdLine> = lines
        .iter()
        .filter(|line| matches!(line.code, Some(CodeLineKind::Header { .. })))
        .collect();
    assert_eq!(headers.len(), 2, "围栏无语言块 + 缩进块各 1 个头部");
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.code == Some(CodeLineKind::TopBorder))
            .count(),
        2
    );
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.code == Some(CodeLineKind::Divider))
            .count(),
        2
    );
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.code == Some(CodeLineKind::BottomBorder))
            .count(),
        2
    );
    for (expected_idx, header) in headers.iter().enumerate() {
        assert!(
            header
                .text()
                .starts_with(&format!("┃ {DEFAULT_CODE_LANG} "))
                && header.text().ends_with(" [c] ┃"),
            "默认语言应左对齐、复制按钮右对齐：{:?}",
            header.text()
        );
        assert_eq!(header.width(), 24);
        assert_eq!(
            header.code,
            Some(CodeLineKind::Header {
                block_index: expected_idx,
                lang: DEFAULT_CODE_LANG.to_string(),
                button_cols: (19, 22),
            })
        );
    }
}

#[test]
fn narrow_width_truncates_language_with_ellipsis_and_keeps_copy_button() {
    let src = "```typescript\nconst x = 1;\n```";
    // width = 12：`┃ typ… [c] ┃`（左框1+左垫1+typ…4+间隔1+[c]3+右垫1+右框1 = 12）
    let lines = render_wrapped_code_blocks(src, 12);
    assert_eq!(lines[0].code, Some(CodeLineKind::TopBorder));
    assert_eq!(lines[0].width(), 12);
    assert_eq!(lines[1].text(), "┃ typ… [c] ┃");
    assert_eq!(lines[1].width(), 12);
    assert_eq!(
        lines[1].code,
        Some(CodeLineKind::Header {
            block_index: 0,
            lang: "typescript".to_string(),
            button_cols: (7, 10),
        })
    );

    // 边界宽度 4..=9：按分级降级策略不越界。
    for (width, expected_text, expected_cols) in [
        (9u16, "┃ … [c] ┃", (4, 7)),
        (8u16, "┃  [c] ┃", (3, 6)),
        (7u16, "┃ [c] ┃", (2, 5)),
        (6u16, "┃ [c]┃", (2, 5)),
        (5u16, "┃[c]┃", (1, 4)),
        (4u16, "┃[c┃", (1, 3)),
    ] {
        let lines = render_wrapped_code_blocks(src, width);
        assert_eq!(lines[1].text(), expected_text, "width={width}");
        assert_eq!(lines[1].width(), usize::from(width), "width={width}");
        assert_eq!(
            lines[1].code,
            Some(CodeLineKind::Header {
                block_index: 0,
                lang: "typescript".to_string(),
                button_cols: expected_cols,
            }),
            "width={width}"
        );
    }
}

#[test]
fn soft_wrapped_code_lines_and_blank_lines_prepend_left_bar_on_every_row() {
    let src = "```sh\necho alpha beta gamma delta\n\necho done\n```";
    let lines = render_wrapped_code_blocks(src, 14);
    let body_lines: Vec<&MdLine> = lines
        .iter()
        .filter(|line| matches!(line.code, Some(CodeLineKind::Body { .. })))
        .collect();
    assert!(body_lines.len() >= 4, "长行应软换行拆成多条视觉行");
    for line in &body_lines {
        assert!(
            line.text().starts_with("┃ ") && line.text().ends_with(" ┃"),
            "每个视觉行（含续行与空行）必须由左右细框与 1 列内边距包裹：{:?}",
            line.text()
        );
        assert_eq!(
            line.width(),
            14,
            "带完整边框的代码行应右对齐补齐至 14 列：{}",
            line.width()
        );
    }
    assert!(
        body_lines
            .iter()
            .any(|line| line.text() == "┃            ┃"),
        "空代码行也应保留左右边框与等宽空白"
    );
}

#[test]
fn code_blocks_have_one_blank_line_only_below_surrounding_text() {
    let src = "before\n\n```rust\nlet x = 1;\n```\n\nafter";
    let lines = render_wrapped_code_blocks(src, 30);
    assert_eq!(
        lines.len(),
        8,
        "正文 / 顶边 / 头部 / 分割线 / 代码 / 底边 / 空行 / 正文"
    );
    assert_eq!(lines[0].text(), "before");
    assert_eq!(lines[1].code, Some(CodeLineKind::TopBorder), "顶部不补空行");
    assert_eq!(
        lines[2].code,
        Some(CodeLineKind::Header {
            block_index: 0,
            lang: "rust".to_string(),
            button_cols: (25, 28),
        })
    );
    assert_eq!(lines[3].code, Some(CodeLineKind::Divider));
    assert_eq!(lines[4].text(), "┃ let x = 1;                 ┃");
    assert_eq!(lines[5].code, Some(CodeLineKind::BottomBorder));
    assert_eq!(lines[6].width(), 0, "代码块后应有一行空行");
    assert_eq!(lines[7].text(), "after");
}

#[test]
fn consecutive_code_blocks_share_a_single_blank_line_and_edges_stay_tight() {
    // 消息以代码块开头：不在顶边前补空行（首行要承载步骤标记）。
    let lines = render_wrapped_code_blocks("```rust\nlet a = 1;\n```", 20);
    assert_eq!(
        lines.len(),
        5,
        "起始代码块：顶边 / 头部 / 分割 / 代码 / 底边"
    );
    assert_eq!(lines[0].code, Some(CodeLineKind::TopBorder));
    assert_eq!(lines[4].code, Some(CodeLineKind::BottomBorder));

    // 两个相邻代码块之间只保留一行空白，不叠加两行。
    let lines =
        render_wrapped_code_blocks("```rust\nlet a = 1;\n```\n\n```rust\nlet b = 2;\n```", 20);
    assert_eq!(lines.len(), 11, "5 + 1空行 + 5");
    assert_eq!(lines[5].width(), 0, "相邻代码块之间恰好一行空行");
    assert_eq!(
        lines[9].text(),
        "┃ let b = 2;       ┃",
        "第二个代码块正文紧接分割线"
    );

    // 缩进代码块同样只在下方留一行空行。
    let lines = render_wrapped_code_blocks("before\n\n    indented\n\nafter", 20);
    let texts: Vec<String> = lines.iter().map(MdLine::text).collect();
    assert_eq!(texts.len(), 8);
    assert_eq!(texts[0], "before");
    assert_eq!(texts[1], format!("┏{}┓", "━".repeat(18)));
    assert!(
        texts[2].starts_with("┃ text ") && texts[2].ends_with(" [c] ┃"),
        "缩进代码块头部：{:?}",
        texts[2]
    );
    assert_eq!(texts[3], format!("┠{}┨", "─".repeat(18)));
    assert_eq!(texts[4], "┃ indented         ┃");
    assert_eq!(texts[5], format!("┗{}┛", "━".repeat(18)));
    assert_eq!(texts[6], "", "缩进代码块后应有一行空行");
    assert_eq!(texts[7], "after");
}

#[test]
fn ultra_narrow_header_and_body_stay_within_width() {
    for width in 1..7u16 {
        let lines = render_wrapped_code_blocks("```rust\nx\n```", width);
        for line in &lines {
            assert!(
                line.width() <= usize::from(width),
                "width={width} 时行宽 {} 越界：{:?}",
                line.width(),
                line.text()
            );
        }
        assert!(
            lines
                .iter()
                .any(|line| line.code == Some(CodeLineKind::TopBorder)),
            "width={width} 时仍应保留顶边"
        );
    }
}

#[test]
fn list_continuation_paragraph_is_not_treated_as_indented_code() {
    for src in [
        "1. step\n\n    explanation paragraph\n2. next",
        "- item\n\n    explanation paragraph\n- next",
    ] {
        let lines = render_wrapped_code_blocks(src, 40);
        assert!(
            lines.iter().all(|line| line.code.is_none()),
            "列表续段不得生成代码块 chrome：{src:?} -> {lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.text().contains("explanation paragraph")),
            "续段正文必须保留：{src:?} -> {lines:?}"
        );
    }

    let src = "1. step\n\n    explanation\n2. next\n\n```rust\ncode\n```";
    assert_eq!(
        extract_code_block(src, 0).as_deref(),
        Some("code"),
        "列表续段不得占用代码块序号"
    );
}

#[test]
fn code_block_inside_list_keeps_sibling_list_indent() {
    let src = "- a\n  - b\n    ```sh\n    cmd\n    ```\n  - c";
    let lines = render_wrapped_code_blocks(src, 40);
    let sibling = lines
        .iter()
        .find(|line| line.text() == "• c")
        .expect("sibling list item");
    assert_eq!(
        sibling.indent, 2,
        "列表内代码块之后的兄弟项仍保持二级缩进：{lines:?}"
    );
    assert_eq!(
        extract_code_block(src, 0).as_deref(),
        Some("    cmd"),
        "列表内围栏代码块提取保持原始行"
    );
}

#[test]
fn header_sanitizes_control_chars_in_language_label() {
    let src = "```ru\tst\nlet x = 1;\n```";
    let lines = render_wrapped_code_blocks(src, 20);
    let header = &lines[1];
    assert!(
        !header.text().chars().any(char::is_control),
        "语言标签不得把控制字符带进渲染行：{:?}",
        header.text()
    );
    assert_eq!(
        header.text(),
        "┃ ru st        [c] ┃",
        "制表符应替换为空格并左对齐，复制按钮右对齐：{:?}",
        header.text()
    );
    assert_eq!(header.width(), 20);
    assert_eq!(
        header.code,
        Some(CodeLineKind::Header {
            block_index: 0,
            lang: "ru st".to_string(),
            button_cols: (15, 18),
        })
    );
}

#[test]
fn header_drops_zero_width_language_chars() {
    let src = "```e\u{0301}\nlet x = 1;\n```";
    let lines = render_wrapped_code_blocks(src, 20);
    let header = &lines[1];
    assert!(
        header.text().chars().all(|ch| ch.width().unwrap_or(0) > 0),
        "语言标签不得把零宽/组合字符带进渲染行：{:?}",
        header.text()
    );
    assert_eq!(
        header.text(),
        "┃ e            [c] ┃",
        "组合字符应被丢弃并左对齐，复制按钮右对齐：{:?}",
        header.text()
    );
    assert_eq!(
        header.code,
        Some(CodeLineKind::Header {
            block_index: 0,
            lang: "e".to_string(),
            button_cols: (15, 18),
        })
    );
}

#[test]
fn plain_text_flow_diagram_and_layout_sketch_render_without_code_block_chrome() {
    let src = [
        "Router (dispatch by event)",
        "  ├─> [when valid] save state -> emit Saved",
        "  └─> [when invalid] show error -> keep open",
        "",
        "┌Workspaces─────[+]─[≡]┐",
        "└[WEB]──────────────[◀]┘",
    ]
    .join("\n");
    let lines = render_wrapped_code_blocks(&src, 60);
    assert!(
        lines.iter().all(|line| line.code.is_none()),
        "纯文本流图与字符框图（缩进 < 4 列）不得触发代码块边框：{lines:?}"
    );
    let texts: Vec<String> = lines.iter().map(MdLine::text).collect();
    assert_eq!(
        texts,
        vec![
            "Router (dispatch by event)".to_string(),
            "  ├─> [when valid] save state -> emit Saved".to_string(),
            "  └─> [when invalid] show error -> keep open".to_string(),
            String::new(),
            "┌Workspaces─────[+]─[≡]┐".to_string(),
            "└[WEB]──────────────[◀]┘".to_string(),
        ]
    );
}

#[test]
fn ultra_narrow_wide_code_char_stays_within_width() {
    for width in 1..=3u16 {
        let lines = render_wrapped_code_blocks("```\n日\n```", width);
        for line in &lines {
            assert!(
                line.width() <= usize::from(width),
                "width={width} 时宽字符行宽 {} 越界：{:?}",
                line.width(),
                line.text()
            );
        }
    }
}

#[test]
fn width_one_code_line_does_not_explode_into_per_char_rows() {
    let lines = render_wrapped_code_blocks("```\nabcdefghij\n```", 1);
    let bodies: Vec<&MdLine> = lines
        .iter()
        .filter(|line| matches!(line.code, Some(CodeLineKind::Body { .. })))
        .collect();
    assert_eq!(bodies.len(), 1, "宽度 1 时一条逻辑代码行只留一条 `┃`");
    assert_eq!(bodies[0].text(), "┃");
}

#[test]
fn code_body_drops_zero_width_chars() {
    let lines = render_wrapped_code_blocks("```\n👨\u{200d}👩\u{200d}👧 x\n```", 16);
    let body = lines
        .iter()
        .find(|line| matches!(line.code, Some(CodeLineKind::Body { .. })))
        .expect("body");
    assert!(
        body.text().chars().all(|ch| ch.width().unwrap_or(0) > 0),
        "正文不得保留零宽/ZWJ 字符：{:?}",
        body.text()
    );
    assert!(
        body.text().contains('x'),
        "正文内容不得被裁掉：{:?}",
        body.text()
    );
    assert!(body.width() <= 16);
}

#[test]
fn four_backtick_fence_is_not_closed_by_inner_three_backticks() {
    let src = "````markdown\n```rust\nlet a = 1;\n```\n````";
    let lines = render_wrapped_code_blocks(src, 40);
    let bodies: Vec<&MdLine> = lines
        .iter()
        .filter(|line| matches!(line.code, Some(CodeLineKind::Body { .. })))
        .collect();
    assert_eq!(bodies.len(), 3, "内层三反引号是代码正文：{lines:?}");
    assert!(bodies[0].text().starts_with("┃ ```rust") && bodies[0].text().ends_with(" ┃"));
    assert!(bodies[1].text().starts_with("┃ let a = 1;") && bodies[1].text().ends_with(" ┃"));
    assert!(bodies[2].text().starts_with("┃ ```") && bodies[2].text().ends_with(" ┃"));
    assert_eq!(
        extract_code_block(src, 0).as_deref(),
        Some("```rust\nlet a = 1;\n```"),
        "四反引号围栏复制应保留内层三反引号"
    );
}

#[test]
fn extreme_widths_do_not_panic_or_overflow() {
    for width in [0u16, 1, 2, u16::MAX] {
        let limit = usize::from(width.max(1));
        let lines = render_wrapped_code_blocks("```rust\n日\n```", width);
        for line in &lines {
            assert!(
                line.width() <= limit,
                "width={width} 时行宽 {} 越界：{:?}",
                line.width(),
                line.text()
            );
        }
    }
}

#[test]
fn unlimited_width_code_block_keeps_body() {
    let lines = render_wrapped_code_blocks("```rust\nlet x = 1;\n```", u16::MAX);
    assert!(lines.iter().any(|line| {
        matches!(line.code, Some(CodeLineKind::Body { .. }))
            && line.text().starts_with("┃ let x = 1;")
            && line.text().ends_with(" ┃")
    }));
}

#[test]
fn unclosed_fence_trailing_newline_is_not_an_extra_code_line() {
    let src = "```rust\nlet x = 1;\n";
    let lines = render_wrapped_code_blocks(src, 30);
    assert_eq!(lines.len(), 5, "顶边 / 头部 / 分割 / 1 行正文 / 底边");
    assert_eq!(lines[3].text(), "┃ let x = 1;                 ┃");
    assert_eq!(lines[4].code, Some(CodeLineKind::BottomBorder));
    assert_eq!(
        extract_code_block(src, 0).as_deref(),
        Some("let x = 1;"),
        "复制不得带末尾换行"
    );

    let src = "```rust\n";
    let lines = render_wrapped_code_blocks(src, 30);
    assert_eq!(lines.len(), 4, "空围栏有顶边 / 头部 / 分割 / 底边");
    assert_eq!(lines[3].code, Some(CodeLineKind::BottomBorder));
    assert_eq!(extract_code_block(src, 0).as_deref(), Some(""));

    let src = "```\n\n";
    let lines = render_wrapped_code_blocks(src, 30);
    assert_eq!(lines.len(), 5, "真正的空代码行必须保留");
    assert_eq!(lines[3].text(), "┃                            ┃");
    assert_eq!(lines[4].code, Some(CodeLineKind::BottomBorder));
    assert_eq!(extract_code_block(src, 0).as_deref(), Some(""));
}

#[test]
fn code_lines_expand_tabs_and_replace_control_chars() {
    let src = "```rust\n\tlet x = 1;\r\n\u{1}bad\n```";
    let lines = render_wrapped_code_blocks(src, 40);
    let bodies: Vec<&MdLine> = lines
        .iter()
        .filter(|line| matches!(line.code, Some(CodeLineKind::Body { .. })))
        .collect();
    assert_eq!(bodies.len(), 2);
    assert!(
        bodies[0].text().starts_with("┃     let x = 1;") && bodies[0].text().ends_with(" ┃"),
        "制表符按 4 列展开，`\\r` 替换为空格：{:?}",
        bodies[0].text()
    );
    assert!(
        bodies[1].text().starts_with("┃  bad") && bodies[1].text().ends_with(" ┃"),
        "其他控制字符替换为空格：{:?}",
        bodies[1].text()
    );
    for line in &bodies {
        assert!(line.text().chars().all(|ch| !ch.is_control()));
    }
}

#[test]
fn plain_render_wrapped_keeps_code_blocks_without_chrome_for_compact_and_tools() {
    let src = "```rust\nlet x = 1;\n```";
    for lines in [
        render_wrapped(src, 30),
        render_wrapped_literal_rules(src, 30),
    ] {
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].code, None);
        assert_eq!(lines[0].text(), "let x = 1;");
    }
}

#[test]
fn extract_code_block_strips_crlf_line_endings() {
    let src = "```rust\r\nlet x = 1;\r\n\r\nlet y = 2;\r\n```";
    assert_eq!(
        extract_code_block(src, 0).as_deref(),
        Some("let x = 1;\n\nlet y = 2;"),
        "围栏代码块复制必须剥离 CRLF 的 `\\r`"
    );

    let src = "    indented();\r\n";
    assert_eq!(
        extract_code_block(src, 0).as_deref(),
        Some("indented();"),
        "缩进代码块复制必须剥离 CRLF 的 `\\r`"
    );
}

#[test]
fn extract_code_block_index_matches_render_after_list_quote_and_table() {
    let src = "Intro\n\n- item\n\n> quoted\n\n| a | b |\n| - | - |\n| c | d |\n\n```rust\nfirst\n```\n\n    indented\n";
    let headers: Vec<usize> = render_wrapped_code_blocks(src, 40)
        .iter()
        .filter_map(|line| match line.code {
            Some(CodeLineKind::Header { block_index, .. }) => Some(block_index),
            _ => None,
        })
        .collect();
    assert_eq!(headers, vec![0, 1], "列表/引用/表格之后的代码块序号");
    assert_eq!(extract_code_block(src, 0).as_deref(), Some("first"));
    assert_eq!(extract_code_block(src, 1).as_deref(), Some("indented"));
}

#[test]
fn extract_code_block_returns_raw_unwrapped_code_for_fenced_indented_and_unclosed_blocks() {
    let src = [
        "Intro",
        "```rust",
        "fn first() {",
        "    let a = 1;",
        "}",
        "```",
        "",
        "    indented_one();",
        "",
        "    indented_two();",
        "",
        "```",
        "```",
        "",
        "```python",
        "def streaming():",
        "    return 42",
    ]
    .join("\n");

    assert_eq!(
        extract_code_block(&src, 0).as_deref(),
        Some("fn first() {\n    let a = 1;\n}")
    );
    assert_eq!(
        extract_code_block(&src, 1).as_deref(),
        Some("indented_one();\n\nindented_two();")
    );
    assert_eq!(
        extract_code_block(&src, 2).as_deref(),
        Some(""),
        "空围栏代码块返回空串"
    );
    assert_eq!(
        extract_code_block(&src, 3).as_deref(),
        Some("def streaming():\n    return 42"),
        "未闭合流式代码块返回已生成代码行"
    );
    assert_eq!(extract_code_block(&src, 4), None);
}

#[test]
fn top_level_blocks_have_single_blank_line_between_paragraphs_headings_quotes_rules_and_tables() {
    // 1. 段落单换行紧邻，双换行/多空行合并为 1 行空行，首尾空行不产生多余空行。
    let para_src = "\n\n第一段第一行\n第一段第二行\n\n\n\n第二段正文\n\n";
    let para_texts: Vec<String> = render_wrapped_code_blocks(para_src, 40)
        .iter()
        .map(MdLine::text)
        .collect();
    assert_eq!(
        para_texts,
        vec![
            "第一段第一行".to_string(),
            "第一段第二行".to_string(),
            String::new(),
            "第二段正文".to_string(),
        ]
    );

    // 2. 标题、引用、分割线、表格即便源码未写空行，与前后顶层块之间也恒隔 1 行空行；
    // 连续 `>` 行保持紧邻，隔空行的两个 `>` 块之间空 1 行。
    let struct_src = [
        "开场段落",
        "## 小标题",
        "标题下紧跟段落",
        "> 引用第一行",
        "> 引用第二行",
        "",
        "> 独立第二段引用",
        "---",
        "| 列一 | 列二 |",
        "| --- | --- |",
        "| 值一 | 值二 |",
        "表后收尾段落",
    ]
    .join("\n");
    let struct_lines = render_wrapped_code_blocks(&struct_src, 40);
    let texts: Vec<String> = struct_lines.iter().map(MdLine::text).collect();

    let heading_idx = texts
        .iter()
        .position(|t| t == "小标题")
        .expect("heading line");
    assert_eq!(texts[heading_idx - 1], "", "标题上方空 1 行");
    assert_eq!(texts[heading_idx + 1], "", "标题下方空 1 行");

    let q1_idx = texts
        .iter()
        .position(|t| t == "> 引用第一行")
        .expect("quote 1");
    assert_eq!(texts[q1_idx - 1], "", "引用块上方空 1 行");
    assert_eq!(
        texts[q1_idx + 1],
        "> 引用第二行",
        "连续引用行之间不得插空行"
    );
    assert_eq!(texts[q1_idx + 2], "", "两个独立引用块之间空 1 行");
    assert_eq!(texts[q1_idx + 3], "> 独立第二段引用");
    assert_eq!(texts[q1_idx + 4], "", "引用块与分割线之间空 1 行");
    assert!(texts[q1_idx + 5].starts_with('─'), "分割线行");
    assert_eq!(texts[q1_idx + 6], "", "分割线与表格之间空 1 行");
    assert!(texts[q1_idx + 7].starts_with('┌'), "表格顶边框");

    let end_para_idx = texts
        .iter()
        .position(|t| t == "表后收尾段落")
        .expect("trailing paragraph");
    assert_eq!(texts[end_para_idx - 1], "", "表格下方与段落之间空 1 行");
}

#[test]
fn list_spacing_distinguishes_tight_loose_nested_exit_and_kind_switch() {
    // 1. 紧凑列表（含窄屏软折行成多视觉行的项）：项间 0 空行。
    let tight_src =
        "- 第一条比较长的列表项在窄宽度下会自动软折行\n- 第二条紧凑列表项\n- 第三条紧凑列表项";
    let tight_lines = render_wrapped_code_blocks(tight_src, 18);
    assert!(
        tight_lines.len() >= 4,
        "第一条列表项应软折行成多行：{tight_lines:?}"
    );
    assert!(
        tight_lines.iter().all(|line| !line.text().is_empty()),
        "紧凑列表项（即使软折行）之间不得插入空行：{tight_lines:?}"
    );

    // 2. 松散列表（源码含 `\n\n`）：项间保留 1 行空行。
    let loose_src = "- 松散项一\n\n- 松散项二\n\n- 松散项三";
    let loose_texts: Vec<String> = render_wrapped_code_blocks(loose_src, 40)
        .iter()
        .map(MdLine::text)
        .collect();
    assert_eq!(
        loose_texts,
        vec![
            "• 松散项一".to_string(),
            String::new(),
            "• 松散项二".to_string(),
            String::new(),
            "• 松散项三".to_string(),
        ]
    );

    // 3. 父列表项 → 嵌套子列表保持 0 空行；子列表结束退回外层列表项自动补 1 行空行。
    let nested_src = "1. 第一大点\n   - 子项 A\n   - 子项 B\n2. 第二大点";
    let nested_texts: Vec<String> = render_wrapped_code_blocks(nested_src, 40)
        .iter()
        .map(MdLine::text)
        .collect();
    assert_eq!(
        nested_texts,
        vec![
            "1. 第一大点".to_string(),
            "• 子项 A".to_string(),
            "• 子项 B".to_string(),
            String::new(),
            "2. 第二大点".to_string(),
        ]
    );

    // 4. 同级不同类型列表切换（无序 ↔ 有序 ↔ 任务）即使源码无空行也自动补 1 行空行。
    let switch_src = "- 无序项\n1. 有序项\n- [x] 任务项";
    let switch_texts: Vec<String> = render_wrapped_code_blocks(switch_src, 40)
        .iter()
        .map(MdLine::text)
        .collect();
    assert_eq!(
        switch_texts,
        vec![
            "• 无序项".to_string(),
            String::new(),
            "1. 有序项".to_string(),
            String::new(),
            "[x] 任务项".to_string(),
        ]
    );
}

#[test]
fn assistant_report_layout_separates_sections_lists_and_paragraphs_while_non_assistant_stays_compact()
 {
    let src = [
        "已通过 `codegraph` 与 `codebase-memory-mcp` 核查完毕。",
        "",
        "## 核查结论",
        "",
        "**1. AGENTS.md 的两条描述更准确，允许保留**",
        "",
        "两点保留：",
        "- **`app/` 不是完全无 IO**：保留“主状态更新保持纯内存”的表述。",
        "- **`src/db/mod.rs` 确实承载连接打开**：保留。",
        "",
        "**2. 规范红线与单文件体量核查**",
        "",
        "全仓目前共 **19 个生产文件 > 1000 行**。",
        "",
        "测试文件同样已与规范脱节：单文件超 1500 行的测试共 **10 个**。",
    ]
    .join("\n");

    let assistant_texts: Vec<String> = render_wrapped_code_blocks(&src, 80)
        .iter()
        .map(MdLine::text)
        .collect();
    assert_eq!(
        assistant_texts,
        vec![
            "已通过 codegraph 与 codebase-memory-mcp 核查完毕。".to_string(),
            String::new(),
            "核查结论".to_string(),
            String::new(),
            "1. AGENTS.md 的两条描述更准确，允许保留".to_string(),
            String::new(),
            "两点保留：".to_string(),
            String::new(),
            "• app/ 不是完全无 IO：保留“主状态更新保持纯内存”的表述。".to_string(),
            "• src/db/mod.rs 确实承载连接打开：保留。".to_string(),
            String::new(),
            "2. 规范红线与单文件体量核查".to_string(),
            String::new(),
            "全仓目前共 19 个生产文件 > 1000 行。".to_string(),
            String::new(),
            "测试文件同样已与规范脱节：单文件超 1500 行的测试共 10 个。".to_string(),
        ]
    );

    // 紧凑模式（render_wrapped 与工具/汇报卡片 render_wrapped_literal_rules）继续保持无空行。
    for compact_lines in [
        render_wrapped(&src, 80),
        render_wrapped_literal_rules(&src, 80),
    ] {
        assert!(
            compact_lines.iter().all(|line| !line.text().is_empty()),
            "紧凑模式不得插入块间空行：{compact_lines:?}"
        );
    }

    // 思考块模式（render_wrapped_spaced）与正文产出完全一致的块间空行（不含代码块边框）。
    let thinking_texts: Vec<String> = render_wrapped_spaced(&src, 80)
        .iter()
        .map(MdLine::text)
        .collect();
    assert_eq!(thinking_texts, assistant_texts);

    // P1-3：列表项含松散续段（`\n\n` 引导）后进入下一条同级列表项，续段上下均空 1 行。
    let loose_cont = "1. step\n\n    explanation\n2. next";
    let loose_texts: Vec<String> = render_wrapped_code_blocks(loose_cont, 80)
        .iter()
        .map(MdLine::text)
        .collect();
    assert_eq!(
        loose_texts,
        vec![
            "1. step".to_string(),
            String::new(),
            "explanation".to_string(),
            String::new(),
            "2. next".to_string(),
        ]
    );
}

#[test]
fn thinking_render_wrapped_spaced_separates_code_blocks_without_chrome_and_keeps_edges_tight() {
    let src = [
        "",
        "先检查宽度限制。",
        "",
        "需要确认两点：",
        "- 主对话与面板是否统一",
        "- 极窄屏幕如何降级",
        "```rust",
        "let limit = width * 3 / 4;",
        "```",
        "结论是按整块 loading 限制。",
        "",
    ]
    .join("\n");

    let lines = render_wrapped_spaced(&src, 80);
    let texts: Vec<String> = lines.iter().map(MdLine::text).collect();
    assert_eq!(
        texts,
        vec![
            "先检查宽度限制。".to_string(),
            String::new(),
            "需要确认两点：".to_string(),
            String::new(),
            "• 主对话与面板是否统一".to_string(),
            "• 极窄屏幕如何降级".to_string(),
            String::new(),
            "let limit = width * 3 / 4;".to_string(),
            String::new(),
            "结论是按整块 loading 限制。".to_string(),
        ]
    );
    assert!(
        lines.iter().all(|line| line.code.is_none()),
        "思考块不得启用代码块边框或复制按钮：{lines:?}"
    );
    assert!(
        !texts.first().is_some_and(String::is_empty) && !texts.last().is_some_and(String::is_empty),
        "首尾不得产出多余空行：{texts:?}"
    );
}

#[test]
fn nested_plain_text_flow_and_list_tree_keep_diagram_indents_without_code_chrome() {
    // 1. V10：含 8 空格缩进的嵌套竖向流图，不得触发缩进代码块或在 Step 3 前插空行。
    let v10_src = [
        "Step 1: check Redis",
        "  ┃",
        "  ▼",
        "Step 2 (choose one)",
        "  ├─> [hit] return cached",
        "  └─> [miss] query DB",
        "        ┃",
        "        ▼",
        "Step 3: backfill Redis -> return",
    ]
    .join("\n");
    let v10_lines = render_wrapped_code_blocks(&v10_src, 80);
    assert!(
        v10_lines.iter().all(|line| line.code.is_none()),
        "8 空格嵌套流图不得触发代码块：{v10_lines:?}"
    );
    assert_eq!(
        v10_lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec![
            "Step 1: check Redis",
            "  ┃",
            "  ▼",
            "Step 2 (choose one)",
            "  ├─> [hit] return cached",
            "  └─> [miss] query DB",
            "        ┃",
            "        ▼",
            "Step 3: backfill Redis -> return",
        ]
    );
    assert_eq!(extract_code_block(&v10_src, 0), None);

    // 2. V07：列表内嵌套 `└─>` 树形续行必须按层级递增保留缩进，不得被抹平。
    let v07_src = "- item\n  └─> lvl1\n      └─> lvl2\n          └─> lvl3";
    let v07_lines = render_wrapped_code_blocks(v07_src, 80);
    assert!(
        v07_lines.iter().all(|line| line.code.is_none()),
        "列表内树形流图不得触发代码块：{v07_lines:?}"
    );
    let indents: Vec<u16> = v07_lines.iter().map(|line| line.indent).collect();
    assert_eq!(indents, vec![0, 2, 6, 10]);
    assert_eq!(
        v07_lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec!["• item", "└─> lvl1", "└─> lvl2", "└─> lvl3"]
    );
    assert_eq!(extract_code_block(v07_src, 0), None);

    // 3. V08：紧接 `▼` 且无空行的 6 空格纯文本续行，按 CommonMark §4.4 不得劫持为缩进代码块。
    let v08_src = "        ▼\n      当前页与 Tabs 段保持不变";
    let v08_lines = render_wrapped_code_blocks(v08_src, 80);
    assert!(
        v08_lines.iter().all(|line| line.code.is_none()),
        "无空行引导的 6 空格续行不得劫持为缩进代码块：{v08_lines:?}"
    );
    assert_eq!(
        v08_lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec!["        ▼", "      当前页与 Tabs 段保持不变"]
    );
    assert_eq!(extract_code_block(v08_src, 0), None);
}

#[test]
fn box_drawing_frame_preserves_inline_markdown_delimiters_verbatim() {
    let src = "┌Panel──┐\n│ `saved` *req* _opt_ ~~old~~ │\n└───────┘";
    let lines = render_wrapped_code_blocks(src, 80);
    assert!(
        lines.iter().all(|line| line.code.is_none()),
        "闭合字符框图不得触发代码块 chrome：{lines:?}"
    );
    assert_eq!(
        lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec![
            "┌Panel────────────────────────┐",
            "│ `saved` *req* _opt_ ~~old~~ │",
            "└─────────────────────────────┘",
        ]
    );
    assert_eq!(
        lines[1].spans,
        vec![
            ("│".to_string(), style::md_read_rule()),
            (
                " `saved` *req* _opt_ ~~old~~ ".to_string(),
                style::md_read_body()
            ),
            ("│".to_string(), style::md_read_rule()),
        ],
        "闭合框内行不得被拆分为行内 Markdown 样式片段，且左右框线为弱化灰"
    );
    for line in &lines {
        assert_eq!(line.width(), 31);
    }
}

#[test]
fn header_pure_zero_width_or_control_language_falls_back_to_text() {
    for src in [
        "```\u{200b}\nlet x = 1;\n```",
        "```\u{0007}\nlet x = 1;\n```",
    ] {
        let lines = render_wrapped_code_blocks(src, 24);
        let header = &lines[1];
        assert!(
            header.text().starts_with("┃ text ") && header.text().ends_with(" [c] ┃"),
            "纯零宽/控制字符语言标签应回退为 `text` 左对齐、`[c]` 右对齐：{:?}",
            header.text()
        );
        assert_eq!(header.width(), 24);
    }

    let outer_ctrl = render_wrapped_code_blocks("```\u{0007}rust\u{0007}\nlet x = 1;\n```", 24);
    assert!(
        outer_ctrl[1].text().starts_with("┃ rust ") && outer_ctrl[1].text().ends_with(" [c] ┃"),
        "首尾控制字符转为空格后应裁剪外侧空白：{:?}",
        outer_ctrl[1].text()
    );
}

#[test]
fn header_exact_layout_at_ultra_narrow_and_default_widths() {
    let src = "```rust\nx\n```";
    for (cols, expected_text, expected_cols) in [
        (1u16, "┃", (1, 1)),
        (2u16, "┃[", (1, 2)),
        (3u16, "┃[c", (1, 3)),
        (10u16, "┃ r… [c] ┃", (5, 8)),
    ] {
        let lines = render_wrapped_code_blocks(src, cols);
        assert_eq!(lines[1].text(), expected_text, "cols={cols}");
        assert_eq!(lines[1].width(), usize::from(cols), "cols={cols}");
        assert_eq!(
            lines[1].code,
            Some(CodeLineKind::Header {
                block_index: 0,
                lang: "rust".to_string(),
                button_cols: expected_cols,
            }),
            "cols={cols}"
        );
    }

    let default_header = super::header_line("rust", 0, None);
    assert_eq!(default_header.width(), 40);
    assert_eq!(
        default_header.text(),
        format!("┃ rust{}[c] ┃", " ".repeat(29))
    );
    assert_eq!(
        default_header.code,
        Some(CodeLineKind::Header {
            block_index: 0,
            lang: "rust".to_string(),
            button_cols: (35, 38),
        })
    );
}
