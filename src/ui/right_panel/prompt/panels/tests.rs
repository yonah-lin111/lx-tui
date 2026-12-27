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
    assert_eq!(layout.tabs.len(), 5);

    // Hit tab 0 (Files), 1 (refDir), 2 (Skills), 3 (MCP), 4 (Remote) on header row (rect.y + 1)
    for idx in 0..5 {
        let tab_x = layout.tabs[idx].x;
        assert_eq!(
            mention_tab_at(&editor, area, tab_x, layout.rect.y + 1),
            Some(idx)
        );
    }

    // Docs editor stays at 4 tabs (without Remote)
    let mut docs = Prompt::new_docs(PaneId::alloc());
    docs.resize(60, 20);
    docs.insert_char('@');
    docs.mention_switch_tab(1);
    let docs_layout = mention_layout(&docs, area).expect("docs layout");
    assert_eq!(docs_layout.tabs.len(), 4);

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
    use crate::app::markdown::{SlashItem, TodoBindState, TodoChooserEntry, TodoChooserMember};
    use crate::db::PromptTodoBinding;
    use crate::db::todo::{TodoPriority, TodoStatus};
    use crate::ui::widgets::command_panel::TreeSubLine;

    let mut editor = Prompt::new(PaneId::from_raw_for_test(1));
    editor.resize(44, 36);
    editor.insert_str("/addTodo");
    assert!(editor.slash_confirm());
    let items = vec![
        SlashItem::todo_entry(TodoChooserEntry {
            binding: PromptTodoBinding::Item("t1".into()),
            status: TodoStatus::InProgress,
            priority: TodoPriority::P1,
            members: vec![TodoChooserMember {
                priority: TodoPriority::P1,
                text: "short task".into(),
            }],
            bind_state: TodoBindState::BoundCurrent,
        }),
        SlashItem::todo_entry(TodoChooserEntry {
            binding: PromptTodoBinding::Item("t2".into()),
            status: TodoStatus::Todo,
            priority: TodoPriority::P0,
            members: vec![TodoChooserMember {
                priority: TodoPriority::P0,
                text: "fix authentication token refresh bug on session expiry".into(),
            }],
            bind_state: TodoBindState::Unbound,
        }),
        SlashItem::todo_entry(TodoChooserEntry {
            binding: PromptTodoBinding::Group("g2".into()),
            status: TodoStatus::Todo,
            priority: TodoPriority::P0,
            members: vec![
                TodoChooserMember {
                    priority: TodoPriority::P2,
                    text: "two a".into(),
                },
                TodoChooserMember {
                    priority: TodoPriority::P0,
                    text: "two b".into(),
                },
            ],
            bind_state: TodoBindState::Unbound,
        }),
        SlashItem::todo_entry(TodoChooserEntry {
            binding: PromptTodoBinding::Group("g5".into()),
            status: TodoStatus::Todo,
            priority: TodoPriority::P0,
            members: vec![
                TodoChooserMember {
                    priority: TodoPriority::P0,
                    text: "first member".into(),
                },
                TodoChooserMember {
                    priority: TodoPriority::P1,
                    text: "second member".into(),
                },
                TodoChooserMember {
                    priority: TodoPriority::P2,
                    text: "third member".into(),
                },
                TodoChooserMember {
                    priority: TodoPriority::P3,
                    text: "fourth member".into(),
                },
                TodoChooserMember {
                    priority: TodoPriority::P1,
                    text: "fifth member".into(),
                },
            ],
            bind_state: TodoBindState::Unbound,
        }),
    ];
    editor.set_todo_chooser_entries(items);
    let area = Rect::new(0, 0, 44, 36);
    let data = slash_panel_data(&editor, area.width).expect("todo chooser data");
    assert_eq!(data.current, Some(0));
    assert!(data.is_todo_chooser);
    let command_items = slash_items(&data);
    assert!(matches!(
        &command_items[0],
        CommandItem::TreeRow {
            status: "[~]",
            status_style,
            badge: "P1",
            line1: "short task",
            bind_tag,
            sub1: None,
            sub2: None,
            prefix_style,
            text_style,
            ..
        } if *bind_tag == text::TODO_CHOOSER_TAG_CURRENT
            && *status_style == crate::ui::style::todo_status_active()
            && *text_style == crate::ui::style::text()
            && *prefix_style == crate::ui::style::todo_status_open()
    ));
    assert!(matches!(
        &command_items[1],
        CommandItem::TreeRow {
            status: "[ ]",
            badge: "P0",
            line1,
            sub1: Some(TreeSubLine {
                prefix: "       ",
                text,
                suffix: "",
                ..
            }),
            sub2: None,
            text_style,
            ..
        } if !line1.is_empty() && !text.is_empty() && *text_style == crate::ui::style::text()
    ));
    assert!(matches!(
        &command_items[2],
        CommandItem::TreeRow {
            status: "[ ]",
            badge: "P0",
            line1: "two a",
            sub1: Some(TreeSubLine {
                prefix: "    └─ ",
                text: "two b",
                suffix: "",
                ..
            }),
            sub2: None,
            ..
        }
    ));
    assert!(matches!(
        &command_items[3],
        CommandItem::TreeRow {
            status: "[ ]",
            badge: "P0",
            line1: "first member",
            sub1: Some(TreeSubLine {
                prefix: "    ├─ ",
                text: "second member",
                suffix: "",
                ..
            }),
            sub2: Some(TreeSubLine {
                prefix: "    └─ ",
                text: "third member",
                suffix: " (+2)",
                ..
            }),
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
        rendered.iter().any(
            |l| l.contains("❯ [~] P1 short task") && l.contains(text::TODO_CHOOSER_TAG_CURRENT)
        ),
        "{rendered:?}"
    );
    let two_head = rendered
        .iter()
        .position(|l| l.contains("[ ] P0 two a"))
        .expect("2-member head");
    assert!(
        rendered[two_head + 1].contains("    └─ two b"),
        "{rendered:?}"
    );
    let p0_col = rendered[two_head].find("P0").expect("P0 col");
    assert_eq!(
        rendered[two_head + 1][..rendered[two_head + 1].find('└').expect("└")]
            .chars()
            .count(),
        rendered[two_head][..p0_col].chars().count(),
        "2-member └─ must align with P0"
    );

    let five_head = rendered
        .iter()
        .position(|l| l.contains("[ ] P0 first member"))
        .expect("5-member head");
    assert!(
        rendered[five_head + 1].contains("    ├─ second member"),
        "{rendered:?}"
    );
    assert!(
        rendered[five_head + 2].contains("    └─ third member (+2)"),
        "{rendered:?}"
    );
}

#[test]
fn todo_chooser_caps_height_to_half_area_and_survives_small_viewport() {
    use crate::app::markdown::{SlashItem, TodoBindState, TodoChooserEntry, TodoChooserMember};
    use crate::db::PromptTodoBinding;
    use crate::db::todo::{TodoPriority, TodoStatus};

    let make_entries = || {
        (0..6)
            .map(|i| {
                SlashItem::todo_entry(TodoChooserEntry {
                    binding: PromptTodoBinding::Group(format!("g{i}")),
                    status: TodoStatus::Todo,
                    priority: TodoPriority::P0,
                    members: vec![
                        TodoChooserMember {
                            priority: TodoPriority::P0,
                            text: format!("group {i} first member"),
                        },
                        TodoChooserMember {
                            priority: TodoPriority::P1,
                            text: format!("group {i} second member"),
                        },
                        TodoChooserMember {
                            priority: TodoPriority::P2,
                            text: format!("group {i} third member"),
                        },
                    ],
                    bind_state: if i == 0 {
                        TodoBindState::BoundCurrent
                    } else {
                        TodoBindState::Unbound
                    },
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
        "max height must match Mention (area.height / 2 = {}): {:?}",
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
    use crate::app::markdown::{SlashItem, TodoBindState, TodoChooserEntry, TodoChooserMember};
    use crate::app::prompt::Prompt;
    use crate::db::PromptTodoBinding;
    use crate::db::todo::{TodoPriority, TodoStatus};
    use crate::tiling::PaneId;
    use crate::ui::widgets::command_panel::TreeSubLine;

    let mut editor = Prompt::new(PaneId::from_raw_for_test(1));
    editor.resize(40, 20);
    editor.insert_str("/addTodo");
    assert!(editor.slash_confirm());

    // area.width = 40 → content_avail = 35 → first_w = 35 - 7 = 28，cont_w = 35 - 7 = 28，恰好 2 行满宽 = 56 列。
    let exact_two_lines = format!("{}{}", "a".repeat(28), "b".repeat(28));
    editor.set_todo_chooser_entries(vec![SlashItem::todo_entry(TodoChooserEntry {
        binding: PromptTodoBinding::Item("t10".into()),
        status: TodoStatus::Todo,
        priority: TodoPriority::P1,
        members: vec![TodoChooserMember {
            priority: TodoPriority::P1,
            text: exact_two_lines,
        }],
        bind_state: TodoBindState::Unbound,
    })]);

    let data = slash_panel_data(&editor, 40).expect("todo chooser data");
    let items = slash_items(&data);
    let [
        CommandItem::TreeRow {
            line1,
            sub1:
                Some(TreeSubLine {
                    prefix,
                    text: line2,
                    suffix: "",
                    ..
                }),
            sub2: None,
            ..
        },
    ] = items.as_slice()
    else {
        panic!("expected single 2-line TodoTree row, got {items:?}");
    };
    assert_eq!(*line1, "a".repeat(28));
    assert_eq!(*line2, "b".repeat(28), "满两行文本不得被误截断追加省略号");
    assert_eq!(*prefix, "       ");
}

#[test]
fn todo_chooser_renders_tabs_active_style_and_hit_tests_including_narrow_widths() {
    use ratatui::style::{Color, Modifier};

    use crate::app::markdown::{
        SlashItem, TodoBindState, TodoChooserEntry, TodoChooserMember, TodoChooserTab,
    };
    use crate::db::PromptTodoBinding;
    use crate::db::todo::{TodoPriority, TodoStatus};

    let make_item = |id: &str, label: &str| {
        SlashItem::todo_entry(TodoChooserEntry {
            binding: PromptTodoBinding::Item(id.into()),
            status: TodoStatus::Todo,
            priority: TodoPriority::P1,
            members: vec![TodoChooserMember {
                priority: TodoPriority::P1,
                text: label.into(),
            }],
            bind_state: TodoBindState::Unbound,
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
fn todo_chooser_renders_tri_state_bind_markers_brackets_tags_and_selection_bg() {
    use ratatui::style::Color;

    use crate::app::markdown::{SlashItem, TodoBindState, TodoChooserEntry, TodoChooserMember};
    use crate::db::PromptTodoBinding;
    use crate::db::todo::{TodoPriority, TodoStatus};
    use crate::ui::style;

    let area = Rect::new(0, 0, 44, 24);
    let mut editor = Prompt::new(PaneId::from_raw_for_test(1));
    editor.resize(area.width, area.height);
    editor.insert_str("/addTodo");
    assert!(editor.slash_confirm());
    editor.set_todo_chooser_entries(vec![
        SlashItem::todo_entry(TodoChooserEntry {
            binding: PromptTodoBinding::Item("t-cur".into()),
            status: TodoStatus::InProgress,
            priority: TodoPriority::P1,
            members: vec![TodoChooserMember {
                priority: TodoPriority::P1,
                text: "current task".into(),
            }],
            bind_state: TodoBindState::BoundCurrent,
        }),
        SlashItem::todo_entry(TodoChooserEntry {
            binding: PromptTodoBinding::Item("t-other".into()),
            status: TodoStatus::Todo,
            priority: TodoPriority::P2,
            members: vec![TodoChooserMember {
                priority: TodoPriority::P2,
                text: "other page task".into(),
            }],
            bind_state: TodoBindState::BoundOther,
        }),
        SlashItem::todo_entry(TodoChooserEntry {
            binding: PromptTodoBinding::Item("t-free".into()),
            status: TodoStatus::Todo,
            priority: TodoPriority::P3,
            members: vec![TodoChooserMember {
                priority: TodoPriority::P3,
                text: "unbound task".into(),
            }],
            bind_state: TodoBindState::Unbound,
        }),
    ]);

    let data = slash_panel_data(&editor, area.width).expect("todo chooser data");
    assert_eq!(
        data.current,
        Some(0),
        "只有 BoundCurrent 计入左侧 ❯ current"
    );
    assert_eq!(data.active, 0);

    let layout = slash_layout(&editor, area).expect("layout");
    let mut buf = Buffer::empty(area);
    render_panels(&mut buf, area, &editor);

    let line_at = |y: u16| -> String {
        (0..area.width)
            .map(|x| buf[(x, y)].symbol().chars().next().unwrap_or(' '))
            .collect()
    };
    let find_col = |y: u16, needle: &str| -> u16 {
        let row = line_at(y);
        let byte_idx = row
            .find(needle)
            .unwrap_or_else(|| panic!("expected {needle:?} in row {y}: {row:?}"));
        row[..byte_idx].chars().count() as u16
    };

    let amber = Color::Indexed(214);
    let accent_fg = style::accent().fg.expect("accent fg");
    let active_fg = style::todo_status_active().fg.expect("active fg");
    let sel_bg = style::overlay_selection().bg.expect("selection bg");
    let open_fg = style::todo_status_open().fg.unwrap_or(Color::Reset);

    // 第 1 张卡片（BoundCurrent + active，单行）：蓝色 ❯ + 橙色 [] + 黄色 ~ + 蓝色 [current]，且保留选中底色。
    let y0 = layout.content.y;
    let marker_x = find_col(y0, text::CURRENT_ITEM_MARKER);
    assert_eq!(buf[(marker_x, y0)].fg, accent_fg);
    assert_eq!(buf[(marker_x, y0)].bg, sel_bg);
    let bracket0_x = find_col(y0, "[~]");
    assert_eq!(buf[(bracket0_x, y0)].fg, amber);
    assert_eq!(buf[(bracket0_x, y0)].bg, sel_bg);
    assert_eq!(buf[(bracket0_x + 1, y0)].fg, active_fg);
    assert_eq!(buf[(bracket0_x + 1, y0)].bg, sel_bg);
    assert_eq!(buf[(bracket0_x + 2, y0)].fg, amber);
    assert_eq!(buf[(bracket0_x + 2, y0)].bg, sel_bg);
    let cur_tag_x = find_col(y0, text::TODO_CHOOSER_TAG_CURRENT);
    assert_eq!(buf[(cur_tag_x, y0)].fg, accent_fg);
    assert_eq!(buf[(cur_tag_x, y0)].bg, sel_bg);

    // 第 2 张卡片（BoundOther，单行）：无 ❯，橙色 [] + 橙色 [bound]。
    let y1 = layout.content.y + 1;
    let row1 = line_at(y1);
    assert!(
        !row1.contains(text::CURRENT_ITEM_MARKER),
        "BoundOther 不得显示 ❯: {row1:?}"
    );
    let bracket1_x = find_col(y1, "[ ]");
    assert_eq!(buf[(bracket1_x, y1)].fg, amber);
    assert_eq!(buf[(bracket1_x + 2, y1)].fg, amber);
    let bound_tag_x = find_col(y1, text::TODO_CHOOSER_TAG_BOUND);
    assert_eq!(buf[(bound_tag_x, y1)].fg, amber);

    // 第 3 张卡片（Unbound，单行）：无 ❯，普通状态色 []，无 [current]/[bound] 标签。
    let y2 = layout.content.y + 2;
    let row2 = line_at(y2);
    assert!(!row2.contains(text::CURRENT_ITEM_MARKER), "{row2:?}");
    assert!(!row2.contains(text::TODO_CHOOSER_TAG_CURRENT), "{row2:?}");
    assert!(!row2.contains(text::TODO_CHOOSER_TAG_BOUND), "{row2:?}");
    let bracket2_x = find_col(y2, "[ ]");
    assert_eq!(buf[(bracket2_x, y2)].fg, open_fg);
    assert_ne!(buf[(bracket2_x, y2)].fg, amber);

    // 极窄面板（18 列）仍可正常布局与绘制：保留 `[~]` / `P1` 与首行正文前缀，省略放不下的 `[current]` 标签且四边边框完整。
    let narrow = Rect::new(0, 0, 18, 16);
    let mut narrow_buf = Buffer::empty(narrow);
    editor.resize(narrow.width, narrow.height);
    let narrow_layout = slash_layout(&editor, narrow).expect("narrow layout");
    render_panels(&mut narrow_buf, narrow, &editor);
    let rect = narrow_layout.rect;
    assert_eq!(narrow_buf[(rect.x, rect.y)].symbol(), "┌");
    assert_eq!(narrow_buf[(rect.right() - 1, rect.y)].symbol(), "┐");
    assert_eq!(narrow_buf[(rect.x, rect.bottom() - 1)].symbol(), "└");
    assert_eq!(
        narrow_buf[(rect.right() - 1, rect.bottom() - 1)].symbol(),
        "┘"
    );
    let narrow_y0 = narrow_layout.content.y;
    assert_eq!(narrow_buf[(rect.x, narrow_y0)].symbol(), "│");
    assert_eq!(narrow_buf[(rect.right() - 1, narrow_y0)].symbol(), "│");
    let narrow_row0: String = (rect.x..rect.right())
        .map(|x| {
            narrow_buf[(x, narrow_y0)]
                .symbol()
                .chars()
                .next()
                .unwrap_or(' ')
        })
        .collect();
    assert!(narrow_row0.contains("[~] P1"), "{narrow_row0:?}");
    assert!(narrow_row0.contains("cur"), "{narrow_row0:?}");
    assert!(
        !narrow_row0.contains(text::TODO_CHOOSER_TAG_CURRENT),
        "窄宽下放不下时应省略 [current] 保正文: {narrow_row0:?}"
    );
}

#[test]
fn todo_chooser_active_on_bound_other_preserves_selection_bg_and_aligns_with_current() {
    use ratatui::style::Color;

    use crate::app::markdown::{SlashItem, TodoBindState, TodoChooserEntry, TodoChooserMember};
    use crate::db::PromptTodoBinding;
    use crate::db::todo::{TodoPriority, TodoStatus};
    use crate::ui::style;

    let area = Rect::new(0, 0, 44, 24);
    let mut editor = Prompt::new(PaneId::from_raw_for_test(1));
    editor.resize(area.width, area.height);
    editor.insert_str("/addTodo");
    assert!(editor.slash_confirm());
    editor.set_todo_chooser_entries(vec![
        SlashItem::todo_entry(TodoChooserEntry {
            binding: PromptTodoBinding::Group("g-cur".into()),
            status: TodoStatus::InProgress,
            priority: TodoPriority::P0,
            members: vec![
                TodoChooserMember {
                    priority: TodoPriority::P0,
                    text: "current head".into(),
                },
                TodoChooserMember {
                    priority: TodoPriority::P1,
                    text: "current tail".into(),
                },
            ],
            bind_state: TodoBindState::BoundCurrent,
        }),
        SlashItem::todo_entry(TodoChooserEntry {
            binding: PromptTodoBinding::Group("g-other".into()),
            status: TodoStatus::Todo,
            priority: TodoPriority::P1,
            members: vec![
                TodoChooserMember {
                    priority: TodoPriority::P1,
                    text: "other head".into(),
                },
                TodoChooserMember {
                    priority: TodoPriority::P2,
                    text: "other tail".into(),
                },
            ],
            bind_state: TodoBindState::BoundOther,
        }),
        SlashItem::todo_entry(TodoChooserEntry {
            binding: PromptTodoBinding::Item("t-free".into()),
            status: TodoStatus::Todo,
            priority: TodoPriority::P3,
            members: vec![TodoChooserMember {
                priority: TodoPriority::P3,
                text: "unbound task".into(),
            }],
            bind_state: TodoBindState::Unbound,
        }),
    ]);
    assert!(editor.slash_move(1));

    let data = slash_panel_data(&editor, area.width).expect("todo chooser data");
    assert_eq!(data.current, Some(0));
    assert_eq!(data.active, 1);

    let layout = slash_layout(&editor, area).expect("layout");
    let mut buf = Buffer::empty(area);
    render_panels(&mut buf, area, &editor);

    let line_at = |y: u16| -> String {
        (0..area.width)
            .map(|x| buf[(x, y)].symbol().chars().next().unwrap_or(' '))
            .collect()
    };
    let find_col = |y: u16, needle: &str| -> u16 {
        let row = line_at(y);
        let byte_idx = row
            .find(needle)
            .unwrap_or_else(|| panic!("expected {needle:?} in row {y}: {row:?}"));
        row[..byte_idx].chars().count() as u16
    };

    let amber = Color::Indexed(214);
    let accent_fg = style::accent().fg.expect("accent fg");
    let sel_fg = style::overlay_selection().fg.expect("selection fg");
    let sel_bg = style::overlay_selection().bg.expect("selection bg");

    // active != current：第 0 项（BoundCurrent + InProgress，2 行）保留左侧蓝色 ❯ 且无高亮底色；
    // `[` `]` 为 Amber、`~` 为黄色，正文与子项连接符 `└` 保持默认色。
    let y0 = layout.content.y;
    let marker_x = find_col(y0, text::CURRENT_ITEM_MARKER);
    assert_eq!(buf[(marker_x, y0)].fg, accent_fg);
    assert_ne!(buf[(marker_x, y0)].bg, sel_bg);
    let bracket0_x = find_col(y0, "[~]");
    let default_fg = style::text().fg.unwrap_or(Color::Reset);
    assert_eq!(buf[(bracket0_x, y0)].fg, amber);
    assert_eq!(buf[(bracket0_x + 1, y0)].fg, Color::Yellow);
    assert_eq!(buf[(bracket0_x + 2, y0)].fg, amber);
    let head0_x = find_col(y0, "current head");
    assert_eq!(buf[(head0_x, y0)].fg, default_fg);
    let conn0_x = find_col(y0 + 1, "└");
    assert_eq!(buf[(conn0_x, y0 + 1)].fg, default_fg);
    let tail0_x = find_col(y0 + 1, "current tail");
    assert_eq!(buf[(tail0_x, y0 + 1)].fg, default_fg);

    // 第 1 项（BoundOther + active，2 行）：无 ❯，橙色 `[ ]` 与橙色 `[bound]` 保留选中底色，且列位置与第 0 项对齐。
    let y1 = layout.content.y + 2;
    let row1 = line_at(y1);
    assert!(!row1.contains(text::CURRENT_ITEM_MARKER), "{row1:?}");
    let bracket1_x = find_col(y1, "[ ]");
    assert_eq!(
        bracket1_x, bracket0_x,
        "BoundOther 必须与带 ❯ 的 current 行左缘对齐"
    );
    assert_eq!(buf[(bracket1_x, y1)].fg, amber);
    assert_eq!(buf[(bracket1_x, y1)].bg, sel_bg);
    assert_eq!(buf[(bracket1_x + 1, y1)].fg, sel_fg);
    assert_eq!(buf[(bracket1_x + 1, y1)].bg, sel_bg);
    assert_eq!(buf[(bracket1_x + 2, y1)].fg, amber);
    assert_eq!(buf[(bracket1_x + 2, y1)].bg, sel_bg);

    let bound_tag_x = find_col(y1, text::TODO_CHOOSER_TAG_BOUND);
    assert_eq!(buf[(bound_tag_x, y1)].fg, amber);
    assert_eq!(buf[(bound_tag_x, y1)].bg, sel_bg);
    assert_eq!(buf[(layout.content.x + 1, y1 + 1)].bg, sel_bg);
    assert_eq!(
        find_col(y1 + 1, "└"),
        find_col(y0 + 1, "└"),
        "子行树形前缀 └ 必须与 current 行对齐"
    );
    assert_eq!(
        find_col(y1 + 1, "└"),
        find_col(y0, "P0"),
        "子行树形前缀 └ 必须对齐首行 P(n)"
    );

    // 第 2 项（Unbound）：同样与第 0 项对齐，且无选中底色。
    let y2 = layout.content.y + 4;
    let bracket2_x = find_col(y2, "[ ]");
    assert_eq!(bracket2_x, bracket0_x);
    assert_ne!(buf[(bracket2_x, y2)].bg, sel_bg);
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
    assert!(abs_data.scope.as_deref() == Some("D:"));
    assert_eq!(abs_data.rows.len(), 1);
}

#[test]
fn mention_all_tabs_prefix_detail_with_tree_last_and_align_with_label() {
    use crate::app::markdown::MentionEntry;
    use crate::app::prompt::McpMentionEntry;
    use crate::skills::{SkillEntry, SkillScope, SkillSource};

    let area = Rect::new(0, 0, 60, 20);
    let mut editor = create_editor_with_ref_folders();
    editor.set_mention_root(Some(PathBuf::from("/tmp/ws")));
    editor.set_mention_skills(vec![SkillEntry {
        name: "grill-me".into(),
        description: "Review architecture".into(),
        path: PathBuf::from("/skills/grill-me/SKILL.md"),
        scope: SkillScope::User,
        source: SkillSource::Lx,
        enabled: true,
        shadowed_by: None,
    }]);
    editor.set_mention_mcp_servers(vec![McpMentionEntry::new(
        "codegraph",
        "stdio · codegraph serve",
    )]);

    editor.insert_char('@');
    let gen_id = editor
        .take_mention_scan_request()
        .expect("scan request")
        .generation();
    editor.apply_mention_entries(
        gen_id,
        vec![MentionEntry {
            path: "src/app.rs".into(),
            is_directory: false,
        }],
    );

    let expected_by_tab = [
        (0usize, "app.rs", "└─ src"),
        (
            1usize,
            "herdr-master/",
            "└─ /Users/yonah/projects/herdr-master",
        ),
        (2usize, "grill-me", "└─ Skill · Review architecture"),
        (3usize, "codegraph", "└─ MCP · stdio · codegraph serve"),
    ];

    for (tab_idx, label, detail_prefix) in expected_by_tab {
        while editor.mention_tab() != MentionTab::from_index(tab_idx).expect("tab") {
            assert!(editor.mention_switch_tab(1));
        }
        let data = mention_panel_data(&editor, area.width).expect("panel data");
        let items = data.items();
        let mut buf = Buffer::empty(area);
        let rect = command_panel::render(area, &mut buf, &mention_view(&items, &data, 10))
            .expect("panel renders");

        let lines: Vec<String> = (rect.y..rect.bottom())
            .map(|y| (0..area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect();
        let label_idx = lines
            .iter()
            .position(|line| line.contains(label))
            .unwrap_or_else(|| panic!("tab {tab_idx} missing label {label:?}: {lines:?}"));
        let label_col = lines[label_idx]
            .find(label)
            .map(|byte_idx| lines[label_idx][..byte_idx].chars().count())
            .expect("label col");
        let detail_line = &lines[label_idx + 1];
        assert!(
            detail_line.contains(detail_prefix),
            "tab {tab_idx} missing detail {detail_prefix:?}: {detail_line:?}"
        );
        let branch_col = detail_line
            .find("└─ ")
            .map(|byte_idx| detail_line[..byte_idx].chars().count())
            .expect("branch col");
        assert_eq!(
            branch_col, label_col,
            "tab {tab_idx} `└` 必须与首行名称左缘对齐: label={:?} detail={:?}",
            lines[label_idx], detail_line
        );
    }
}

#[test]
fn add_todo_chooser_highlights_builtin_and_custom_type_prefixes() {
    use crate::app::markdown::{SlashItem, TodoBindState, TodoChooserEntry, TodoChooserMember};
    use crate::config::todo::{CustomTodoType, TodoTypeColor, TodoTypesConfig};
    use crate::db::PromptTodoBinding;
    use crate::db::todo::{TodoPriority, TodoStatus};
    use crate::ui::style;
    use ratatui::style::Modifier;

    let mut editor = Prompt::new(PaneId::from_raw_for_test(1));
    editor.resize(50, 24);
    editor.insert_str("/addTodo");
    assert!(editor.slash_confirm());
    editor.set_todo_chooser_entries(vec![
        SlashItem::todo_entry(TodoChooserEntry {
            binding: PromptTodoBinding::Group("g-types".into()),
            status: TodoStatus::Todo,
            priority: TodoPriority::P1,
            members: vec![
                TodoChooserMember {
                    priority: TodoPriority::P1,
                    text: "bug: fix crash".into(),
                },
                TodoChooserMember {
                    priority: TodoPriority::P2,
                    text: "add: export button".into(),
                },
                TodoChooserMember {
                    priority: TodoPriority::P2,
                    text: "ops: deploy script".into(),
                },
            ],
            bind_state: TodoBindState::Unbound,
        }),
        SlashItem::todo_entry(TodoChooserEntry {
            binding: PromptTodoBinding::Item("t-done".into()),
            status: TodoStatus::Done,
            priority: TodoPriority::P2,
            members: vec![TodoChooserMember {
                priority: TodoPriority::P2,
                text: "add: already shipped".into(),
            }],
            bind_state: TodoBindState::Unbound,
        }),
    ]);

    let custom_types = TodoTypesConfig {
        custom_types: vec![CustomTodoType {
            name: "ops".into(),
            color: TodoTypeColor::Purple,
        }],
    };
    let area = Rect::new(0, 0, 50, 24);
    let mut buf = Buffer::empty(area);
    render_panels_with_todo_types(&mut buf, area, &editor, &custom_types);

    let find_row = |needle: &str| -> (u16, u16) {
        for y in 0..area.height {
            let line: String = (0..area.width).map(|x| buf[(x, y)].symbol()).collect();
            if let Some(byte_idx) = line.find(needle) {
                let col = u16::try_from(line[..byte_idx].chars().count()).expect("col");
                return (col, y);
            }
        }
        panic!("missing {needle:?} in rendered buffer");
    };

    // 第 1 项被选中：`<type>:` 保留类型前景色，同时继承选中行底色；普通正文保持正文前景。
    let (bug_x, bug_y) = find_row("bug: fix crash");
    let bug_style = style::todo_type_prefix(TodoTypeColor::Red, TodoStatus::Todo, false);
    assert_eq!(buf[(bug_x, bug_y)].fg, bug_style.fg.expect("bug fg"));
    assert_eq!(buf[(bug_x + 3, bug_y)].fg, bug_style.fg.expect("colon fg"));
    assert_eq!(
        buf[(bug_x, bug_y)].bg,
        style::overlay_selection().bg.expect("sel bg")
    );
    assert_eq!(
        buf[(bug_x + 5, bug_y)].fg,
        style::overlay_selection().fg.expect("body fg")
    );

    let (add_x, add_y) = find_row("add: export button");
    let add_style = style::todo_type_prefix(TodoTypeColor::Emerald, TodoStatus::Todo, false);
    assert_eq!(buf[(add_x, add_y)].fg, add_style.fg.expect("add fg"));

    let (ops_x, ops_y) = find_row("ops: deploy script");
    let ops_style = style::todo_type_prefix(TodoTypeColor::Purple, TodoStatus::Todo, false);
    assert_eq!(buf[(ops_x, ops_y)].fg, ops_style.fg.expect("ops fg"));

    // 已完成条目：`add:` 仍带绿色前景且叠加 DIM + 删除线，`[x]` 不带删除线。
    let (done_x, done_y) = find_row("add: already shipped");
    let done_style = style::todo_type_prefix(TodoTypeColor::Emerald, TodoStatus::Done, false);
    assert_eq!(
        buf[(done_x, done_y)].fg,
        done_style.fg.expect("done add fg")
    );
    assert!(buf[(done_x, done_y)].modifier.contains(Modifier::DIM));
    assert!(
        buf[(done_x, done_y)]
            .modifier
            .contains(Modifier::CROSSED_OUT)
    );
    let (checkbox_x, checkbox_y) = find_row("[x]");
    assert_eq!(checkbox_y, done_y);
    for dx in 0..3u16 {
        assert!(
            !buf[(checkbox_x + dx, done_y)]
                .modifier
                .contains(Modifier::CROSSED_OUT),
            "checkbox col {dx} must not have strikethrough"
        );
    }
}
