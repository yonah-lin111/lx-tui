//! `/move` 双 Tab 渲染与分组头跳过测试。

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;

use super::*;
use crate::app::state::MoveCandidate;

#[test]
fn move_panel_renders_tabs_section_headers_skips_headers_and_hides_empty_sections() {
    let switched = vec![MoveCandidate {
        name: "current".into(),
        target_path: "/Users/alice/projects/current".into(),
        repo_key: "/Users/alice/projects/current".into(),
        git_branch: Some("main".into()),
        section: MoveSection::Switched,
        is_current: true,
    }];
    let workspaces = vec![
        MoveCandidate {
            name: "alpha".into(),
            target_path: "/Users/alice/projects/alpha".into(),
            repo_key: "/Users/alice/projects/alpha".into(),
            git_branch: Some("dev".into()),
            section: MoveSection::ActiveWorkspaces,
            is_current: false,
        },
        MoveCandidate {
            name: "beta".into(),
            target_path: "/Users/alice/projects/beta".into(),
            repo_key: "/Users/alice/projects/beta".into(),
            git_branch: None,
            section: MoveSection::HistoryWorkspaces,
            is_current: false,
        },
    ];

    let mut panel = MovePanel::new(switched, workspaces);
    assert!(panel.set_tab(MoveTab::Workspaces));

    let area = Rect::new(0, 0, 72, 20);
    let input = Rect::new(2, 16, 68, 3);
    let lay = layout(area, input, &panel).expect("move layout");

    // 顶部 Tab 应有 2 个命中区域，且切换后激活态同步更新。
    assert_eq!(lay.tabs.len(), 2);

    // 渲染输出应包含 Move 标题、双 Tab、Active/History 分组头与 [git: dev]。
    let mut terminal = Terminal::new(TestBackend::new(72, 20)).expect("backend");
    terminal
        .draw(|f| render(area, input, f.buffer_mut(), &panel))
        .expect("draw");
    let buf = terminal.backend().buffer();
    let mut rendered = String::new();
    for y in 0..20 {
        for x in 0..72 {
            rendered.push_str(buf[(x, y)].symbol());
        }
        rendered.push('\n');
    }
    assert!(rendered.contains("Move"));
    assert!(rendered.contains("Switched"));
    assert!(rendered.contains("Workspaces"));
    assert!(rendered.contains("Active"));
    assert!(rendered.contains("History"));
    assert!(rendered.contains("git: dev"));
    assert!(rendered.contains("└─ /Users/alice/projects/alpha"));

    // 点击分组头行 (`Active`) 返回 None，点击第一条候选 (`alpha`) 第 1 行与第 2 行 (`└─`) 均返回 Some(0)。
    let header_row = lay.content.y;
    assert_eq!(
        item_at(area, input, &panel, lay.content.x + 2, header_row),
        None
    );
    assert_eq!(
        item_at(area, input, &panel, lay.content.x + 2, header_row + 1),
        Some(0)
    );
    assert_eq!(
        item_at(area, input, &panel, lay.content.x + 2, header_row + 2),
        Some(0)
    );

    // 过滤仅命中 History 中的 `beta` 时，空的 `Active` 分组头自动隐藏。
    panel.set_query("beta");
    let labels = rendered_labels(&panel);
    assert_eq!(labels, vec!["History".to_string(), "beta".to_string()]);
}

#[test]
fn move_panel_detail_uses_tree_prefix_and_ellipsizes_for_narrow_widths() {
    use unicode_width::UnicodeWidthStr;

    let switched = vec![MoveCandidate {
        name: "repo".into(),
        target_path: "/Users/alice/very/deep/nested/workspace/project-repo".into(),
        repo_key: "/Users/alice/very/deep/nested/workspace/project-repo".into(),
        git_branch: None,
        section: MoveSection::Switched,
        is_current: false,
    }];
    let panel = MovePanel::new(switched, Vec::new());

    // 宽面板：保留完整 `└─ <path>`
    let wide = MovePanelModel::build(&panel, 80);
    let OwnedMoveRow::Candidate { detail, .. } = &wide.rows[0] else {
        panic!("expected candidate row");
    };
    assert_eq!(
        detail,
        "└─ /Users/alice/very/deep/nested/workspace/project-repo"
    );

    // 窄面板：带 `└─ ` 前缀且中间省略，总显示宽度不超过 detail_width
    let narrow = MovePanelModel::build(&panel, 25);
    let OwnedMoveRow::Candidate {
        detail: narrow_detail,
        ..
    } = &narrow.rows[0]
    else {
        panic!("expected candidate row");
    };
    assert!(narrow_detail.starts_with("└─ "));
    assert!(narrow_detail.contains('…'));
    assert!(narrow_detail.width() <= 25 - MOVE_DETAIL_MARGIN);

    // 极窄宽度不 panic
    let tiny = MovePanelModel::build(&panel, 6);
    let OwnedMoveRow::Candidate {
        detail: tiny_detail,
        ..
    } = &tiny.rows[0]
    else {
        panic!("expected candidate row");
    };
    assert!(tiny_detail.starts_with("└─ "));
}
