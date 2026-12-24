//! `/model`、`/resume` 面板渲染测试：当前项 `❯` 标记、同底色高亮、时间列与去轨道滚动条。

use super::*;
use crate::app::state::lx::slash::{HistoryEntry, HistoryPanel};
use crate::app::state::{ModelCandidate, ModelPickerStage, PanelWindow, SlashPanel};

/// 把整页缓冲区拼成文本行。
pub(super) fn buffer_lines(buf: &Buffer, area: Rect) -> Vec<String> {
    (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buf[(x, y)].symbol().chars().next().unwrap_or(' '))
                .collect()
        })
        .collect()
}

/// 三个候选的 `/model` 第一级面板，指定索引为"当前模型"。
fn model_panel_lx(current: Option<usize>) -> Lx {
    let mut lx = Lx::new();
    lx.slash = Some(SlashPanel::Model(Box::new(ModelPicker {
        stage: ModelPickerStage::Models,
        candidates: (0..3)
            .map(|index| ModelCandidate {
                selection: crate::config::ai::ModelSelection {
                    provider: "p".into(),
                    model: format!("model-{index}"),
                    variant: None,
                },
                provider_name: "Provider".into(),
                model_name: format!("model-{index}"),
            })
            .collect(),
        favorites: Vec::new(),
        recent: Vec::new(),
        current,
        current_variant: None,
        window: PanelWindow::new(current.unwrap_or(0)),
        filter: String::new(),
        filtered: (0..3).collect(),
    })));
    lx
}

/// 两条历史的 `/resume` 面板，第 2 条为"当前会话"（5 分钟前更新）。
fn history_panel_lx() -> Lx {
    let mut lx = Lx::new();
    lx.slash = Some(SlashPanel::History(Box::new(HistoryPanel {
        entries: vec![
            HistoryEntry {
                session_id: "sess-a".into(),
                title: "Alpha".into(),
                status: "active".into(),
                entry_mode: Some("native".into()),
                updated_at_ms: 1_000,
                is_favorite: false,
                favorited_at_ms: None,
                live_status: None,
            },
            HistoryEntry {
                session_id: "sess-b".into(),
                title: "Beta".into(),
                status: "active".into(),
                entry_mode: Some("hybrid".into()),
                updated_at_ms: 2_000,
                is_favorite: false,
                favorited_at_ms: None,
                live_status: None,
            },
        ],
        loading: false,
        current: Some(1),
        now_ms: 2_000 + 5 * 60_000,
        filter: String::new(),
        filtered: vec![0, 1],
        window: PanelWindow::new(1),
    })));
    lx
}

#[test]
fn model_panel_marks_current_model_with_marker() {
    let area = Rect::new(0, 0, 80, 24);
    let lx = model_panel_lx(Some(1));
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area);
    let marked: Vec<&String> = lines
        .iter()
        .filter(|line| line.contains(text::CURRENT_ITEM_MARKER))
        .collect();
    assert_eq!(marked.len(), 1, "只有当前模型带标记: {lines:?}");
    assert!(marked[0].contains("model-1"), "{:?}", marked[0]);
}

#[test]
fn model_panel_without_current_model_marks_active_with_default_marker() {
    let area = Rect::new(0, 0, 80, 24);
    let lx = model_panel_lx(None);
    let panel = slash_layout(area, &lx).expect("slash layout");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let row0 = panel.content.y;
    assert_eq!(
        buf[(panel.content.x, row0)].symbol(),
        text::CURRENT_ITEM_MARKER,
        "正在选择的项带 ❯ 标记"
    );
    assert_eq!(
        buf[(panel.content.x, row0)].bg,
        ratatui::style::Color::Reset,
        "无边框面板保持透明底色"
    );
}

#[test]
fn model_panel_renders_top_blue_rule_and_markers() {
    // 顶部单条蓝色横线、面板透明底色；当前模型标为蓝色 ❯ + 蓝色名称，正在选择的行带默认色 ❯。
    let area = Rect::new(0, 0, 80, 24);
    let mut lx = model_panel_lx(Some(0));
    if let Some(SlashPanel::Model(picker)) = lx.slash.as_mut() {
        picker.window.active = 1;
        picker.window.anchor = 1;
    }
    let panel = slash_layout(area, &lx).expect("slash layout");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());

    // 顶部第 0 行为独立蓝色横线，第 1 行为干净的标题行。
    assert_eq!(buf[(panel.rect.x, panel.rect.y)].symbol(), "─");
    assert_eq!(
        buf[(panel.rect.x, panel.rect.y)].fg,
        ratatui::style::Color::Cyan,
        "顶部横线为蓝色"
    );
    for y in panel.rect.y..panel.rect.bottom() {
        for x in panel.rect.x..panel.rect.right() {
            assert_ne!(
                buf[(x, y)].bg,
                ratatui::style::Color::Indexed(240),
                "无边框模式移除条目选中背景色"
            );
        }
    }
    // 第 0 行是当前生效模型（current=0, active=1）：蓝色 ❯ + 蓝色名称。
    let row0 = panel.content.y;
    assert_eq!(
        buf[(panel.content.x, row0)].symbol(),
        text::CURRENT_ITEM_MARKER
    );
    assert_eq!(
        buf[(panel.content.x, row0)].fg,
        ratatui::style::Color::Cyan,
        "已选中模型的 ❯ 为蓝色"
    );
    assert_eq!(
        buf[(panel.content.x + 2, row0)].fg,
        ratatui::style::Color::Cyan,
        "已选中模型的名称为蓝色"
    );
    // 第 1 行是正在选择的模型（active=1, current=0）：默认颜色 ❯ + 默认颜色名称。
    let row1 = panel.content.y + 1;
    assert_eq!(
        buf[(panel.content.x, row1)].symbol(),
        text::CURRENT_ITEM_MARKER
    );
    assert_eq!(
        buf[(panel.content.x, row1)].fg,
        ratatui::style::Color::Reset,
        "正在选择的项 ❯ 为默认颜色"
    );
}

#[test]
fn model_panel_names_stay_aligned_with_marker_column() {
    // 按单元格验证：标记行 `❯ 名字`，未标记行 `  名字`，名字左缘同列。
    let area = Rect::new(0, 0, 80, 24);
    let lx = model_panel_lx(Some(1));
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let line_at = |y: u16| -> String { (0..area.width).map(|x| buf[(x, y)].symbol()).collect() };
    let row_of = |needle: &str| -> u16 {
        (0..area.height)
            .find(|y| line_at(*y).contains(needle))
            .expect("row")
    };
    let marked_row = row_of("model-1");
    let plain_row = row_of("model-0");
    assert!(
        line_at(marked_row).contains(&format!("{} model-1", text::CURRENT_ITEM_MARKER)),
        "标记行是 `❯ 名字`: {:?}",
        line_at(marked_row)
    );
    // 名字首字符的单元格列：标记列只占宽度，不挤动名字左缘。
    let first_name_cell = |line: &str, name: &str| -> u16 {
        let chars: Vec<char> = line.chars().collect();
        let needle: Vec<char> = name.chars().collect();
        let width = chars.len();
        let name_width = needle.len();
        (0..width.saturating_sub(name_width))
            .find(|start| chars[*start..*start + name_width] == needle[..])
            .map(|start| u16::try_from(start).unwrap_or(0))
            .unwrap_or(0)
    };
    assert_eq!(
        first_name_cell(&line_at(marked_row), "model-1"),
        first_name_cell(&line_at(plain_row), "model-0"),
        "标记项与未标记项名字同列"
    );
}

