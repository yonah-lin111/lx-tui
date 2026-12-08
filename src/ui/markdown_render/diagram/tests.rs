//! 字符图表围栏自动拆壳、两阶段闭合对齐、边框着色与流式等价性单测。

use crate::ui::markdown_render::{
    CodeLineKind, IncrementalMarkdownState, MdLine, display_width, extract_code_block,
    render_wrapped_code_blocks,
};
use crate::ui::style;

use super::{is_box_border_char, is_diagram_fence_lang, render_preview_diagram};

fn assert_incremental_matches_full(source: &str, width: u16) {
    let mut state = IncrementalMarkdownState::default();
    let mut boundaries: Vec<usize> = source.char_indices().map(|(idx, _)| idx).collect();
    boundaries.push(source.len());
    for end in boundaries {
        let piece = &source[..end];
        let (prefix, _, tail) = state.update(piece, width);
        let mut got: Vec<MdLine> = (*prefix).clone();
        got.extend(tail);
        assert_eq!(
            got,
            render_wrapped_code_blocks(piece, width),
            "width={width} 前缀在第 {end} 字节处与全量渲染不一致"
        );
    }
}

fn assert_border_and_text_styles(line: &MdLine) {
    for (text, span_style) in &line.spans {
        let all_border = text.chars().all(is_box_border_char);
        let none_border = text.chars().all(|ch| !is_box_border_char(ch));
        assert!(
            all_border || none_border,
            "span 不应混杂框线与正文：{text:?}"
        );
        if all_border {
            assert_eq!(
                *span_style,
                style::md_read_rule(),
                "框线字符样式应为 md_read_rule：{text:?}"
            );
        } else {
            assert_eq!(
                *span_style,
                style::md_read_body(),
                "框内正文样式应为 md_read_body：{text:?}"
            );
        }
    }
}

#[test]
fn turn5_layout_a_fenced_regression_unwraps_and_closes_to_58_cols() {
    // 真实会话 `sess-18ead8f4dab974f8-0` Turn 5 Layout A：
    // 14 行外包裸 ``` 围栏，其中第 6 行与第 13 行为 57 列、其余 12 行为 58 列。
    let layout_a = [
        "```",
        "┌────────────────────────────────────────────────────────┐",
        "│  lx Admin                                 [⚙]  [User]  │",
        "├────────────────────────────────────────────────────────┤",
        "│  Dashboard   │  Users                  [Export] [+ New]│",
        "│  Users     ◀ │  ┌──────────────────────────────────┐   │",
        "│  Roles       │  │ [Search email     ] [All v] [⟳] │   │",
        "│  Audit Logs  │  ├────────────┬─────────┬───────┬───┤   │",
        "│  Settings    │  │ Name       │ Role    │ State │Op │   │",
        "│              │  ├────────────┼─────────┼───────┼───┤   │",
        "│              │  │ Ada        │ Admin   │ Active│[E]│   │",
        "│              │  │ Bob        │ Viewer  │ Idle  │[E]│   │",
        "│              │  └────────────┴─────────┴───────┴───┘   │",
        "│              │  1–20 of 348                   [◀] [▶] │",
        "└──────────────┴─────────────────────────────────────────┘",
        "```",
    ]
    .join("\n");

    let lines = render_wrapped_code_blocks(&layout_a, 80);
    assert_eq!(lines.len(), 14, "拆壳后应恰好输出 14 行：{lines:?}");
    assert!(
        lines.iter().all(|line| line.code.is_none()),
        "拆壳后不得带任何代码块 chrome：{lines:?}"
    );
    for (idx, line) in lines.iter().enumerate() {
        assert_eq!(
            line.width(),
            58,
            "第 {} 行列宽应闭合为 58：{:?}",
            idx + 1,
            line.text()
        );
        assert_border_and_text_styles(line);
    }
    assert_eq!(
        lines[5].text(),
        "│  Roles       │  │ [Search email     ] [All v] [⟳]  │   │",
        "第 6 行内嵌子框缺失的 1 列应由 Pass 1 补在内框右竖线前，外框 58 列同步保持闭合"
    );
    assert_eq!(
        lines[12].text(),
        "│              │  1–20 of 348                   [◀] [▶]  │",
        "第 13 行缺失的 1 列应由 Pass 2 补在外框右竖线前"
    );
    assert_eq!(extract_code_block(&layout_a, 0), None);
}

