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
fn todo_chooser_renders_vertical_cards_for_single_and_group_items() {
    use crate::app::markdown::{SlashItem, TodoChooserEntry};
    use crate::db::PromptTodoBinding;
    use crate::db::todo::{TodoPriority, TodoStatus};

    let mut editor = Prompt::new(PaneId::from_raw_for_test(1));
    editor.resize(40, 32);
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
            binding: PromptTodoBinding::Item("t2".into()),
            status: TodoStatus::Todo,
            priority: TodoPriority::P0,
            lines: vec!["fix authentication token refresh bug on session expiry".into()],
            bound: false,
        }),
        SlashItem::todo_entry(TodoChooserEntry {
            binding: PromptTodoBinding::Group("g1".into()),
            status: TodoStatus::Todo,
            priority: TodoPriority::P2,
            lines: vec![
                "first member".into(),
                "second member".into(),
                "third member".into(),
            ],
            bound: false,
        }),
    ];
    editor.set_todo_chooser_entries(items);
    let area = Rect::new(0, 0, 40, 32);
    let data = slash_panel_data(&editor, area.width).expect("todo chooser data");
    assert_eq!(data.current, Some(0));
    assert!(data.is_todo_chooser);
    let command_items = slash_items(&data);
    assert!(matches!(
        &command_items[0],
        CommandItem::TreeRow {
            status: "[~]",
            badge: "P1",
            prefix1: "• ",
            line1: "short task",
            prefix2: "",
            line2: "",
            suffix2: "",
            ..
        }
    ));
    assert!(matches!(
        &command_items[1],
        CommandItem::TreeRow {
            status: "[ ]",
            badge: "P0",
            prefix1: "• ",
            line1,
            prefix2: "  ",
            line2,
            suffix2: "",
            text_style,
            ..
        } if !line1.is_empty() && !line2.is_empty() && *text_style == crate::ui::style::text()
    ));
    assert!(matches!(
        &command_items[2],
        CommandItem::TreeRow {
            status: "[ ]",
            badge: "P2",
            prefix1: "• ",
            line1: "first member",
            prefix2: "• ",
            line2: "second member",
            suffix2: " (+1)",
            ..
        }
    ));

    let mut buf = Buffer::empty(area);
    render_panels(&mut buf, area, &editor);
    let rendered: Vec<String> = (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buf[(x, y)].symbol().chars().next().unwrap_or(' '))
                .collect::<String>()
        })
        .collect();
    assert!(
        rendered.iter().any(|l| l.contains("❯ [~] · P1")),
        "{rendered:?}"
    );
    assert!(
        rendered.iter().any(|l| l.contains("• short task")),
        "{rendered:?}"
    );
    assert!(
        rendered.iter().any(|l| l.contains("[ ] · P2")),
        "{rendered:?}"
    );
    assert!(
        rendered.iter().any(|l| l.contains("• first member")),
        "{rendered:?}"
    );
    assert!(
        rendered.iter().any(|l| l.contains("• second member (+1)")),
        "{rendered:?}"
    );
}

#[test]
fn todo_chooser_caps_height_to_half_area_and_survives_small_viewport() {
    use crate::app::markdown::{SlashItem, TodoChooserEntry};
    use crate::db::PromptTodoBinding;
    use crate::db::todo::{TodoPriority, TodoStatus};

    let make_entries = || {
        (0..6)
            .map(|i| {
                SlashItem::todo_entry(TodoChooserEntry {
                    binding: PromptTodoBinding::Group(format!("g{i}")),
                    status: TodoStatus::Todo,
                    priority: TodoPriority::P1,
                    lines: vec![
                        format!("group {i} first member"),
                        format!("group {i} second member"),
                        format!("group {i} third member"),
                    ],
                    bound: i == 0,
                })
            })
            .collect::<Vec<_>>()
    };

    // 1. 常规高度（24 行）：面板高度严格受限于 area.height / 2 = 12，并显示滚动条。
    let mut editor = Prompt::new(PaneId::from_raw_for_test(1));
    editor.resize(40, 24);
    editor.insert_str("/addTodo");
    assert!(editor.slash_confirm());
    editor.set_todo_chooser_entries(make_entries());
    let area = Rect::new(0, 0, 40, 24);
    let lay = slash_layout(&editor, area).expect("todo chooser layout");
    assert!(
        lay.rect.height <= area.height / 2,
        "max height must match @Command (area.height / 2 = {}): {:?}",
        area.height / 2,
        lay.rect
    );
    assert!(
        lay.scrollbar.is_some(),
        "overflowing cards should show scrollbar"
    );

    // 2. 矮屏（16 行，半高 8 行）下 3 行 Todo 卡片自动降级为紧凑边框而非整板消失。
    let mut small = Prompt::new(PaneId::from_raw_for_test(2));
    small.resize(40, 16);
    small.insert_str("/addTodo");
    assert!(small.slash_confirm());
    small.set_todo_chooser_entries(make_entries());
    let small_area = Rect::new(0, 0, 40, 16);
    let small_lay = slash_layout(&small, small_area)
        .expect("3-row todo cards must not vanish when half-height is 8");
    assert!(small_lay.rect.height <= small_area.height / 2);
    assert!(small_lay.visible >= 1);
}

