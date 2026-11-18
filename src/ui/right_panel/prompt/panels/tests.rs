//! Prompt 浮层面板渲染与 Tab 命中单元测试。

use std::path::PathBuf;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::*;
use crate::app::prompt::{MentionTab, Prompt};
use crate::app::referenced::ReferencedFolder;
use crate::tiling::PaneId;
use crate::ui::text;

fn create_editor_with_ref_folders() -> Prompt {
    let mut editor = Prompt::new(PaneId::from_raw_for_test(1));
    editor.resize(60, 20);
    editor.sync_referenced_folders(&[
        ReferencedFolder {
            id: 1,
            path: PathBuf::from("/Users/yonah/projects/herdr-master"),
        },
        ReferencedFolder {
            id: 2,
            path: PathBuf::from("/Users/yonah/projects/lx-agent"),
        },
    ]);
    editor
}

#[test]
fn renders_ref_dir_tab_and_switches_view() {
    let mut editor = create_editor_with_ref_folders();
    let area = Rect::new(0, 0, 60, 20);

    editor.insert_char('@');
    assert_eq!(editor.mention_tab(), MentionTab::Files);

    // Switch to refDir
    assert!(editor.mention_switch_tab(1));
    assert_eq!(editor.mention_tab(), MentionTab::RefDir);

    let layout = mention_layout(&editor, area).expect("mention layout");
    let mut buf = Buffer::empty(area);
    assert!(
        command_panel::render(
            area,
            &mut buf,
            &mention_view(
                &mention_panel_data(&editor, area.width)
                    .expect("data")
                    .items(),
                &mention_panel_data(&editor, area.width).expect("data"),
                area.height / 2
            )
        )
        .is_some()
    );

    // Header row (rect.y + 1) contains tabs
    let top: String = (0..area.width)
        .map(|x| buf[(x, layout.rect.y + 1)].symbol())
        .collect();
    assert!(top.contains(text::MENTION_TAB_FILES), "{top}");
    assert!(top.contains(text::MENTION_TAB_REF_DIR), "{top}");

    // Content rows contain referenced folder display names
    let content: String = buf.content.iter().map(|cell| cell.symbol()).collect();
    assert!(content.contains("herdr-master/"), "{content}");
    assert!(content.contains("lx-agent/"), "{content}");
    assert!(content.contains("└─ "), "{content}");

    // Footer bar (rect.bottom() - 2) shows refDir specific hint (no enter folder)
    let bottom: String = (0..area.width)
        .map(|x| buf[(x, layout.rect.bottom() - 2)].symbol())
        .collect();
    assert!(bottom.contains(text::MENTION_FOOTER_REF_DIR), "{bottom}");
    assert!(!bottom.contains("enter"), "{bottom}");
}

#[test]
fn mention_tab_at_hits_tabs() {
    let mut editor = create_editor_with_ref_folders();
    let area = Rect::new(0, 0, 60, 20);
    editor.insert_char('@');
    editor.mention_switch_tab(1); // open refDir so it is visible

    let layout = mention_layout(&editor, area).expect("mention layout");
    assert_eq!(layout.tabs.len(), 4);

    // Hit tab 0 (Files), 1 (refDir), 2 (Skills), 3 (MCP) on header row (rect.y + 1)
    for idx in 0..4 {
        let tab_x = layout.tabs[idx].x;
        assert_eq!(
            mention_tab_at(&editor, area, tab_x, layout.rect.y + 1),
            Some(idx)
        );
    }

    // Outside tabs on the header row returns None
    assert_eq!(
        mention_tab_at(&editor, area, layout.rect.x, layout.rect.y + 1),
        None
    );
}

