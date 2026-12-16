//! Hybrid `@` `External` Tab 渲染、命中测试、`@[refer-external]` 高亮与沙箱权限标签单测。

use std::path::PathBuf;

use ratatui::style::{Color, Modifier};
use unicode_width::UnicodeWidthStr;

use super::*;
use crate::app::prompt::MentionTab;
use crate::app::state::lx::{
    ExternalAgentMentionEntry, ExternalAgentRunView, ExternalMentionCandidate,
};
use crate::chat::hybrid::{ExternalAgentCatalogEntry, ExternalAgentStatus};
use crate::config::sandbox::SandboxMode;
use crate::ui::mention::external_agent_row;
use crate::ui::widgets::command_panel::CommandItem;

fn sample_catalog() -> Vec<ExternalAgentCatalogEntry> {
    vec![
        ExternalAgentCatalogEntry {
            id: "codex".into(),
            display_name: "Codex".into(),
            description: "Codex CLI coding agent".into(),
            installed: false,
            cli_installed: true,
            requires_adapter: true,
            command: None,
            binary_path: None,
            default_model: None,
            has_configured_default: false,
            available_models: Vec::new(),
            model_variants: std::collections::BTreeMap::new(),
        },
        ExternalAgentCatalogEntry {
            id: "opencode".into(),
            display_name: "OpenCode".into(),
            description: "OpenCode coding agent via ACP".into(),
            installed: true,
            cli_installed: true,
            requires_adapter: false,
            command: Some("opencode".into()),
            binary_path: Some(PathBuf::from("/usr/local/bin/opencode")),
            default_model: None,
            has_configured_default: false,
            available_models: Vec::new(),
            model_variants: std::collections::BTreeMap::new(),
        },
        ExternalAgentCatalogEntry {
            id: "agy".into(),
            display_name: "Antigravity".into(),
            description: "Google Antigravity CLI via native ACP".into(),
            installed: false,
            cli_installed: false,
            requires_adapter: false,
            command: None,
            binary_path: None,
            default_model: None,
            has_configured_default: false,
            available_models: Vec::new(),
            model_variants: std::collections::BTreeMap::new(),
        },
    ]
}

fn sample_external_run(
    agent_id: &str,
    provider: &str,
    title: &str,
    status: ExternalAgentStatus,
) -> ExternalAgentRunView {
    ExternalAgentRunView {
        agent_id: agent_id.into(),
        provider: provider.into(),
        acp_session_id: format!("ses_{agent_id}"),
        title: title.into(),
        cwd: "/work/demo".into(),
        model: None,
        status,
        started_at_ms: 1_000,
        last_active_at_ms: None,
        completed_at_ms: (!status.is_active()).then_some(2_000),
        live_activity: None,
        last_report: None,
        error_message: None,
        chat: crate::app::state::LxChat::new(),
        available_models: Vec::new(),
        waiting_interaction: None,
        wait_pending_delivery: status.is_running(),
    }
}

fn hybrid_mention_lx(query: &str) -> Lx {
    let mut lx = Lx::new();
    lx.entry = LxEntry::Hybrid;
    lx.set_mention_root(Some(PathBuf::from("/work/demo")));
    lx.set_mention_external_catalog(sample_catalog());
    lx.insert_char('@');
    let (generation, _) = lx.take_mention_scan_request().expect("scan request");
    lx.apply_mention_entries(
        generation,
        Path::new("/work/demo"),
        vec![MentionEntry {
            path: "src/main.rs".into(),
            is_directory: false,
        }],
    );
    for ch in query.chars() {
        lx.insert_char(ch);
    }
    lx
}