#[test]
fn history_panel_shows_relative_time_instead_of_session_id() {
    let area = Rect::new(0, 0, 80, 24);
    let lx = history_panel_lx();
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area);
    let all = lines.join("\n");
    let alpha_line = lines
        .iter()
        .find(|line| line.contains("Alpha"))
        .expect("Alpha row");
    let beta_line = lines
        .iter()
        .find(|line| line.contains("Beta"))
        .expect("Beta row");
    assert!(
        beta_line.contains("5m ago"),
        "右侧应展示相对时间: {beta_line}"
    );
    assert!(
        !alpha_line.contains("Native")
            && !alpha_line.contains("Hybrid")
            && !beta_line.contains("Native")
            && !beta_line.contains("Hybrid"),
        "/resume 不再显示 Native / Hybrid 标签，右侧仅显示收藏与时间: {all}"
    );
    assert!(!all.contains("sess-a"), "不再显示会话 id: {all}");
    assert!(
        all.contains(text::CURRENT_ITEM_MARKER),
        "高亮行带焦点标记: {all}"
    );
    assert!(
        all.contains(text::AGENT_STATUS_DOT),
        "当前已绑定会话状态槽带 ● 标记: {all}"
    );
}

#[test]
fn history_panel_marks_only_bound_session() {
    let area = Rect::new(0, 0, 80, 24);
    let lx = history_panel_lx();
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area);
    let marked: Vec<&String> = lines
        .iter()
        .filter(|line| line.contains(text::CURRENT_ITEM_MARKER))
        .collect();
    assert_eq!(marked.len(), 1, "只有已绑定会话带标记: {lines:?}");
    assert!(marked[0].contains("Beta"), "{:?}", marked[0]);
}

#[test]
fn slash_panel_scrollbar_has_no_track_border() {
    // 候选多于可见行时出现滚动条：只有 thumb，没有轨道竖线。
    let area = Rect::new(0, 0, 80, 24);
    let mut lx = Lx::new();
    lx.slash = Some(SlashPanel::Model(Box::new(ModelPicker {
        stage: ModelPickerStage::Models,
        candidates: (0..30)
            .map(|index| ModelCandidate {
                selection: crate::config::ai::ModelSelection {
                    provider: "p".into(),
                    model: format!("model-{index}"),
                    variant: None,
                },
                provider_name: "Provider".into(),
                model_name: format!("model-{index}"),
            })
            .collect(),
        favorites: Vec::new(),
        recent: Vec::new(),
        current: Some(0),
        current_variant: None,
        window: PanelWindow::new(0),
        filter: String::new(),
        filtered: (0..30).collect(),
    })));
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let layout = slash_layout(area, &lx).expect("panel");
    let bar = layout.scrollbar.expect("overflow");
    let lines = buffer_lines(&buf, area);
    assert!(lines.iter().any(|line| line.contains('▐')), "thumb 可见");
    assert!(
        lines.iter().all(|line| !line.contains('▕')),
        "轨道不再画竖线: {lines:?}"
    );
    // 轨道列在 thumb 之外是空格（保留占位，不画符号）。
    for y in bar.track.y..bar.track.bottom() {
        if y >= bar.thumb.y && y < bar.thumb.bottom() {
            continue;
        }
        let row: Vec<char> = lines[usize::from(y)].chars().collect();
        assert_eq!(row[usize::from(bar.track.x)], ' ', "轨道列留空");
    }
}

#[test]
fn history_panel_renders_top_rule_and_borderless_footer() {
    let area = Rect::new(0, 0, 100, 24);
    let lx = history_panel_lx();
    let panel = slash_layout(area, &lx).expect("history layout");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area);
    let all = lines.join("\n");
    assert!(
        all.contains(crate::ui::text::LX_HISTORY_PANEL_TITLE),
        "顶栏显示标题: {all}"
    );
    let footer_row = usize::from(panel.rect.bottom() - 1);
    assert!(
        lines[footer_row].contains(crate::ui::text::LX_HISTORY_PANEL_FOOTER),
        "底边显示快捷键提示: {:?}",
        lines[footer_row]
    );
    assert!(
        !lines[footer_row].contains('─') && !lines[footer_row].contains('│'),
        "底边提示行无边框: {:?}",
        lines[footer_row]
    );
    assert_eq!(
        panel.rect.height,
        2 + mention::PANEL_BORDER_ROWS + mention::PANEL_FOOTER_ROWS,
        "命令面板高度按实际候选数自适应收缩（2 行顶部 + 2 行内容 + 2 行底边 = 6 行）"
    );
}

#[test]
fn model_panel_renders_top_rule_and_borderless_footer() {
    let area = Rect::new(0, 0, 100, 24);
    let lx = model_panel_lx(Some(0));
    let panel = slash_layout(area, &lx).expect("model layout");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area);
    let all = lines.join("\n");
    assert!(
        all.contains(crate::ui::text::LX_MODEL_PANEL_TITLE),
        "顶栏显示 Model 标题: {all}"
    );
    let footer_row = usize::from(panel.rect.bottom() - 1);
    assert!(
        lines[footer_row].contains(crate::ui::text::LX_SLASH_PANEL_FOOTER),
        "底边显示快捷键提示: {:?}",
        lines[footer_row]
    );
    assert_eq!(
        panel.rect.height,
        3 + mention::PANEL_BORDER_ROWS + mention::PANEL_FOOTER_ROWS,
        "命令面板高度按实际候选数自适应收缩（2 行顶部 + 3 行内容 + 2 行底边 = 7 行）"
    );
}

