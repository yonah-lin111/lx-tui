//! 增量 Markdown 与全量渲染的逐行等价性回归。

use crate::ui::markdown_render::{IncrementalMarkdownState, MdLine, render_wrapped_code_blocks};

/// 逐步喂入每个字节边界，断言 `prefix + tail` 始终等于全量渲染。
fn assert_equivalent(source: &str, width: u16) {
    let mut state = IncrementalMarkdownState::default();
    let mut boundaries: Vec<usize> = source.char_indices().map(|(index, _)| index).collect();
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

/// 含全部块级语法的样张。
const COMPLEX: &str = "# 标题\n\
\n\
段落带 **粗体**、*斜体*、`行内代码`、~~删除线~~ 与 [链接](https://example.com)。\n\
\n\
- 顶层一\n\
  - 嵌套二\n\
    - 嵌套三\n\
- [x] 已完成\n\
- [ ] 未完成\n\
\n\
1. 有序一\n\
2. 有序二\n\
\n\
> 引用第一行\n\
> 引用第二行\n\
\n\
![图片](https://example.com/a.png)\n\
\n\
| 名称 | 数量 |\n\
| :--- | ---: |\n\
| 甲 | 1 |\n\
| 乙 | 22 |\n\
\n\
---\n\
\n\
```rust\n\
fn main() {\n\
    // 注释\n\
    let value = 42;\n\
\n\
    println!(\"{value}\");\n\
}\n\
```\n\
\n\
    缩进代码一\n\
    缩进代码二\n\
\n\
收尾段落。\n";

#[test]
fn incremental_matches_full_render_at_widths() {
    for width in [8u16, 20, 45, 96] {
        assert_equivalent(COMPLEX, width);
    }
}

/// 流式中的未闭合围栏、表格与缩进代码块。
#[test]
fn incremental_matches_full_render_while_blocks_are_open() {
    let open = "开头\n\n```rust\nfn a() {\n    let x = 1;\n";
    assert_equivalent(open, 24);
    assert_equivalent("表格前\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n| 3", 20);
    assert_equivalent("代码前\n\n    第一行\n\n    第二行\n", 30);
}

/// 超长围栏代码块逐行追加：稳定前缀必须持续增长，尾部只留未完成行。
#[test]
fn long_fence_commits_lines_as_they_complete() {
    let mut state = IncrementalMarkdownState::default();
    let mut source = String::from("```rust\n");
    let mut last_prefix_rows = 0usize;
    for line in 0..120 {
        source.push_str(&format!("let value_{line} = {line};\n"));
        let (prefix, _, tail) = state.update(&source, 40);
        assert!(prefix.len() >= last_prefix_rows, "稳定前缀不得回退");
        last_prefix_rows = prefix.len();
        assert!(tail.len() <= 2, "未闭合代码块只应留极短尾部：{tail:?}");
    }
    assert!(last_prefix_rows >= 120, "换行后的代码行应立即固化");
}

/// 内容被整体重写（rewind / 会话切换）时按前缀指纹重置，不沿用旧行。
#[test]
fn rewritten_source_resets_the_prefix() {
    let mut state = IncrementalMarkdownState::default();
    state.update("第一版内容\n第二行\n", 30);
    let (prefix, _, tail) = state.update("完全不同的内容\n", 30);
    let mut got = (*prefix).clone();
    got.extend(tail);
    assert_eq!(got, render_wrapped_code_blocks("完全不同的内容\n", 30));
}

/// 宽度变化必须全量重排（折行依赖宽度）。
#[test]
fn width_change_reflows_everything() {
    let source = "一段足够长的中英文 mixed 文本，用来验证折行宽度变化。\n";
    let mut state = IncrementalMarkdownState::default();
    state.update(source, 60);
    let (prefix, _, tail) = state.update(source, 20);
    let mut got = (*prefix).clone();
    got.extend(tail);
    assert_eq!(got, render_wrapped_code_blocks(source, 20));
}

/// 确定性伪随机块序列：覆盖标题/列表/引用/围栏/表格/缩进代码/空行的交错组合。
#[test]
fn randomized_block_sequences_match_full_render() {
    const PIECES: &[&str] = &[
        "# 标题",
        "## 二级标题",
        "普通段落 with **粗体** and `code`",
        "- 列表项",
        "  - 嵌套项",
        "1. 有序项",
        "- [x] 任务",
        "> 引用",
        "---",
        "```rust",
        "```",
        "    let x = 1;",
        "| a | b |",
        "| --- | --- |",
        "| 1 | 2 |",
        "    缩进代码",
        "",
    ];
    // 线性同余发生器：固定种子保证可复现。
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    for case in 0..6 {
        let mut source = String::new();
        for _ in 0..120 {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            source.push_str(PIECES[(seed >> 33) as usize % PIECES.len()]);
            source.push('\n');
        }
        let width = if case % 2 == 0 { 40 } else { 17 };
        let mut state = IncrementalMarkdownState::default();
        let mut checked = 0;
        for end in (0..=source.len()).step_by(7) {
            if !source.is_char_boundary(end) {
                continue;
            }
            let piece = &source[..end];
            let (prefix, _, tail) = state.update(piece, width);
            let mut got = (*prefix).clone();
            got.extend(tail);
            assert_eq!(
                got,
                render_wrapped_code_blocks(piece, width),
                "随机块序列 case={case} width={width} 前缀在第 {end} 字节处不一致"
            );
            checked += 1;
        }
        assert!(checked > 10, "必须覆盖足够多的流式前缀");
    }
}

/// 块间距与列表松紧/嵌套回退/引用块在任意字节流式边界下与全量渲染严格一致。
#[test]
fn block_and_list_spacing_transitions_match_full_render_at_every_char_boundary() {
    let sample = "\
开场结论段落第一行\n\
开场结论段落第二行\n\
\n\
## 核查结论\n\
\n\
**1. 第一部分标题段落**\n\
两点保留：\n\
- 紧凑项一\n\
  紧凑项一的缩进续行\n\
- 紧凑项二\n\
  - 子列表项 A\n\
  - 子列表项 B\n\
- 子列表退回外层项\n\
1. 同级切换有序项\n\
\n\
2. 松散有序项二\n\
\n\
    有序项二的缩进续段\n\
\n\
> 引用块一第一行\n\
> 引用块一第二行\n\
\n\
> 引用块二独立成块\n\
\n\
---\n\
| 模块 | 行数 |\n\
| --- | ---: |\n\
| app | 512 |\n\
收尾总结段落\n";
    for width in [80, 32, 16] {
        assert_equivalent(sample, width);
    }

    // P1-4：列表后接 4 空格缩进表格时，safe_line_count 同步列表栈而不将表头误判为缩进代码块提前固化。
    let list_indented_table = "- 列表项\n    | A | B |\n  | --- | --- |\n  | 1 | 2 |\n";
    assert_equivalent(list_indented_table, 60);
}

/// 混合多级纯文本流图（含 8 空格竖线与 6 空格续行）、闭合字符框图、缩进代码块与围栏代码块的增量等价性。
#[test]
fn plain_text_diagrams_and_box_frames_match_full_render_incrementally() {
    let sample = "\
Step 1: check cache\n\
  │\n\
  ▼\n\
Step 2 (choose one)\n\
  ├─> [hit] return cached\n\
  └─> [miss] query DB\n\
        │\n\
        ▼\n\
      当前页与 Tabs 段保持不变\n\
\n\
- item\n\
  └─> lvl1\n\
      └─> lvl2\n\
          └─> lvl3\n\
\n\
┌Panel──┐\n\
│ `saved` *req* _opt_ ~~old~~ │\n\
└───────┘\n\
\n\
    indented_after_blank();\n\
    second_indented_line();\n\
\n\
```rust\n\
fn main() {\n\
    println!(\"ok\");\n\
}\n\
```\n\
\n\
Done.\n";
    for width in [80u16, 36, 16] {
        assert_equivalent(sample, width);
    }
}

/// P1-1：裸框图含空左边框 `│`/`║` 时，在任意字节边界下流式增量与全量渲染严格一致。
#[test]
fn bare_box_diagrams_with_empty_bars_match_full_render_incrementally() {
    for sample in [
        "┌──────┐\n│\nplain\n└──────┘\n",
        "┌──────┐\n│ foo\n│\nplain\n└──────┘\n",
        "┌──────┐\n│\n│\n└──────┘\n",
        "┌──────┐\n│ foo\n\nplain\n└──────┘\n",
    ] {
        for width in [80u16, 24] {
            assert_equivalent(sample, width);
        }
    }
}

/// 思考块流式增量渲染（`RenderOptions::THINKING`）在任意 UTF-8 分片边界下与 `render_wrapped_spaced` 严格逐行等价。
#[test]
fn thinking_streaming_matches_render_wrapped_spaced_incrementally() {
    let sample = "\
## 推理步骤\n\
\n\
先检查 `queries.rs` 与 `paint/thinking.rs`：\n\
- 列表项一\n\
  - 子项 A\n\
- 列表项二\n\
\n\
```rust\n\
fn check() {\n\
\n\
    let x = 1;\n\
}\n\
```\n\
\n\
| 列A | 列B |\n\
| --- | --- |\n\
| 1 | 2 |\n\
\n\
结论：增量前缀可跨帧复用。\n";
    for width in [80u16, 32] {
        let mut state = IncrementalMarkdownState::default();
        let mut acc = String::new();
        for ch in sample.chars() {
            acc.push(ch);
            let (prefix, _, tail) = state.update_thinking(&acc, width);
            let mut got = (*prefix).clone();
            got.extend(tail);
            let expected = crate::ui::markdown_render::render_wrapped_spaced(&acc, width);
            assert_eq!(
                got,
                expected,
                "update_thinking mismatch at width={width}, len={}",
                acc.len()
            );
        }
    }
}