#[test]
fn hybrid_mention_renders_six_tabs_native_five_and_ai_web_files_only() {
    let area = Rect::new(0, 0, 100, 24);

    // 1. Hybrid: 7 个 Tab（Files | refDir | Skills | MCP | Subagents | External | Remote）。
    let hybrid = hybrid_mention_lx("");
    let hybrid_panel = mention::layout(area, &hybrid).expect("hybrid mention layout");
    assert_eq!(hybrid_panel.tabs.len(), 7);
    let mut hybrid_buf = Buffer::empty(area);
    let _ = render(
        area,
        &mut hybrid_buf,
        &hybrid,
        true,
        None,
        &mut PaneCache::default(),
    );
    let header_y = hybrid_panel.rect.y + 1;
    let hybrid_header: String = (hybrid_panel.rect.x..hybrid_panel.rect.right())
        .map(|x| hybrid_buf[(x, header_y)].symbol())
        .collect();
    for expected in [
        text::MENTION_TAB_FILES,
        text::MENTION_TAB_REF_DIR,
        text::MENTION_TAB_SKILLS,
        text::MENTION_TAB_MCP,
        text::MENTION_TAB_SUBAGENTS,
        text::hybrid::MENTION_TAB_EXTERNAL,
        text::MENTION_TAB_REMOTE,
    ] {
        assert!(
            hybrid_header.contains(expected),
            "Hybrid header missing tab {expected:?}: {hybrid_header:?}"
        );
    }

    // 2. Native: 6 个 Tab，含 Remote、无 External。
    let mut native = mention_lx(vec![MentionEntry {
        path: "src/main.rs".into(),
        is_directory: false,
    }]);
    native.entry = LxEntry::Native;
    let native_panel = mention::layout(area, &native).expect("native mention layout");
    assert_eq!(native_panel.tabs.len(), 6);
    let mut native_buf = Buffer::empty(area);
    let _ = render(
        area,
        &mut native_buf,
        &native,
        true,
        None,
        &mut PaneCache::default(),
    );
    let native_header: String = (native_panel.rect.x..native_panel.rect.right())
        .map(|x| native_buf[(x, native_panel.rect.y + 1)].symbol())
        .collect();
    assert!(
        native_header.contains(text::MENTION_TAB_SUBAGENTS),
        "{native_header:?}"
    );
    assert!(
        !native_header.contains(text::hybrid::MENTION_TAB_EXTERNAL),
        "Native must not render External tab: {native_header:?}"
    );

    // 3. AiWeb: 仅 Files Tab。
    let mut web = mention_lx(vec![MentionEntry {
        path: "src/main.rs".into(),
        is_directory: false,
    }]);
    web.entry = LxEntry::AiWeb;
    let web_panel = mention::layout(area, &web).expect("ai_web mention layout");
    assert_eq!(web_panel.tabs.len(), 1);
    let mut web_buf = Buffer::empty(area);
    let _ = render(
        area,
        &mut web_buf,
        &web,
        true,
        None,
        &mut PaneCache::default(),
    );
    let web_header: String = (web_panel.rect.x..web_panel.rect.right())
        .map(|x| web_buf[(x, web_panel.rect.y + 1)].symbol())
        .collect();
    assert!(web_header.contains(text::MENTION_TAB_FILES));
    assert!(!web_header.contains(text::MENTION_TAB_REF_DIR));
    assert!(!web_header.contains(text::MENTION_TAB_SKILLS));
    assert!(!web_header.contains(text::MENTION_TAB_MCP));
    assert!(!web_header.contains(text::MENTION_TAB_SUBAGENTS));
    assert!(!web_header.contains(text::hybrid::MENTION_TAB_EXTERNAL));
}

#[test]
fn hybrid_mention_tab_at_hits_external_tab_index_five() {
    let wide = Rect::new(0, 0, 100, 24);
    let mut lx = hybrid_mention_lx("");
    let wide_panel = mention::layout(wide, &lx).expect("wide hybrid panel");
    let ext_slot = wide_panel
        .tabs
        .iter()
        .find(|slot| slot.index == 5)
        .expect("External tab slot");
    assert_eq!(
        mention_tab_at(wide, &lx, ext_slot.rect.x, ext_slot.rect.y),
        Some(5)
    );
    assert_eq!(
        mention_tab_at(wide, &lx, ext_slot.rect.right() - 1, ext_slot.rect.y),
        Some(5)
    );
    assert_eq!(MentionTab::from_hybrid_index(5), Some(MentionTab::External));
    assert_eq!(mention_tab_at(wide, &lx, 0, 0), None);

    // 窄宽下切换到 External Tab 后窗口右移保持可见，命中仍映射回下标 5。
    let narrow = Rect::new(0, 0, 44, 24);
    assert!(lx.mention_set_tab(MentionTab::External));
    let narrow_panel = mention::layout(narrow, &lx).expect("narrow hybrid panel");
    let narrow_ext = narrow_panel
        .tabs
        .iter()
        .find(|slot| slot.index == 5)
        .expect("External tab stays visible in narrow pane");
    assert_eq!(
        mention_tab_at(narrow, &lx, narrow_ext.rect.x, narrow_ext.rect.y),
        Some(5)
    );
}

