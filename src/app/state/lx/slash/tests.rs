//! `/` 面板状态单元测试：相对时间、当前项与窗口定位。

use super::*;
use crate::config::ai::connect::ConnectSettings;

/// 构造一条会话条目（`updated_at_ms` 为绝对毫秒）。
fn entry(session_id: &str, title: &str, updated_at_ms: i64) -> HistoryEntry {
    HistoryEntry {
        session_id: session_id.into(),
        title: title.into(),
        status: "active".into(),
        entry_mode: Some("native".into()),
        updated_at_ms,
        is_favorite: false,
        favorited_at_ms: None,
        live_status: None,
    }
}

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

#[test]
fn time_label_is_relative_within_a_week() {
    let now = 1_800_000_000_000;
    let label = |elapsed: i64| entry("s", "t", now - elapsed).time_label(now);
    assert_eq!(label(0), "just now");
    assert_eq!(label(30_000), "just now");
    assert_eq!(label(MINUTE), "1m ago");
    assert_eq!(label(59 * MINUTE), "59m ago");
    assert_eq!(label(HOUR), "1h ago");
    assert_eq!(label(23 * HOUR), "23h ago");
    assert_eq!(label(DAY), "1d ago");
    assert_eq!(label(6 * DAY), "6d ago");
}

#[test]
fn time_label_switches_to_absolute_date_beyond_a_week() {
    let now = 1_800_000_000_000;
    // 8 天前：改绝对日期，不再显示 `8d ago`。
    let label = entry("s", "t", now - 8 * DAY).time_label(now);
    assert!(
        label.len() == 10 && label.matches('-').count() == 2,
        "应为 YYYY-MM-DD: {label}"
    );
    assert!(!label.contains("ago"), "{label}");
}

#[test]
fn time_label_treats_future_timestamps_as_just_now() {
    // 时钟回拨：不显示负数。
    let now = 1_800_000_000_000;
    assert_eq!(entry("s", "t", now + HOUR).time_label(now), "just now");
}

#[test]
fn absolute_date_formats_known_epochs() {
    // 1970-01-01 / 2000-03-01 / 2024-02-29（闰日）。
    assert_eq!(format_date(0), "1970-01-01");
    assert_eq!(format_date(951_868_800_000), "2000-03-01");
    assert_eq!(format_date(1_709_164_800_000), "2024-02-29");
}

#[test]
fn connect_command_is_registered_and_matched() {
    assert_eq!(SlashCommand::Connect.name(), "connect");
    assert_eq!(SlashCommand::Connect.text(), "/connect");
    assert!(SlashCommand::Connect.aliases().is_empty());
    assert_eq!(
        SlashCommand::Connect.description(),
        crate::ui::text::LX_CONNECT_COMMAND_DESC
    );
    let matched = SlashPanel::commands_matching("/conn");
    assert_eq!(matched.first(), Some(&SlashCommand::Connect));
}

#[test]
fn mcp_command_and_mcps_alias_match_in_command_panel() {
    assert_eq!(SlashCommand::Mcp.name(), "mcp");
    assert_eq!(SlashCommand::Mcp.text(), "/mcp");
    assert_eq!(SlashCommand::Mcp.aliases(), &["mcps"]);
    assert_eq!(
        SlashCommand::Mcp.description(),
        crate::ui::text::LX_MCP_COMMAND_DESC
    );
    let matched_mcp = SlashPanel::commands_matching("/mcp");
    assert_eq!(matched_mcp.first(), Some(&SlashCommand::Mcp));
    let matched_mcps = SlashPanel::commands_matching("/mcps");
    assert_eq!(matched_mcps.first(), Some(&SlashCommand::Mcp));
}

#[test]
fn connect_panel_lists_presets_alphabetically() {
    let pane = crate::tiling::PaneId::alloc();
    let panel =
        crate::app::state::ConnectPanel::new_with_env(pane, &ConnectSettings::default(), |_| None);
    assert!(panel.entries.len() > 10, "预设目录非空");
    let names: Vec<String> = panel
        .entries
        .iter()
        .map(|entry| entry.name.to_ascii_lowercase())
        .collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted, "供应商按名称 A-Z 排序");
    assert_eq!(panel.filtered.len(), panel.entries.len());
    assert_eq!(panel.stage, crate::app::state::ConnectStage::Providers);
}

#[test]
fn connect_panel_refilters_by_name_and_id() {
    let pane = crate::tiling::PaneId::alloc();
    let mut panel =
        crate::app::state::ConnectPanel::new_with_env(pane, &ConnectSettings::default(), |_| None);
    panel.refilter("github-copilot");
    assert_eq!(
        panel.active_entry().map(|entry| entry.id.as_str()),
        Some("github-copilot"),
        "id 精确命中排在首位"
    );
    panel.refilter("deepseek");
    assert!(
        panel
            .visible()
            .iter()
            .all(|entry| entry.name.to_ascii_lowercase().contains("deepseek")
                || entry.id.contains("deepseek"))
    );
    panel.refilter("zzzz-no-such-provider");
    assert!(panel.filtered.is_empty());
    assert!(panel.is_filter_empty());
    panel.refilter("");
    assert_eq!(
        panel.filtered.len(),
        panel.entries.len(),
        "清空搜索恢复全量"
    );
}

