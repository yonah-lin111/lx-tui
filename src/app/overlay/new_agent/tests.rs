use super::*;
use crate::detect::{AgentKind, InstalledAgent};

const DEV_LX_COMMAND: &str = "'/Users/yonah/projects/agent/lx-tui/target/debug/lx-tui' chat";

fn agent(kind: AgentKind, command: &str) -> InstalledAgent {
    InstalledAgent {
        kind,
        command: command.to_string(),
    }
}

fn all_agents() -> Vec<InstalledAgent> {
    vec![
        agent(AgentKind::Lx, DEV_LX_COMMAND),
        agent(AgentKind::OpenCode, "opencode"),
        agent(AgentKind::Codex, "codex"),
        agent(AgentKind::Claude, "claude"),
        agent(AgentKind::Antigravity, "agy"),
    ]
}

fn dialog_with(agents: Vec<InstalledAgent>, query: &str) -> NewAgentDialog {
    let mut dialog = NewAgentDialog::new(0, agents);
    dialog.query = TextInput::new(query.to_string());
    dialog
}

fn filtered_kinds(dialog: &NewAgentDialog) -> Vec<AgentKind> {
    dialog
        .filtered_indices()
        .into_iter()
        .map(|idx| dialog.agents[idx].kind)
        .collect()
}

#[test]
fn empty_and_whitespace_query_preserves_original_order() {
    let d1 = dialog_with(all_agents(), "");
    assert_eq!(d1.filtered_indices(), vec![0, 1, 2, 3, 4]);

    let d2 = dialog_with(all_agents(), "   \t ");
    assert_eq!(d2.filtered_indices(), vec![0, 1, 2, 3, 4]);
}

#[test]
fn fuzzy_shorthands_match_expected_agents() {
    assert_eq!(
        filtered_kinds(&dialog_with(all_agents(), "oc")),
        vec![AgentKind::OpenCode]
    );
    assert_eq!(
        filtered_kinds(&dialog_with(all_agents(), "cld")),
        vec![AgentKind::Claude]
    );
    assert_eq!(
        filtered_kinds(&dialog_with(all_agents(), "cx")),
        vec![AgentKind::Codex]
    );
    assert_eq!(
        filtered_kinds(&dialog_with(all_agents(), "ag")),
        vec![AgentKind::Antigravity]
    );
    assert_eq!(
        filtered_kinds(&dialog_with(all_agents(), "ant")),
        vec![AgentKind::Antigravity]
    );
    assert_eq!(
        filtered_kinds(&dialog_with(all_agents(), "lt")),
        vec![AgentKind::Lx]
    );
}

#[test]
fn dev_path_parent_directories_never_trigger_false_matches() {
    let lx_only = vec![agent(AgentKind::Lx, DEV_LX_COMMAND)];

    for noise in ["oc", "ag", "cd", "projects", "target", "debug", "chat"] {
        assert!(
            dialog_with(lx_only.clone(), noise)
                .filtered_indices()
                .is_empty(),
            "开发态路径父目录或参数 `{noise}` 不应误匹配 lx"
        );
    }

    assert_eq!(
        filtered_kinds(&dialog_with(lx_only.clone(), "lt")),
        vec![AgentKind::Lx]
    );
    assert_eq!(
        filtered_kinds(&dialog_with(lx_only, "lx-tui")),
        vec![AgentKind::Lx]
    );
}

#[test]
fn command_match_target_strips_quotes_args_and_parent_dirs() {
    assert_eq!(command_match_target(DEV_LX_COMMAND), "lx-tui");
    assert_eq!(
        command_match_target("\"/opt/local/bin/opencode2\" --serve"),
        "opencode2"
    );
    assert_eq!(command_match_target("codex --quiet"), "codex");
    assert_eq!(command_match_target("  claude  "), "claude");
    assert_eq!(command_match_target("   "), "");
}

#[test]
fn tiered_ranking_places_prefix_above_substring_and_exact_above_prefix() {
    // `c`：codex / claude 为前缀，opencode(pos 4) 与 antigravity-cli(pos 12) 为中间子串。
    let kinds = filtered_kinds(&dialog_with(all_agents(), "c"));
    assert_eq!(
        kinds,
        vec![
            AgentKind::Codex,
            AgentKind::Claude,
            AgentKind::OpenCode,
            AgentKind::Antigravity,
        ]
    );

    // 构造同 kind（排除别名干扰）的 4 条自定义命令，验证 exact > prefix > substring > subsequence。
    let ranked = dialog_with(
        vec![
            agent(AgentKind::Lx, "mid-foo-bar"), // 子串
            agent(AgentKind::Lx, "foo-bar"),     // 前缀
            agent(AgentKind::Lx, "f_o_o"),       // 有序子序列
            agent(AgentKind::Lx, "foo"),         // 精确匹配
        ],
        "foo",
    );
    assert_eq!(ranked.filtered_indices(), vec![3, 1, 0, 2]);
}

#[test]
fn case_insensitive_and_tie_preserves_original_index() {
    assert_eq!(
        filtered_kinds(&dialog_with(all_agents(), "  OC  ")),
        vec![AgentKind::OpenCode]
    );
    assert_eq!(
        filtered_kinds(&dialog_with(all_agents(), "CLD")),
        vec![AgentKind::Claude]
    );
    assert_eq!(
        filtered_kinds(&dialog_with(all_agents(), "Cx")),
        vec![AgentKind::Codex]
    );
    assert_eq!(
        filtered_kinds(&dialog_with(all_agents(), "AgY")),
        vec![AgentKind::Antigravity]
    );

    // 同 kind 同分候选按原始下标升序稳定输出。
    let tied = dialog_with(
        vec![
            agent(AgentKind::Codex, "codex-a"),
            agent(AgentKind::Codex, "codex-b"),
            agent(AgentKind::Codex, "codex-c"),
        ],
        "codex",
    );
    assert_eq!(tied.filtered_indices(), vec![0, 1, 2]);
}

#[test]
fn selection_normalization_move_and_empty_match_behavior() {
    let mut dialog = dialog_with(all_agents(), "c");
    // "c" 排序后为 [Codex(2), Claude(3), OpenCode(1), Antigravity(4)]
    assert_eq!(
        dialog.selected_agent().map(|a| a.kind),
        Some(AgentKind::Codex)
    );

    assert!(dialog.move_selection(1));
    assert_eq!(dialog.selected, 1);
    assert_eq!(
        dialog.selected_agent().map(|a| a.kind),
        Some(AgentKind::Claude)
    );

    // 下界/上界钳制
    assert!(dialog.move_selection(10));
    assert_eq!(dialog.selected, 3);
    assert!(!dialog.move_selection(1));
    assert!(dialog.move_selection(-5));
    assert_eq!(dialog.selected, 0);

    // normalize_selection 重置选区与视口
    dialog.selected = 2;
    dialog.viewport = Some(1);
    dialog.normalize_selection();
    assert_eq!(dialog.selected, 0);
    assert_eq!(dialog.viewport, None);

    // 无匹配时返回空且 selected_agent 为 None，move_selection 为 no-op 并清空 viewport
    dialog.query = TextInput::new("zzzzzz".to_string());
    dialog.viewport = Some(1);
    assert!(dialog.filtered_indices().is_empty());
    assert!(dialog.selected_agent().is_none());
    assert!(!dialog.move_selection(1));
    assert_eq!(dialog.viewport, None);
}
