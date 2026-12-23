//! New agent 弹窗的几何、命中与渲染测试。

use super::*;

use crate::app::overlay::TextInput;
use crate::detect::{AgentKind, InstalledAgent};
use crate::ui::widgets;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

const SCREEN: Rect = Rect {
    x: 0,
    y: 0,
    width: 80,
    height: 24,
};

fn agent(kind: AgentKind, command: &str) -> InstalledAgent {
    InstalledAgent {
        kind,
        command: command.to_string(),
    }
}

fn agents(count: usize) -> Vec<InstalledAgent> {
    crate::detect::ALL_AGENT_KINDS
        .iter()
        .cycle()
        .enumerate()
        .take(count)
        .map(|(index, kind)| {
            let label = text::agent_label(*kind);
            let command = if index < crate::detect::ALL_AGENT_KINDS.len() {
                label.to_string()
            } else {
                format!("{label}-{index}")
            };
            agent(*kind, &command)
        })
        .collect()
}

fn make_dialog(agents: Vec<InstalledAgent>, selected: usize) -> NewAgentDialog {
    NewAgentDialog {
        workspace: 0,
        agents,
        query: TextInput::new(String::new()),
        selected,
        viewport: None,
    }
}

fn draw(
    dialog: &NewAgentDialog,
    width: u16,
    height: u16,
) -> (Vec<String>, Buffer, Option<(u16, u16)>) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test backend");
    let mut cursor = None;
    terminal
        .draw(|frame| {
            cursor = render_new_agent(frame, frame.area(), dialog);
        })
        .expect("draw succeeds");
    let buffer = terminal.backend().buffer().clone();
    let lines = (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect()
        })
        .collect();
    (lines, buffer, cursor)
}

#[test]
fn shell_height_follows_row_count_and_clamps() {
    let height = |count| {
        new_agent_shell(SCREEN, count)
            .expect("shell fits")
            .area
            .height
    };
    assert_eq!(height(0), 9);
    assert_eq!(height(1), 9);
    assert_eq!(height(2), 10);
    assert_eq!(height(8), 16);
    assert_eq!(height(100), 16, "超过 8 条按 8 条计算");

    let narrow = new_agent_shell(Rect::new(0, 0, 20, 8), 8).expect("narrow shell");
    assert_eq!(narrow.area.width, 20);
    assert_eq!(narrow.area.height, 8);
}

#[test]
fn max_rows_reserves_search_divider_breathing_and_button_rows() {
    let shell = new_agent_shell(SCREEN, 3).expect("shell fits");
    assert_eq!(shell.inner.height, 7);
    assert_eq!(
        new_agent_max_rows(&shell),
        3,
        "常规高度预留搜索行、分割线、呼吸行与按钮行"
    );

    let mut dialog = make_dialog(agents(8), 5);
    assert_eq!(new_agent_visible_start(&dialog, 8), 0);
    assert_eq!(new_agent_visible_start(&dialog, 3), 3, "高亮行滚入窗口");
    dialog.selected = 0;
    assert_eq!(new_agent_visible_start(&dialog, 3), 0);
    assert_eq!(new_agent_visible_start(&dialog, 0), 0);

    // 过滤结果缩窄后即使 selected 尚未归零，窗口起点仍钳到合法边界。
    dialog.query = TextInput::new("claude".to_string());
    dialog.selected = 5;
    assert_eq!(new_agent_visible_start(&dialog, 3), 0);
}

#[test]
fn row_hit_maps_visible_offset_into_filtered_index() {
    let dialog = make_dialog(agents(8), 0);
    let shell = new_agent_shell(SCREEN, dialog.agents.len()).expect("shell");
    assert_eq!(new_agent_max_rows(&shell), 8);
    let x = shell.inner.x;
    assert_eq!(
        new_agent_row_at(&shell, &dialog, x, shell.inner.y),
        None,
        "搜索行不是候选行"
    );
    assert_eq!(
        new_agent_row_at(&shell, &dialog, x, shell.inner.y + 1),
        None,
        "分割线不是候选行"
    );
    assert_eq!(
        new_agent_row_at(&shell, &dialog, x, shell.inner.y + 2),
        Some(0)
    );
    assert_eq!(
        new_agent_row_at(&shell, &dialog, x, shell.inner.y + 9),
        Some(7)
    );
    assert_eq!(
        new_agent_row_at(&shell, &dialog, x, shell.inner.y + 10),
        None,
        "呼吸行不是候选行"
    );
    assert_eq!(
        new_agent_row_at(&shell, &dialog, x, shell.inner.y + 11),
        None,
        "按钮行不是候选行"
    );
    assert_eq!(
        new_agent_row_at(&shell, &dialog, shell.inner.x - 1, shell.inner.y + 2),
        None,
        "内框外不命中"
    );

    // 短屏窗口：列表溢出时窗口跟随高亮，且滚动条列不命中候选行。
    let short = new_agent_shell(Rect::new(0, 0, 80, 9), dialog.agents.len()).expect("short");
    assert_eq!(new_agent_max_rows(&short), 2);
    let scrolled = make_dialog(agents(8), 5);
    assert_eq!(
        new_agent_row_at(&short, &scrolled, short.inner.x, short.inner.y + 2),
        Some(4),
        "窗口起点跟随高亮"
    );
    assert_eq!(
        new_agent_row_at(
            &short,
            &scrolled,
            short.inner.right() - 1,
            short.inner.y + 2
        ),
        None,
        "滚动条列不命中候选行"
    );
}