#[test]
fn connect_panel_reports_stage_windows() {
    let pane = crate::tiling::PaneId::alloc();
    let mut panel =
        crate::app::state::ConnectPanel::new_with_env(pane, &ConnectSettings::default(), |_| None);
    panel.refilter("openai");
    assert_eq!(panel.item_count(), 1);
    assert!(panel.move_active(1));
    assert_eq!(panel.window().active, 0, "单项列表移动后仍在首项");
}

#[test]
fn panel_window_new_puts_target_at_bottom_of_window() {
    // `new(active)` 把高亮当窗口底部锚点：候选很多时高亮贴底可见。
    let window = PanelWindow::new(30);
    assert_eq!(window.active, 30);
    assert_eq!(window.anchor, 30);
    assert_eq!(window.viewport, None, "未滚轮时不引入显式视口");
}

#[test]
fn model_picker_reports_current_index_per_stage() {
    let candidates = vec![ModelCandidate {
        selection: crate::config::ai::ModelSelection {
            provider: "p".into(),
            model: "m".into(),
            variant: Some("high".into()),
        },
        provider_name: "Provider".into(),
        model_name: "Model".into(),
    }];
    let mut picker = ModelPicker {
        stage: ModelPickerStage::Models,
        candidates,
        favorites: Vec::new(),
        recent: Vec::new(),
        current: Some(0),
        current_variant: None,
        window: PanelWindow::new(0),
        filter: String::new(),
        filtered: vec![0],
    };
    let panel = SlashPanel::Model(Box::new(picker.clone()));
    assert_eq!(panel.current_index(), Some(0), "第一级标当前模型");

    picker.stage = ModelPickerStage::Variants {
        model: crate::config::ai::ModelSelection {
            provider: "p".into(),
            model: "m".into(),
            variant: Some("high".into()),
        },
        variants: vec!["low".into(), "high".into()],
    };
    // 换级后过滤视图按新阶段重建（真实路径由 apply_slash_enter 完成）。
    picker.filtered = vec![0, 1];
    picker.current_variant = Some(1);
    let panel = SlashPanel::Model(Box::new(picker));
    assert_eq!(panel.current_index(), Some(1), "第二级标当前 variant");
}

#[test]
fn history_panel_reports_current_session() {
    let panel = HistoryPanel {
        entries: vec![entry("a", "A", 1), entry("b", "B", 2)],
        loading: false,
        current: Some(1),
        now_ms: 10,
        window: PanelWindow::new(1),
        filter: String::new(),
        filtered: vec![0, 1],
    };
    assert_eq!(
        SlashPanel::History(Box::new(panel)).current_index(),
        Some(1)
    );
}

#[test]
fn commands_panel_has_no_current_item() {
    let panel = SlashPanel::Commands {
        items: vec![
            SlashEntry::Command(SlashCommand::Model),
            SlashEntry::Command(SlashCommand::Resume),
        ],
        window: PanelWindow::new(0),
        query: "/".into(),
    };
    assert_eq!(panel.current_index(), None, "命令候选没有已生效项");
}

/// 过滤：空查询恢复全量恒等视图（顺序不变）。
#[test]
fn history_refilter_empty_query_restores_full_list() {
    let mut panel = HistoryPanel {
        entries: vec![entry("b", "Beta", 2), entry("a", "Alpha", 1)],
        loading: false,
        current: None,
        now_ms: 10,
        window: PanelWindow::new(0),
        filter: String::new(),
        filtered: Vec::new(),
    };
    panel.refilter("");
    assert_eq!(panel.filtered, vec![0, 1], "空查询是恒等视图");
    assert!(!panel.is_filter_empty(), "空查询不算过滤为空");
    panel.refilter("   ");
    assert_eq!(panel.filtered, vec![0, 1], "全空白同样不过滤");
}

/// 过滤：按标题匹配，前缀命中排在子序列命中之前。
#[test]
fn history_refilter_matches_title_with_prefix_first() {
    let mut panel = HistoryPanel {
        entries: vec![
            entry("s1", "重构登录模块", 3),
            entry("s2", "登录态过期修复", 2),
            entry("s3", "渲染性能", 1),
        ],
        loading: false,
        current: None,
        now_ms: 10,
        window: PanelWindow::new(0),
        filter: String::new(),
        filtered: Vec::new(),
    };
    panel.refilter("登录");
    // s2 标题以 `登录` 开头（前缀 800）→ 排前；s1 是子串命中（600）→ 排后。
    assert_eq!(panel.filtered, vec![1, 0], "前缀优先于子串");
    assert_eq!(panel.visible().len(), 2, "只留命中的两条");
    assert_eq!(panel.visible()[0].session_id, "s2", "首位是前缀命中");
}

/// 过滤：session id 也参与匹配（用户能直接搜 id）。
#[test]
fn history_refilter_matches_session_id() {
    let mut panel = HistoryPanel {
        entries: vec![
            entry("9a3f5c21e0b7", "Alpha", 2),
            entry("6f1c8d40aa11", "Beta", 1),
        ],
        loading: false,
        current: None,
        now_ms: 10,
        window: PanelWindow::new(0),
        filter: String::new(),
        filtered: Vec::new(),
    };
    panel.refilter("9a3f");
    assert_eq!(panel.filtered, vec![0], "按 id 前缀命中");
    assert_eq!(panel.visible()[0].session_id, "9a3f5c21e0b7");
}