#[test]
fn hybrid_external_tab_pins_active_runs_above_ready_above_missing() {
    let area = Rect::new(0, 0, 100, 28);
    let mut lx = hybrid_mention_lx("");
    lx.external_agents.runs = vec![
        sample_external_run(
            "ext_done_0001",
            "opencode",
            "Finished task",
            ExternalAgentStatus::Completed,
        ),
        sample_external_run(
            "ext_active_123456",
            "opencode",
            "Refactor auth flow",
            ExternalAgentStatus::Running,
        ),
    ];
    assert!(lx.mention_set_tab(MentionTab::External));

    let panel = mention::layout(area, &lx).expect("external tab layout");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let text = buffer_text(&buf);

    let active_primary = "ext_active_1 [opencode]";
    let active_detail = "└─ Active · running · Refactor auth flow";
    let ready_primary = "OpenCode (opencode)";
    let ready_detail = "└─ Ready · OpenCode coding agent via ACP";
    let missing_primary = "Codex (codex)";
    let missing_detail = "└─ ACP adapter not installed · install in Settings → Agents";
    let agy_primary = "Antigravity (agy)";
    let agy_detail = "└─ not installed · install in Settings → Agents";

    assert!(text.contains(active_primary), "{text}");
    assert!(text.contains(active_detail), "{text}");
    assert!(text.contains(ready_primary), "{text}");
    assert!(text.contains(ready_detail), "{text}");
    assert!(text.contains(missing_primary), "{text}");
    assert!(text.contains(missing_detail), "{text}");
    assert!(text.contains(agy_primary), "{text}");
    assert!(text.contains(agy_detail), "{text}");
    assert!(
        !text.contains("Finished task"),
        "非活跃实例不应出现在 External 候选列表: {text}"
    );

    let row_of = |needle: &str| -> u16 {
        (panel.content.y..panel.content.bottom())
            .find(|&y| {
                let line: String = (panel.content.x..panel.content.right())
                    .map(|x| buf[(x, y)].symbol())
                    .collect();
                line.contains(needle)
            })
            .unwrap_or_else(|| panic!("missing {needle:?} in\n{text}"))
    };
    let active_y = row_of(active_primary);
    let ready_y = row_of(ready_primary);
    let missing_y = row_of(missing_primary);
    assert!(active_y < ready_y, "active run pinned above Ready entry");
    assert!(
        ready_y < missing_y,
        "Ready entry ordered above Not installed"
    );

    // 菱形前缀 `◆` 可见且按类别着色；`item_at` 精确命中对应条目。
    let diamond_x = panel.content.x + 2;
    assert_eq!(
        buf[(diamond_x, active_y)].symbol(),
        text::MENTION_SKILL_ICON
    );
    assert_eq!(buf[(diamond_x, ready_y)].symbol(), text::MENTION_SKILL_ICON);
    assert_eq!(
        buf[(diamond_x, missing_y)].symbol(),
        text::MENTION_SKILL_ICON
    );
    assert_eq!(
        mention_item_at(area, &lx, panel.content.x, active_y),
        Some(0)
    );
    assert_eq!(
        mention_item_at(area, &lx, panel.content.x, ready_y),
        Some(1)
    );
    assert_eq!(
        mention_item_at(area, &lx, panel.content.x, missing_y),
        Some(2)
    );
    // 次行 `└` 与首行名称左缘（`◆ ` 后第 1 列 = diamond_x + 2）严格同列对齐。
    let name_col = diamond_x + 2;
    assert_eq!(buf[(name_col, active_y + 1)].symbol(), "└");
    assert_eq!(buf[(name_col, ready_y + 1)].symbol(), "└");
    assert_eq!(buf[(name_col, missing_y + 1)].symbol(), "└");
}

#[test]
fn hybrid_external_tab_empty_filter_renders_status_and_is_non_interactive() {
    let area = Rect::new(0, 0, 100, 24);
    let mut lx = hybrid_mention_lx("nonexistent-agent-xyz");
    assert!(lx.mention_set_tab(MentionTab::External));

    let panel = mention::layout(area, &lx).expect("empty external status panel");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let text = buffer_text(&buf);

    assert!(
        text.contains(text::hybrid::MENTION_EXTERNAL_EMPTY),
        "empty state missing: {text}"
    );
    assert_eq!(
        mention_item_at(area, &lx, panel.content.x, panel.content.y),
        None,
        "空态占位行不可点击采纳"
    );
    // 顶部 Tab 栏在空态下仍可点击切换。
    assert_eq!(
        mention_tab_at(area, &lx, panel.tabs[0].rect.x, panel.tabs[0].rect.y),
        Some(0)
    );
}