#[test]
fn filtered_row_hit_maps_to_filtered_positions() {
    let mut dialog = make_dialog(
        vec![
            agent(AgentKind::Claude, "claude"),
            agent(AgentKind::OpenCode, "opencode2"),
            agent(AgentKind::Codex, "codex"),
        ],
        0,
    );
    dialog.query = TextInput::new("open".to_string());
    assert_eq!(dialog.filtered_indices(), vec![1]);
    let shell = new_agent_shell(SCREEN, 3).expect("shell");
    assert_eq!(
        new_agent_row_at(&shell, &dialog, shell.inner.x, shell.inner.y + 2),
        Some(0),
        "命中下标是过滤结果中的位置"
    );
    assert_eq!(
        new_agent_row_at(&shell, &dialog, shell.inner.x, shell.inner.y + 3),
        None
    );
}

#[test]
fn button_hit_targets_create_and_cancel() {
    let shell = new_agent_shell(SCREEN, 1).expect("shell");
    let rects = widgets::modal::button_row(
        shell.inner,
        &NEW_AGENT_BUTTONS,
        BUTTON_GAP,
        shell.inner.height.saturating_sub(1),
    );
    let center = |rect: Rect| (rect.x + rect.width / 2, rect.y);
    let (create_x, create_y) = center(rects[0]);
    let (cancel_x, cancel_y) = center(rects[1]);
    assert_eq!(
        new_agent_button_at(&shell, create_x, create_y),
        Some(NewAgentButton::Create)
    );
    assert_eq!(
        new_agent_button_at(&shell, cancel_x, cancel_y),
        Some(NewAgentButton::Cancel)
    );
    assert_eq!(
        new_agent_button_at(&shell, shell.inner.x, shell.inner.y),
        None
    );
}

#[test]
fn render_lists_agents_and_highlights_selected_row() {
    let dialog = make_dialog(
        vec![
            agent(AgentKind::Claude, "claude"),
            agent(AgentKind::OpenCode, "opencode2"),
            agent(AgentKind::Codex, "codex"),
        ],
        1,
    );
    let (lines, buffer, cursor) = draw(&dialog, 80, 24);

    assert!(lines.iter().any(|line| line.contains("New agent")));
    assert!(lines.iter().any(|line| line.contains("claude")));
    assert!(lines.iter().any(|line| line.contains("codex")));
    assert!(
        lines.iter().any(|line| line.contains("search agents")),
        "搜索框渲染占位符"
    );
    assert!(
        lines.iter().any(|line| line.contains(text::DIVIDER_MID)),
        "搜索框与列表之间存在分隔线"
    );
    let opencode = lines
        .iter()
        .find(|line| line.contains("opencode2"))
        .expect("selected row shows hit command");
    assert!(opencode.contains("opencode"), "左侧仍是稳定 Agent 标签");

    let shell = new_agent_shell(SCREEN, 3).expect("shell");
    let selected_y = shell.inner.y + 3;
    let selected_x = shell.inner.x;
    assert_eq!(
        buffer[(selected_x, selected_y)].bg,
        Color::Indexed(240),
        "选中行整行铺选中底色"
    );
    assert_eq!(
        buffer[(selected_x, shell.inner.y + 2)].bg,
        Color::Reset,
        "未选中行不上底色"
    );
    assert!(
        cursor.is_some_and(|(x, y)| x > shell.inner.x && y == shell.inner.y),
        "空搜索时光标停在搜索框首行"
    );
}

