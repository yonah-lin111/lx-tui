//! 单元测试；仅测试构建编译。
use super::*;

fn user_msg(turn_context: Option<&str>) -> ChatMessageView {
    ChatMessageView {
        id: "u-1".into(),
        role: "user".into(),
        kind: "chat".into(),
        status: "complete".into(),
        sequence: 1,
        turn_index: 1,
        shell: None,
        steps: Vec::new(),
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        turn_output_tokens: None,
        decode_ms: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_context: turn_context.map(str::to_string),
    }
}

#[test]
fn ignores_system_environment_and_runtime_only_turn_context() {
    let msg = user_msg(Some(
        "<turn_context>\n<environment_context><cwd>/repo</cwd></environment_context>\n<runtime_context>\n[local runtime] plan\n<multi_agent_mode>auto</multi_agent_mode>\n</runtime_context>\n</turn_context>",
    ));
    assert!(collect_sections(&msg).is_empty());
}

#[test]
fn extracts_only_preview_subagent_and_external_blocks_and_formats_header_suffix() {
    let single_msg = user_msg(Some(
        "<turn_context>\n<runtime_context>\n<previews>\n- round=1 format=grill_me status=cancelled\n</previews>\n</runtime_context>\n</turn_context>",
    ));
    let single = collect_sections(&single_msg);
    assert_eq!(header_suffix(&single), "Preview");

    let multi_msg = user_msg(Some(
        "<turn_context>\n<environment_context><cwd>/repo</cwd></environment_context>\n<runtime_context>\n<previews>\n- round=1 format=grill_me status=cancelled\n</previews>\n<subagents>\n- id=a1 status=cancelled stopped_by_user=true\n</subagents>\n<external_agents>\n- id=e1 status=cancelled stopped_by_user=true\n</external_agents>\n</runtime_context>\n</turn_context>",
    ));
    let multi = collect_sections(&multi_msg);
    let labels: Vec<&str> = multi.iter().map(|s| s.label).collect();
    assert_eq!(labels, vec!["Preview", "Subagent", "External"]);
    assert_eq!(header_suffix(&multi), "3 updates");
}

#[test]
fn ignores_routine_roster_and_submitted_preview_in_ui_card() {
    let msg = user_msg(Some(
        "<turn_context>\n<runtime_context>\n<previews>\n- round=1 format=grill_me status=submitted\n</previews>\n<subagents>\n- path=/root/a1 id=a1 nickname=a1 role=explorer status=completed\n</subagents>\n<external_agents>\n- id=e1 provider=opencode status=running cwd=/repo\n</external_agents>\n</runtime_context>\n</turn_context>",
    ));
    assert!(
        collect_sections(&msg).is_empty(),
        "常规名册与已提交 Preview 不应弹出 ◆ Context injected 卡片"
    );
}

#[test]
fn collapsed_shows_single_header_line_without_tree_and_expands_on_click() {
    let sections = vec![InjectedSection {
        label: "Preview",
        body: "<previews>\n- round=1 format=grill_me status=cancelled\n</previews>".into(),
    }];
    let collapsed = build(&sections, 80, false);
    assert_eq!(collapsed.rows(), 1, "默认折叠仅显示单行标题，不显示 ├─/└─");
    assert!(collapsed.click_span().is_some());

    let expanded = build(&sections, 80, true);
    assert!(expanded.rows() > 1, "展开后显示树体详情");
    assert_eq!(
        expanded.click_span().map(|s| (s.offset, s.rows)),
        Some((0, expanded.rows())),
        "展开态整卡任意行均可点击收起"
    );
    let mut grid = crate::ui::main_content::lx::history::Grid::new(ratatui::layout::Rect::new(
        0,
        0,
        80,
        expanded.rows() as u16,
    ));
    let mut row = 0;
    expanded.draw(
        &mut grid,
        ratatui::layout::Rect::new(0, 0, 80, expanded.rows() as u16),
        0,
        &mut row,
    );
    let rendered: String = (0..expanded.rows() as u16)
        .map(|y| (0..80u16).map(|x| grid.cell(x, y).ch).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        rendered.contains("round=1 format=grill_me status=cancelled"),
        "展开态保留实际条目:\n{rendered}"
    );
    assert!(
        !rendered.contains("<previews>") && !rendered.contains("</previews>"),
        "展开态不得显示 XML 标签:\n{rendered}"
    );
}