#[test]
fn mention_panel_tabs_render_and_hit_test_in_lx() {
    let area = Rect::new(0, 0, 80, 24);
    let mut lx = mention_lx(vec![MentionEntry {
        path: "src/main.rs".into(),
        is_directory: false,
    }]);
    lx.sync_referenced_folders(&[crate::app::referenced::ReferencedFolder {
        id: 1,
        path: std::path::PathBuf::from("/Users/yonah/projects/codex-main"),
    }]);
    lx.set_mention_skills(vec![crate::skills::SkillEntry {
        name: "release-checklist".into(),
        description: "Release steps".into(),
        path: std::path::PathBuf::from("/skills/release-checklist/SKILL.md"),
        scope: crate::skills::SkillScope::User,
        source: crate::skills::SkillSource::Lx,
        enabled: true,
        shadowed_by: None,
    }]);
    lx.set_mention_mcp_servers(vec![crate::app::prompt::McpMentionEntry::new(
        "codegraph",
        "stdio · codegraph serve --mcp",
    )]);
    let panel = mention::layout(area, &lx).expect("mention layout");
    assert_eq!(
        panel.tabs.len(),
        6,
        "顶栏包含 Files / refDir / Skills / MCP / Subagents / Remote 六个 Tab"
    );
    for idx in 0..6 {
        assert_eq!(
            mention_tab_at(area, &lx, panel.tabs[idx].x, panel.tabs[idx].y),
            Some(idx)
        );
    }

    let assert_branch_aligned = |buf: &Buffer, label: &str, detail_needle: &str| {
        let lines = buffer_lines(buf, area);
        let label_idx = lines
            .iter()
            .position(|line| line.contains(label))
            .unwrap_or_else(|| panic!("missing label {label:?}: {lines:?}"));
        let label_col = lines[label_idx][..lines[label_idx].find(label).expect("label")]
            .chars()
            .count();
        let detail_line = &lines[label_idx + 1];
        assert!(
            detail_line.contains(detail_needle),
            "missing {detail_needle:?} in {detail_line:?}"
        );
        let branch_col = detail_line[..detail_line.find("└─ ").expect("branch")]
            .chars()
            .count();
        assert_eq!(
            branch_col, label_col,
            "`└` 必须对齐首行名称左缘: label={:?} detail={:?}",
            lines[label_idx], detail_line
        );
    };

    // Files Tab 文件条目的父目录带 `└─ ` 且与首行名称左缘对齐。
    let mut files_buf = Buffer::empty(area);
    let _ = render(
        area,
        &mut files_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    assert_branch_aligned(&files_buf, "main.rs", "└─ src");

    // 切到 refDir 后渲染出引用文件夹条目，且顶边为蓝色横线、无边框。
    assert!(lx.mention_switch_tab(1));
    let panel = mention::layout(area, &lx).expect("refDir layout");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let all = buffer_lines(&buf, area).join("\n");
    assert!(all.contains("codex-main/"), "refDir 条目可见: {all}");
    assert_branch_aligned(&buf, "codex-main/", "└─ /Users/yonah/projects/codex-main");
    assert_eq!(
        buf[(panel.rect.x, panel.rect.y)].symbol(),
        "─",
        "提及面板第 0 行为蓝色横线"
    );
    assert_eq!(
        buf[(panel.rect.x, panel.rect.y)].fg,
        ratatui::style::Color::Cyan,
        "横线为强调色"
    );

    // 切到 Skills Tab 渲染 skill 条目。
    assert!(lx.mention_switch_tab(1));
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let all = buffer_lines(&buf, area).join("\n");
    assert!(all.contains("release-checklist"), "Skills 条目可见: {all}");
    assert!(
        all.contains("└─ Skill · Release steps"),
        "Skills 描述带 └─ 前缀: {all}"
    );
    assert_branch_aligned(&buf, "release-checklist", "└─ Skill · Release steps");

    // 切到 MCP Tab 渲染 MCP server 条目。
    assert!(lx.mention_switch_tab(1));
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let all = buffer_lines(&buf, area).join("\n");
    assert!(all.contains("codegraph"), "MCP 条目可见: {all}");
    assert!(
        all.contains("└─ MCP · stdio · codegraph serve --mcp"),
        "MCP 描述带 └─ 前缀: {all}"
    );
    assert_branch_aligned(&buf, "codegraph", "└─ MCP · stdio · codegraph serve --mcp");

    // 切到 Subagents Tab 渲染默认内置角色条目。
    assert!(lx.mention_switch_tab(1));
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let all = buffer_lines(&buf, area).join("\n");
    assert!(all.contains("explorer"), "Subagents 内置角色可见: {all}");
    assert!(
        all.contains("└─ Built-in ·"),
        "Subagents 内置角色描述带 └─ 前缀: {all}"
    );
    assert_branch_aligned(&buf, "explorer", "└─ Built-in ·");
}

#[test]
fn mention_subagents_items_use_distinct_colors_by_kind_and_status() {
    use crate::app::state::lx::mention::{SubagentMentionItem, SubagentRunMentionEntry};
    use crate::config::subagents::{BaseRole, ResolvedRoleSpec, RoleCapabilities};
    use crate::ui::mention::subagent_item_style;
    use ratatui::style::Color;

    let running = SubagentRunMentionEntry {
        agent_id: "a1".into(),
        nickname: Some("Turing".into()),
        role: "explorer".into(),
        status: "running".into(),
        title: "scan".into(),
    };
    let idle = SubagentRunMentionEntry {
        status: "idle".into(),
        ..running.clone()
    };
    let blocked = SubagentRunMentionEntry {
        status: "blocked".into(),
        ..running.clone()
    };
    let builtin = ResolvedRoleSpec {
        name: "explorer".into(),
        base_role: BaseRole::Explorer,
        is_builtin: true,
        is_project_scoped: false,
        description: "desc".into(),
        system_prompt_override: None,
        default_model: None,
        lock_model: false,
        capabilities: RoleCapabilities::default(),
        nickname_candidates: Vec::new(),
    };
    let custom = ResolvedRoleSpec {
        name: "auditor".into(),
        is_builtin: false,
        ..builtin.clone()
    };

    let s_running = subagent_item_style(&SubagentMentionItem::Active(&running));
    let s_idle = subagent_item_style(&SubagentMentionItem::Active(&idle));
    let s_blocked = subagent_item_style(&SubagentMentionItem::Active(&blocked));
    let s_builtin = subagent_item_style(&SubagentMentionItem::Role(&builtin));
    let s_custom = subagent_item_style(&SubagentMentionItem::Role(&custom));

    assert_eq!(s_running.fg, Some(Color::Rgb(0xde, 0x8f, 0x54)));
    assert_eq!(s_idle.fg, Some(Color::Rgb(0x56, 0xb8, 0x8e)));
    assert_eq!(s_blocked.fg, Some(Color::Yellow));
    assert_eq!(s_builtin.fg, Some(Color::Indexed(117)));
    assert_eq!(s_custom.fg, Some(Color::Indexed(218)));
    assert_ne!(s_running, s_builtin);
    assert_ne!(s_idle, s_builtin);
    assert_ne!(s_builtin, s_custom);
}

#[test]
fn mention_subagents_tab_stays_visible_in_narrow_pane() {
    // 42 列下五个 Tab 放不下：窗口右移保证当前 Subagents 可见，命中仍返回原始下标 4。
    let area = Rect::new(0, 0, 42, 24);
    let mut lx = mention_lx(vec![MentionEntry {
        path: "src/main.rs".into(),
        is_directory: false,
    }]);
    assert!(lx.mention_set_tab(crate::app::prompt::MentionTab::Subagents));
    let panel = mention::layout(area, &lx).expect("mention layout");
    let slot = panel
        .tabs
        .iter()
        .find(|slot| slot.index == 4)
        .expect("Subagents Tab 必须可见");
    assert_eq!(
        mention_tab_at(area, &lx, slot.rect.x, slot.rect.y),
        Some(4),
        "命中映射回原始 Tab 下标"
    );
    assert_eq!(
        crate::app::prompt::MentionTab::from_index(4),
        Some(crate::app::prompt::MentionTab::Subagents)
    );
    assert!(
        panel.tabs.iter().all(|slot| slot.index != 0),
        "窗口从 Files 右移后才放得下当前 Tab"
    );
}

#[test]
fn rename_input_renders_muted_argument_hint_until_user_types_argument() {
    let area = Rect::new(0, 0, 80, 24);
    let mut lx = Lx::new();
    lx.input = "/rename ".into();
    lx.cursor = lx.input.len();

    let mut buf = Buffer::empty(area);
    let cursor = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    assert!(cursor.is_some(), "聚焦时返回光标坐标");

    let lines = buffer_lines(&buf, area);
    let input_row = (0..area.height)
        .find(|y| lines[usize::from(*y)].contains("/rename"))
        .expect("input row");
    assert!(
        lines[usize::from(input_row)].contains("/rename  [name]"),
        "输入框在 `/rename ` 后显示 `[name]` 参数说明: {:?}",
        lines[usize::from(input_row)]
    );
    let bracket_x = (0..area.width)
        .find(|x| buf[(*x, input_row)].symbol() == "[")
        .expect("`[name]` 起始列");
    assert_eq!(
        buf[(bracket_x, input_row)].fg,
        crate::ui::style::muted().fg.unwrap_or_default(),
        "`[name]` 必须为灰色 muted 字体"
    );

    // 用户输入参数字符后，`[name]` 立即消失。
    lx.input = "/rename demo".into();
    lx.cursor = lx.input.len();
    let mut buf2 = Buffer::empty(area);
    let _ = render(area, &mut buf2, &lx, true, None, &mut PaneCache::default());
    let lines2 = buffer_lines(&buf2, area);
    assert!(
        !lines2[usize::from(input_row)].contains("[name]"),
        "输入参数后不再显示 `[name]`: {:?}",
        lines2[usize::from(input_row)]
    );
}

#[test]
fn model_panel_refilter_renders_first_matching_item_selected() {
    let area = Rect::new(0, 0, 80, 24);
    let mut lx = model_panel_lx(None);
    if let Some(SlashPanel::Model(picker)) = lx.slash.as_mut() {
        picker.window.active = 2;
        picker.window.anchor = 2;
        picker.refilter("model");
        assert_eq!(picker.window.active, 0, "过滤后 active 必须重置为 0");
    }
    let panel = slash_layout(area, &lx).expect("slash layout");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    assert_eq!(
        buf[(panel.content.x, panel.content.y)].symbol(),
        text::CURRENT_ITEM_MARKER,
        "首项带 ❯ 标记"
    );
}

#[test]
fn history_panel_refilter_renders_first_matching_item_selected() {
    let area = Rect::new(0, 0, 100, 24);
    let mut lx = history_panel_lx();
    if let Some(SlashPanel::History(history)) = lx.slash.as_mut() {
        history.window.active = 1;
        history.refilter("Alpha");
        assert_eq!(history.window.active, 0, "过滤后 active 必须重置为 0");
    }
    let panel = slash_layout(area, &lx).expect("slash layout");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    assert_eq!(
        buf[(panel.content.x, panel.content.y)].symbol(),
        text::CURRENT_ITEM_MARKER,
        "首项 Alpha 带 ❯ 标记"
    );
}

#[test]
fn lx_md_block_panel_matches_command_panel_style_full_width_and_mouse_hit() {
    let area = Rect::new(0, 0, 80, 24);
    let mut lx = Lx::new();
    lx.resize(80, 24);
    lx.insert_char('#');
    assert!(lx.panel.is_some(), "输入 # 触发 md 格式面板");
    let input = super::super::input_rect(area, &lx).expect("input rect");
    let panel = super::super::block_panel_layout(area, &lx).expect("md panel layout");
    assert_eq!(
        panel.rect.width, input.width,
        "md 命令面板宽度必须拉满至输入框全宽"
    );
    assert_eq!(panel.rect.x, input.x, "md 命令面板左缘对齐输入框");
    assert_eq!(
        panel.rect.bottom(),
        input.y,
        "md 命令面板底边紧贴输入框上沿"
    );

    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    // 无边框样式：无直角四框，顶部为蓝色横线，选中项带 `❯` 标记。
    let top_rule_y = panel.rect.y;
    assert_eq!(
        buf[(panel.rect.x, top_rule_y)].symbol(),
        "─",
        "顶部蓝色横线应从面板左缘开始"
    );
    assert_eq!(
        buf[(panel.rect.right() - 1, top_rule_y)].symbol(),
        "─",
        "顶部蓝色横线应铺满面板全宽"
    );
    let first_row: String = (panel.content.x..panel.content.right())
        .map(|x| buf[(x, panel.content.y)].symbol())
        .collect();
    assert!(
        first_row.contains('❯') && first_row.contains("Heading 1"),
        "首项应显示 ❯ 选中标记与 Heading 1：{first_row:?}"
    );
    assert!(
        super::super::command_panel_contains(area, &lx, panel.rect.x + 2, panel.rect.y + 1),
        "md 格式面板矩形纳入 command_panel_contains 防穿透保护"
    );
    assert_eq!(
        super::super::block_panel_item_at(area, &lx, panel.content.x + 2, panel.content.y),
        Some(0),
        "点击首行应命中索引 0"
    );
    assert_eq!(
        super::super::block_panel_item_at(area, &lx, panel.content.x + 2, panel.content.y + 1),
        Some(1),
        "点击第二行应命中索引 1"
    );
    assert!(lx.panel_set_active(2));
    assert!(lx.panel_accept());
    assert_eq!(lx.input, "### ");

    // 窄宽度下绘制 md 面板：宽度依然严格对齐输入框，不溢出边界。
    let narrow = Rect::new(0, 0, 26, 20);
    let mut narrow_lx = Lx::new();
    narrow_lx.resize(26, 20);
    narrow_lx.insert_char('#');
    let narrow_input = super::super::input_rect(narrow, &narrow_lx).expect("narrow input");
    let narrow_panel =
        super::super::block_panel_layout(narrow, &narrow_lx).expect("narrow md panel");
    assert_eq!(narrow_panel.rect.width, narrow_input.width);
    let mut narrow_buf = Buffer::empty(narrow);
    let _ = render(
        narrow,
        &mut narrow_buf,
        &narrow_lx,
        true,
        None,
        &mut PaneCache::default(),
    );
}

#[test]
fn lx_slash_and_mention_panels_adapt_height_up_to_max() {
    let area = Rect::new(0, 0, 80, 24);
    let frame_rows = mention::PANEL_BORDER_ROWS + mention::PANEL_FOOTER_ROWS;

    // 1. `/` 命令列表（8 个内置命令）与空态 `/resume`（1 行占位）按条目数自适应高度。
    let slash_lx = slash_commands_lx(0);
    let slash_panel = slash_layout(area, &slash_lx).expect("slash layout");
    assert_eq!(slash_panel.rect.height, 8 + frame_rows);

    let empty_resume = slash_resume_empty_lx();
    let resume_panel = slash_layout(area, &empty_resume).expect("empty resume layout");
    assert_eq!(resume_panel.rect.height, 1 + frame_rows);

    // 2. `/model` 过滤前后（3 个候选 vs 1 个候选）高度按候选数自适应收缩，底边始终紧贴输入框。
    let mut model_lx = model_panel_lx(Some(0));
    let before = slash_layout(area, &model_lx).expect("before filter");
    assert_eq!(before.rect.height, 3 + frame_rows);
    if let Some(SlashPanel::Model(picker)) = model_lx.slash.as_mut() {
        picker.refilter("model-2");
    }
    let single = slash_layout(area, &model_lx).expect("single match");
    assert_eq!(single.rect.height, 1 + frame_rows);
    assert_eq!(before.rect.bottom(), single.rect.bottom());
}

#[test]
fn mcp_panel_renders_statuses_and_dims_settings_disabled_rows() {
    use crate::app::state::{McpPanel, McpPanelEntry, McpServerState};

    let area = Rect::new(0, 0, 90, 24);
    let mut lx = Lx::new();
    lx.slash = Some(SlashPanel::Mcp(Box::new(McpPanel::new(vec![
        McpPanelEntry {
            name: "codegraph".into(),
            summary: "stdio: codegraph".into(),
            preview: "2 tools · stdio: codegraph".into(),
            state: McpServerState::Connected { tools: 2 },
        },
        McpPanelEntry {
            name: "memory".into(),
            summary: "stdio: memory".into(),
            preview: "stdio: memory".into(),
            state: McpServerState::DisabledInPane,
        },
        McpPanelEntry {
            name: "github".into(),
            summary: "https://api.github.com/mcp".into(),
            preview: "https://api.github.com/mcp".into(),
            state: McpServerState::DisabledInSettings,
        },
    ]))));

    let panel = slash_layout(area, &lx).expect("mcp layout");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area);
    let all = lines.join("\n");

    assert!(all.contains(text::LX_MCP_PANEL_TITLE), "顶栏标题: {all}");
    assert!(all.contains(text::LX_MCP_PANEL_FOOTER), "底栏快捷键: {all}");
    assert!(all.contains("[Connected]"), "Connected 标签: {all}");
    assert!(all.contains("[Disabled]"), "Disabled 标签: {all}");
    assert!(
        all.contains("[Disabled in settings]"),
        "Disabled in settings 标签: {all}"
    );

    // Row 2 ("github", DisabledInSettings) must be rendered with muted foreground.
    let disabled_row_y = panel.content.y + 2;
    assert_eq!(
        buf[(panel.content.x + 2, disabled_row_y)].fg,
        crate::ui::style::muted()
            .fg
            .unwrap_or(ratatui::style::Color::Reset),
        "设置中禁用的行使用 muted 置灰渲染"
    );

    // Navigating onto Row 2 ("github", DisabledInSettings) still renders a muted `❯` cursor marker.
    if let Some(SlashPanel::Mcp(mcp)) = lx.slash.as_mut() {
        mcp.window.set_active(2);
    }
    let mut buf2 = Buffer::empty(area);
    let _ = render(area, &mut buf2, &lx, false, None, &mut PaneCache::default());
    assert_eq!(
        buf2[(panel.content.x, disabled_row_y)].symbol(),
        text::CURRENT_ITEM_MARKER,
        "焦点落在 Disabled in settings 行时仍显示 ❯ 光标"
    );
    assert_eq!(
        buf2[(panel.content.x, disabled_row_y)].fg,
        crate::ui::style::muted()
            .fg
            .unwrap_or(ratatui::style::Color::Reset),
        "Disabled in settings 行的 ❯ 光标使用 muted 颜色"
    );
}