/// 过滤：大小写不敏感。
#[test]
fn history_refilter_is_case_insensitive() {
    let mut panel = HistoryPanel {
        entries: vec![entry("s1", "Login Fix", 1)],
        loading: false,
        current: None,
        now_ms: 10,
        window: PanelWindow::new(0),
        filter: String::new(),
        filtered: Vec::new(),
    };
    panel.refilter("LOGIN");
    assert_eq!(panel.filtered, vec![0]);
}

/// 过滤：无命中时 `is_filter_empty` 为真（与「真的没有会话」区分）。
#[test]
fn history_refilter_marks_filter_empty_only_when_no_match() {
    let mut panel = HistoryPanel {
        entries: vec![entry("s1", "Alpha", 1)],
        loading: false,
        current: None,
        now_ms: 10,
        window: PanelWindow::new(0),
        filter: String::new(),
        filtered: Vec::new(),
    };
    panel.refilter("zzzz");
    assert!(panel.filtered.is_empty());
    assert!(panel.is_filter_empty(), "有过滤词且无命中");

    let mut empty = HistoryPanel::default();
    empty.refilter("");
    assert!(empty.filtered.is_empty());
    assert!(!empty.is_filter_empty(), "真无数据不算过滤为空");
}

/// 过滤：高亮越界后钳回范围内；退格恢复全量视图。
#[test]
fn history_refilter_clamps_highlight_and_recovers_on_backspace() {
    let mut panel = HistoryPanel {
        entries: vec![entry("s1", "Alpha", 1), entry("s2", "Beta", 2)],
        loading: false,
        current: None,
        now_ms: 10,
        window: PanelWindow::new(1),
        filter: String::new(),
        filtered: Vec::new(),
    };
    panel.refilter("alp");
    assert_eq!(panel.filtered, vec![0]);
    assert_eq!(panel.window.active, 0, "高亮钳到唯一命中项");

    panel.refilter("");
    assert_eq!(panel.filtered, vec![0, 1], "退格恢复全量");
    assert_eq!(panel.window.active, 0, "高亮保持在范围内");
}

/// 过滤：已生效项被过滤掉时不再画标记（不把 `❯` 错贴到别的行）。
#[test]
fn history_filtered_current_index_is_none_when_filtered_out() {
    let mut panel = HistoryPanel {
        entries: vec![entry("s1", "Alpha", 1), entry("s2", "Beta", 2)],
        loading: false,
        current: Some(1),
        now_ms: 10,
        window: PanelWindow::new(0),
        filter: String::new(),
        filtered: vec![0, 1],
    };
    assert_eq!(
        SlashPanel::History(Box::new(panel.clone())).current_index(),
        Some(1),
        "未过滤时标记在第 2 行"
    );
    panel.refilter("alpha");
    assert_eq!(
        SlashPanel::History(Box::new(panel)).current_index(),
        None,
        "已生效项被过滤掉后不画标记"
    );
}

/// `/model` 第一级：模型名与 provider 名都参与匹配。
#[test]
fn model_picker_refilter_matches_model_and_provider() {
    let candidates = vec![
        ModelCandidate {
            selection: crate::config::ai::ModelSelection {
                provider: "p1".into(),
                model: "gpt-5".into(),
                variant: None,
            },
            provider_name: "9router".into(),
            model_name: "gpt-5".into(),
        },
        ModelCandidate {
            selection: crate::config::ai::ModelSelection {
                provider: "p2".into(),
                model: "deepseek".into(),
                variant: None,
            },
            provider_name: "penguin".into(),
            model_name: "deepseek".into(),
        },
    ];
    let mut picker = ModelPicker {
        stage: ModelPickerStage::Models,
        candidates,
        favorites: Vec::new(),
        recent: Vec::new(),
        current: None,
        current_variant: None,
        window: PanelWindow::new(0),
        filter: String::new(),
        filtered: vec![0, 1],
    };
    picker.refilter("gpt");
    assert_eq!(picker.filtered, vec![0], "按模型名命中");
    picker.refilter("penguin");
    assert_eq!(picker.filtered, vec![1], "按 provider 名命中");
    picker.refilter("router");
    assert_eq!(picker.filtered, vec![0], "provider 名子串也命中");
}

/// `/model` 第二级**不支持过滤**：无论输入什么，都保持全量视图。
#[test]
fn model_picker_variant_stage_never_filters() {
    let mut picker = ModelPicker {
        stage: ModelPickerStage::Variants {
            model: crate::config::ai::ModelSelection {
                provider: "p".into(),
                model: "m".into(),
                variant: None,
            },
            variants: vec!["low".into(), "high".into(), "max".into()],
        },
        candidates: Vec::new(),
        favorites: Vec::new(),
        recent: Vec::new(),
        current: None,
        current_variant: None,
        window: PanelWindow::new(0),
        filter: String::new(),
        filtered: vec![0, 1, 2],
    };
    picker.refilter("hi");
    assert_eq!(picker.filtered, vec![0, 1, 2], "第二级恒为全量");
    assert!(picker.filter.is_empty(), "第二级不记录过滤词");
    assert!(!picker.is_filter_empty(), "第二级不会出现 no matches");
    picker.refilter("zzzz");
    assert_eq!(picker.filtered, vec![0, 1, 2], "无意义的词也不影响第二级");
}

