//! Docs 编辑器特性门控（`PromptFeatures::DOCS`）单测：
//! 启用纯 Markdown `/` 斜杠命令、禁用 `&&&`/`+++` 模板块，保留 `@` 提及、`References`、`md` 块命令与粘贴面板。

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
fn docs_editor_exposes_docs_features_and_enables_md_slash_commands() {
    let mut prompt = docs_editor(40, 10);
    assert_eq!(prompt.features(), PromptFeatures::DOCS);

    // 1. 输入 `/` 打开 Docs 纯 Markdown 命令面板：含 5 个内置模板，不含 &&&/+++/worktree/todo。
    prompt.insert_str("/");
    let panel = prompt.slash_panel().expect("Docs `/` 命令面板打开");
    let names: Vec<&str> = panel
        .items()
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(names, ["note", "meeting", "checklist", "table", "callout"]);

    // 2. 过滤 `/no` 并确认：整行替换为 `# \n\n- `，光标落在 `# ` 之后。
    prompt.insert_str("no");
    assert!(prompt.slash_confirm());
    assert_eq!(prompt.text(), "# \n\n- ");
    assert_eq!(prompt.cursor(), 2);

    // 3. 注入自定义纯 Markdown 命令（docsMD）并忽略意外传入的 AgentBlock，确认正常插入。
    prompt.set_custom_commands(vec![
        crate::app::markdown::SlashItem::custom_markdown(
            "standup",
            crate::app::markdown::CommandSource::User,
            crate::app::markdown::SlashScope::Global,
            "## Standup\n\n- Done:\n- Next:",
            "Daily standup",
        ),
        crate::app::markdown::SlashItem::custom_block(
            "ignored",
            crate::app::markdown::CommandSource::User,
            None,
            "block body",
            "Should not appear",
        ),
    ]);
    prompt.set_text("");
    prompt.insert_str("/stand");
    let custom_panel = prompt.slash_panel().expect("custom docs slash panel");
    let custom_names: Vec<&str> = custom_panel
        .items()
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(custom_names, ["standup"]);
    assert!(prompt.slash_confirm());
    assert_eq!(prompt.text(), "## Standup\n\n- Done:\n- Next:");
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
    let generation = prompt
        .take_mention_scan_request()
        .expect("scan requested")
        .generation();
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

#[test]
fn set_custom_commands_only_refreshes_when_commands_panel_is_open() {
    let custom_a = || {
        vec![crate::app::markdown::SlashItem::custom_markdown(
            "alpha",
            crate::app::markdown::CommandSource::User,
            crate::app::markdown::SlashScope::Global,
            "alpha body",
            "Alpha",
        )]
    };
    let custom_b = || {
        vec![crate::app::markdown::SlashItem::custom_markdown(
            "beta",
            crate::app::markdown::CommandSource::User,
            crate::app::markdown::SlashScope::Global,
            "beta body",
            "Beta",
        )]
    };

    // 1. Esc 压制态：后台重载自定义命令不得把 `/` 面板重新弹出。
    let mut suppressed = docs_editor(40, 10);
    suppressed.insert_str("/");
    assert!(suppressed.slash_panel().is_some());
    assert!(suppressed.slash_escape());
    assert!(suppressed.slash_panel().is_none());
    suppressed.set_custom_commands(custom_a());
    assert!(
        suppressed.slash_panel().is_none(),
        "Esc 压制态下后台重载不得重新弹出 `/` 面板"
    );

    // 2. clear_panel（例如切回树视图或失焦）后：后台重载不得弹出 `/` 面板。
    let mut cleared = docs_editor(40, 10);
    cleared.insert_str("/");
    cleared.clear_panel();
    assert!(cleared.slash_panel().is_none());
    cleared.set_custom_commands(custom_a());
    assert!(
        cleared.slash_panel().is_none(),
        "面板已关闭时后台重载不得弹出 `/` 面板"
    );

    // 3. 普通 `/` 命令面板正打开时：后台重载即时刷新候选列表。
    let mut open = docs_editor(40, 10);
    open.set_custom_commands(custom_a());
    open.insert_str("/");
    assert!(
        open.slash_panel()
            .expect("slash panel")
            .items()
            .iter()
            .any(|item| item.name == "alpha")
    );
    open.set_custom_commands(custom_b());
    let refreshed_names: Vec<&str> = open
        .slash_panel()
        .expect("refreshed slash panel")
        .items()
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert!(refreshed_names.contains(&"beta"));
    assert!(!refreshed_names.contains(&"alpha"));

    // 4. WorktreeChooser 二级选择器打开时：后台重载不得关闭选择器。
    let mut full = Prompt::new(PaneId::from_raw_for_test(10));
    full.resize(80, 12);
    full.set_worktree_repo(Some(PathBuf::from("/repo")));
    full.set_text("&&& addTemplate --start\n{title: }\nbody\n&&& addTemplate --end\n");
    let body_end = full.text().find("body").expect("body") + "body".len();
    full.set_cursor_offset_for_test(body_end);
    full.insert_char(' ');
    full.backspace();
    full.newline();
    full.insert_str("/gitW");
    assert!(full.slash_confirm());
    assert!(full.worktree_chooser_open());
    full.set_custom_commands(custom_a());
    assert!(
        full.worktree_chooser_open(),
        "后台重载不得误关已打开的 WorktreeChooser"
    );
}

#[test]
fn slash_confirm_sanitizes_raw_custom_command_body_and_aligns_cursor() {
    let mut prompt = docs_editor(60, 10);
    prompt.set_custom_commands(vec![crate::app::markdown::SlashItem::custom_markdown(
        "dirty",
        crate::app::markdown::CommandSource::User,
        crate::app::markdown::SlashScope::Global,
        "line1\r\n\tindented\rline3",
        "Dirty body",
    )]);
    prompt.insert_str("/dirty");
    assert!(prompt.slash_confirm());
    assert!(!prompt.text().contains('\r'));
    assert!(!prompt.text().contains('\t'));
    assert_eq!(prompt.text(), "line1\n  indented\nline3");
    assert_eq!(prompt.cursor(), prompt.text().len());
}

#[test]
fn paste_cancel_rolls_back_without_reopening_completion_panels() {
    let mut prompt = docs_editor(60, 10);
    prompt.insert_str("/");
    assert!(prompt.slash_escape());
    assert!(prompt.slash_panel().is_none());

    let anchor = crate::app::paste::PasteAnchor::at_cursor(prompt.cursor());
    let req = prompt.begin_paste_read(anchor);
    let candidate = crate::app::paste::PasteCandidate::external(
        PathBuf::from("/tmp/note.md"),
        crate::app::paste::PasteCandidateKind::File,
    );
    assert!(prompt.paste_stage(req, vec![candidate]));
    assert!(prompt.paste_panel().is_some());

    assert!(prompt.paste_cancel());
    assert_eq!(prompt.text(), "/");
    assert!(prompt.paste_panel().is_none());
    assert!(
        prompt.slash_panel().is_none(),
        "取消粘贴提案回滚占位后不得弹出 `/` 补全面板"
    );
}
