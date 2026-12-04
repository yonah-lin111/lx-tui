use super::*;
use crate::app::state::{TaskPage, TaskTab};

#[test]
fn lx_paste_targets_the_btw_composer_not_the_hidden_main_input() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.view = PaneView::Lx;
        target.lx.task = Some(TaskPage {
            tab: TaskTab::Btw,
            ..Default::default()
        });
        target.lx.btw.ensure_thread("qa-1");
        target.lx.btw.editing = true;
    }

    // 1 行文本低于默认 4 行阈值：直接落入 BTW composer，不弹面板。
    assert!(handle_lx_paste(&mut state, "hello".to_string()));
    {
        let target = state.pane_anywhere(pane).expect("pane");
        let composer = target.lx.btw.active_composer().expect("composer");
        assert!(composer.text_paste_panel().is_none());
        assert_eq!(composer.input, "hello");
    }

    // 达到默认 5 行阈值：粘贴提案必须打开在 BTW composer 上，而非主输入框。
    assert!(handle_lx_paste(
        &mut state,
        "l1\nl2\nl3\nl4\nl5".to_string()
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(
        target
            .lx
            .btw
            .active_composer()
            .expect("composer")
            .text_paste_panel()
            .is_some(),
        "粘贴提案必须打开在 BTW composer 上"
    );
    assert!(
        target.lx.text_paste_panel().is_none(),
        "主输入框不能收到 BTW 的粘贴提案"
    );
}

#[test]
fn paste_threshold_and_custom_items_apply_to_both_prompt_and_lx() {
    let mut state = AppState::demo_lx();
    state.paste_config = crate::config::paste::PasteConfig {
        line_threshold: 2,
        custom_items: vec![crate::config::paste::CustomPasteItem {
            name: "sql".into(),
            color: crate::config::paste::PasteItemColor::Purple,
        }],
    };

    // Prompt: 1 行直接插入，2 行弹出含自定义项 `Paste sql` 的面板。
    state.set_focus(crate::app::state::FocusedContainer::Prompt);
    handle_terminal_paste(&mut state, "single".into());
    assert!(state.prompt.text_paste_panel().is_none());
    assert_eq!(state.prompt.text(), "single");

    handle_terminal_paste(&mut state, "SELECT 1\nFROM t".into());
    let panel = state
        .prompt
        .text_paste_panel()
        .expect("panel opens at 2 lines");
    assert_eq!(panel.actions.len(), 5);
    assert_eq!(panel.actions[4].label(), "Paste sql");
    let custom_action = panel.actions[4].clone();
    assert!(state.prompt.text_paste_confirm(custom_action));
    assert!(state.prompt.text().contains("<pasted-sql lines=\"2\">"));

    // Lx: 1 行直接插入，2 行弹出含自定义项 `Paste sql` 的面板。
    state.set_focus(crate::app::state::FocusedContainer::Panes);
    let pane = state.active_tab().layout.focus();
    assert!(handle_lx_paste(&mut state, "one".into()));
    assert_eq!(state.pane_anywhere(pane).expect("pane").lx.input, "one");

    assert!(handle_lx_paste(&mut state, "SELECT 1\nFROM t".into()));
    let target = state.pane_mut_anywhere(pane).expect("pane");
    let lx_panel = target
        .lx
        .text_paste_panel()
        .expect("lx panel opens at 2 lines");
    assert_eq!(lx_panel.actions.len(), 5);
    assert_eq!(lx_panel.actions[4].label(), "Paste sql");
    let custom_action = lx_panel.actions[4].clone();
    assert!(target.lx.text_paste_confirm(custom_action));
    assert!(target.lx.input.contains("<pasted-sql lines=\"2\">"));
}

#[test]
fn multiline_paste_aligns_continuation_lines_to_list_and_space_indent() {
    let mut state = AppState::demo_lx();

    // 1. Prompt：在 `- text\n  - ` 后粘贴 `11111111\n  22222`（低于 5 行直接粘贴），
    // 后续行自动补齐列表首行缩进（4 空格），保留原有 2 空格相对缩进 → 共 6 空格。
    state.set_focus(crate::app::state::FocusedContainer::Prompt);
    state.prompt.set_text("- text\n  - ");
    handle_terminal_paste(&mut state, "11111111\n  22222".into());
    assert!(state.prompt.text_paste_panel().is_none());
    assert_eq!(state.prompt.text(), "- text\n  - 11111111\n      22222");

    // 2. Prompt：达到 5 行弹出粘贴面板，选择 `Paste raw` 同样对齐列表缩进。
    state.prompt.set_text("- text\n  - ");
    handle_terminal_paste(&mut state, "l1\n  l2\nl3\n\nl5".into());
    assert!(state.prompt.text_paste_panel().is_some());
    assert!(
        state
            .prompt
            .text_paste_confirm(crate::app::paste::TextPasteAction::Raw)
    );
    assert_eq!(
        state.prompt.text(),
        "- text\n  - l1\n      l2\n    l3\n\n    l5"
    );

    // 3. Lx：在 `- text\n  - ` 后直接粘贴 `11111111\n  22222`，效果完全一致。
    state.set_focus(crate::app::state::FocusedContainer::Panes);
    let pane = state.active_tab().layout.focus();
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .insert_str("- text\n  - ");
    assert!(handle_lx_paste(&mut state, "11111111\n  22222".into()));
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "- text\n  - 11111111\n      22222"
    );
}