#[test]
fn render_shows_typed_query_and_filtered_rows() {
    let mut dialog = make_dialog(
        vec![
            agent(AgentKind::Claude, "claude"),
            agent(AgentKind::OpenCode, "opencode2"),
            agent(AgentKind::Codex, "codex"),
        ],
        0,
    );
    dialog.query = TextInput::new("open".to_string());
    let (lines, _, _) = draw(&dialog, 80, 24);

    assert!(lines.iter().any(|line| line.contains("open")));
    assert!(
        lines.iter().any(|line| line.contains("opencode2")),
        "命令命中的候选保留"
    );
    assert!(
        !lines.iter().any(|line| line.contains("claude")),
        "未命中的候选必须隐藏"
    );
    assert!(!lines.iter().any(|line| line.contains("codex")));
}

#[test]
fn render_no_match_state_and_muted_create_button() {
    let mut dialog = make_dialog(
        vec![
            agent(AgentKind::Claude, "claude"),
            agent(AgentKind::Codex, "codex"),
        ],
        0,
    );
    dialog.query = TextInput::new("zzz".to_string());
    let (lines, buffer, _) = draw(&dialog, 80, 24);

    assert!(
        lines.iter().any(|line| line.contains("No matching agents")),
        "过滤空结果显示独立空态"
    );

    let shell = new_agent_shell(SCREEN, 2).expect("shell");
    let rects = widgets::modal::button_row(
        shell.inner,
        &NEW_AGENT_BUTTONS,
        BUTTON_GAP,
        shell.inner.height.saturating_sub(1),
    );
    let create = rects[0];
    assert_ne!(
        buffer[(create.x, create.y)].bg,
        Color::Cyan,
        "无匹配时禁用主按钮"
    );
}

#[test]
fn render_empty_state_and_muted_create_button() {
    let dialog = make_dialog(Vec::new(), 0);
    let (lines, buffer, _) = draw(&dialog, 80, 24);

    assert!(
        lines
            .iter()
            .any(|line| line.contains("No coding agents installed"))
    );
    assert!(lines.iter().any(|line| line.contains("create")));

    let shell = new_agent_shell(SCREEN, 0).expect("shell");
    let rects = widgets::modal::button_row(
        shell.inner,
        &NEW_AGENT_BUTTONS,
        BUTTON_GAP,
        shell.inner.height.saturating_sub(1),
    );
    let create = rects[0];
    // 空列表禁用主按钮：不给实心强调色底。
    assert_ne!(buffer[(create.x, create.y)].bg, Color::Cyan);
}

#[test]
fn hidden_row_below_window_is_not_hit() {
    let dialog = make_dialog(agents(8), 0);
    let shell = new_agent_shell(Rect::new(0, 0, 80, 8), 8).expect("shell");
    assert_eq!(new_agent_max_rows(&shell), 1);
    assert_eq!(
        new_agent_row_at(&shell, &dialog, shell.inner.x, shell.inner.y + 3),
        None,
        "窗口外的行不命中"
    );
}

#[test]
fn builtin_lx_renders_clean_label_without_host_binary_path() {
    let dialog = make_dialog(
        vec![agent(
            AgentKind::Lx,
            "'/Users/yonah/projects/agent/lx-tui/target/debug/lx-tui' chat",
        )],
        0,
    );
    let (lines, _, _) = draw(&dialog, 80, 24);
    let shell = new_agent_shell(SCREEN, 1).expect("shell");
    let row = &lines[usize::from(shell.inner.y + 2)];
    assert!(
        row.contains("❯ lx"),
        "内置 lx 应完整显示干净的 lx，实际行: {row:?}"
    );
    assert!(
        !row.contains("/Users/") && !row.contains("target/") && !row.contains('…'),
        "内置 lx 不应显示宿主绝对路径或截断省略号，实际行: {row:?}"
    );
}

#[test]
fn long_external_command_truncates_right_side_without_crushing_label() {
    let dialog = make_dialog(
        vec![agent(
            AgentKind::OpenCode,
            "very-long-custom-opencode-wrapper-binary-name-exceeding-modal-width",
        )],
        0,
    );
    let (lines, _, _) = draw(&dialog, 80, 24);
    let shell = new_agent_shell(SCREEN, 1).expect("shell");
    let row = &lines[usize::from(shell.inner.y + 2)];
    assert!(
        row.contains("❯ opencode"),
        "左侧 label 必须完整保留，不被超长命令挤压成省略号，实际行: {row:?}"
    );
    assert!(
        row.contains("very-long-custom") && row.contains('…'),
        "右侧超长命令应在剩余空间内截断展示，实际行: {row:?}"
    );
}