#[test]
fn external_agent_row_truncates_unicode_width_safely() {
    let run = ExternalMentionCandidate::ActiveRun(ExternalAgentMentionEntry {
        agent_id: "ext_9988776655".into(),
        provider: "opencode".into(),
        title: "修复多字节中文标题\n第二行详情".into(),
        status: ExternalAgentStatus::Idle,
        model: None,
        available_models: Vec::new(),
    });
    let row = external_agent_row(&run, 20);
    let CommandItem::Stacked {
        icon,
        label,
        detail,
        ..
    } = row.item()
    else {
        panic!("expected Stacked command item");
    };
    assert_eq!(icon, Some(text::MENTION_SKILL_ICON));
    assert!(label.width() <= 22, "label width overflow: {label:?}");
    assert!(detail.width() <= 20, "detail width overflow: {detail:?}");
    assert!(detail.starts_with("└─ Active · idle · "), "{detail:?}");
    assert!(detail.ends_with('…'));

    let empty_run = ExternalMentionCandidate::ActiveRun(ExternalAgentMentionEntry {
        agent_id: "ext_01".into(),
        provider: "opencode".into(),
        title: "   ".into(),
        status: ExternalAgentStatus::Running,
        model: None,
        available_models: Vec::new(),
    });
    let empty_row = external_agent_row(&empty_run, 60);
    let CommandItem::Stacked { label, detail, .. } = empty_row.item() else {
        panic!("expected Stacked command item");
    };
    assert_eq!(label, "ext_01 [opencode]");
    assert_eq!(detail, "└─ Active · running");

    let cjk_catalog = ExternalMentionCandidate::Catalog(ExternalAgentCatalogEntry {
        id: "opencode".into(),
        display_name: "中文外部代理名称测试".into(),
        description: "超长中文描述文本用于验证宽度截断".into(),
        installed: true,
        cli_installed: true,
        requires_adapter: false,
        command: Some("opencode".into()),
        binary_path: None,
        default_model: None,
        has_configured_default: false,
        available_models: Vec::new(),
        model_variants: std::collections::BTreeMap::new(),
    });
    let cat_row = external_agent_row(&cjk_catalog, 14);
    let CommandItem::Stacked { label, detail, .. } = cat_row.item() else {
        panic!("expected Stacked command item");
    };
    assert!(label.width() <= 16, "cjk label width overflow: {label:?}");
    assert!(
        detail.width() <= 14,
        "cjk detail width overflow: {detail:?}"
    );
    assert!(label.ends_with('…'));
    assert!(detail.starts_with("└─ "), "{detail:?}");
    assert!(detail.ends_with('…'));
}

#[test]
fn refer_external_highlights_with_refer_file_style_in_lx_input() {
    let area = Rect::new(0, 0, 80, 16);
    let mut lx = Lx::new();
    lx.entry = LxEntry::Hybrid;
    let reference = "@[refer-external](opencode)";
    lx.insert_str(&format!("use {reference} now"));

    let input = layout(area, &lx).input.expect("input rect");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());

    let y = input.y + 1;
    let content_x = input.x + INPUT_PREFIX;
    let refer_start = content_x + 4;
    let refer_len = reference.len() as u16;
    let expected = crate::ui::style::markdown_refer_external();

    assert_eq!(buf[(content_x, y)].fg, Color::Reset);
    assert!(!buf[(content_x, y)].modifier.contains(Modifier::UNDERLINED));

    for dx in 0..refer_len {
        let cell = &buf[(refer_start + dx, y)];
        assert_eq!(
            cell.fg,
            expected.fg.expect("refer file fg"),
            "refer-external fg mismatch at offset {dx}"
        );
        assert!(
            cell.modifier.contains(Modifier::UNDERLINED),
            "refer-external underline missing at offset {dx}"
        );
    }

    let after_x = refer_start + refer_len + 1;
    assert_eq!(buf[(after_x, y)].symbol(), "n");
    assert_eq!(buf[(after_x, y)].fg, Color::Reset);
    assert!(!buf[(after_x, y)].modifier.contains(Modifier::UNDERLINED));
}