#[test]
fn paste_anchor_respects_single_cell_word_selection() {
    let mut state = AppState::demo_lx();
    state.prompt.resize(40, 10);
    state.prompt.set_text("a x b");
    state.selection = Some(crate::app::selection::Selection::programmatic_range(
        state.prompt.id(),
        (0, 2),
        (0, 2),
    ));
    assert_eq!(paste_anchor(&state).selection, Some((2, 3)));

    // Character 粒度下单点不构成选区，应回退为光标。
    state.selection = Some(crate::app::selection::Selection::begin(
        state.prompt.id(),
        0,
        2,
    ));
    assert_eq!(paste_anchor(&state).selection, None);
}

#[test]
fn handle_lx_paste_bypasses_panels_and_indentation_in_plain_mode() {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx = crate::app::state::Lx::plain();
        target.lx.insert_str("  - ");
    }
    assert!(handle_lx_paste(
        &mut state,
        "l1\nl2\nl3\nl4\nl5".to_string()
    ));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.text_paste_panel().is_none());
    assert!(lx.paste_panel().is_none());
    assert_eq!(lx.input, "  - l1\nl2\nl3\nl4\nl5");

    let dir = env!("CARGO_MANIFEST_DIR").to_string();
    assert!(handle_lx_paste(&mut state, dir.clone()));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.paste_panel().is_none());
    assert!(lx.input.ends_with(&dir));
}

#[test]
fn lx_paste_routes_to_external_model_filter_and_ignores_variants() {
    use crate::app::actions::LxInput;
    use crate::app::state::LxEntry;
    use crate::app::update::apply_lx_input;
    use crate::chat::hybrid::{AcpModelOption, ExternalAgentCatalogEntry};

    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.view = PaneView::Lx;
        target.lx.entry = LxEntry::Hybrid;
        let mut variants = std::collections::BTreeMap::new();
        variants.insert("co/ds".into(), vec!["default".into(), "high".into()]);
        target
            .lx
            .set_mention_external_catalog(vec![ExternalAgentCatalogEntry {
                id: "opencode".into(),
                display_name: "OpenCode".into(),
                description: "OpenCode".into(),
                installed: true,
                cli_installed: true,
                requires_adapter: false,
                command: Some("opencode".into()),
                binary_path: None,
                default_model: None,
                has_configured_default: false,
                available_models: vec![AcpModelOption {
                    value: "co/ds".into(),
                    name: "co/ds".into(),
                    description: None,
                }],
                model_variants: variants,
            }]);
    }
    apply_lx_input(&mut state, LxInput::Char('@'));
    apply_lx_input(&mut state, LxInput::Left);
    apply_lx_input(&mut state, LxInput::Enter);

    // 第一级粘贴写入过滤框，剥离换行且不改写主草稿。
    assert!(handle_lx_paste(&mut state, "co/ds\r\n".to_string()));
    {
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert_eq!(lx.input, "@");
        assert_eq!(
            lx.mention().external_model_picker().unwrap().filter.text(),
            "co/ds"
        );
    }

    // 进入第二级 Variants 后，粘贴被忽略且不污染过滤框或主草稿。
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(
        state
            .pane_anywhere(pane)
            .unwrap()
            .lx
            .mention()
            .external_model_picker()
            .unwrap()
            .in_variants()
    );
    assert!(!handle_lx_paste(&mut state, "ignored-paste".to_string()));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.input, "@");
    assert_eq!(
        lx.mention().external_model_picker().unwrap().filter.text(),
        "co/ds"
    );
}