/// 一级高亮项经视图换算到原始候选（采纳时不能拿视图索引当数据索引）。
#[test]
fn model_picker_active_candidate_maps_view_index_to_real_index() {
    let mut picker = ModelPicker {
        stage: ModelPickerStage::Models,
        candidates: vec![
            ModelCandidate {
                selection: crate::config::ai::ModelSelection {
                    provider: "p".into(),
                    model: "gpt-5".into(),
                    variant: None,
                },
                provider_name: "9router".into(),
                model_name: "gpt-5".into(),
            },
            ModelCandidate {
                selection: crate::config::ai::ModelSelection {
                    provider: "p".into(),
                    model: "deepseek".into(),
                    variant: None,
                },
                provider_name: "9router".into(),
                model_name: "deepseek".into(),
            },
        ],
        favorites: Vec::new(),
        recent: Vec::new(),
        current: None,
        current_variant: None,
        window: PanelWindow::new(0),
        filter: String::new(),
        filtered: vec![0, 1],
    };
    picker.refilter("deep");
    // 视图里只有 1 项，高亮位置 0 对应原始索引 1。
    assert_eq!(picker.window.active, 0);
    assert_eq!(picker.active_stage_index(), Some(1));
    assert_eq!(
        picker.active_candidate().map(|c| c.model_name.as_str()),
        Some("deepseek")
    );
}

#[test]
fn slash_trigger_closes_after_whitespace_and_argument_hint_follows_rename() {
    assert_eq!(slash_trigger("/rename", 7), Some("/rename".to_string()));
    assert_eq!(
        slash_trigger("/rename ", 8),
        None,
        "命令后输入空格进入参数区，不再触发命令候选面板"
    );
    assert_eq!(
        active_argument_hint("/rename "),
        Some(crate::ui::text::LX_RENAME_ARG_HINT),
        "刚回显 `/rename ` 时显示灰色 [name] 提示"
    );
    assert_eq!(
        active_argument_hint("/rename   "),
        Some(crate::ui::text::LX_RENAME_ARG_HINT),
        "仅含空白时仍显示 [name] 提示"
    );
    assert_eq!(
        active_argument_hint("/rename"),
        None,
        "未带空格时还在命令候选阶段，不显示参数提示"
    );
    assert_eq!(
        active_argument_hint("/rename my-session"),
        None,
        "已输入参数字符后隐藏 [name] 提示"
    );
    assert_eq!(
        active_argument_hint("/rename \nsecond"),
        None,
        "多行不显示参数提示"
    );
    assert_eq!(
        active_argument_hint("/title "),
        Some(crate::ui::text::LX_RENAME_ARG_HINT),
        "别名 `/title ` 同样显示 [name] 提示"
    );
    assert_eq!(parse_rename_command("/rename"), Some(""));
    assert_eq!(parse_rename_command("/rename   "), Some(""));
    assert_eq!(parse_rename_command("/rename 询问用户"), Some("询问用户"));
    assert_eq!(parse_rename_command("/title 新标题"), Some("新标题"));
    assert_eq!(parse_rename_command("/renamefoo"), None);
}

#[test]
fn history_refilter_resets_selected_item_to_first() {
    let mut panel = HistoryPanel {
        entries: vec![
            entry("a", "Alpha", 1),
            entry("b", "Beta", 2),
            entry("c", "Charlie", 3),
        ],
        loading: false,
        current: None,
        now_ms: 10,
        window: PanelWindow::new(2),
        filter: String::new(),
        filtered: vec![0, 1, 2],
    };
    assert_eq!(panel.window.active, 2);
    panel.refilter("a");
    assert_eq!(panel.window.active, 0, "过滤词变动后高亮项重置为首项");
    assert_eq!(panel.window.anchor, 0, "锚点同步重置为首项");
    assert_eq!(panel.window.viewport, None, "视口同步复位");

    // 手动移动到下一项
    panel.window.move_active(1, panel.filtered.len());
    assert_eq!(panel.window.active, 1);

    // 相同 query 不重置
    panel.refilter("a");
    assert_eq!(panel.window.active, 1, "相同 query 保留手动选择的高亮");

    // 变动 query 再次重置
    panel.refilter("al");
    assert_eq!(panel.window.active, 0, "再次变动 query 重置为首项");
}

#[test]
fn model_picker_refilter_resets_selected_item_to_first() {
    let mut picker = ModelPicker {
        stage: ModelPickerStage::Models,
        candidates: vec![
            ModelCandidate {
                selection: crate::config::ai::ModelSelection {
                    provider: "p1".into(),
                    model: "gpt-4o".into(),
                    variant: None,
                },
                provider_name: "openai".into(),
                model_name: "gpt-4o".into(),
            },
            ModelCandidate {
                selection: crate::config::ai::ModelSelection {
                    provider: "p2".into(),
                    model: "gpt-5".into(),
                    variant: None,
                },
                provider_name: "openai".into(),
                model_name: "gpt-5".into(),
            },
        ],
        favorites: Vec::new(),
        recent: Vec::new(),
        current: None,
        current_variant: None,
        window: PanelWindow::new(1),
        filter: String::new(),
        filtered: vec![0, 1],
    };
    assert_eq!(picker.window.active, 1);
    picker.refilter("gpt");
    assert_eq!(picker.window.active, 0, "过滤词变动后高亮项重置为首项");

    picker.window.move_active(1, picker.filtered.len());
    assert_eq!(picker.window.active, 1);

    picker.refilter("gpt");
    assert_eq!(picker.window.active, 1, "相同 query 保留手动选择的高亮");

    picker.refilter("gpt-5");
    assert_eq!(picker.window.active, 0, "再次变动 query 重置为首项");
}