#[test]
fn fenced_diagram_languages_unwrap_while_real_code_and_plain_logs_stay_code_blocks() {
    for lang in [
        "",
        "text",
        "TEXT",
        "plaintext",
        "plain",
        "txt",
        "ascii",
        "diagram",
        "box",
        "wireframe",
        "layout",
        "flowchart",
        "flow",
        "art",
    ] {
        assert!(is_diagram_fence_lang(lang), "lang={lang}");
        let src = format!("```{lang}\n┌────┐\n│ ok │\n└────┘\n```");
        let lines = render_wrapped_code_blocks(&src, 60);
        assert!(
            lines.iter().all(|line| line.code.is_none()),
            "lang={lang} 应自动拆壳：{lines:?}"
        );
        assert_eq!(extract_code_block(&src, 0), None);
    }

    // 真实编程语言即使内部字符串含框线字符，也绝不拆壳。
    for lang in ["rust", "ts", "json", "python", "bash"] {
        assert!(!is_diagram_fence_lang(lang), "lang={lang}");
        let src = format!("```{lang}\nlet s = \"┌────┐\\n│ ok │\\n└────┘\";\n```");
        let lines = render_wrapped_code_blocks(&src, 60);
        assert!(
            lines
                .iter()
                .any(|line| line.code == Some(CodeLineKind::Body)),
            "真实语言 `{lang}` 不得被拆壳"
        );
        assert!(extract_code_block(&src, 0).is_some());
    }

    // 裸 ``` 或 ```text 中的普通日志/列表不得被误拆壳。
    let plain_log = [
        "```text",
        "2026-11-24 INFO server started",
        "2026-11-24 INFO retry -> fallback",
        "2026-11-24 INFO ready",
        "```",
    ]
    .join("\n");
    let log_lines = render_wrapped_code_blocks(&plain_log, 60);
    assert!(
        log_lines
            .iter()
            .any(|line| matches!(line.code, Some(CodeLineKind::Header { block_index: 0, .. }))),
        "普通日志必须保留代码块头部与复制按钮"
    );
    assert_eq!(
        extract_code_block(&plain_log, 0).as_deref(),
        Some(
            "2026-11-24 INFO server started\n2026-11-24 INFO retry -> fallback\n2026-11-24 INFO ready"
        )
    );
}

#[test]
fn unwrapped_diagram_before_real_rust_block_keeps_copy_button_index_zero() {
    let src = [
        "```",
        "┌──────┐",
        "│ View │",
        "└──────┘",
        "```",
        "",
        "```rust",
        "fn main() {",
        "    println!(\"hello\");",
        "}",
        "```",
    ]
    .join("\n");

    let rendered = render_wrapped_code_blocks(&src, 60);
    let headers: Vec<usize> = rendered
        .iter()
        .filter_map(|line| match line.code {
            Some(CodeLineKind::Header { block_index, .. }) => Some(block_index),
            _ => None,
        })
        .collect();
    assert_eq!(headers, vec![0], "拆壳图表后首个真实代码块序号应为 0");
    assert_eq!(
        extract_code_block(&src, 0).as_deref(),
        Some("fn main() {\n    println!(\"hello\");\n}")
    );
    assert_eq!(extract_code_block(&src, 1), None);
}

#[test]
fn box_normalization_fixes_missing_right_bar_ascii_pipe_nested_box_cjk_and_title() {
    // 1. 缺失右侧 `│` + 误写 ASCII `|` + 标题顶边拉长。
    let messy = [
        "┌Panel──┐",
        "│ alpha",
        "│ beta  |",
        "│ 中文宽字符 │",
        "└───────┘",
    ]
    .join("\n");
    let messy_lines = render_wrapped_code_blocks(&messy, 60);
    let expected_w = display_width("│ 中文宽字符 │");
    assert_eq!(expected_w, 14);
    assert_eq!(
        messy_lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec![
            "┌Panel───────┐",
            "│ alpha      │",
            "│ beta       │",
            "│ 中文宽字符 │",
            "└────────────┘",
        ]
    );
    for line in &messy_lines {
        assert_eq!(line.width(), expected_w);
        assert_border_and_text_styles(line);
    }

    // 2. 嵌套子框某行短 2 列（即使外框已用尾部空格凑齐），Pass 1 优先闭合子框。
    let nested = [
        "┌──────────────────┐",
        "│ ┌──────────┐     │",
        "│ │ inner  │       │",
        "│ └──────────┘     │",
        "└──────────────────┘",
    ]
    .join("\n");
    let nested_lines = render_wrapped_code_blocks(&nested, 60);
    assert_eq!(
        nested_lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec![
            "┌──────────────────┐",
            "│ ┌──────────┐     │",
            "│ │ inner    │     │",
            "│ └──────────┘     │",
            "└──────────────────┘",
        ]
    );
    for line in &nested_lines {
        assert_eq!(line.width(), 20);
        assert_border_and_text_styles(line);
    }

    // 3. 双线框与圆角框同样正确补齐与分色。
    let double_box = "╔══╗\n║ hello ║\n╚══╝";
    let double_lines = render_wrapped_code_blocks(double_box, 60);
    assert_eq!(
        double_lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec!["╔═══════╗", "║ hello ║", "╚═══════╝"]
    );
    for line in &double_lines {
        assert_border_and_text_styles(line);
    }
}

