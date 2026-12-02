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
        full.contains("[Project]"),
        "原项目行应带 [Project] 标签:\n{full}"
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

    let project_row = lines
        .iter()
        .position(|line| line.contains("/work/main-project"))
        .expect("project row");
    assert!(
        lines[project_row].contains("[Project]"),
        "原项目行带 [Project] 标签"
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