#[test]
fn connect_panel_tracks_text_input_and_inline_errors() {
    use crate::app::state::{ConnectPromptStep, ConnectStage, PanelWindow};
    let pane = crate::tiling::PaneId::alloc();
    let mut panel =
        crate::app::state::ConnectPanel::new_with_env(pane, &ConnectSettings::default(), |_| None);
    assert!(panel.has_text_input(), "供应商列表过滤使用模态输入框");
    assert_eq!(panel.active_row(), Some(0), "供应商列表默认高亮首项");
    panel.stage = ConnectStage::InputPrompt {
        provider_id: "anthropic".into(),
        provider_name: "Anthropic".into(),
        method_index: 0,
        step: ConnectPromptStep::ApiKey,
        answers: std::collections::BTreeMap::new(),
        error: None,
    };
    assert!(panel.has_text_input());
    assert_eq!(panel.active_row(), None, "API Key 输入阶段没有可执行行");
    assert!(panel.set_error("Invalid API key"));
    assert_eq!(panel.current_error(), Some("Invalid API key"));
    panel.clear_error();
    assert_eq!(panel.current_error(), None);
    panel.validating = true;
    panel.hover = Some(2);
    panel.reset_to_providers();
    assert_eq!(panel.stage, ConnectStage::Providers);
    assert!(!panel.validating);
    assert!(panel.hover.is_none());
    assert!(panel.input.text().is_empty());
    panel.stage = ConnectStage::Manage {
        provider_id: "anthropic".into(),
        provider_name: "Anthropic".into(),
        source: crate::config::ai::connect::ConnectionSource::ApiKey,
        actions: vec![crate::app::state::ConnectManageAction::SelectModel],
        window: PanelWindow::default(),
    };
    assert!(!panel.has_text_input(), "管理菜单没有输入框");
    assert_eq!(panel.active_row(), Some(0), "管理菜单可执行当前高亮动作");
    assert!(
        !panel.set_error("disconnect failed"),
        "管理阶段错误降级为 Toast"
    );
}

#[test]
fn connect_panel_refresh_entries_updates_tags_and_count() {
    use crate::config::ai::connect::{ConnectSettings, ConnectedPresetRecord};
    let pane = crate::tiling::PaneId::alloc();
    let mut panel =
        crate::app::state::ConnectPanel::new_with_env(pane, &ConnectSettings::default(), |_| None);
    assert_eq!(panel.connected_count(), 0);
    let mut connect = ConnectSettings::default();
    let mut record = ConnectedPresetRecord::new("anthropic");
    record.api_key = Some("key".into());
    connect.providers.insert("anthropic".into(), record);
    panel.refresh_entries(&connect, &std::collections::BTreeMap::new());
    assert_eq!(panel.connected_count(), 1);
    let entry = panel
        .entries
        .iter()
        .find(|entry| entry.id == "anthropic")
        .expect("anthropic entry");
    assert_eq!(
        entry.source,
        Some(crate::config::ai::connect::ConnectionSource::ApiKey)
    );
    assert!(entry.tag.contains("API key"));
}

#[test]
fn web_slash_commands_include_report_and_local_entries_exclude_it() {
    use crate::app::state::LxEntry;

    let web_entries = SlashPanel::command_entries_for(LxEntry::AiWeb, "");
    assert!(
        web_entries.contains(&SlashEntry::Command(SlashCommand::Report)),
        "AI Web 必须露出 /report"
    );

    for entry in [LxEntry::Native, LxEntry::Hybrid, LxEntry::Automation] {
        let items = SlashPanel::command_entries_for(entry, "");
        assert!(
            !items.contains(&SlashEntry::Command(SlashCommand::Report)),
            "{entry:?} 主列表不得露出 /report"
        );
    }

    assert_eq!(SlashCommand::Report.echo_prefix(), Some("/report "));
    assert_eq!(SlashCommand::Report.argument_hint(), Some("[note]"));
    assert_eq!(active_argument_hint("/report "), Some("[note]"));
    assert_eq!(parse_report_command("/report"), Some(""));
    assert_eq!(
        parse_report_command("/report   focus\nline2  "),
        Some("focus\nline2")
    );
    assert_eq!(parse_report_command("/reported"), None);
    assert_eq!(parse_report_command("hello /report"), None);
}