#[test]
fn fenced_flow_diagram_unwraps_without_code_chrome_preserving_indents() {
    let src = [
        "```",
        "Step 1: validate input -> write DB",
        "  │",
        "  ▼",
        "Step 2 (choose one)",
        "  ├─> [when valid] save state -> emit Saved",
        "  └─> [when invalid] show error -> keep open",
        "```",
    ]
    .join("\n");
    let lines = render_wrapped_code_blocks(&src, 80);
    assert!(
        lines.iter().all(|line| line.code.is_none()),
        "围栏流图应自动拆壳：{lines:?}"
    );
    assert_eq!(
        lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec![
            "Step 1: validate input -> write DB",
            "  │",
            "  ▼",
            "Step 2 (choose one)",
            "  ├─> [when valid] save state -> emit Saved",
            "  └─> [when invalid] show error -> keep open",
        ]
    );
    assert_eq!(extract_code_block(&src, 0), None);
}

#[test]
fn streaming_incremental_matches_full_render_for_fenced_and_bare_diagrams() {
    let mixed = [
        "Intro paragraph.",
        "",
        "```",
        "┌─────────┐",
        "│ Header",
        "│ body  |",
        "└─────────┘",
        "```",
        "",
        "```text",
        "2026-11-24 line 1",
        "2026-11-24 line 2",
        "2026-11-24 line 3",
        "2026-11-24 line 4",
        "2026-11-24 line 5",
        "```",
        "",
        "```",
        "┌─────────┐",
        "plain line 1",
        "plain line 2",
        "plain line 3",
        "plain line 4",
        "plain line 5",
        "```",
        "",
        "┌Title┐",
        "│ wide content row │",
        "└─────┘",
        "",
        "```rust",
        "let x = 1;",
        "```",
        "",
        "Tail.",
    ]
    .join("\n");

    for width in [80u16, 32] {
        assert_incremental_matches_full(&mixed, width);
    }

    // 未闭合图表围栏与未闭合裸框图在流式末尾也必须逐字等价。
    let open_fenced = "Intro\n\n```\n┌────┐\n│ hi\n";
    let open_bare = "Intro\n\n┌────┐\n│ hi\n";
    assert_incremental_matches_full(open_fenced, 40);
    assert_incremental_matches_full(open_bare, 40);
}

#[test]
fn render_preview_diagram_unwraps_fenced_box_closes_borders_and_mutes_rules() {
    let src = [
        "```text",
        "┌Panel──┐",
        "│ `raw` *text*",
        "│ ok    |",
        "└───────┘",
        "```",
    ]
    .join("\n");
    let lines = render_preview_diagram(&src);
    assert_eq!(lines.len(), 4);
    assert_eq!(
        lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec![
            "┌Panel────────┐",
            "│ `raw` *text*│",
            "│ ok          │",
            "└─────────────┘",
        ]
    );
    for line in &lines {
        assert!(line.code.is_none());
        assert_eq!(line.width(), 15);
        assert_border_and_text_styles(line);
    }
}

#[test]
fn render_preview_diagram_expands_tabs_and_preserves_plain_lines_and_empty_inputs() {
    let inside_tab = "┌──┐\n│\tx│\n└──┘";
    let inside_lines = render_preview_diagram(inside_tab);
    assert_eq!(
        inside_lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec!["┌────┐", "│   x│", "└────┘"]
    );
    for line in &inside_lines {
        assert_border_and_text_styles(line);
    }

    let indented_tab = "\t┌──┐\n\t│a│\n\t└──┘";
    let indented_lines = render_preview_diagram(indented_tab);
    assert_eq!(indented_lines.len(), 3);
    for line in &indented_lines {
        assert_eq!(line.indent, 4);
        assert_border_and_text_styles(line);
    }
    assert_eq!(
        indented_lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec!["┌──┐", "│a │", "└──┘"]
    );

    let plain = "  Header\n\n    -> step 1\n  └─> step 2";
    let plain_lines = render_preview_diagram(plain);
    assert_eq!(
        plain_lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec!["  Header", "", "    -> step 1", "  └─> step 2"]
    );
    for line in &plain_lines {
        for (_, span_style) in &line.spans {
            assert_eq!(*span_style, style::md_read_body());
        }
    }

    assert_eq!(render_preview_diagram("").len(), 1);
    assert_eq!(render_preview_diagram("   \n  ").len(), 2);
}