#[test]
fn history_panel_loading_and_empty_states_are_centered() {
    let area = Rect::new(0, 0, 80, 24);
    let mut lx = Lx::new();
    lx.slash = Some(SlashPanel::History(Box::new(HistoryPanel {
        loading: true,
        ..Default::default()
    })));
    let panel = slash_layout(area, &lx).expect("loading history layout");
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let row: String = (panel.content.x..panel.content.right())
        .map(|x| buf[(x, panel.content.y)].symbol())
        .collect();
    assert!(row.contains(text::LX_HISTORY_LOADING), "{row:?}");
    let left_pad = row.find(text::LX_HISTORY_LOADING).expect("loading text");
    assert!(left_pad > 10, "加载文案在面板内水平居中: {row:?}");

    if let Some(SlashPanel::History(h)) = lx.slash.as_mut() {
        h.loading = false;
    }
    let mut buf2 = Buffer::empty(area);
    let _ = render(area, &mut buf2, &lx, false, None, &mut PaneCache::default());
    let row2: String = (panel.content.x..panel.content.right())
        .map(|x| buf2[(x, panel.content.y)].symbol())
        .collect();
    assert!(row2.contains(text::LX_HISTORY_EMPTY), "{row2:?}");
    let empty_pad = row2.find(text::LX_HISTORY_EMPTY).expect("empty text");
    assert!(empty_pad > 10, "空状态文案在面板内水平居中: {row2:?}");
}