#[test]
fn todo_chooser_placeholder_renders_centered_instead_of_left_aligned() {
    use crate::app::markdown::SlashItem;

    let mut editor = Prompt::new(PaneId::from_raw_for_test(1));
    editor.resize(40, 16);
    editor.insert_str("/addTodo");
    assert!(editor.slash_confirm());
    editor.set_todo_chooser_entries(vec![SlashItem::todo_placeholder(text::TODO_EMPTY)]);

    let area = Rect::new(0, 0, 40, 16);
    let data = slash_panel_data(&editor, area.width).expect("placeholder data");
    assert!(data.placeholder);
    let items = slash_items(&data);
    assert!(matches!(
        items.as_slice(),
        [CommandItem::Inline {
            label,
            preview: "",
            tag: "",
        }] if *label == text::TODO_EMPTY
    ));

    let layout = slash_layout(&editor, area).expect("slash layout");
    let mut buf = Buffer::empty(area);
    render_panels(&mut buf, area, &editor);
    let row_y = layout.content.y + layout.content.height.saturating_sub(1) / 2;
    let line: String = (layout.content.x..layout.content.right())
        .map(|x| buf[(x, row_y)].symbol().chars().next().unwrap_or(' '))
        .collect();
    let offset = line
        .find(text::TODO_EMPTY)
        .expect("placeholder text rendered in content row");
    let expected = usize::from(
        layout
            .content
            .width
            .saturating_sub(u16::try_from(text::TODO_EMPTY.len()).unwrap_or(0))
            / 2,
    );
    assert!(offset > 0, "placeholder must not be left-aligned: {line:?}");
    assert_eq!(offset, expected, "placeholder must be centered: {line:?}");
}

#[test]
fn todo_chooser_single_item_exact_two_lines_is_not_falsely_truncated() {
    use crate::app::markdown::{SlashItem, TodoChooserEntry};
    use crate::app::prompt::Prompt;
    use crate::db::PromptTodoBinding;
    use crate::db::todo::{TodoPriority, TodoStatus};
    use crate::tiling::PaneId;

    let mut editor = Prompt::new(PaneId::from_raw_for_test(1));
    editor.resize(40, 20);
    editor.insert_str("/addTodo");
    assert!(editor.slash_confirm());

    // area.width = 40 → content_avail = 35 → body_w = 35 - 2("• ") = 33，恰好 2 行满宽 = 66 列。
    let exact_two_lines = format!("{}{}", "a".repeat(33), "b".repeat(33));
    editor.set_todo_chooser_entries(vec![SlashItem::todo_entry(TodoChooserEntry {
        binding: PromptTodoBinding::Item("t10".into()),
        status: TodoStatus::Todo,
        priority: TodoPriority::P1,
        lines: vec![exact_two_lines],
        bound: false,
    })]);

    let data = slash_panel_data(&editor, 40).expect("todo chooser data");
    let items = slash_items(&data);
    let [
        CommandItem::TreeRow {
            line1,
            line2,
            prefix2,
            ..
        },
    ] = items.as_slice()
    else {
        panic!("expected single TodoTree row, got {items:?}");
    };
    assert_eq!(*line1, "a".repeat(33));
    assert_eq!(*line2, "b".repeat(33), "满两行文本不得被误截断追加省略号");
    assert_eq!(*prefix2, "  ");
}