#[test]
fn handle_lx_paste_ignores_paste_while_web_report_panel_is_open() {
    let mut state = AppState::standalone_lx();
    let pane = state.standalone_pane_id().expect("standalone lx pane");
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.entry = crate::app::state::LxEntry::AiWeb;
        target.lx.slash = Some(crate::app::state::SlashPanel::WebReport(Box::new(
            crate::app::state::WebReportPanel::new(String::new()),
        )));
    }
    assert!(!handle_lx_paste(&mut state, "pasted text".into()));
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.input.is_empty());
    assert!(matches!(
        lx.slash,
        Some(crate::app::state::SlashPanel::WebReport(_))
    ));
}

#[test]
fn prompt_and_lx_paste_after_at_merges_quoted_windows_path_with_full_span() {
    use crate::app::markdown::TrackedSpanKind;

    let pasted = "\"C:\\Users\\Lenovo\\Desktop\\eol config\"".to_string();

    // 1. Prompt：`@` 后粘贴带引号 Windows 路径，剥离引号并整段登记 FileMention。
    let mut state = AppState::demo();
    state.set_focus(crate::app::state::FocusedContainer::Prompt);
    state.prompt.insert_str("see @");
    handle_terminal_paste(&mut state, pasted.clone());
    assert!(state.prompt.paste_panel().is_none());
    assert_eq!(
        state.prompt.text(),
        "see @C:\\Users\\Lenovo\\Desktop\\eol config "
    );
    let spans = state.prompt.tracked_spans().as_slice();
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].kind, TrackedSpanKind::FileMention);
    assert_eq!(
        &state.prompt.text()[spans[0].range.clone()],
        "@C:\\Users\\Lenovo\\Desktop\\eol config"
    );

    // 2. Lx：相同场景整段合并高亮，且不弹出 PastePanel。
    let mut lx_state = AppState::standalone_lx();
    let pane = lx_state.standalone_pane_id().expect("standalone lx");
    lx_state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .insert_str("see @");
    assert!(handle_lx_paste(&mut lx_state, pasted));
    let lx = &lx_state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.paste_panel().is_none());
    assert_eq!(lx.input, "see @C:\\Users\\Lenovo\\Desktop\\eol config ");
    let lx_spans = lx.tracked_spans().as_slice();
    assert_eq!(lx_spans.len(), 1);
    assert_eq!(lx_spans[0].kind, TrackedSpanKind::FileMention);
    assert_eq!(
        &lx.input[lx_spans[0].range.clone()],
        "@C:\\Users\\Lenovo\\Desktop\\eol config"
    );
}