#[test]
fn loading_session_renders_centered_in_chat_history_area() {
    let area = Rect::new(0, 0, 80, 24);
    let mut lx = Lx::new();
    lx.chat.loading_session = true;
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area);
    let (row_idx, line) = lines
        .iter()
        .enumerate()
        .find(|(_, line)| line.contains(text::LX_SESSION_LOADING))
        .expect("loading history row");
    assert!(
        row_idx > 3 && row_idx < 18,
        "会话历史加载文案在消息列表垂直居中: row={row_idx}"
    );
    let col_idx = line.find(text::LX_SESSION_LOADING).expect("col");
    assert!(col_idx > 15, "会话历史加载文案水平居中: col={col_idx}");
}

/// 详情命令在 `/` 面板里按普通内联条目渲染：命令名、说明与 Built-in 标签。
#[test]
fn detail_commands_render_inline_labels_and_tags() {
    let area = Rect::new(0, 0, 80, 24);
    let mut lx = Lx::new();
    lx.input = "/".into();
    lx.slash = Some(SlashPanel::Commands {
        items: crate::app::state::lx::slash::composer::entries(
            crate::app::state::lx::slash::composer::DetailContext::Agent,
            "",
        ),
        window: PanelWindow::default(),
        query: "/".into(),
    });
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area).join("\n");
    for label in ["/rewind", "/compact", "/report"] {
        assert!(lines.contains(label), "缺少 {label}：{lines}");
    }
    assert!(!lines.contains("/undo"), "隐藏别名不进面板：{lines}");
    assert!(!lines.contains("/new"), "Agents 不出现 /new：{lines}");
    assert!(lines.contains("Rewind the last turn"), "{lines}");
    assert!(lines.matches("Built-in").count() >= 3, "{lines}");
}