#[test]
fn bare_box_with_empty_vertical_bars_matches_full_render_incrementally() {
    let cases = [
        "┌──────┐\n│\nplain\n└──────┘\n",
        "┌──────┐\n│ foo\n│\nplain\n└──────┘\n",
        "┌──────┐\n│\n│\n└──────┘\n",
        "┌──────┐\n│ foo\n\nplain\n└──────┘\n",
        "┌──────┐\n│\n│ foo\nplain\n└──────┘\n",
        "╔══════╗\n║\nplain\n╚══════╝\n",
    ];
    for case in cases {
        for width in [80u16, 32, 16] {
            assert_incremental_matches_full(case, width);
        }
    }

    // `│` 后紧跟普通文本 `plain` 时不得跨行拉入后续 `└──────┘`。
    let split_lines = render_wrapped_code_blocks("┌──────┐\n│\nplain\n└──────┘\n", 80);
    assert_eq!(
        split_lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec!["┌──────┐", "│", "plain", "└──────┘"]
    );

    // 连续空竖线后紧跟底边时整体闭合为 8 列框图。
    let closed_lines = render_wrapped_code_blocks("┌──────┐\n│\n│\n└──────┘\n", 80);
    assert_eq!(
        closed_lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec!["┌──────┐", "│      │", "│      │", "└──────┘"]
    );
    for line in &closed_lines {
        assert_border_and_text_styles(line);
    }
}

#[test]
fn tree_and_code_branch_literals_stay_code_blocks_while_parallel_and_elongated_flows_unwrap() {
    // 1. 含 `│` 隔行的 `tree` 目录树必须保留完整代码块 chrome 与 `[❐]`。
    let tree_src = ["```", "project/", "├─ src/", "│", "└─ Cargo.toml", "```"].join("\n");
    let tree_lines = render_wrapped_code_blocks(&tree_src, 60);
    assert!(
        tree_lines
            .iter()
            .any(|line| matches!(line.code, Some(CodeLineKind::Header { block_index: 0, .. }))),
        "`tree` 目录树不得被误拆壳：{tree_lines:?}"
    );
    assert!(extract_code_block(&tree_src, 0).is_some());

    // 2. 无语言围栏中包含 `"├─>"` 字符串字面量的代码不得被误拆壳。
    let code_src = [
        "```",
        "fn is_branch(s: &str) -> bool {",
        "    s.contains(\"├─>\")",
        "}",
        "```",
    ]
    .join("\n");
    let code_lines = render_wrapped_code_blocks(&code_src, 60);
    assert!(
        code_lines
            .iter()
            .any(|line| matches!(line.code, Some(CodeLineKind::Header { block_index: 0, .. }))),
        "含 `\"├─>\"` 字面量的无语言代码不得被误拆壳：{code_lines:?}"
    );
    assert!(extract_code_block(&code_src, 0).is_some());

    // 3. 以 `▼`/`▲` 开头的普通说明文本不得按流图拆壳。
    let prose_src = [
        "```text",
        "▼ Details",
        "Click to expand",
        "▲ Collapse",
        "```",
    ]
    .join("\n");
    let prose_lines = render_wrapped_code_blocks(&prose_src, 60);
    assert!(
        prose_lines
            .iter()
            .any(|line| matches!(line.code, Some(CodeLineKind::Header { block_index: 0, .. }))),
        "含 `▼`/`▲` 的普通说明不得被误拆壳：{prose_lines:?}"
    );

    // 4. 并行双竖柱 + 加长分支箭头流图必须正确拆壳。
    let parallel_src = [
        "```",
        "A          B",
        "│          │",
        "├───> C    └───> D",
        "```",
    ]
    .join("\n");
    let parallel_lines = render_wrapped_code_blocks(&parallel_src, 60);
    assert!(
        parallel_lines.iter().all(|line| line.code.is_none()),
        "并行竖柱与加长分支箭头流图应自动拆壳：{parallel_lines:?}"
    );
    assert_eq!(
        parallel_lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec!["A          B", "│          │", "├───> C    └───> D"]
    );
    assert_eq!(extract_code_block(&parallel_src, 0), None);

    // 5. 常规顺序流图与分支流图继续正常拆壳。
    for flow in [
        "```\nStep A\n│\n▼\nStep B\n```",
        "```\nStep A\n├─> Branch 1\n└─> Branch 2\n```",
    ] {
        let lines = render_wrapped_code_blocks(flow, 60);
        assert!(
            lines.iter().all(|line| line.code.is_none()),
            "常规流图应正常拆壳：{flow} -> {lines:?}"
        );
        assert_eq!(extract_code_block(flow, 0), None);
    }
}