#[test]
fn ref_dir_empty_state_renders_notice_and_ignores_item_click() {
    let mut editor = Prompt::new(PaneId::from_raw_for_test(1));
    editor.resize(60, 20);
    let area = Rect::new(0, 0, 60, 20);

    editor.insert_char('@');
    editor.mention_switch_tab(1); // switch to refDir with 0 folders

    let layout = mention_layout(&editor, area).expect("mention layout");
    let mut buf = Buffer::empty(area);
    let data = mention_panel_data(&editor, area.width).expect("data");
    let items = data.items();
    command_panel::render(
        area,
        &mut buf,
        &mention_view(&items, &data, area.height / 2),
    );

    assert!(matches!(
        data.rows.first(),
        Some(MentionRowText::Empty(msg)) if *msg == text::MENTION_REF_DIR_EMPTY
    ));
    let content: String = buf
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>()
        .replace(' ', "");
    assert!(
        content.contains(&text::MENTION_REF_DIR_EMPTY.replace(' ', "")),
        "{content}"
    );

    // Clicking on empty state does not hit any valid item
    assert_eq!(
        mention_item_at(&editor, area, layout.content.x, layout.content.y),
        None
    );
    // 空状态占位行不铺选中底色，且 command_panel_contains 覆盖整个面板矩形。
    assert_eq!(
        buf[(layout.content.x + 1, layout.content.y)].bg,
        ratatui::style::Color::Reset,
        "空状态占位行不得渲染为选中高亮底色"
    );
    assert!(command_panel_contains(
        &editor,
        area,
        layout.rect.x + 2,
        layout.rect.y + 1
    ));
    assert!(command_panel_contains(
        &editor,
        area,
        layout.content.x,
        layout.content.y
    ));
}

#[test]
fn mention_panel_filter_adjusts_selected_item_to_first() {
    let mut editor = create_editor_with_ref_folders();
    let area = Rect::new(0, 0, 60, 20);

    editor.insert_char('@');
    editor.mention_switch_tab(1); // refDir tab with 2 folders
    assert_eq!(editor.mention_tab(), MentionTab::RefDir);

    // 手动移动到下一项
    assert!(editor.mention_move(1));
    let data = mention_panel_data(&editor, area.width).expect("data");
    assert_eq!(data.active, 1);

    // 输入过滤字符 'h'，过滤词变动，选中的 item 调整为首项 (0)
    editor.insert_char('h');
    let data = mention_panel_data(&editor, area.width).expect("data");
    assert_eq!(data.active, 0, "模糊匹配后选中的 item 必须为首项");
}

#[test]
fn slash_panel_filter_adjusts_selected_item_to_first() {
    let mut editor = Prompt::new(PaneId::from_raw_for_test(1));
    editor.resize(60, 20);

    editor.insert_char('/');
    assert!(editor.slash_move(1));
    let data = slash_panel_data(&editor, 60).expect("data");
    assert_eq!(data.active, 1);

    // 输入过滤字符 'r'，过滤词变动，选中的 item 调整为首项 (0)
    editor.insert_char('r');
    let data = slash_panel_data(&editor, 60).expect("data");
    assert_eq!(data.active, 0, "模糊匹配后选中的 item 必须为首项");
}

#[test]
fn todo_chooser_renders_stacked_rows_without_dates_or_todo_tags() {
    use crate::app::markdown::{SlashItem, TodoChooserEntry};
    use crate::db::PromptTodoBinding;
    use crate::db::todo::{TodoPriority, TodoStatus};

    let mut editor = Prompt::new(PaneId::from_raw_for_test(1));
    editor.resize(36, 16);
    editor.insert_str("/addTodo");
    assert!(editor.slash_confirm());
    let items = vec![
        SlashItem::todo_entry(TodoChooserEntry {
            binding: PromptTodoBinding::Item("t1".into()),
            status: TodoStatus::InProgress,
            priority: TodoPriority::P1,
            lines: vec!["short task".into()],
            bound: true,
        }),
        SlashItem::todo_entry(TodoChooserEntry {
            binding: PromptTodoBinding::Group("g1".into()),
            status: TodoStatus::Todo,
            priority: TodoPriority::P2,
            lines: vec!["first member".into(), "second member".into()],
            bound: false,
        }),
    ];
    editor.set_todo_chooser_entries(items);
    let data = slash_panel_data(&editor, 36).expect("todo chooser data");
    assert_eq!(data.current, Some(0));
    let command_items = slash_items(&data);
    assert!(matches!(
        &command_items[0],
        CommandItem::Stacked { icon: Some("[~] P1"), label, detail: "", .. } if *label == "short task"
    ));
    assert!(matches!(
        &command_items[1],
        CommandItem::Stacked { icon: Some("[ ] P2"), label, detail, .. }
            if *label == "first member" && *detail == "second member"
    ));
}
