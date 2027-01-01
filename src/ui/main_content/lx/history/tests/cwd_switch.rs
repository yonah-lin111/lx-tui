//! 手动 `/cd` 系统事件卡片（`◆ Working directory`）：渲染、连续合并单跳 `a -> b`、
//! 跳过 `Tool` 来源、点击展开/收起、序列交错、居中与锚点测试。

use super::*;
use crate::app::state::CwdSwitchNoticeView;
use crate::db::chat::CwdSwitchSource;

fn cwd_notice(
    sequence: i64,
    from: &str,
    to: &str,
    source: CwdSwitchSource,
    prompt: &str,
) -> CwdSwitchNoticeView {
    CwdSwitchNoticeView {
        id: format!("csw-{sequence}"),
        sequence,
        from_cwd: from.into(),
        to_cwd: to.into(),
        source,
        injected_prompt: prompt.into(),
        created_at_ms: 1_761_300_000_000 + sequence * 1_000,
    }
}

fn rows_text(grid: &Grid, area: Rect) -> Vec<String> {
    (area.y..area.bottom())
        .map(|y| {
            (area.x..area.right())
                .map(|x| grid.cell(x, y).ch)
                .collect::<String>()
        })
        .collect()
}

#[test]
fn cwd_switch_coalesces_user_chain_and_toggles_prompt_preview() {
    let (a, b, c, exp_a, exp_b, exp_c) = if let Some(home) = crate::platform::home_dir() {
        (
            home.join("projects/a").to_string_lossy().into_owned(),
            home.join("projects/b").to_string_lossy().into_owned(),
            home.join("projects/c").to_string_lossy().into_owned(),
            "~/projects/a".to_string(),
            "~/projects/b".to_string(),
            "~/projects/c".to_string(),
        )
    } else {
        (
            "/ws/a".to_string(),
            "/ws/b".to_string(),
            "/ws/c".to_string(),
            "/ws/a".to_string(),
            "/ws/b".to_string(),
            "/ws/c".to_string(),
        )
    };

    let mut lx = Lx::new();
    lx.chat.messages = vec![message("user", "complete", vec![text_part("hello")])];
    lx.cwd_switch.set_switches(vec![
        cwd_notice(
            1,
            &a,
            &b,
            CwdSwitchSource::User,
            "Step 1\nline 2\nline 3\nline 4\nline 5",
        ),
        cwd_notice(
            2,
            &b,
            &c,
            CwdSwitchSource::User,
            "Step 2\nline 2\nline 3\nline 4\nline 5",
        ),
    ]);

    let area = Rect::new(0, 0, 100, 18);
    let mut pane_cache = cache();
    let mut grid = Grid::new(area);
    let drawn = render(&mut grid, area, &lx, 0, &mut pane_cache);
    assert_eq!(drawn, layout(area, &lx, &mut pane_cache).total_rows);
    let text = rows_text(&grid, area).join("\n");
    assert_eq!(
        text.matches("◆ Context update").count(),
        2,
        "连续两次真实手动 /cd 各自保留一张 Context update 卡:\n{text}"
    );
    assert!(
        text.contains(&format!("Directory · User   {exp_a} -> {exp_b}")),
        "{text}"
    );
    assert!(
        text.contains(&format!("Directory · User   {exp_b} -> {exp_c}")),
        "{text}"
    );
    assert!(
        text.contains("Prompt · 7 lines"),
        "默认折叠显示 Prompt 行数: {text}"
    );
    assert!(!text.contains("Step 1"), "折叠态隐藏注入正文: {text}");
    assert!(!text.contains("Step 2"), "折叠态隐藏注入正文: {text}");

    let header_y = rows_text(&grid, area)
        .iter()
        .position(|line| line.starts_with("◆ Context update"))
        .expect("header row") as u16;
    assert_eq!(
        grid.cell(area.x, area.y + header_y).style,
        style::chat_system_event()
    );
    assert_eq!(
        grid.cell(area.x + 2, area.y + header_y + 1).style,
        style::chat_notice_connector()
    );
    // 标题行与摘要行均不响应点击（仅 Prompt 标签行可点）。
    assert!(
        super::super::super::card_target_at(
            area,
            &lx,
            area.x + 4,
            area.y + header_y,
            &mut pane_cache
        )
        .is_none(),
        "标题行不得响应点击"
    );
    assert!(
        super::super::super::card_target_at(
            area,
            &lx,
            area.x + 6,
            area.y + header_y + 1,
            &mut pane_cache
        )
        .is_none(),
        "Directory 摘要行不得响应点击"
    );

    // 点击第二张卡的 `Prompt · 7 lines` 标签（C06：独立展开，不影响第一张）。
    let prompt_rows: Vec<u16> = (area.y..area.bottom())
        .filter(|y| {
            (area.x..area.right())
                .map(|x| grid.cell(x, *y).ch)
                .collect::<String>()
                .contains("Prompt · 7 lines")
        })
        .collect();
    assert_eq!(prompt_rows.len(), 2, "两张卡各有独立 Prompt 行");
    let second_prompt_y = prompt_rows[1];
    let hit = super::super::super::card_target_at(
        area,
        &lx,
        area.x + 6,
        second_prompt_y,
        &mut pane_cache,
    );
    assert!(
        matches!(
            hit,
            Some(crate::app::state::CardTarget::CwdSwitch { ref switch_id }) if switch_id == "csw-2"
        ),
        "点击第二张卡 Prompt 应命中 csw-2: {hit:?}"
    );

    let mut state = crate::app::state::AppState::demo();
    let pane = state.active_tab().layout.focus();
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.view = crate::app::state::PaneView::Lx;
        target.lx = lx;
    }
    let Some(target_card) = hit else {
        panic!("expected hit");
    };
    assert!(crate::app::update::toggle_lx_card(
        &mut state,
        pane,
        target_card.clone()
    ));

    let expanded_lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(
        !expanded_lx.cwd_switch.is_expanded("csw-1"),
        "第一张保持折叠"
    );
    assert!(expanded_lx.cwd_switch.is_expanded("csw-2"), "第二张展开");
    let area_tall = Rect::new(0, 0, 100, 26);
    let mut grid2 = Grid::new(area_tall);
    let drawn2 = render(&mut grid2, area_tall, expanded_lx, 0, &mut pane_cache);
    assert_eq!(
        drawn2,
        layout(area_tall, expanded_lx, &mut pane_cache).total_rows
    );
    let expanded = rows_text(&grid2, area_tall).join("\n");
    assert!(
        expanded.contains("Step 2") && expanded.contains("line 5"),
        "展开第二张后显示完整提示词: {expanded}"
    );
    assert!(!expanded.contains("Step 1"), "第一张正文仍折叠: {expanded}");

    // 展开正文行本身不可点击（C12）。
    let body_y = (area_tall.y..area_tall.bottom())
        .find(|y| {
            (area_tall.x..area_tall.right())
                .map(|x| grid2.cell(x, *y).ch)
                .collect::<String>()
                .contains("Step 2")
        })
        .expect("expanded body row");
    assert!(
        super::super::super::card_target_at(
            area_tall,
            expanded_lx,
            area_tall.x + 8,
            body_y,
            &mut pane_cache
        )
        .is_none(),
        "展开正文行不得响应点击"
    );

    assert!(crate::app::update::toggle_lx_card(
        &mut state,
        pane,
        target_card
    ));
    let collapsed_lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert!(collapsed_lx.cwd_switch.expanded.is_empty());
}

