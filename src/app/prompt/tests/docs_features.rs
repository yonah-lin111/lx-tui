//! Docs 编辑器特性门控（`PromptFeatures::DOCS`）单测：
//! 禁用 `/` 斜杠命令与 `&&&`/`+++` 模板块，保留 `@` 提及、`References`、`md` 块命令与粘贴面板。

use std::path::PathBuf;

use crate::app::markdown::{MentionEntry, ReferKind};
use crate::app::prompt::{Prompt, PromptFeatures};
use crate::tiling::PaneId;

fn docs_editor(cols: u16, rows: u16) -> Prompt {
    let mut prompt = Prompt::new_docs(PaneId::from_raw_for_test(9));
    prompt.resize(cols, rows);
    prompt
}

#[test]
fn docs_editor_exposes_docs_features_and_disables_slash_commands() {
    let mut prompt = docs_editor(40, 10);
    assert_eq!(prompt.features(), PromptFeatures::DOCS);

    prompt.insert_str("/");
    assert!(prompt.slash_panel().is_none(), "Docs 禁用 `/` 斜杠命令面板");

    prompt.insert_str("add");
    assert!(prompt.slash_panel().is_none());
    assert!(!prompt.slash_confirm());
}

#[test]
fn docs_editor_treats_template_and_supple_markers_as_plain_lines() {
    let mut prompt = docs_editor(40, 12);
    let raw = "&&& addTemplate --start {title: My Task}\n{wt: dev}\n+++ add --start\n- Reference: foo\n+++ add --end\n&&& addTemplate --end";
    prompt.set_text(raw);

    let rows = prompt.visual_rows();
    assert!(
        rows.iter().all(|row| !row.top_border),
        "Docs 不生成模板块视觉顶边行"
    );
    assert_eq!(rows.len(), 6);
    assert_eq!(prompt.cursor_cell(), Some((5, 21)));

    // `{title: ...}` 与 `{wt: ...}` 不再是受保护只读行，允许自由编辑。
    let title_offset = prompt.text().find("My Task").expect("title");
    prompt.set_cursor_offset_for_test(title_offset);
    prompt.insert_str("Edited ");
    assert!(prompt.text().contains("Edited My Task"));

    let wt_offset = prompt.text().find("dev").expect("wt");
    prompt.set_cursor_offset_for_test(wt_offset);
    prompt.insert_str("main-");
    assert!(prompt.text().contains("{wt: main-dev}"));
    assert!(prompt.block_binding().is_none());
}

#[test]
fn docs_editor_keeps_md_block_mention_and_full_doc_refer_panels() {
    let mut prompt = docs_editor(40, 12);

    // 1. md 块命令面板 `#` 正常工作。
    prompt.insert_str("#");
    assert!(prompt.panel().is_some());
    assert!(prompt.panel_confirm());
    assert_eq!(prompt.text(), "# ");

    // 2. `@` 面板正常打开并插入提及。
    prompt.set_mention_root(Some(PathBuf::from("/repo")));
    prompt.insert_str("\n@lib");
    let (generation, _) = prompt.take_mention_scan_request().expect("scan requested");
    prompt.apply_mention_entries(
        generation,
        vec![MentionEntry {
            path: "src/lib.rs".into(),
            is_directory: false,
        }],
    );
    assert!(prompt.mention().is_some());
    assert!(prompt.mention_confirm());
    assert!(prompt.text().contains("@src/lib.rs "));

    // 3. `References` 面板跨 `&&&` 伪文本作用域（全篇文档共享候选）。
    prompt.insert_str("\n&&& addTemplate --start\n");
    let ref_text =
        crate::app::markdown::format_reference(ReferKind::File, &PathBuf::from("docs/guide.md"))
            .expect("format reference");
    prompt.insert_str(&ref_text);
    prompt.insert_str("\n&&& addTemplate --end\ngui");
    assert!(
        prompt.refer_panel().is_some(),
        "Docs 全文共享 References 面板"
    );
    assert!(prompt.refer_confirm());
    assert!(prompt.text().ends_with(&format!("{ref_text} ")));
}
