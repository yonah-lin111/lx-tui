//! `Prompt` 与 `Docs` 类飞书 Markdown 列表缩进/删除与 `/`、`@` 触发回归测试。

use super::*;
use crate::app::actions::EditorCommand;
use crate::app::state::AppState;
use crate::app::update::{apply_docs_editor, apply_editor, focus_prompt};

#[test]
fn tab_and_shift_tab_indent_outdent_and_renumber_ordered_lists_with_single_undo() {
    let mut p = prompt(40, 10);
    p.insert_str("1. a\n2. b\n3. c");
    // 光标回到 `2. b` 末尾
    p.move_up();
    assert_eq!(p.cursor(), 9);

    p.indent();
    assert_eq!(p.text(), "1. a\n  1. b\n2. c");
    assert_eq!(p.cursor(), 11);

    // 单步 Ctrl+Z 完整撤销缩进与连带重编号
    p.undo();
    assert_eq!(p.text(), "1. a\n2. b\n3. c");
    assert_eq!(p.cursor(), 9);

    // 重做并反缩进恢复连续编号
    p.redo();
    assert_eq!(p.text(), "1. a\n  1. b\n2. c");
    p.outdent();
    assert_eq!(p.text(), "1. a\n2. b\n3. c");
    assert_eq!(p.cursor(), 9);

    // 顶层列表项反缩进为 no-op（不得误删）
    p.outdent();
    assert_eq!(p.text(), "1. a\n2. b\n3. c");
}

#[test]
fn backspace_outdents_and_removes_ordered_markers_with_single_undo() {
    let mut p = prompt(40, 10);
    p.insert_str("1. a\n  1. b\n2. c");
    // 光标放在 `  1. b` 的标记后（`b` 之前）
    let b_pos = p.text().find('b').expect("b");
    p.set_cursor_offset_for_test(b_pos);

    p.backspace();
    assert_eq!(p.text(), "1. a\n2. b\n3. c");
    p.undo();
    assert_eq!(p.text(), "1. a\n  1. b\n2. c");

    p.redo();
    p.backspace();
    assert_eq!(p.text(), "1. a\nb\n1. c");
    p.undo();
    assert_eq!(p.text(), "1. a\n2. b\n3. c");
}