#[test]
fn cd_command_is_registered_with_aliases_hint_and_entry_visibility() {
    use crate::app::state::{Lx, LxEntry};

    assert_eq!(SlashCommand::Cd.name(), "cd");
    assert_eq!(SlashCommand::Cd.text(), "/cd");
    assert_eq!(SlashCommand::Cd.aliases(), &["dir", "cwd"]);
    assert_eq!(
        SlashCommand::Cd.description(),
        crate::ui::text::LX_CD_COMMAND_DESC
    );
    assert_eq!(SlashCommand::Cd.echo_prefix(), Some("/cd "));
    assert_eq!(
        SlashCommand::Cd.argument_hint(),
        Some(crate::ui::text::LX_CD_ARG_HINT)
    );
    assert!(SlashCommand::ALL.contains(&SlashCommand::Cd));

    assert_eq!(
        SlashPanel::commands_matching("/cd").first(),
        Some(&SlashCommand::Cd)
    );
    assert_eq!(
        SlashPanel::commands_matching("/dir").first(),
        Some(&SlashCommand::Cd)
    );
    assert_eq!(
        SlashPanel::commands_matching("/cwd").first(),
        Some(&SlashCommand::Cd)
    );

    for entry in [LxEntry::Native, LxEntry::Hybrid] {
        let items = SlashPanel::command_entries_for(entry, "");
        assert!(
            items.contains(&SlashEntry::Command(SlashCommand::Cd)),
            "{entry:?} 应露出 /cd"
        );
    }
    for entry in [LxEntry::AiWeb, LxEntry::Automation] {
        let items = SlashPanel::command_entries_for(entry, "");
        assert!(
            !items.contains(&SlashEntry::Command(SlashCommand::Cd)),
            "{entry:?} 不得露出 /cd"
        );
    }

    assert_eq!(
        active_argument_hint("/cd "),
        Some(crate::ui::text::LX_CD_ARG_HINT)
    );
    assert_eq!(
        active_argument_hint("/cd   "),
        Some(crate::ui::text::LX_CD_ARG_HINT)
    );
    assert_eq!(
        active_argument_hint("/dir "),
        Some(crate::ui::text::LX_CD_ARG_HINT)
    );
    assert_eq!(
        active_argument_hint("/cwd "),
        Some(crate::ui::text::LX_CD_ARG_HINT)
    );
    assert_eq!(active_argument_hint("/cd"), None);
    assert_eq!(active_argument_hint("/cd ../other"), None);
    assert_eq!(active_argument_hint("/cd \nline2"), None);

    assert_eq!(parse_cd_command("/cd"), Some(""));
    assert_eq!(parse_cd_command("/cd   "), Some(""));
    assert_eq!(parse_cd_command("/cd ../other"), Some("../other"));
    assert_eq!(parse_cd_command("  /dir /tmp/demo  "), Some("/tmp/demo"));
    assert_eq!(parse_cd_command("/cwd ~/work"), Some("~/work"));
    assert_eq!(parse_cd_command("/cd\nsecond"), None);
    assert_eq!(parse_cd_command("/cdrom"), None);

    let mut native_lx = Lx::new();
    native_lx.input = "/cd ".into();
    assert_eq!(
        native_lx.active_argument_hint(),
        Some(crate::ui::text::LX_CD_ARG_HINT)
    );
    for entry in [LxEntry::AiWeb, LxEntry::Automation] {
        let mut lx = Lx::new();
        lx.entry = entry;
        lx.input = "/cd ".into();
        assert_eq!(
            lx.active_argument_hint(),
            None,
            "{entry:?} 不应渲染 /cd 参数提示"
        );
    }
    let mut composer = Lx::composer();
    composer.input = "/cd ".into();
    assert_eq!(composer.active_argument_hint(), None);
}

#[test]
fn right_web_slash_commands_exclude_exit() {
    use crate::app::state::LxEntry;

    let web_entries = SlashPanel::command_entries_for_mode(LxEntry::AiWeb, true, "");
    assert_eq!(web_entries.len(), 6);
    assert!(!web_entries.contains(&SlashEntry::Command(SlashCommand::Exit)));
    assert!(web_entries.contains(&SlashEntry::Command(SlashCommand::Report)));
    assert!(web_entries.contains(&SlashEntry::Command(SlashCommand::Model)));
    assert!(SlashPanel::command_entries_for_mode(LxEntry::AiWeb, true, "exit").is_empty());

    let standalone_web = SlashPanel::command_entries_for(LxEntry::AiWeb, "");
    assert!(standalone_web.contains(&SlashEntry::Command(SlashCommand::Exit)));
}

/// 构造含多个供应商与模型（可选 variants 与最近使用列表）的测试配置。
fn settings_with_models_and_recent(
    models: &[(&str, &str, &str)],
    recent: &[(&str, &str)],
) -> crate::config::ai::AiSettings {
    use crate::config::ai::{
        AiSettings, ModelConfig, ModelSelection, ProviderConfig, ProviderOptions, ProviderTransport,
    };
    let mut settings = AiSettings::default();
    for &(provider_id, model_id, model_name) in models {
        if !settings.enabled_providers.iter().any(|p| p == provider_id) {
            settings.enabled_providers.push(provider_id.to_string());
        }
        let provider = settings
            .providers
            .entry(provider_id.to_string())
            .or_insert_with(|| ProviderConfig {
                id: provider_id.to_string(),
                kind: ProviderTransport::OpenaiCompatible,
                name: format!("Provider-{provider_id}"),
                options: ProviderOptions {
                    base_url: "https://api.example.com/v1".into(),
                    api_key: Some("sk-test".into()),
                },
                models: Default::default(),
                extra: Default::default(),
            });
        provider.models.insert(
            model_id.to_string(),
            ModelConfig {
                id: model_id.to_string(),
                name: model_name.to_string(),
                transport: None,
                limit: None,
                modalities: None,
                variants: Default::default(),
                variant: None,
                pricing: None,
                extra: Default::default(),
            },
        );
    }
    settings.recent_models = recent
        .iter()
        .map(|&(p, m)| ModelSelection {
            provider: p.to_string(),
            model: m.to_string(),
            variant: None,
        })
        .collect();
    settings
}