#[test]
fn mid_turn_xml_extracts_multiple_user_stopped_and_preview_cancelled() {
    let xml = "<turn_context>\n<runtime_context>\n<previews>\n- round=1 format=grill_me status=cancelled note=\"cancelled; do not wait for submission\"\n</previews>\n<subagents>\n- path=/root/a1 id=a1 nickname=a1 role=explorer status=stopped stopped_by_user=true\n- path=/root/a2 id=a2 nickname=a2 role=executor status=stopped stopped_by_user=true\n</subagents>\n</runtime_context>\n</turn_context>";
    let sections = collect_sections_from_text(xml);
    assert_eq!(sections.len(), 2);
    assert_eq!(header_suffix(&sections), "2 updates");
}

#[test]
fn dedupes_already_announced_subagent_stop_across_mid_turn_and_next_turn() {
    let mid_turn = "<turn_context>\n<runtime_context>\n<subagents>\n- path=/root/turing id=sub-18f1b756c547b138-a8 nickname=Turing role=explorer status=stopped stopped_by_user=true\n</subagents>\n</runtime_context>\n</turn_context>";
    let mut announced = HashSet::new();
    record_announced_event_keys(mid_turn, &mut announced);

    let next_turn_same = user_msg(Some(
        "<turn_context>\n<runtime_context>\n<subagents>\n- path=/root/turing id=sub-18f1b756c547b138-a8 nickname=Turing role=explorer status=stopped stopped_by_user=true · 分析 src/ui 目录\n</subagents>\n</runtime_context>\n</turn_context>",
    ));
    assert!(
        !has_unannounced_sections(&next_turn_same, &announced),
        "已在上一轮轮中内联注入展示过的同一个 subagent 停止事件，下一轮不得重复弹卡"
    );

    let next_turn_new_subagent = user_msg(Some(
        "<turn_context>\n<runtime_context>\n<subagents>\n- path=/root/turing id=sub-18f1b756c547b138-a8 nickname=Turing role=explorer status=stopped stopped_by_user=true\n- path=/root/ada id=sub-2 nickname=Ada role=executor status=stopped stopped_by_user=true\n</subagents>\n</runtime_context>\n</turn_context>",
    ));
    assert!(
        has_unannounced_sections(&next_turn_new_subagent, &announced),
        "出现新的未展示停止事件时应正常展示"
    );
    let filtered = collect_unannounced_sections_from_text(
        next_turn_new_subagent.turn_context.as_deref().unwrap_or(""),
        &announced,
    );
    assert_eq!(filtered.len(), 1);
    assert!(
        !filtered[0].body.contains("sub-18f1b756c547b138-a8"),
        "已展示过的旧事件行不得再次渲染"
    );
    assert!(
        filtered[0].body.contains("id=sub-2"),
        "仅保留新出现的未展示事件行"
    );
}

#[test]
fn code_review_card_renders_always_visible_subagent_leaf_without_xml() {
    let xml = "<turn_context>\n<runtime_context>\n<reviews>\n- id=sub-18f472623bbc9658-5 reviewer=Turing role=reviewer status=running model=gemini-4-helium#medium title=\"Review: uncommitted changes\"\n</reviews>\n</runtime_context>\n</turn_context>";
    let sections = collect_sections_from_text(xml);
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].label, "Code review");
    assert_eq!(
        review_agent_links(&sections),
        vec!["sub-18f472623bbc9658-5".to_string()]
    );

    let card = build(&sections, 100, false);
    assert!(card.rows() >= 2, "Code review 卡片应常显标题 + └─ 内容行");
    let area = ratatui::layout::Rect::new(0, 0, 100, card.rows() as u16);
    let mut grid = crate::ui::main_content::lx::Grid::new(area);
    let mut row = 0usize;
    card.draw(&mut grid, area, 0, &mut row);
    let rendered = (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| grid.cell(x, y).ch)
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rendered.contains("◆ Code review"), "{rendered}");
    assert!(
        rendered.contains(
            "└─ Turing [reviewer] — Review: uncommitted changes (gemini-4-helium#medium)"
        ),
        "{rendered}"
    );
    assert!(
        !rendered.contains("<reviews>"),
        "不得直接展示 XML：{rendered}"
    );
}
