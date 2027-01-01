//! `/cd` 二级目录选择面板渲染与命中测试。

use std::path::{Path, PathBuf};

use super::slash_panels::buffer_lines;
use super::*;
use crate::app::state::{CdPanel, SlashPanel};

#[test]
fn cd_panel_renders_project_tag_current_marker_and_footer() {
    let area = Rect::new(0, 0, 88, 24);
    let startup = Path::new("/work/main-project");
    let repo_a = PathBuf::from("/work/repo-alpha");
    let repo_b = PathBuf::from("/work/repo-beta");
    let mut lx = Lx::new();
    lx.replace_input("/cd ");
    lx.slash = Some(SlashPanel::Cd(Box::new(CdPanel::new(
        Some(startup),
        Some(&repo_a),
        &[repo_a.clone(), repo_b.clone()],
    ))));

    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area);
    let full = lines.join("\n");

    assert!(full.contains(text::LX_CD_PANEL_TITLE), "标题可见:\n{full}");
    assert!(full.contains(text::LX_CD_PANEL_FOOTER), "页脚可见:\n{full}");
    assert!(
        full.contains("[Start]") && full.contains("Project"),
        "原项目行应带 Project 分组与 [Start] 标签:\n{full}"
    );
    assert!(full.contains("/work/main-project"), "{full}");
    assert!(full.contains("/work/repo-alpha"), "{full}");
    assert!(full.contains("/work/repo-beta"), "{full}");

    // 当前生效目录（/work/repo-alpha）带蓝色 ❯ 标记，非当前目录不带 ❯。
    let current_row = lines
        .iter()
        .position(|line| line.contains("/work/repo-alpha"))
        .expect("current row");
    assert!(
        lines[current_row].contains(text::CURRENT_ITEM_MARKER),
        "当前目录行应显示 ❯:\n{}",
        lines[current_row]
    );
    let marker_x = lines[current_row]
        .chars()
        .take_while(|&ch| ch != '❯')
        .count() as u16;
    assert_eq!(
        buf[(marker_x, current_row as u16)].fg,
        style::accent().fg.unwrap_or(Color::Reset),
        "当前目录 ❯ 应使用蓝色强调色"
    );

    let project_header_row = lines
        .iter()
        .position(|line| line.trim() == text::LX_CD_GROUP_PROJECT)
        .expect("Project group header row");
    let external_header_row = lines
        .iter()
        .position(|line| line.trim() == text::LX_CD_GROUP_EXTERNAL)
        .expect("External group header row");
    let project_row = lines
        .iter()
        .position(|line| line.contains("/work/main-project"))
        .expect("project row");
    assert!(
        project_header_row < project_row && project_row < external_header_row,
        "Project 分组头在项目路径之上，External 分组头在外部路径之上:\n{full}"
    );
    assert!(
        lines[project_row].contains("[Start]") && !lines[project_row].contains("Project"),
        "路径行只带路径与 [Start] 标签，不再重复 Project 前缀:\n{}",
        lines[project_row]
    );
    // 分组头不可点击。
    let lay = slash::layout(area, &lx).expect("cd panel layout");
    assert_eq!(
        slash::item_at(area, &lx, lay.rect.x + 4, project_header_row as u16),
        None,
        "Project 分组头不可点击"
    );
    assert_eq!(
        slash::item_at(area, &lx, lay.rect.x + 4, external_header_row as u16),
        None,
        "External 分组头不可点击"
    );
    let project_marker_x = lines[project_row]
        .chars()
        .take_while(|&ch| ch != '❯')
        .count() as u16;
    assert_eq!(
        buf[(project_marker_x, project_row as u16)].fg,
        style::text().fg.unwrap_or(Color::Reset),
        "高亮但非当前目录的 ❯ 应使用常规文本色而非蓝色强调色"
    );

    let other_row = lines
        .iter()
        .position(|line| line.contains("/work/repo-beta"))
        .expect("other row");
    assert!(
        !lines[other_row].contains(text::CURRENT_ITEM_MARKER),
        "既非高亮也非当前目录的行不应显示 ❯"
    );

    // 命中测试：可点选条目。
    let lay = slash::layout(area, &lx).expect("cd panel layout");
    assert_eq!(
        slash::item_at(area, &lx, lay.rect.x + 4, project_row as u16),
        Some(0)
    );
    assert_eq!(
        slash::item_at(area, &lx, lay.rect.x + 4, current_row as u16),
        Some(1)
    );
}