/// 停止面板：五项动作、默认全停、禁用原因与计数。
#[test]
fn stop_panel_renders_actions_counts_and_disabled_reasons() {
    use crate::app::state::{StopAvailability, StopPanel};

    let area = Rect::new(0, 0, 100, 24);
    let mut lx = Lx::new();
    lx.slash = Some(SlashPanel::Stop(Box::new(StopPanel::new(
        StopAvailability {
            main: false,
            subagents: 3,
            external_agents: 2,
            shells: 1,
            processes: 2,
        },
    ))));
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area).join("\n");
    for needle in [
        text::LX_STOP_PANEL_TITLE,
        text::LX_STOP_ACTION_ALL,
        text::LX_STOP_ACTION_MAIN,
        text::LX_STOP_ACTION_SUBAGENTS,
        text::LX_STOP_EXTERNAL_AGENTS,
        text::LX_STOP_ACTION_SHELLS,
        text::LX_STOP_ACTION_CANCEL,
        "3 running",
        "2 running",
        "1 shells",
        text::LX_STOP_UNAVAILABLE_MAIN,
    ] {
        assert!(lines.contains(needle), "缺少 {needle}: {lines}");
    }
}

/// 报告二级面板：三项动作、默认重发与来源标签。
#[test]
fn report_panel_renders_resend_regenerate_and_scope() {
    use crate::app::state::{DetailTarget, ReportPanel};

    let area = Rect::new(0, 0, 100, 24);
    let mut lx = Lx::new();
    lx.slash = Some(SlashPanel::Report(Box::new(ReportPanel::new(
        DetailTarget::Agent("agent-1".into()),
        String::new(),
        Some("previous body".into()),
    ))));
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area).join("\n");
    for needle in [
        text::detail::LX_REPORT_PANEL_TITLE,
        text::detail::LX_REPORT_ACTION_RESEND,
        text::detail::LX_REPORT_ACTION_REGENERATE,
        text::detail::LX_REPORT_ACTION_CANCEL,
        text::detail::LX_REPORT_SCOPE_AGENT,
    ] {
        assert!(lines.contains(needle), "缺少 {needle}: {lines}");
    }
}

/// 详情 `Rewind` 面板：轮次显示四项动作与范围，compact 只显示恢复与取消。
#[test]
fn detail_rewind_panels_render_scope_and_actions() {
    use crate::app::state::{DetailRewindKind, RewindPanel, SnapshotState};

    let area = Rect::new(0, 0, 100, 24);
    let mut lx = Lx::new();
    lx.input = "/rewind".into();
    lx.slash = Some(SlashPanel::Rewind(Box::new(RewindPanel::for_detail(
        DetailRewindKind::Agent,
        SnapshotState::KnownEmpty,
    ))));
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area).join("\n");
    assert!(lines.contains("Rewind"), "{lines}");
    assert!(lines.contains("last private turn"), "{lines}");
    assert!(
        lines.contains(text::LX_REWIND_ACTION_REVERT_AND_DELETE),
        "{lines}"
    );
    assert!(lines.contains(text::LX_REWIND_ACTION_CANCEL), "{lines}");

    lx.slash = Some(SlashPanel::Rewind(Box::new(
        RewindPanel::for_detail_compact(DetailRewindKind::Btw),
    )));
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area).join("\n");
    assert!(lines.contains(text::LX_COMPACT_SCOPE), "{lines}");
    assert!(lines.contains(text::LX_COMPACT_ACTION_RESTORE), "{lines}");
    assert!(
        !lines.contains(text::LX_REWIND_ACTION_REVERT_AND_DELETE),
        "{lines}"
    );
}

#[test]
fn web_report_panel_renders_native_hybrid_cancel() {
    use crate::app::state::{LxEntry, WebReportPanel};

    let area = Rect::new(0, 0, 100, 24);
    let mut lx = Lx::new();
    lx.entry = LxEntry::AiWeb;
    lx.slash = Some(SlashPanel::WebReport(Box::new(WebReportPanel::new(
        String::new(),
    ))));
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, false, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area).join("\n");
    for needle in [
        text::detail::LX_REPORT_PANEL_TITLE,
        text::detail::LX_WEB_REPORT_TARGET_NATIVE,
        text::detail::LX_WEB_REPORT_TARGET_HYBRID,
        text::detail::LX_REPORT_ACTION_CANCEL,
        text::detail::LX_WEB_REPORT_SCOPE,
    ] {
        assert!(lines.contains(needle), "缺少 {needle}: {lines}");
    }
}

#[test]
fn approval_command_panel_renders_context_options_and_hit_tests() {
    use crate::app::state::{ApprovalState, RequestKey};
    use crate::chat::sandbox::{
        AdditionalPermissions, FileSystemRequest, SandboxApprovalKind, SandboxApprovalRequest,
    };
    use crate::ui::main_content::lx::{approval_item_at, command_panel_contains};

    let area = Rect::new(0, 0, 100, 24);
    let mut lx = Lx::new();
    let pane = crate::tiling::PaneId::alloc();
    lx.approvals.push_back(ApprovalState::new(
        RequestKey {
            pane,
            session: "sess-1".into(),
            generation: 1,
        },
        "call-1".into(),
        SandboxApprovalRequest {
            kind: SandboxApprovalKind::Escalation,
            command: "cargo publish --dry-run".into(),
            from_cwd: None,
            cwd: "/ws".into(),
            justification: "needs network registry".into(),
            prefix_rule: Some(vec!["cargo".into(), "publish".into()]),
            additional: Some(AdditionalPermissions {
                network: Some(true),
                file_system: Some(FileSystemRequest {
                    write: vec!["/tmp/out".into()],
                    ..Default::default()
                }),
            }),
            denial_excerpt: None,
            source: Some("Turing [executor]".into()),
        },
    ));
    // 同时打开 slash 时，审批面板必须压制 slash、独占地盘。
    lx.slash = Some(SlashPanel::Permission(Box::new(
        crate::app::state::PermissionPicker::new(
            crate::config::sandbox::SandboxMode::WorkspaceWrite,
            None,
        ),
    )));
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area);
    let joined = lines.join("\n");
    for needle in [
        text::LX_APPROVAL_ESCALATION,
        text::LX_APPROVAL_SUBAGENT_TAG,
        text::LX_APPROVAL_SUBAGENT_LABEL,
        "Turing [executor]",
        "Reason:",
        "needs network registry",
        "Command:",
        "cargo publish --dry-run",
        "Requested:",
        text::LX_APPROVAL_OPT_ONCE,
        text::LX_APPROVAL_OPT_SESSION,
        text::LX_APPROVAL_OPT_ALLOW_ALL,
        text::LX_APPROVAL_OPT_MEMORY_ONLY_PREVIEW,
        text::LX_APPROVAL_OPT_DENY,
        text::LX_APPROVAL_FOOTER_ESCALATION,
    ] {
        assert!(joined.contains(needle), "缺少 {needle}: {joined}");
    }
    let (sub_y, sub_x) = lines
        .iter()
        .enumerate()
        .find_map(|(y, line)| line.find("Turing [executor]").map(|x| (y as u16, x as u16)))
        .expect("subagent context row");
    assert_eq!(
        buf[(sub_x, sub_y)].fg,
        ratatui::style::Color::Cyan,
        "Subagent 来源值应以强调色突出"
    );
    assert!(!joined.contains("Read Only"), "slash 面板应被审批抑制");
    assert!(slash_layout(area, &lx).is_none());

    let (opt_y, opt_x) = lines
        .iter()
        .enumerate()
        .find_map(|(y, line)| {
            line.find(text::LX_APPROVAL_OPT_SESSION)
                .map(|x| (y as u16, x as u16))
        })
        .expect("session option row");
    assert_eq!(approval_item_at(area, &lx, opt_x, opt_y), Some(1));
    assert!(command_panel_contains(area, &lx, opt_x, opt_y));
}

