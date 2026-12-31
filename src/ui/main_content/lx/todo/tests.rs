//! 常驻 Todo 清单渲染与几何测试。
use super::*;
use crate::app::state::{Lx, PlanSnapshotView, PlanStepView};

fn view(steps: &[(&str, PlanStepView)]) -> PlanSnapshotView {
    PlanSnapshotView {
        revision: 1,
        explanation: None,
        steps: steps
            .iter()
            .map(|(step, status)| ((*step).to_string(), *status))
            .collect(),
    }
}

fn lx_with(plan: PlanSnapshotView, expanded: bool) -> Lx {
    let mut lx = Lx::new();
    lx.chat.session_id = Some("sess-todo".into());
    lx.chat.plan = Some(plan);
    if expanded {
        assert!(lx.toggle_todo_expanded());
    }
    lx
}

fn rendered(lx: &Lx, width: u16) -> String {
    let height = height(lx, width).max(1);
    let area = Rect::new(0, 0, width, height);
    let mut grid = Grid::new(area);
    draw(&mut grid, Some(area), lx);
    let mut out = String::new();
    for y in 0..height {
        for x in 0..width {
            let glyph = grid.cell(x, y);
            if glyph.ch != crate::ui::main_content::lx::grid::CONTINUATION {
                out.push(glyph.ch);
            }
        }
        out.push('\n');
    }
    out
}

#[test]
fn collapsed_shows_progress_next_step_and_show_hint() {
    let lx = lx_with(
        view(&[
            ("Done", PlanStepView::Completed),
            ("Verify process cleanup", PlanStepView::InProgress),
            ("Review terminal display", PlanStepView::Pending),
        ]),
        false,
    );
    assert!(visible(&lx));
    assert_eq!(height(&lx, 80), 1);
    let text = rendered(&lx, 80);
    assert!(text.contains("Todo · 1/3 completed"), "{text}");
    assert!(text.contains("Next: Verify process cleanup"), "{text}");
    assert!(text.contains("show"), "{text}");
    assert!(!text.contains("Done"), "收起态不展开步骤：{text}");
    assert_eq!(text.lines().count(), 1);
}

#[test]
fn expanded_preserves_order_shows_completed_and_hide_hint() {
    let lx = lx_with(
        view(&[
            ("Done", PlanStepView::Completed),
            ("Active", PlanStepView::InProgress),
            ("Queued", PlanStepView::Pending),
        ]),
        true,
    );
    assert_eq!(height(&lx, 80), 4, "标题 + 3 行步骤");
    let text = rendered(&lx, 80);
    assert!(text.contains("hide"), "{text}");
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[1].contains("[x] Done"), "{text}");
    assert!(lines[2].contains("[~] Active"), "{text}");
    assert!(lines[3].contains("[ ] Queued"), "{text}");
    // 保留模型原始顺序，不把 in_progress 提到最前。
    let done = text.find("[x] Done").expect("done");
    let active = text.find("[~] Active").expect("active");
    assert!(done < active, "{text}");
}

#[test]
fn item_wraps_at_most_two_lines_and_truncates_rest() {
    let long = "step one alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu";
    let lx = lx_with(view(&[(long, PlanStepView::Pending)]), true);
    let width = 34u16;
    let h = height(&lx, width);
    assert!(h >= 3, "标题 + 最多两行正文，height={h}");
    assert!(h <= 3, "单条最多两行正文，height={h}");
    let text = rendered(&lx, width);
    assert!(text.contains('…'), "超过两行必须截断提示：{text}");
    assert_eq!(text.lines().count(), usize::from(h));
}