#[test]
fn cd_panel_renders_custom_path_placeholder_without_marker_or_hit() {
    let area = Rect::new(0, 0, 88, 24);
    let mut panel = CdPanel::new(Some(Path::new("/work/main-project")), None, &[]);
    panel.set_query("/brand/new/dir");
    let mut lx = Lx::new();
    lx.replace_input("/cd /brand/new/dir");
    lx.slash = Some(SlashPanel::Cd(Box::new(panel)));

    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area);
    let full = lines.join("\n");

    assert!(
        full.contains(text::LX_CD_PANEL_CUSTOM_HINT),
        "无匹配时显示手敲路径提示:\n{full}"
    );
    let hint_row = lines
        .iter()
        .position(|line| line.contains(text::LX_CD_PANEL_CUSTOM_HINT))
        .expect("hint row");
    assert!(
        !lines[hint_row].contains(text::CURRENT_ITEM_MARKER),
        "占位行隐藏 ❯"
    );
    let lay = slash::layout(area, &lx).expect("placeholder layout");
    assert_eq!(
        slash::item_at(area, &lx, lay.rect.x + 4, hint_row as u16),
        None,
        "占位行不可点击"
    );
}

#[test]
fn cd_panel_renders_empty_placeholder_when_no_directories_exist() {
    let area = Rect::new(0, 0, 88, 24);
    let mut lx = Lx::new();
    lx.replace_input("/cd ");
    lx.slash = Some(SlashPanel::Cd(Box::new(CdPanel::new(None, None, &[]))));

    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area);
    let full = lines.join("\n");

    assert!(
        full.contains(text::LX_CD_PANEL_EMPTY),
        "无候选目录时显示空态提示:\n{full}"
    );
    let empty_row = lines
        .iter()
        .position(|line| line.contains(text::LX_CD_PANEL_EMPTY))
        .expect("empty row");
    let lay = slash::layout(area, &lx).expect("empty layout");
    assert_eq!(
        slash::item_at(area, &lx, lay.rect.x + 4, empty_row as u16),
        None
    );
}

#[test]
fn cd_panel_narrow_width_ellipsizes_middle_preserving_worktree_names_and_project_tag() {
    let area = Rect::new(0, 0, 50, 24);
    let startup = Path::new("/Users/developer/projects/company/lx-tui/.worktrees/main-branch");
    let wt_a = PathBuf::from("/Users/developer/projects/company/lx-tui/.worktrees/feat-a");
    let wt_b = PathBuf::from("/Users/developer/projects/company/lx-tui/.worktrees/feat-b");

    let mut lx = Lx::new();
    lx.replace_input("/cd ");
    lx.slash = Some(SlashPanel::Cd(Box::new(CdPanel::new(
        Some(startup),
        Some(&wt_a),
        &[wt_a.clone(), wt_b],
    ))));

    let mut buf = Buffer::empty(area);
    let _ = render(area, &mut buf, &lx, true, None, &mut PaneCache::default());
    let lines = buffer_lines(&buf, area);
    let full = lines.join("\n");

    let project_line = lines
        .iter()
        .find(|line| line.contains("[Start]") || line.contains("[S]"))
        .expect("project row visible with Start tag");
    assert!(
        project_line.contains('…') && project_line.contains("main-branch"),
        "原项目超长路径应中间省略并保留尾段与 Start: {project_line:?}"
    );
    let feat_a_line = lines
        .iter()
        .find(|line| line.contains("feat-a"))
        .expect("feat-a row visible");
    assert!(
        feat_a_line.contains('…'),
        "worktree feat-a 应使用中间省略保留可辨识尾段:\n{full}"
    );
    let feat_b_line = lines
        .iter()
        .find(|line| line.contains("feat-b"))
        .expect("feat-b row visible");
    assert!(
        feat_b_line.contains('…'),
        "worktree feat-b 应使用中间省略保留可辨识尾段:\n{full}"
    );

    // 超过 8 条溢出出现滚动条（占用最右 1 列）时，同样不得把尾部目录名或 [Project] 挤截。
    let mut many: Vec<PathBuf> = (0..10)
        .map(|i| {
            PathBuf::from(format!(
                "/Users/developer/projects/company/lx-tui/.worktrees/branch-{i}"
            ))
        })
        .collect();
    many[0] = PathBuf::from("/Users/developer/projects/company/lx-tui/.worktrees/feat-a");
    many[1] = PathBuf::from("/Users/developer/projects/company/lx-tui/.worktrees/feat-b");
    let mut lx_overflow = Lx::new();
    lx_overflow.replace_input("/cd ");
    lx_overflow.slash = Some(SlashPanel::Cd(Box::new(CdPanel::new(
        Some(startup),
        Some(&many[0]),
        &many,
    ))));
    let mut buf_overflow = Buffer::empty(area);
    let _ = render(
        area,
        &mut buf_overflow,
        &lx_overflow,
        true,
        None,
        &mut PaneCache::default(),
    );
    let overflow_lines = buffer_lines(&buf_overflow, area);
    let overflow_full = overflow_lines.join("\n");
    let overflow_project = overflow_lines
        .iter()
        .find(|line| line.contains("[Start]") || line.contains("[S]"))
        .expect("overflow project row");
    assert!(
        overflow_project.contains('…') && overflow_project.contains("main-branch"),
        "滚动条存在时仍需扣减滚动条列并保留尾段: {overflow_project:?}"
    );
    assert!(
        overflow_full.contains("feat-a") && overflow_full.contains("feat-b"),
        "滚动条存在时相邻 worktree 尾段仍需可区分:\n{overflow_full}"
    );
}