#[test]
fn permission_panel_highlights_effective_marks_default_and_filters() {
    use crate::config::sandbox::SandboxMode;

    let area = Rect::new(0, 0, 90, 24);
    let mut lx = Lx::new();
    let mut picker = crate::app::state::PermissionPicker::new(
        SandboxMode::WorkspaceWrite,
        Some(SandboxMode::ReadOnly),
    );
    assert_eq!(picker.window.active, 0, "打开时高亮当前生效项 Read Only");
    lx.slash = Some(SlashPanel::Permission(Box::new(picker.clone())));
    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let joined = buffer_lines(&buf, area).join("\n");
    assert!(joined.contains(text::LX_PERMISSION_PANEL_TITLE), "{joined}");
    assert!(joined.contains("Read Only"), "{joined}");
    assert!(joined.contains("Workspace Write"), "{joined}");
    assert!(joined.contains("Full Access"), "{joined}");
    assert!(joined.contains(text::SLASH_TAG_DEFAULT), "{joined}");
    assert!(!joined.contains(text::SLASH_TAG_BUILTIN), "{joined}");

    picker.refilter("zzz");
    lx.slash = Some(SlashPanel::Permission(Box::new(picker)));
    let mut buf2 = Buffer::empty(area);
    let _ = render(area, &mut buf2, &lx, true, None, &mut PaneCache::default());
    let empty_text = buffer_lines(&buf2, area).join("\n");
    assert!(
        empty_text.contains(text::LX_SLASH_NO_MATCHES),
        "{empty_text}"
    );
}

#[test]
fn approval_renders_above_ask_when_both_are_pending() {
    use crate::app::state::{ApprovalState, AskState, RequestKey};
    use crate::chat::sandbox::{SandboxApprovalKind, SandboxApprovalRequest};
    use crate::chat::tools::ask::{AskOption, AskQuestion};
    use crate::ui::main_content::lx::{
        approval_item_at, approval_layout, approval_visible, ask_rect,
    };

    let area = Rect::new(0, 0, 100, 24);
    let mut lx = Lx::new();
    let pane = crate::tiling::PaneId::alloc();
    let key = RequestKey {
        pane,
        session: "sess-1".into(),
        generation: 1,
    };
    lx.ask = Some(AskState::new(
        key.clone(),
        "call-ask".into(),
        vec![AskQuestion {
            id: "q1".into(),
            header: "Mode".into(),
            question: "Which target?".into(),
            multi_select: false,
            options: vec![AskOption {
                label: "Local".into(),
                description: String::new(),
                preview: None,
            }],
        }],
    ));
    lx.approvals.push_back(ApprovalState::new(
        key,
        "call-app".into(),
        SandboxApprovalRequest {
            kind: SandboxApprovalKind::Escalation,
            command: "touch ~/x".into(),
            from_cwd: None,
            cwd: "/ws".into(),
            justification: "needs home write".into(),
            prefix_rule: None,
            additional: None,
            denial_excerpt: None,
            source: Some("Turing [executor]".into()),
        },
    ));

    assert!(approval_visible(&lx));
    let ask_box = ask_rect(area, &lx).expect("ask rect");
    let app_layout = approval_layout(area, &lx).expect("approval layout above ask");
    assert_eq!(app_layout.rect.bottom(), ask_box.y);

    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area);
    let joined = lines.join("\n");
    assert!(joined.contains(text::LX_APPROVAL_ESCALATION), "{joined}");
    assert!(joined.contains("Which target?"), "{joined}");
    assert!(joined.contains("Local"), "{joined}");

    let (opt_y, opt_x) = lines
        .iter()
        .enumerate()
        .find_map(|(y, line)| {
            line.find(text::LX_APPROVAL_OPT_ONCE)
                .map(|x| (y as u16, x as u16))
        })
        .expect("approval option visible");
    assert_eq!(approval_item_at(area, &lx, opt_x, opt_y), Some(0));
}

#[test]
fn approval_suppresses_mention_refer_paste_and_markdown_panels() {
    use crate::app::paste::{PasteCandidate, PasteCandidateKind};
    use crate::app::state::{
        ApprovalState, AssistantStepView, ChatMessageView, ChatPartView, RequestKey,
    };
    use crate::chat::events::PartKind;
    use crate::chat::sandbox::{SandboxApprovalKind, SandboxApprovalRequest};
    use crate::ui::main_content::lx::{
        mention_item_at, mention_layout, mention_tab_at, paste_item_at, paste_layout,
        refer_item_at, refer_layout,
    };

    let area = Rect::new(0, 0, 100, 24);
    let pane = crate::tiling::PaneId::alloc();
    let app_state = ApprovalState::new(
        RequestKey {
            pane,
            session: "sess-1".into(),
            generation: 1,
        },
        "call-1".into(),
        SandboxApprovalRequest {
            kind: SandboxApprovalKind::Escalation,
            command: "echo hi".into(),
            from_cwd: None,
            cwd: "/ws".into(),
            justification: "need".into(),
            prefix_rule: None,
            additional: None,
            denial_excerpt: None,
            source: None,
        },
    );

    // 1. Mention 面板在审批入队前可见，入队后全部几何、命中与绘制均被抑制。
    let mut mention_state = mention_lx(vec![MentionEntry {
        path: "src/main.rs".into(),
        is_directory: false,
    }]);
    let m_lay = mention_layout(area, &mention_state).expect("mention armed");
    mention_state.approvals.push_back(app_state.clone());
    assert!(mention_layout(area, &mention_state).is_none());
    assert!(mention_item_at(area, &mention_state, m_lay.content.x, m_lay.content.y).is_none());
    assert!(mention_tab_at(area, &mention_state, m_lay.tabs[0].x, m_lay.tabs[0].y).is_none());
    let mut m_buf = Buffer::empty(area);
    let _ = render(
        area,
        &mut m_buf,
        &mention_state,
        true,
        None,
        &mut PaneCache::default(),
    );
    let m_joined = buffer_lines(&m_buf, area).join("\n");
    assert!(
        !m_joined.contains("src/main.rs"),
        "mention 应被抑制: {m_joined}"
    );

    // 2. Markdown 块面板在审批入队前可见，入队后 block_panel_layout 与绘制均被抑制。
    let mut md_lx = Lx::new();
    md_lx.resize(80, 24);
    md_lx.insert_char('#');
    assert!(
        super::super::block_panel_layout(area, &md_lx).is_some(),
        "md block panel armed"
    );
    md_lx.approvals.push_back(app_state.clone());
    assert!(super::super::block_panel_layout(area, &md_lx).is_none());
    let mut md_buf = Buffer::empty(area);
    let _ = render(
        area,
        &mut md_buf,
        &md_lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    let md_joined = buffer_lines(&md_buf, area).join("\n");
    assert!(
        !md_joined.contains("Heading 1"),
        "md 块面板应被抑制: {md_joined}"
    );

    // 3. 快捷引用面板在审批入队前可见，入队后全部几何、命中与绘制均被抑制。
    let mut refer_lx = Lx::new();
    refer_lx.resize(80, 24);
    refer_lx.chat.messages.push(ChatMessageView {
        sequence: 0,
        id: "1".into(),
        role: "user".into(),
        status: "complete".into(),
        turn_index: 0,
        kind: "chat".into(),
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: "@src/main.rs".into(),
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            },
        }],
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_output_tokens: None,
        decode_ms: None,
        turn_context: None,
    });
    refer_lx.insert_char('m');
    refer_lx.insert_char('a');
    let r_lay = refer_layout(area, &refer_lx).expect("refer panel armed");
    refer_lx.approvals.push_back(app_state.clone());
    assert!(refer_layout(area, &refer_lx).is_none());
    assert!(refer_item_at(area, &refer_lx, r_lay.content.x, r_lay.content.y).is_none());

    // 4. 粘贴面板在审批入队前可见，入队后全部几何、命中与绘制均被抑制。
    let mut paste_lx = Lx::new();
    paste_lx.paste_open(vec![PasteCandidate::external(
        std::path::PathBuf::from("/tmp/file.txt"),
        PasteCandidateKind::File,
    )]);
    let p_lay = paste_layout(area, &paste_lx).expect("paste panel armed");
    paste_lx.approvals.push_back(app_state);
    assert!(paste_layout(area, &paste_lx).is_none());
    assert!(paste_item_at(area, &paste_lx, p_lay.content.x, p_lay.content.y).is_none());
}