#[test]
fn tool_source_cwd_switches_are_skipped_and_split_user_coalescing() {
    let mut only_tool = Lx::new();
    only_tool.cwd_switch.set_switches(vec![cwd_notice(
        1,
        "/ws/a",
        "/ws/b",
        CwdSwitchSource::Tool,
        "",
    )]);
    assert!(!has_history(&only_tool));
    assert!(!only_tool.has_history_content());
    assert_eq!(
        layout(Rect::new(0, 0, 80, 10), &only_tool, &mut cache()).total_rows,
        0
    );

    // `[User(1), Tool(2), User(3)]`：绝不把 Tool 吞进 `&cwd_switches[first..=last]`。
    let mut mixed = Lx::new();
    mixed.cwd_switch.set_switches(vec![
        cwd_notice(1, "/ws/a", "/ws/b", CwdSwitchSource::User, "User switch 1"),
        cwd_notice(2, "/ws/b", "/ws/c", CwdSwitchSource::Tool, "Tool secret"),
        cwd_notice(3, "/ws/c", "/ws/d", CwdSwitchSource::User, "User switch 2"),
    ]);
    assert!(has_history(&mixed));
    assert!(mixed.has_history_content());

    let area = Rect::new(0, 0, 80, 20);
    let mut pane_cache = cache();
    let mut grid = Grid::new(area);
    let drawn = render(&mut grid, area, &mixed, 0, &mut pane_cache);
    assert_eq!(drawn, layout(area, &mixed, &mut pane_cache).total_rows);
    let text = rows_text(&grid, area).join("\n");
    assert_eq!(
        text.matches("◆ Context update").count(),
        2,
        "中间夹有 Tool 切换时必须拆为两条独立 Context update 卡: {text}"
    );
    assert!(text.contains("Directory · User   /ws/a -> /ws/b"), "{text}");
    assert!(text.contains("Directory · User   /ws/c -> /ws/d"), "{text}");
    assert!(
        !text.contains("Tool secret"),
        "Tool 记录正文不得泄露到系统卡: {text}"
    );

    // 仅有空提示 User 记录（如仅对齐 `@` 根）不触发历史存在性、不渲染空卡。
    let mut only_empty_user = Lx::new();
    only_empty_user.cwd_switch.set_switches(vec![cwd_notice(
        1,
        "/ws/a",
        "/ws/a",
        CwdSwitchSource::User,
        "",
    )]);
    assert!(!has_history(&only_empty_user));
    assert!(!only_empty_user.has_history_content());
    assert_eq!(
        layout(Rect::new(0, 0, 80, 10), &only_empty_user, &mut cache()).total_rows,
        0
    );
}