#[test]
fn hybrid_entry_renders_sandbox_permission_label_matching_native() {
    let area = Rect::new(0, 0, 60, 16);

    for (mode, allow_all, expected_segment) in [
        (SandboxMode::ReadOnly, false, "─Read Only─"),
        (SandboxMode::WorkspaceWrite, false, "─Workspace Write─"),
        (SandboxMode::DangerFullAccess, false, "─Full Access─"),
        (
            SandboxMode::WorkspaceWrite,
            true,
            "─Workspace Write · Auto-approve─",
        ),
    ] {
        let mut native = Lx::new();
        native.entry = LxEntry::Native;
        native.sandbox_mode = Some(mode);
        native.sandbox_allow_all = allow_all;

        let mut hybrid = Lx::new();
        hybrid.entry = LxEntry::Hybrid;
        hybrid.sandbox_mode = Some(mode);
        hybrid.sandbox_allow_all = allow_all;

        let native_input = layout(area, &native).input.expect("native input");
        let hybrid_input = layout(area, &hybrid).input.expect("hybrid input");
        assert_eq!(hybrid_input, native_input);

        let mut native_buf = Buffer::empty(area);
        let _ = render(
            area,
            &mut native_buf,
            &native,
            true,
            None,
            &mut PaneCache::default(),
        );
        let mut hybrid_buf = Buffer::empty(area);
        let _ = render(
            area,
            &mut hybrid_buf,
            &hybrid,
            true,
            None,
            &mut PaneCache::default(),
        );

        let top_y = hybrid_input.y;
        let native_line: String = (native_input.x..native_input.right())
            .map(|x| native_buf[(x, top_y)].symbol())
            .collect();
        let hybrid_line: String = (hybrid_input.x..hybrid_input.right())
            .map(|x| hybrid_buf[(x, top_y)].symbol())
            .collect();

        assert!(
            hybrid_line.ends_with(expected_segment),
            "Hybrid input box must render {expected_segment:?}: {hybrid_line:?}"
        );
        assert_eq!(hybrid_line, native_line);
        for x in hybrid_input.x..hybrid_input.right() {
            assert_eq!(hybrid_buf[(x, top_y)].fg, native_buf[(x, top_y)].fg);
            assert_eq!(hybrid_buf[(x, top_y)].bg, native_buf[(x, top_y)].bg);
            assert_eq!(
                hybrid_buf[(x, top_y)].modifier,
                native_buf[(x, top_y)].modifier
            );
        }
    }
}

#[test]
fn external_mention_second_level_model_panel_renders_and_filters() {
    use crate::chat::hybrid::AcpModelOption;

    let area = Rect::new(0, 0, 100, 24);
    let mut lx = hybrid_mention_lx("");
    let mut run = sample_external_run(
        "ext_models",
        "opencode",
        "model switch",
        ExternalAgentStatus::Idle,
    );
    run.model = Some("provider/model-a".into());
    run.available_models = vec![
        AcpModelOption {
            value: "provider/model-a".into(),
            name: "Model A".into(),
            description: None,
        },
        AcpModelOption {
            value: "provider/model-b".into(),
            name: "Model B".into(),
            description: None,
        },
    ];
    lx.external_agents.upsert_run(run);
    lx.sync_mention_external_runs();
    assert!(lx.mention_set_tab(MentionTab::External));
    assert!(
        lx.mention_open_external_models(),
        "Shift+Enter on an active agent opens models"
    );
    assert!(lx.mention().external_models_open());

    let mut buf = Buffer::empty(area);
    let cursor = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let text = buffer_text(&buf);
    assert!(cursor.is_some(), "search row must return hardware cursor");
    assert!(text.contains("Model"), "{text}");
    assert!(
        text.contains("Filter or enter model id..."),
        "subagent-style search placeholder missing: {text}"
    );
    assert!(text.contains("Model A"), "{text}");
    assert!(text.contains("Model B"), "{text}");
    assert!(text.contains("●"), "current model dot missing: {text}");

    // Query text filters the second-level list; the panel keeps its title and no tabs.
    for ch in "B".chars() {
        lx.mention_model_insert_char(ch);
    }
    let mut buf = Buffer::empty(area);
    let cursor_after = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let text = buffer_text(&buf);
    assert!(
        cursor_after.is_some() && cursor_after != cursor,
        "hardware cursor must advance with typed query"
    );
    assert!(
        text.contains("> B"),
        "subagent-style `> ` search row missing: {text}"
    );
    assert!(text.contains("Model B"), "{text}");
    assert!(!text.contains("Model A"), "{text}");

    // 输入不存在的模型名时，展示 `Use custom model: <input>` 行供直接确认。
    lx.mention_model_clear_filter();
    for ch in "custom/new-model".chars() {
        lx.mention_model_insert_char(ch);
    }
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let text = buffer_text(&buf);
    assert!(
        text.contains("> custom/new-model"),
        "custom filter input missing: {text}"
    );
    assert!(
        text.contains("Use custom model: custom/new-model"),
        "custom model row missing: {text}"
    );
}