#[test]
fn approval_panel_shows_queue_count_and_preserves_subagent_tags_in_narrow_pane() {
    use crate::app::state::{ApprovalState, RequestKey};
    use crate::chat::sandbox::{SandboxApprovalKind, SandboxApprovalRequest};

    let pane = crate::tiling::PaneId::alloc();
    let req = |cmd: &str| SandboxApprovalRequest {
        kind: SandboxApprovalKind::Rule,
        command: cmd.into(),
        from_cwd: None,
        cwd: "/ws".into(),
        justification: "prompt rule".into(),
        prefix_rule: Some(vec!["cargo".into()]),
        additional: None,
        denial_excerpt: None,
        source: Some("Turing [executor]".into()),
    };

    let mut lx = Lx::new();
    lx.approvals.push_back(ApprovalState::new(
        RequestKey {
            pane,
            session: "s1".into(),
            generation: 1,
        },
        "call-1".into(),
        req("cargo publish"),
    ));
    lx.approvals.push_back(ApprovalState::new(
        RequestKey {
            pane,
            session: "s2".into(),
            generation: 1,
        },
        "call-2".into(),
        req("cargo push"),
    ));

    let wide = Rect::new(0, 0, 80, 24);
    let mut wide_buf = Buffer::empty(wide);
    let _ = render(
        wide,
        &mut wide_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    let wide_text = buffer_lines(&wide_buf, wide).join("\n");
    assert!(
        wide_text.contains("[Subagent] +1 pending"),
        "多条审批排队应展示 +1 pending: {wide_text}"
    );

    // 32 列窄窗格下（内容 panel 宽 28 列）：长标题与长昵称都不得挤没 `[Subagent]` 与 `[executor]`。
    lx.approvals.pop_back();
    let narrow = Rect::new(0, 0, 32, 24);
    let mut narrow_buf = Buffer::empty(narrow);
    let _ = render(
        narrow,
        &mut narrow_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    let narrow_text = buffer_lines(&narrow_buf, narrow).join("\n");
    assert!(
        narrow_text.contains(text::LX_APPROVAL_SUBAGENT_TAG),
        "32 列窄窗格应完整保留 [Subagent]: {narrow_text}"
    );
    assert!(
        narrow_text.contains("[executor]"),
        "32 列窄窗格应完整保留 [executor]: {narrow_text}"
    );
}

#[test]
fn change_directory_approval_renders_from_to_reason_and_options() {
    use crate::app::state::{ApprovalState, RequestKey};
    use crate::chat::sandbox::{SandboxApprovalKind, SandboxApprovalRequest};

    let area = Rect::new(0, 0, 100, 24);
    let pane = crate::tiling::PaneId::alloc();
    let mut lx = Lx::new();
    lx.approvals.push_back(ApprovalState::new(
        RequestKey {
            pane,
            session: "sess-cd".into(),
            generation: 1,
        },
        "call-cd".into(),
        SandboxApprovalRequest {
            kind: SandboxApprovalKind::ChangeDirectory,
            command: "change_directory".into(),
            from_cwd: Some("/ws/origin".into()),
            cwd: "/external/target".into(),
            justification: "edit sibling repository".into(),
            prefix_rule: None,
            additional: None,
            denial_excerpt: None,
            source: None,
        },
    ));

    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area);
    let joined = lines.join("\n");
    for needle in [
        text::LX_APPROVAL_CHANGE_DIR,
        text::LX_APPROVAL_FROM_LABEL,
        "/ws/origin",
        text::LX_APPROVAL_TO_LABEL,
        "/external/target",
        text::LX_APPROVAL_REASON_LABEL,
        "edit sibling repository",
        text::LX_APPROVAL_OPT_APPROVE_MOVE,
        text::LX_APPROVAL_OPT_SESSION_PREVIEW,
        text::LX_APPROVAL_OPT_ALLOW_ALL,
        text::LX_APPROVAL_OPT_MEMORY_ONLY_PREVIEW,
        text::LX_APPROVAL_OPT_DENY,
        text::LX_APPROVAL_FOOTER_ONCE,
    ] {
        assert!(joined.contains(needle), "缺少 {needle}: {joined}");
    }
    let (to_y, to_x) = lines
        .iter()
        .enumerate()
        .find_map(|(y, line)| line.find("/external/target").map(|x| (y as u16, x as u16)))
        .expect("To context row");
    assert_eq!(
        buf[(to_x, to_y)].fg,
        ratatui::style::Color::Cyan,
        "To: 目标目录必须以强调色突出"
    );

    // 高度极度紧张时：优先裁剪非强调行（Reason / From），保留 To: 与全部 3 个选项。
    let short_area = Rect::new(0, 0, 100, 13);
    let mut short_buf = Buffer::empty(short_area);
    let _ = render(
        short_area,
        &mut short_buf,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    let short_joined = buffer_lines(&short_buf, short_area).join("\n");
    assert!(short_joined.contains("/external/target"), "{short_joined}");
    assert!(
        short_joined.contains(text::LX_APPROVAL_OPT_APPROVE_MOVE),
        "{short_joined}"
    );
    assert!(
        short_joined.contains(text::LX_APPROVAL_OPT_DENY),
        "{short_joined}"
    );
}