#[test]
fn model_picker_recent_caps_at_5_skips_invalid_and_deduplicates_all_models() {
    let models = [
        ("p1", "m0", "Alpha 0"),
        ("p1", "m1", "Beta 1"),
        ("p1", "m2", "Gamma 2"),
        ("p1", "m3", "Delta 3"),
        ("p1", "m4", "Epsilon 4"),
        ("p1", "m5", "Zeta 5"),
        ("p1", "m6", "Eta 6"),
    ];
    // 前 10 条包含已删/禁用供应商、重复项与超过 5 条的有效项：
    // 无效项跳过，后续有效项自动补位，最终只取前 5 条唯一有效项。
    let recent = [
        ("removed", "gone"),
        ("p1", "m6"),
        ("p1", "m6"), // 重复
        ("p1", "m4"),
        ("disabled", "x"),
        ("p1", "m2"),
        ("p1", "m5"),
        ("p1", "m1"),
        ("p1", "m0"), // 第 6 条有效，被截断
    ];
    let settings = settings_with_models_and_recent(&models, &recent);
    let current = crate::config::ai::ModelSelection {
        provider: "p1".into(),
        model: "m4".into(),
        variant: None,
    };
    let picker = ModelPicker::for_local(&settings, Some(&current)).expect("picker");
    assert!(picker.has_recent_sections());
    assert_eq!(picker.recent.len(), MODEL_PICKER_RECENT_LIMIT);
    let recent_ids: Vec<&str> = picker
        .recent
        .iter()
        .map(|&i| picker.candidates[i].selection.model.as_str())
        .collect();
    assert_eq!(recent_ids, vec!["m6", "m4", "m2", "m5", "m1"]);

    // filtered 顺序 = Recent (5) + 其余非 Recent (m0, m3)，彻底去重。
    let filtered_ids: Vec<&str> = picker
        .filtered
        .iter()
        .map(|&i| picker.candidates[i].selection.model.as_str())
        .collect();
    assert_eq!(filtered_ids, vec!["m6", "m4", "m2", "m5", "m1", "m0", "m3"]);
    // 当前模型 m4 位于 filtered 下标 1，打开时窗口高亮应精准落在 1。
    assert_eq!(picker.window.active, 1);
    assert_eq!(
        picker
            .active_candidate()
            .map(|c| c.selection.model.as_str()),
        Some("m4")
    );
}

#[test]
fn model_picker_recent_sections_toggle_on_filter_and_sync_models() {
    let models = [
        ("p1", "m0", "Alpha"),
        ("p1", "m1", "Beta"),
        ("p1", "m2", "Gamma"),
    ];
    let mut settings = settings_with_models_and_recent(&models, &[("p1", "m2")]);
    let mut picker = ModelPicker::for_local(&settings, None).expect("picker");
    assert!(picker.has_recent_sections());
    assert_eq!(picker.filtered, vec![2, 0, 1]);

    // 输入搜索词后退出分组态，扁平模糊匹配全量候选。
    picker.refilter("alp");
    assert!(!picker.has_recent_sections());
    assert_eq!(picker.filtered, vec![0]);

    // 清空搜索词后恢复 Recent 置顶分组态。
    picker.refilter("");
    assert!(picker.has_recent_sections());
    assert_eq!(picker.filtered, vec![2, 0, 1]);

    // 热更新配置：recent_models 变化时 sync_models 同步刷新 recent 与 filtered。
    settings.recent_models = vec![
        crate::config::ai::ModelSelection {
            provider: "p1".into(),
            model: "m1".into(),
            variant: None,
        },
        crate::config::ai::ModelSelection {
            provider: "p1".into(),
            model: "m0".into(),
            variant: None,
        },
        crate::config::ai::ModelSelection {
            provider: "p1".into(),
            model: "m2".into(),
            variant: None,
        },
    ];
    assert!(picker.sync_models(&settings, None));
    assert_eq!(picker.recent, vec![1, 0, 2]);
    assert_eq!(picker.filtered, vec![1, 0, 2]);
    // 再次用相同配置同步应返回 false（幂等）。
    assert!(!picker.sync_models(&settings, None));

    // for_provider 不启用 Recent 分组。
    let provider_only = ModelPicker::for_provider(&settings, None, "p1");
    assert!(provider_only.recent.is_empty());
    assert!(!provider_only.has_recent_sections());
}