#[test]
fn todo_chooser_renders_tabs_active_style_and_hit_tests_including_narrow_widths() {
    use ratatui::style::{Color, Modifier};

    use crate::app::markdown::{SlashItem, TodoChooserEntry, TodoChooserTab};
    use crate::db::PromptTodoBinding;
    use crate::db::todo::{TodoPriority, TodoStatus};

    let make_item = |id: &str, label: &str| {
        SlashItem::todo_entry(TodoChooserEntry {
            binding: PromptTodoBinding::Item(id.into()),
            status: TodoStatus::Todo,
            priority: TodoPriority::P1,
            lines: vec![label.into()],
            bound: false,
        })
    };

    // 1. 常规宽度：Workspace 激活（深青蓝实心底 + 加粗），Global 未激活（muted）。
    let area = Rect::new(0, 0, 50, 24);
    let mut editor = Prompt::new(PaneId::from_raw_for_test(1));
    editor.resize(50, 24);
    editor.insert_str("/addTodo");
    assert!(editor.slash_confirm());
    editor.set_todo_chooser_state(
        TodoChooserTab::Workspace,
        false,
        vec![make_item("t1", "workspace task")],
    );

    let layout = slash_layout(&editor, area).expect("todo chooser layout");
    assert_eq!(layout.tabs.len(), 2);
    let mut buf = Buffer::empty(area);
    render_panels(&mut buf, area, &editor);
    let header_y = layout.rect.y + 1;
    let header: String = (layout.rect.x..layout.rect.right())
        .map(|x| buf[(x, header_y)].symbol())
        .collect();
    assert!(
        header.contains(text::TODO_CHOOSER_TAB_WORKSPACE),
        "{header:?}"
    );
    assert!(header.contains(text::TODO_CHOOSER_TAB_GLOBAL), "{header:?}");
    assert!(
        !header.contains(text::TODO_CHOOSER_TAB_WORKSPACE_EMPTY),
        "{header:?}"
    );

    let tab0 = layout.tabs[0].rect;
    let tab1 = layout.tabs[1].rect;
    assert_eq!(buf[(tab0.x + 1, tab0.y)].bg, Color::Indexed(24));
    assert_eq!(buf[(tab0.x + 1, tab0.y)].fg, Color::Indexed(255));
    assert!(buf[(tab0.x + 1, tab0.y)].modifier.contains(Modifier::BOLD));
    assert_eq!(buf[(tab1.x + 1, tab1.y)].bg, Color::Reset);
    assert!(buf[(tab1.x + 1, tab1.y)].modifier.contains(Modifier::DIM));

    assert_eq!(slash_tab_at(&editor, area, tab0.x, tab0.y), Some(0));
    assert_eq!(
        slash_tab_at(&editor, area, tab0.right() - 1, tab0.y),
        Some(0)
    );
    assert_eq!(slash_tab_at(&editor, area, tab1.x, tab1.y), Some(1));
    assert_eq!(
        slash_tab_at(&editor, area, tab1.right() - 1, tab1.y),
        Some(1)
    );
    assert_eq!(slash_tab_at(&editor, area, tab0.right(), tab0.y), None);
    assert_eq!(slash_tab_at(&editor, area, layout.rect.x, tab0.y), None);
    assert_eq!(slash_tab_at(&editor, area, tab0.x, layout.rect.y), None);

    // 2. 工作区为空 + Global 激活 + 占位行：显示 `Workspace (none)`，Global 高亮且可点击切回 Tab 0。
    editor.set_todo_chooser_state(
        TodoChooserTab::Global,
        true,
        vec![SlashItem::todo_placeholder(text::SLASH_TODO_EMPTY)],
    );
    let empty_layout = slash_layout(&editor, area).expect("empty layout");
    assert_eq!(empty_layout.tabs.len(), 2);
    let mut buf = Buffer::empty(area);
    render_panels(&mut buf, area, &editor);
    let header_y = empty_layout.rect.y + 1;
    let header: String = (empty_layout.rect.x..empty_layout.rect.right())
        .map(|x| buf[(x, header_y)].symbol())
        .collect();
    assert!(
        header.contains(text::TODO_CHOOSER_TAB_WORKSPACE_EMPTY),
        "{header:?}"
    );
    assert!(header.contains(text::TODO_CHOOSER_TAB_GLOBAL), "{header:?}");
    let t0 = empty_layout.tabs[0].rect;
    let t1 = empty_layout.tabs[1].rect;
    assert_eq!(buf[(t0.x + 1, t0.y)].bg, Color::Reset);
    assert!(buf[(t0.x + 1, t0.y)].modifier.contains(Modifier::DIM));
    assert_eq!(buf[(t1.x + 1, t1.y)].bg, Color::Indexed(24));
    assert!(buf[(t1.x + 1, t1.y)].modifier.contains(Modifier::BOLD));
    assert_eq!(slash_tab_at(&editor, area, t0.x, t0.y), Some(0));
    assert_eq!(slash_tab_at(&editor, area, t1.x, t1.y), Some(1));
    assert_eq!(
        slash_item_at(
            &editor,
            area,
            empty_layout.content.x,
            empty_layout.content.y
        ),
        None,
        "占位行不可点选但顶栏 Tab 仍可命中"
    );

    // 3. 窄宽下窗口滑移保证当前激活 Tab 可见并正确映射原始下标。
    let narrow = Rect::new(0, 0, 24, 20);
    let mut narrow_editor = Prompt::new(PaneId::from_raw_for_test(2));
    narrow_editor.resize(24, 20);
    narrow_editor.insert_str("/addTodo");
    assert!(narrow_editor.slash_confirm());
    narrow_editor.set_todo_chooser_state(
        TodoChooserTab::Global,
        true,
        vec![make_item("g1", "global task")],
    );
    let narrow_layout = slash_layout(&narrow_editor, narrow).expect("narrow layout");
    assert_eq!(narrow_layout.tabs.len(), 1);
    assert_eq!(narrow_layout.tabs[0].index, 1);
    let slot = narrow_layout.tabs[0].rect;
    assert_eq!(
        slash_tab_at(&narrow_editor, narrow, slot.x, slot.y),
        Some(1)
    );

    narrow_editor.set_todo_chooser_state(
        TodoChooserTab::Workspace,
        true,
        vec![SlashItem::todo_placeholder(text::SLASH_TODO_EMPTY)],
    );
    let ws_narrow = slash_layout(&narrow_editor, narrow).expect("ws narrow layout");
    assert_eq!(ws_narrow.tabs[0].index, 0);
    let ws_slot = ws_narrow.tabs[0].rect;
    assert_eq!(
        slash_tab_at(&narrow_editor, narrow, ws_slot.x, ws_slot.y),
        Some(0)
    );

    // 普通 `/` 命令面板不附带 Tab。
    let mut cmd_editor = Prompt::new(PaneId::from_raw_for_test(3));
    cmd_editor.resize(50, 20);
    cmd_editor.insert_char('/');
    let cmd_layout = slash_layout(&cmd_editor, area).expect("commands layout");
    assert!(cmd_layout.tabs.is_empty());
    assert_eq!(
        slash_tab_at(
            &cmd_editor,
            area,
            cmd_layout.rect.x + 2,
            cmd_layout.rect.y + 1
        ),
        None
    );
}