#[test]
fn cd_panel_renders_groups_agent_tag_and_degrades_gracefully_at_40_cols() {
    use crate::app::state::lx::slash::{CdDiscoverySnapshot, CdWorktreeItem};
    use crate::db::chat::CwdSwitchSource;

    let startup = Path::new("/work/app");
    let wt_fix = PathBuf::from("/work/app-fix");
    let ext_notes = PathBuf::from("/tmp/中文笔记/notes");
    let discovery = CdDiscoverySnapshot {
        startup_cwd: startup.to_path_buf(),
        is_git_repo: true,
        project_checkout_root: Some(startup.to_path_buf()),
        other_worktrees: vec![CdWorktreeItem {
            path: wt_fix.clone(),
            branch: Some("fix/login".into()),
        }],
        independent_git_roots: Vec::new(),
    };
    let arrivals = vec![
        (wt_fix.clone(), CwdSwitchSource::Tool),
        (ext_notes.clone(), CwdSwitchSource::Tool),
    ];
    let panel = CdPanel::build(
        Some(startup),
        Some(&wt_fix),
        &[wt_fix.clone(), ext_notes.clone()],
        &arrivals,
        Some(&discovery),
    );

    // 宽屏：完整展示分组、分支、Start 与 Agent。
    let wide = Rect::new(0, 0, 88, 24);
    let mut lx = Lx::new();
    lx.replace_input("/cd ");
    lx.slash = Some(SlashPanel::Cd(Box::new(panel.clone())));
    let mut buf = Buffer::empty(wide);
    let _ = render(wide, &mut buf, &lx, true, None, &mut PaneCache::default());
    let wide_full = buffer_lines(&buf, wide).join("\n");
    assert!(wide_full.contains("Project"), "{wide_full}");
    assert!(wide_full.contains("Worktrees"), "{wide_full}");
    assert!(wide_full.contains("External"), "{wide_full}");
    assert!(wide_full.contains("Agent"), "{wide_full}");
    assert!(wide_full.contains("Start"), "{wide_full}");

    // 40 列窄屏含中文路径：不得 panic、不溢出，组名降级为 Proj/Tree/Ext，保留 Agent/A。
    let narrow = Rect::new(0, 0, 40, 20);
    let mut buf_narrow = Buffer::empty(narrow);
    let _ = render(
        narrow,
        &mut buf_narrow,
        &lx,
        true,
        None,
        &mut PaneCache::default(),
    );
    let narrow_full = buffer_lines(&buf_narrow, narrow).join("\n");
    assert!(
        narrow_full.contains("notes"),
        "窄屏应保留路径尾段:\n{narrow_full}"
    );
    assert!(
        narrow_full.contains("Agent") || narrow_full.contains("[A]"),
        "窄屏应保留 Agent 或缩写 A:\n{narrow_full}"
    );
}