#[test]
fn model_picker_sync_models_preserves_active_identity_across_recent_and_provider_reordering() {
    let initial_models = [
        ("p1", "m0", "Alpha"),
        ("p1", "m1", "Beta"),
        ("p1", "m2", "Gamma"),
        ("p2", "m3", "Delta"),
    ];
    let initial_settings = settings_with_models_and_recent(&initial_models, &[("p1", "m0")]);
    let mut picker = ModelPicker::for_local(&initial_settings, None).expect("picker");
    // filtered 顺序为 [p1/m0, p1/m1, p1/m2, p2/m3]；把高亮移到 p1/m2（filtered 下标 2）。
    picker.window = PanelWindow::new(2);
    assert_eq!(
        picker
            .active_candidate()
            .map(|c| (c.selection.provider.as_str(), c.selection.model.as_str())),
        Some(("p1", "m2"))
    );

    // 场景 1：后台更新重排 recentModels 并把 p2/m3 与 p1/m1 提到前面，p1/m2 的 filtered 下标变化。
    let reordered_recent = settings_with_models_and_recent(
        &initial_models,
        &[("p2", "m3"), ("p1", "m1"), ("p1", "m0")],
    );
    assert!(picker.sync_models(&reordered_recent, None));
    assert_eq!(
        picker
            .active_candidate()
            .map(|c| (c.selection.provider.as_str(), c.selection.model.as_str())),
        Some(("p1", "m2")),
        "recent 重排后高亮必须继续停在原模型 p1/m2"
    );
    assert_eq!(picker.window.active, 3);
    assert_eq!(picker.window.anchor, 3);
    assert_eq!(picker.window.viewport, None);

    // 场景 2：在最前方插入全新供应商 p0（含多个模型），原 p1/m2 位移更大，仍须精准追踪。
    let expanded_models = [
        ("p0", "a0", "Aardvark"),
        ("p0", "a1", "Albatross"),
        ("p1", "m0", "Alpha"),
        ("p1", "m1", "Beta"),
        ("p1", "m2", "Gamma"),
        ("p2", "m3", "Delta"),
    ];
    let expanded_settings =
        settings_with_models_and_recent(&expanded_models, &[("p2", "m3"), ("p1", "m1")]);
    picker.window.viewport = Some(1);
    assert!(picker.sync_models(&expanded_settings, None));
    assert_eq!(
        picker
            .active_candidate()
            .map(|c| (c.selection.provider.as_str(), c.selection.model.as_str())),
        Some(("p1", "m2")),
        "前置插入新供应商后高亮仍必须停在 p1/m2"
    );
    assert_eq!(
        picker.window.viewport,
        Some(1),
        "已存在的合法视口起点应保留"
    );
}

#[test]
fn review_slash_command_parsing_panel_transitions_and_prompt_contract() {
    use crate::app::state::lx::slash::parse_review_command;
    use crate::app::state::lx::slash_review::{
        ReviewPanel, ReviewPanelStage, ReviewPreset, ReviewTarget,
    };

    assert_eq!(parse_review_command("/review"), Some(""));
    assert_eq!(parse_review_command("/review   "), Some(""));
    assert_eq!(
        parse_review_command("/review focus on security in src/auth"),
        Some("focus on security in src/auth")
    );
    assert_eq!(
        parse_review_command("/code-review HEAD~2..HEAD"),
        Some("HEAD~2..HEAD")
    );
    assert_eq!(parse_review_command("/reviewer"), None);
    assert!(SlashCommand::ALL.contains(&SlashCommand::Review));

    // ReviewPanel 阶段流转：Presets -> PickBaseBranch -> back_to_presets -> PickCommit。
    let mut panel = ReviewPanel::new(
        Some("main".into()),
        vec!["dev".into(), "main".into()],
        vec![("abc1234".into(), "feat: add review".into())],
    );
    assert_eq!(panel.len(), ReviewPreset::ALL.len());
    assert_eq!(panel.active_preset(), Some(ReviewPreset::Uncommitted));
    assert!(panel.enter_base_branch_picker());
    assert_eq!(panel.window.active, 1, "默认基线分支 main 应被高亮");
    assert!(matches!(
        panel.stage,
        ReviewPanelStage::PickBaseBranch { .. }
    ));
    assert!(panel.back_to_presets());
    assert!(matches!(panel.stage, ReviewPanelStage::Presets));
    assert!(panel.enter_commit_picker());
    assert!(matches!(panel.stage, ReviewPanelStage::PickCommit { .. }));

    // Git 只读解析辅助。
    assert_eq!(
        crate::git::review::parse_branch_lines("main\n  dev \n\nfeature/x\n", 2),
        vec!["main", "dev"]
    );
    assert_eq!(
        crate::git::review::parse_commit_lines("a1b2c3d\tfix: race\n\ne4f5g6h\tfeat: ui\n", 5),
        vec![
            ("a1b2c3d".to_string(), "fix: race".to_string()),
            ("e4f5g6h".to_string(), "feat: ui".to_string()),
        ]
    );

    // 英文 REVIEW_PROMPT 契约与标题校验。
    for target in [
        ReviewTarget::Uncommitted,
        ReviewTarget::BaseBranch("main".into()),
        ReviewTarget::Commit("abc1234".into()),
        ReviewTarget::Custom("check error handling".into()),
    ] {
        let title = crate::chat::agent::review_title(&target);
        let prompt = crate::chat::agent::build_review_prompt(&target);
        assert!(title.starts_with("Review:"));
        assert!(prompt.contains("[P0]"));
        assert!(prompt.contains("## Verdict"));
        assert!(prompt.contains("## Findings"));
        assert!(prompt.contains("inspect_command"));
    }

    // 内联 `/review <args>` 提交应拦截并入队 `Effect::LaunchReview`。
    let mut state = crate::app::state::AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.replace_input("/review check auth edge cases");
    }
    assert!(crate::app::update::try_submit_review_command(
        &mut state, pane
    ));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        crate::app::effects::Effect::LaunchReview {
            target: ReviewTarget::Custom(msg),
            ..
        } if msg == "check auth edge cases"
    )));
}