#[test]
fn remote_mention_panel_renders_status_placeholders_and_drive_scope() {
    use crate::app::markdown::MentionEntry;
    use crate::app::prompt::{RemoteMentionContext, RemoteMentionStatus};
    use crate::config::remote::RemoteOs;

    let mut editor = Prompt::new(PaneId::from_raw_for_test(1));
    editor.resize(60, 20);
    editor.insert_char('@');

    let set_status = |ed: &mut Prompt, status: RemoteMentionStatus| {
        ed.set_remote_mention_context(Some(RemoteMentionContext {
            host_id: "win-1".into(),
            os: Some(RemoteOs::Windows),
            status,
            cwd: (status == RemoteMentionStatus::Connected).then(|| "D:/project".into()),
        }));
    };

    // 1. Connecting / Disconnected / HostUnavailable 状态各自展示对应英文占位行。
    for (status, expected) in [
        (
            RemoteMentionStatus::Connecting,
            text::REMOTE_MENTION_CONNECTING,
        ),
        (
            RemoteMentionStatus::Disconnected,
            text::REMOTE_MENTION_DISCONNECTED,
        ),
        (
            RemoteMentionStatus::HostUnavailable,
            text::REMOTE_MENTION_HOST_UNAVAILABLE,
        ),
    ] {
        set_status(&mut editor, status);
        let data = mention_panel_data(&editor, 60).expect("empty status panel");
        assert!(matches!(
            data.rows.as_slice(),
            [MentionRowText::Empty(msg)] if *msg == expected
        ));
    }

    // 2. 已连接发起扫描后处于 Loading…，失败则展示 Remote scan failed。
    set_status(&mut editor, RemoteMentionStatus::Connected);
    let req = editor.take_mention_scan_request().expect("remote scan");
    let loading = mention_panel_data(&editor, 60).expect("loading panel");
    assert!(matches!(
        loading.rows.as_slice(),
        [MentionRowText::Empty(msg)] if *msg == text::LX_MENTION_LOADING
    ));

    assert!(editor.apply_remote_mention_entries(
        req.generation(),
        "",
        None,
        false,
        Err("timeout".into()),
    ));
    let failed = mention_panel_data(&editor, 60).expect("error panel");
    assert!(matches!(
        failed.rows.as_slice(),
        [MentionRowText::Empty(msg)] if *msg == text::REMOTE_MENTION_SCAN_FAILED
    ));

    // 3. 跨盘 `@D:/` 与根目录 `@/` scope 渲染。
    editor.insert_str("D:/");
    let req2 = editor.take_mention_scan_request().expect("abs scan");
    assert!(editor.apply_remote_mention_entries(
        req2.generation(),
        "D:/",
        Some("D:/".into()),
        false,
        Ok(vec![MentionEntry {
            path: "D:/project".into(),
            is_directory: true,
        }]),
    ));
    let abs_data = mention_panel_data(&editor, 60).expect("abs panel");
    assert_eq!(abs_data.scope.as_deref(), Some("D:"));
    assert_eq!(abs_data.rows.len(), 1);
}