#[test]
fn direct_cross_os_and_remote_path_paste_registers_pasted_path_span_without_panel() {
    use crate::app::markdown::TrackedSpanKind;

    let mut state = AppState::demo();
    state.set_focus(crate::app::state::FocusedContainer::Prompt);
    handle_terminal_paste(
        &mut state,
        "\"C:\\Users\\Lenovo\\Desktop\\eol config\"".to_string(),
    );
    assert!(state.prompt.paste_panel().is_none());
    assert_eq!(
        state.prompt.text(),
        "C:\\Users\\Lenovo\\Desktop\\eol config "
    );
    let spans = state.prompt.tracked_spans().as_slice();
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].kind, TrackedSpanKind::PastedPath);
    assert_eq!(
        &state.prompt.text()[spans[0].range.clone()],
        "C:\\Users\\Lenovo\\Desktop\\eol config"
    );

    let mut lx_state = AppState::standalone_lx();
    let pane = lx_state.standalone_pane_id().expect("standalone lx");
    assert!(handle_lx_paste(
        &mut lx_state,
        "/opt/my app/config.yaml".to_string()
    ));
    let lx = &lx_state.pane_anywhere(pane).expect("pane").lx;
    assert!(lx.paste_panel().is_none());
    assert_eq!(lx.input, "/opt/my app/config.yaml");
    let lx_spans = lx.tracked_spans().as_slice();
    assert_eq!(lx_spans.len(), 1);
    assert_eq!(lx_spans[0].kind, TrackedSpanKind::PastedPath);
    assert_eq!(
        &lx.input[lx_spans[0].range.clone()],
        "/opt/my app/config.yaml"
    );
}

#[test]
fn slash_command_and_block_comment_paste_do_not_trigger_path_highlighting() {
    let mut lx_state = AppState::standalone_lx();
    let pane = lx_state.standalone_pane_id().expect("standalone lx");
    assert!(handle_lx_paste(&mut lx_state, "/model".to_string()));
    let lx = &lx_state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.input, "/model");
    assert!(lx.tracked_spans().is_empty());

    let mut comment_state = AppState::standalone_lx();
    let comment_pane = comment_state.standalone_pane_id().expect("standalone lx");
    assert!(handle_lx_paste(
        &mut comment_state,
        "/* TODO: fix */".to_string()
    ));
    let comment_lx = &comment_state.pane_anywhere(comment_pane).expect("pane").lx;
    assert_eq!(comment_lx.input, "/* TODO: fix */");
    assert!(comment_lx.tracked_spans().is_empty());
}

#[test]
fn verbatim_unix_path_excludes_trailing_space_and_preserves_adjacent_span() {
    use crate::app::markdown::TrackedSpanKind;

    // 1. 尾随空格不纳入高亮区间，且按 Backspace 可一次整块删除。
    let mut state = AppState::demo();
    state.set_focus(crate::app::state::FocusedContainer::Prompt);
    handle_terminal_paste(&mut state, "/opt/my app/a.conf ".to_string());
    assert_eq!(state.prompt.text(), "/opt/my app/a.conf ");
    let spans = state.prompt.tracked_spans().as_slice();
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].kind, TrackedSpanKind::PastedPath);
    assert_eq!(
        &state.prompt.text()[spans[0].range.clone()],
        "/opt/my app/a.conf"
    );
    state.prompt.backspace();
    assert_eq!(state.prompt.text(), "");

    // 2. 紧贴前一条无尾随空格的 FileMention 粘贴不含空白的 Unix 路径，不抹除前一条区间。
    let mut lx_state = AppState::standalone_lx();
    let pane = lx_state.standalone_pane_id().expect("standalone lx");
    {
        let lx = &mut lx_state.pane_mut_anywhere(pane).expect("pane").lx;
        lx.insert_str("@");
        assert!(lx.paste_path_after_at(&["docs/my file.md".to_string()]));
        // 退回尾随空格之前，紧贴 FileMention 右边界。
        lx.move_left();
    }
    assert!(handle_lx_paste(&mut lx_state, "/opt/a/b".to_string()));
    let lx = &lx_state.pane_anywhere(pane).expect("pane").lx;
    let spans = lx.tracked_spans().as_slice();
    assert_eq!(
        spans.len(),
        2,
        "前一条 FileMention 与新 PastedPath 必须并存"
    );
    assert_eq!(&lx.input[spans[0].range.clone()], "@docs/my file.md");
    assert_eq!(&lx.input[spans[1].range.clone()], "/opt/a/b");
}