#[test]
fn prompt_and_docs_trigger_slash_and_mention_immediately_after_removing_list_item() {
    // 1. Prompt：输入 `- ` 后按 Backspace 移除，紧接着输入 `/` 与 `@` 均正常触发面板
    let mut state = AppState::demo_lx();
    state.prompt.resize(40, 8);
    focus_prompt(&mut state);
    state.prompt.set_mention_root(Some(PathBuf::from("/repo")));

    apply_editor(&mut state, EditorCommand::InsertChar('-'));
    apply_editor(&mut state, EditorCommand::InsertChar(' '));
    assert!(state.prompt.panel().is_some(), "`- ` 打开 md 块面板");
    apply_editor(&mut state, EditorCommand::Backspace);
    assert_eq!(state.prompt.text(), "");
    assert!(state.prompt.panel().is_none(), "移除列表标记后块面板关闭");

    apply_editor(&mut state, EditorCommand::InsertChar('/'));
    assert!(
        state.prompt.slash_panel().is_some(),
        "移除 `- ` 后输入 `/` 必须正常弹出命令面板"
    );
    apply_editor(&mut state, EditorCommand::Backspace);
    assert!(state.prompt.slash_panel().is_none());

    apply_editor(&mut state, EditorCommand::InsertChar('@'));
    assert!(
        state.prompt.mention_active(),
        "移除 `- ` 后输入 `@` 必须正常触发提及会话"
    );

    // 2. Prompt：连续列表 `- a\n- ` 按 Backspace 不留空格，输入 `/` 正常打开并可采纳
    apply_editor(&mut state, EditorCommand::Backspace);
    apply_editor(&mut state, EditorCommand::InsertText("- a".into()));
    apply_editor(&mut state, EditorCommand::Newline);
    assert_eq!(state.prompt.text(), "- a\n- ");
    apply_editor(&mut state, EditorCommand::Backspace);
    assert_eq!(state.prompt.text(), "- a\n");
    apply_editor(&mut state, EditorCommand::InsertChar('/'));
    assert!(
        state.prompt.slash_panel().is_some(),
        "续写列表移除后输入 `/` 必须弹出命令面板"
    );

    // 3. Docs：同样验证移除列表项后 `/` 与 `@` 正常触发，且 Tab 对列表缩进生效
    let mut docs_state = AppState::demo_lx();
    docs_state.docs_panel.mode = crate::app::docs::DocsMode::Editor;
    docs_state.docs_panel.editing = Some(1);
    docs_state.docs.resize(40, 8);
    docs_state
        .docs
        .set_mention_root(Some(PathBuf::from("/repo")));
    apply_docs_editor(&mut docs_state, EditorCommand::InsertText("- item".into()));
    apply_docs_editor(&mut docs_state, EditorCommand::Indent);
    assert_eq!(docs_state.docs.text(), "  - item");
    apply_docs_editor(&mut docs_state, EditorCommand::Outdent);
    assert_eq!(docs_state.docs.text(), "- item");
    // 删掉正文回到 `- ` 再按 Backspace 移除标记
    for _ in 0..4 {
        apply_docs_editor(&mut docs_state, EditorCommand::Backspace);
    }
    assert_eq!(docs_state.docs.text(), "- ");
    apply_docs_editor(&mut docs_state, EditorCommand::Backspace);
    assert_eq!(docs_state.docs.text(), "");
    apply_docs_editor(&mut docs_state, EditorCommand::InsertChar('/'));
    assert!(
        docs_state.docs.slash_panel().is_some(),
        "Docs 移除列表后输入 `/` 必须打开命令面板"
    );
    apply_docs_editor(&mut docs_state, EditorCommand::Backspace);
    apply_docs_editor(&mut docs_state, EditorCommand::InsertChar('@'));
    assert!(
        docs_state.docs.mention_active(),
        "Docs 移除列表后输入 `@` 必须打开提及面板"
    );
}

#[test]
fn prompt_tab_accepts_open_block_panel_before_indenting_and_shift_tab_keeps_template_priority() {
    let mut state = AppState::demo_lx();
    state.prompt.resize(40, 8);
    focus_prompt(&mut state);

    // 面板打开时 Tab 先采纳面板；面板关闭后再按 Tab 走列表缩进
    apply_editor(&mut state, EditorCommand::InsertChar('-'));
    assert!(state.prompt.panel().is_some());
    apply_editor(&mut state, EditorCommand::Indent);
    assert_eq!(state.prompt.text(), "- ");
    assert!(state.prompt.panel().is_none());
    apply_editor(&mut state, EditorCommand::Indent);
    assert_eq!(state.prompt.text(), "  - ");

    // 存在闭合 `&&&` 模板块时，Shift+Tab 优先循环块状态而非列表反缩进
    state
        .prompt
        .set_text("&&& addTemplate --start\n{title: T}\n\n  - nested\n\n&&& addTemplate --end\n");
    let item_pos = state.prompt.text().find("nested").expect("nested");
    state.prompt.set_cursor_offset_for_test(item_pos);
    apply_editor(&mut state, EditorCommand::Outdent);
    assert!(state.prompt.text().contains("--end in_progress"));
    assert!(state.prompt.text().contains("  - nested"));
}

#[test]
fn prompt_indented_slash_accepts_cleanly_without_stale_spaces() {
    let mut p = prompt(40, 8);
    p.insert_str("  /add");
    assert!(p.slash_panel().is_some(), "前导空格后输入 `/add` 应触发");
    assert!(p.slash_confirm());
    assert!(p.text().starts_with("&&& addTemplate --start"));
}