#[test]
fn merged_cwd_switch_collapses_when_non_first_item_was_pre_expanded() {
    let mut lx = Lx::new();
    lx.chat.messages = vec![message("user", "complete", vec![text_part("hello")])];
    lx.cwd_switch.set_switches(vec![
        cwd_notice(
            1,
            "/ws/a",
            "/ws/b",
            CwdSwitchSource::User,
            "Step 1\nline 2\nline 3\nline 4\nline 5",
        ),
        cwd_notice(
            2,
            "/ws/b",
            "/ws/c",
            CwdSwitchSource::User,
            "Step 2\nline 2\nline 3\nline 4\nline 5",
        ),
    ]);
    assert!(lx.cwd_switch.toggle("csw-2"));

    let area = Rect::new(0, 0, 80, 24);
    let mut pane_cache = cache();
    let mut grid = Grid::new(area);
    render(&mut grid, area, &lx, 0, &mut pane_cache);
    let expanded_text = rows_text(&grid, area).join("\n");
    assert_eq!(expanded_text.matches("◆ Context update").count(), 2);
    assert!(expanded_text.contains("line 5"), "{expanded_text}");

    let prompt_rows: Vec<u16> = (area.y..area.bottom())
        .filter(|y| {
            (area.x..area.right())
                .map(|x| grid.cell(x, *y).ch)
                .collect::<String>()
                .contains("Prompt · 7 lines")
        })
        .collect();
    assert_eq!(prompt_rows.len(), 2);
    let hit =
        super::super::super::card_target_at(area, &lx, area.x + 6, prompt_rows[1], &mut pane_cache)
            .expect("hit second cwd switch card");
    let crate::app::state::CardTarget::CwdSwitch { switch_id } = hit else {
        panic!("expected CwdSwitch card target, got {hit:?}");
    };
    assert_eq!(switch_id, "csw-2");
    assert!(lx.cwd_switch.toggle(&switch_id));

    let mut grid_collapsed = Grid::new(area);
    render(&mut grid_collapsed, area, &lx, 0, &mut pane_cache);
    let collapsed_text = rows_text(&grid_collapsed, area).join("\n");
    assert!(!collapsed_text.contains("line 5"), "{collapsed_text}");

    // 独立切换：折叠 csw-1 不会误关已展开的 csw-2。
    let mut state = crate::app::state::AppState::demo();
    let pane = state.active_tab().layout.focus();
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx = lx;
        target.lx.cwd_switch.toggle("csw-1");
        target.lx.cwd_switch.toggle("csw-2");
    }
    assert!(crate::app::update::toggle_cwd_switch(
        &mut state, pane, "csw-1"
    ));
    let target = state.pane_anywhere(pane).expect("pane");
    assert!(!target.lx.cwd_switch.is_expanded("csw-1"));
    assert!(
        target.lx.cwd_switch.is_expanded("csw-2"),
        "手动 /cd 独立折叠，收起 csw-1 不得影响 csw-2"
    );
}