#[test]
fn chat_history_unwrapped_and_bare_diagrams_sanitize_tabs_and_control_chars() {
    // 1. 拆壳围栏框图里的 `\t` 按 4 列制表位对齐，`\x1b` 转为空格。
    let fenced = "```text\n┌──┐\n│\tx\x1b│\n└──┘\n```";
    let fenced_lines = render_wrapped_code_blocks(fenced, 60);
    assert_eq!(
        fenced_lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec!["┌─────┐", "│   x │", "└─────┘"]
    );
    for line in &fenced_lines {
        assert!(!line.text().chars().any(|ch| ch == '\t' || ch.is_control()));
        assert_border_and_text_styles(line);
    }

    // 2. 聊天区裸框图里的 `\t` 与 `\x1b` 同样净化与对齐。
    let bare = "┌──┐\n│\tx\x1b│\n└──┘";
    let bare_lines = render_wrapped_code_blocks(bare, 60);
    assert_eq!(
        bare_lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec!["┌─────┐", "│   x │", "└─────┘"]
    );
    for line in &bare_lines {
        assert!(!line.text().chars().any(|ch| ch == '\t' || ch.is_control()));
        assert_border_and_text_styles(line);
    }

    // 3. 拆壳纯文本流图正文里的 `\t` 与 `\x1b` 同样展开并净化。
    let flow = "```\nStep 1\t->\tStep 2\n  │\n  ▼\nDone\x1b!\n```";
    let flow_lines = render_wrapped_code_blocks(flow, 60);
    assert_eq!(
        flow_lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec!["Step 1  ->  Step 2", "  │", "  ▼", "Done !"]
    );
    for line in &flow_lines {
        assert!(!line.text().chars().any(|ch| ch == '\t' || ch.is_control()));
    }
}

#[test]
fn pass1_aligns_left_column_and_side_by_side_inner_boxes() {
    // 1. 左侧嵌套子框 + 右侧分栏 `│ side`。
    let left_col = [
        "┌─────────────────┐",
        "│ ┌────┐ │ side   │",
        "│ │ a │  │ side   │",
        "│ └────┘ │ side   │",
        "└─────────────────┘",
    ]
    .join("\n");
    let left_lines = render_wrapped_code_blocks(&left_col, 60);
    assert_eq!(
        left_lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec![
            "┌─────────────────┐",
            "│ ┌────┐ │ side   │",
            "│ │ a  │ │ side   │",
            "│ └────┘ │ side   │",
            "└─────────────────┘",
        ]
    );
    for line in &left_lines {
        assert_eq!(line.width(), 19);
        assert_border_and_text_styles(line);
    }

    // 2. 并排两个嵌套子框各自独立闭合对齐。
    let side_by_side = [
        "┌─────────────────────┐",
        "│ ┌────┐   ┌──────┐   │",
        "│ │ a │    │ b   │    │",
        "│ └────┘   └──────┘   │",
        "└─────────────────────┘",
    ]
    .join("\n");
    let sbs_lines = render_wrapped_code_blocks(&side_by_side, 60);
    assert_eq!(
        sbs_lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec![
            "┌─────────────────────┐",
            "│ ┌────┐   ┌──────┐   │",
            "│ │ a  │   │ b    │   │",
            "│ └────┘   └──────┘   │",
            "└─────────────────────┘",
        ]
    );
    for line in &sbs_lines {
        assert_eq!(line.width(), 23);
        assert_border_and_text_styles(line);
    }

    // 3. 左侧多列表格内嵌子框 + 右侧分栏 `│ side`。
    let left_table = [
        "┌──────────────────────┐",
        "│ ┌───┬───┐ │ side     │",
        "│ │ x │ y│  │ side     │",
        "│ └───┴───┘ │ side     │",
        "└──────────────────────┘",
    ]
    .join("\n");
    let table_lines = render_wrapped_code_blocks(&left_table, 60);
    assert_eq!(
        table_lines.iter().map(MdLine::text).collect::<Vec<_>>(),
        vec![
            "┌──────────────────────┐",
            "│ ┌───┬───┐ │ side     │",
            "│ │ x │ y │ │ side     │",
            "│ └───┴───┘ │ side     │",
            "└──────────────────────┘",
        ]
    );
    for line in &table_lines {
        assert_eq!(line.width(), 24);
        assert_border_and_text_styles(line);
    }
}