#[test]
fn expanded_over_five_items_uses_window_around_active_and_reports_hidden() {
    let lx = lx_with(
        view(&[
            ("done 0", PlanStepView::Completed),
            ("done 1", PlanStepView::Completed),
            ("done 2", PlanStepView::Completed),
            ("active 3", PlanStepView::InProgress),
            ("todo 4", PlanStepView::Pending),
            ("todo 5", PlanStepView::Pending),
            ("todo 6", PlanStepView::Pending),
            ("todo 7", PlanStepView::Pending),
        ]),
        true,
    );
    let text = rendered(&lx, 80);
    assert!(text.contains("3/8 completed"), "{text}");
    assert!(text.contains("… 1 completed above"), "{text}");
    assert!(text.contains("… 2 more below"), "{text}");
    assert!(text.contains("[~] active 3"), "{text}");
    assert!(text.contains("[ ] todo 5"), "{text}");
    assert!(!text.contains("done 0"), "窗口外条目不展开：{text}");
    assert!(!text.contains("todo 6"), "窗口外条目不展开：{text}");
    assert_eq!(height(&lx, 80), 1 + 1 + 5 + 1);
}

#[test]
fn all_completed_collapsed_has_no_next_and_expanded_lists_items() {
    let lx = lx_with(
        view(&[
            ("one", PlanStepView::Completed),
            ("two", PlanStepView::Completed),
        ]),
        false,
    );
    let collapsed = rendered(&lx, 60);
    assert!(collapsed.contains("2/2 completed"), "{collapsed}");
    assert!(!collapsed.contains("Next:"), "{collapsed}");
    assert!(!collapsed.contains("[x]"), "{collapsed}");

    let lx = lx_with(
        view(&[
            ("one", PlanStepView::Completed),
            ("two", PlanStepView::Completed),
        ]),
        true,
    );
    let expanded = rendered(&lx, 60);
    assert!(expanded.contains("[x] one"), "{expanded}");
    assert!(expanded.contains("[x] two"), "{expanded}");
}

#[test]
fn empty_or_cleared_plan_is_hidden() {
    let lx = lx_with(view(&[]), false);
    assert!(!visible(&lx));
    assert_eq!(height(&lx, 80), 0);
    let mut lx = Lx::new();
    lx.chat.session_id = Some("sess-empty".into());
    assert!(!visible(&lx));
    assert_eq!(height(&lx, 80), 0);
}

#[test]
fn hit_rect_matches_layout_todo_region_and_toggles_per_session() {
    let mut lx = lx_with(view(&[("step", PlanStepView::Pending)]), false);
    let area = Rect::new(0, 0, 80, 24);
    let lay = super::super::layout(area, &lx);
    let rect = lay.todo.expect("todo rect");
    assert_eq!(rect.height, 1);
    assert!(hit(area, &lx, rect.x, rect.y));
    assert!(!hit(area, &lx, rect.x, rect.y.saturating_sub(1)));
    assert!(!lx.todo_expanded());
    assert!(lx.toggle_todo_expanded());
    assert!(lx.todo_expanded());
    // 切换会话后按新会话 key 独立记忆展开态。
    lx.chat.session_id = Some("sess-other".into());
    assert!(!lx.todo_expanded());
    lx.chat.session_id = Some("sess-todo".into());
    assert!(lx.todo_expanded());
    lx.reset_todo_expanded();
    assert!(!lx.todo_expanded());
}

#[test]
fn narrow_width_keeps_rows_and_draw_in_step_without_garbage() {
    let lx = lx_with(
        view(&[
            (
                "很长的中文步骤名称用于窄宽度折行测试",
                PlanStepView::InProgress,
            ),
            ("short", PlanStepView::Pending),
        ]),
        true,
    );
    for width in [0u16, 1, 2, 4, 5, 8, 9, 10, 20, 40] {
        let expected = height(&lx, width);
        if width == 0 {
            assert_eq!(expected, 0);
            continue;
        }
        let text = rendered(&lx, width);
        assert_eq!(text.lines().count(), usize::from(expected), "width={width}");
        assert!(!text.contains('\u{fffd}'), "width={width}: {text}");
    }
}

#[test]
fn step_lines_uses_shared_wrap_and_second_line_ellipsis() {
    let lines = step_lines("one two three four five six seven eight nine ten", 12);
    assert_eq!(lines.len(), 2);
    let lines = step_lines("alpha beta gamma delta epsilon zeta eta theta iota", 10);
    assert_eq!(lines.len(), 2);
    assert!(lines[1].ends_with('…'), "{lines:?}");
}