#[test]
fn cwd_switch_interleaves_with_messages_and_supports_center_and_anchor() {
    let mut msg0 = message("user", "complete", vec![text_part("first")]);
    msg0.sequence = 0;
    let mut msg2 = message("assistant", "complete", vec![text_part("after switch")]);
    msg2.id = "a1".into();
    msg2.sequence = 2;

    let mut lx = Lx::new();
    lx.chat.messages = vec![msg0, msg2];
    lx.cwd_switch.set_switches(vec![cwd_notice(
        1,
        "/ws/a",
        "/ws/b",
        CwdSwitchSource::User,
        "Switched context",
    )]);

    let area = Rect::new(0, 0, 80, 10);
    let mut pane_cache = cache();
    let snap = super::snapshot::build(60, HistorySource::from(&lx), &mut pane_cache);
    assert_eq!(snap.entries.len(), 3);
    assert!(matches!(snap.entries[0].kind, SnapEntryKind::Message(0)));
    assert!(matches!(
        snap.entries[1].kind,
        SnapEntryKind::CwdSwitch {
            first: 0,
            last: 0,
            count: 1
        }
    ));
    assert!(matches!(snap.entries[2].kind, SnapEntryKind::Message(1)));

    let centered = history_center_target(area, &lx, "csw-1", &mut pane_cache);
    assert!(centered.is_some(), "应支持定位到 CwdSwitch 条目");

    let cwd_row = snap.entries[1].start;
    let anchor = anchor_at(&snap, cwd_row, 60).expect("cwd switch anchor");
    lx.chat.messages[0].steps = vec![AssistantStepView::Part {
        position: 0,
        part: text_part("first\nline 2\nline 3"),
    }];
    let snap2 = super::snapshot::build(60, HistorySource::from(&lx), &mut pane_cache);
    let shifted = anchor_row(&snap2, HistorySource::from(&lx), &anchor, 60).expect("shifted row");
    assert_eq!(shifted, cwd_row + 2);
}

#[test]
fn session_move_renders_distinct_title_and_does_not_coalesce_with_user_cd() {
    let mut lx = Lx::new();
    lx.cwd_switch.set_switches(vec![
        cwd_notice(1, "/ws/a", "/ws/a/sub", CwdSwitchSource::User, "User cd"),
        cwd_notice(2, "/ws/a/sub", "/ws/b", CwdSwitchSource::Move, "Moved ws"),
    ]);

    let mut pane_cache = cache();
    let snap = super::snapshot::build(68, HistorySource::from(&lx), &mut pane_cache);
    assert_eq!(
        snap.entries.len(),
        2,
        "User /cd and Move /move must stay separate cards"
    );

    let area = Rect::new(0, 0, 68, 12);
    let mut grid = Grid::new(area);
    let drawn = render(&mut grid, area, &lx, 0, &mut pane_cache);
    assert!(drawn > 0);
    let text = rows_text(&grid, area).join("\n");
    assert!(text.contains("Context update"), "{text}");
    assert!(text.contains("Session moved"), "{text}");
}
