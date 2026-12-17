//! `render_wrapped_spaced`（思考块 Markdown 块间空行）的边界与回归测试。

use super::{MdLine, render_wrapped_spaced};

fn texts(src: &str, width: u16) -> Vec<String> {
    render_wrapped_spaced(src, width)
        .iter()
        .map(MdLine::text)
        .collect()
}

#[test]
fn empty_and_unclosed_borderless_fences_emit_no_spurious_blank_lines() {
    // 开头空围栏 + 正文：不得产生前导空行（避免思考块 `└─ ` 落空行）。
    assert_eq!(texts("```\n```\nafter", 80), vec!["after"]);
    assert_eq!(texts("```\n```\n```\n```\nafter", 80), vec!["after"]);

    // 段落间夹空围栏：无源码空行时不插双空行；有源码空行时保留单空行。
    assert_eq!(
        texts("before\n```\n```\nafter", 80),
        vec!["before", "after"]
    );
    assert_eq!(
        texts("before\n\n```\n```\nafter", 80),
        vec!["before", "", "after"]
    );

    // 结尾空围栏 / 流式截断未闭合空围栏：不得产生尾随空行。
    assert_eq!(texts("before\n```\n```", 80), vec!["before"]);
    assert_eq!(texts("before\n```rust", 80), vec!["before"]);
    assert_eq!(texts("before\n```rust\n", 80), vec!["before"]);

    // 列表内空围栏：不拆散紧凑列表且不产生双空行。
    assert_eq!(texts("- a\n  ```\n  ```\n- b", 80), vec!["• a", "• b"]);
}

#[test]
fn borderless_fences_strip_leading_trailing_blanks_but_keep_internal_blanks() {
    // 纯空白围栏视为空块，不产出伪空行。
    assert!(texts("```\n\n```", 80).is_empty());
    assert_eq!(
        texts("before\n```\n\n```\nafter", 80),
        vec!["before", "after"]
    );

    // 围栏内首尾空行剥离，仅在块外各保留 1 行块间空行。
    assert_eq!(texts("```\n\nlet x = 1;\n```", 80), vec!["let x = 1;"]);
    assert_eq!(
        texts("before\n```\n\nlet x = 1;\n\n```\nafter", 80),
        vec!["before", "", "let x = 1;", "", "after"]
    );

    // 围栏内部夹在非空代码行之间的空行保持完整。
    assert_eq!(
        texts("before\n```rust\nlet a = 1;\n\nlet b = 2;\n```\nafter", 80),
        vec!["before", "", "let a = 1;", "", "let b = 2;", "", "after"]
    );
}

#[test]
fn indented_code_and_list_code_blocks_preserve_single_spacing() {
    let src = "Intro\n\n    let a = 1;\n\n    let b = 2;\n\nOutro";
    assert_eq!(
        texts(src, 80),
        vec!["Intro", "", "let a = 1;", "", "let b = 2;", "", "Outro"]
    );

    let list_code = "- step 1\n  ```sh\n  cargo test\n  ```\n- step 2";
    assert_eq!(
        texts(list_code, 80),
        vec!["• step 1", "", "  cargo test", "", "• step 2"]
    );
}