#[test]
fn external_agent_row_displays_default_model_for_catalog_and_current_model_for_active_run() {
    let mut catalog = sample_catalog();
    catalog[1].default_model = Some("opencode-go/deepseek-v4.1-flash#medium".into());
    let row = external_agent_row(&ExternalMentionCandidate::Catalog(catalog[1].clone()), 120);
    let CommandItem::Stacked { label, detail, .. } = row.item() else {
        panic!("expected Stacked command item");
    };
    assert_eq!(label, "OpenCode (opencode)");
    assert!(detail.starts_with("└─ "), "{detail:?}");
    assert!(
        detail.contains("default: opencode-go/deepseek-v4.1-flash#medium"),
        "catalog row must show default model: {detail}"
    );

    let mut run = sample_external_run("ext_02", "opencode", "Fix bug", ExternalAgentStatus::Idle);
    run.model = Some("openai/gpt-5".into());
    let run_row = external_agent_row(
        &ExternalMentionCandidate::ActiveRun(run.to_mention_entry()),
        120,
    );
    let CommandItem::Stacked { detail, .. } = run_row.item() else {
        panic!("expected Stacked command item");
    };
    assert!(detail.starts_with("└─ "), "{detail:?}");
    assert!(
        detail.contains("openai/gpt-5"),
        "active run row must show current model: {detail}"
    );
}

#[test]
fn external_model_variants_marks_default_for_bare_current_and_keeps_eight_row_cap() {
    use crate::chat::hybrid::AcpModelOption;

    let area = Rect::new(0, 0, 100, 28);
    let mut lx = hybrid_mention_lx("");
    let mut catalog = sample_catalog();
    catalog[1].default_model = Some("co/ds".into());
    catalog[1].available_models = (0..10)
        .map(|i| AcpModelOption {
            value: if i == 0 {
                "co/ds".into()
            } else {
                format!("co/model-{i}")
            },
            name: if i == 0 {
                "co/ds".into()
            } else {
                format!("Model {i}")
            },
            description: None,
        })
        .collect();
    catalog[1]
        .model_variants
        .insert("co/ds".into(), vec!["default".into(), "high".into()]);
    lx.set_mention_external_catalog(catalog);
    assert!(lx.mention_set_tab(MentionTab::External));
    assert!(lx.mention_open_external_models());

    // `context_lines` 分隔空行计入后，第一级列表可见条数应达到 MAX_POPUP_ROWS（8）。
    let model_panel = mention::layout(area, &lx).expect("model picker layout");
    assert_eq!(model_panel.visible, usize::from(mention::MAX_POPUP_ROWS));

    // `CatalogProbed` 到达时：合并新模型与变体并保留用户过滤输入与光标。
    lx.mention_model_insert_char('d');
    lx.mention_model_insert_char('s');
    let mut refreshed = lx.mention_external_catalog();
    refreshed[1].available_models.push(AcpModelOption {
        value: "co/ds-pro".into(),
        name: "DS Pro".into(),
        description: None,
    });
    lx.set_mention_external_catalog(refreshed);
    let picker = lx
        .mention()
        .external_model_picker()
        .expect("picker stays open");
    assert_eq!(picker.filter.text(), "ds");
    assert_eq!(picker.filter.cursor(), 2);
    assert!(picker.options.iter().any(|o| o.value == "co/ds-pro"));

    // 确认 `co/ds` 进入 Variants：当前为裸模型时 `"default"` 应带 `●` 标记。
    lx.mention_model_clear_filter();
    assert!(lx.mention_confirm());
    assert!(
        lx.mention()
            .external_model_picker()
            .is_some_and(|p| p.in_variants())
    );
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let text = buffer_text(&buf);
    assert!(text.contains("● default"), "{text}");
    assert!(text.contains("○ high"), "{text}");
}
