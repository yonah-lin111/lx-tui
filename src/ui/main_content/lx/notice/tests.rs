//! 通知组件测试：固定标题枚举、原因行、级别配色、换行与行数口径。

use ratatui::layout::Rect;

use super::*;
use crate::ui::main_content::lx::grid::Grid;
use crate::ui::main_content::lx::history::{StepKind, wrap};

fn failed(reason: &str) -> Notice {
    Notice::new(NoticeTitle::Failed, reason)
}

/// 网格整行文本（宽字符占位列跳过）。
fn row_text(grid: &Grid, area: Rect, row: u16) -> String {
    (area.x..area.right())
        .map(|x| grid.cell(x, row).ch)
        .filter(|ch| *ch != '\0')
        .collect::<String>()
        .trim_end()
        .to_string()
}

#[test]
fn titles_are_fixed_enum_values_with_red_or_yellow_only() {
    assert_eq!(NoticeTitle::Failed.label(), "Failed");
    assert_eq!(NoticeTitle::Interrupted.label(), "Interrupted");
    assert_eq!(
        NoticeTitle::Failed.style(),
        style::agent_fail(),
        "失败红 + 粗"
    );
    assert_eq!(
        NoticeTitle::Interrupted.style(),
        style::agent_warn(),
        "中断黄 + 粗（不再有灰色档）"
    );
}

#[test]
fn notice_is_title_plus_exactly_one_reason_line() {
    let notice = failed("http 503");
    let area = Rect::new(0, 0, 40, 4);
    let mut grid = Grid::new(area);
    let mut row = 0;
    draw(&mut grid, &notice, area, 0, &mut row);

    assert_eq!(row, 2, "标题 + 原因各一行");
    assert_eq!(row_text(&grid, area, 0), "◆ Failed");
    assert_eq!(row_text(&grid, area, 1), "  └─ http 503");
    // 标题整行红 + 粗（标记也同色）。
    for x in 0..8 {
        assert_eq!(grid.cell(x, 0).style, style::agent_fail(), "x={x}");
    }
    // 原因行：连接符供应商灰 + 粗、正文 Crisp Slate 冷岩板灰。
    assert_eq!(grid.cell(2, 1).style, style::chat_notice_connector());
    assert!(
        style::chat_notice_connector()
            .add_modifier
            .contains(ratatui::style::Modifier::BOLD),
        "连接符加粗"
    );
    assert_eq!(
        style::chat_notice_connector().fg,
        style::chat_provider().fg,
        "连接符用供应商同款前景（默认灰）"
    );
    assert_eq!(grid.cell(5, 1).style, style::md_read_body());
}

#[test]
fn reason_wraps_aligned_and_rows_match_draw() {
    let notice = failed("http 503 · upstream overloaded, retry later");
    for width in [40u16, 24, 14, 6] {
        let area = Rect::new(0, 0, width, 40);
        let mut grid = Grid::new(area);
        let mut row = 0;
        draw(&mut grid, &notice, area, 0, &mut row);
        assert_eq!(rows(&notice, width), row, "width={width}：行数口径一致");
        if width > 5 {
            // 首条原因行带连接符；续行按前缀宽度对齐、不重复画。
            let title_rows = u16::try_from(wrap("◆ Failed", width).len()).expect("rows");
            let first = row_text(&grid, area, title_rows);
            assert!(first.starts_with("  └─ "), "width={width}: {first}");
        }
    }
}

#[test]
fn too_narrow_for_prefix_falls_back_to_full_width_reason() {
    // 前缀 5 列，宽度 4 放不下 → 原因行整宽、无连接符。
    let width = 4;
    let notice = failed("http 503");
    let area = Rect::new(0, 0, width, 8);
    let mut grid = Grid::new(area);
    let mut row = 0;
    draw(&mut grid, &notice, area, 0, &mut row);
    assert_eq!(rows(&notice, width), row);
    let title_rows = wrap("◆ Failed", width).len();
    let reason: String = (title_rows..row)
        .map(|line| row_text(&grid, area, u16::try_from(line).expect("row")))
        .collect();
    assert!(!reason.contains("└─"), "不放连接符：{reason}");
    assert!(reason.contains("http"), "原因整宽：{reason}");
}

#[test]
fn scrolled_out_rows_do_not_paint() {
    let notice = failed("http 503");
    let area = Rect::new(0, 0, 40, 2);
    let mut grid = Grid::new(area);
    // 视口从第 1 行开始：标题被滚出，原因落在首行。
    let mut row = 0;
    draw(&mut grid, &notice, area, 1, &mut row);
    assert_eq!(row, 2);
    assert_eq!(row_text(&grid, area, 0), "  └─ http 503");
}

/// 通知的行首标记必须是**系统事件菱形**，且颜色按级别红/黄。
#[test]
fn notice_marker_is_diamond_in_red_or_yellow() {
    for (title, expected) in [
        (NoticeTitle::Failed, style::agent_fail()),
        (NoticeTitle::Interrupted, style::agent_warn()),
    ] {
        let notice = Notice::new(title, "reason");
        let area = Rect::new(0, 0, 40, 4);
        let mut grid = Grid::new(area);
        let mut row = 0;
        draw(&mut grid, &notice, area, 0, &mut row);

        let cell = grid.cell(0, 0);
        assert_eq!(
            cell.ch,
            crate::ui::text::agent::STEP_MARK_DIAMOND_FILLED,
            "{:?} 行首应为实心菱形（系统事件标记），不再是 `!`",
            title
        );
        assert_eq!(cell.style, expected, "{:?} 标记取该级别状态色", title);
        // 标记后紧跟 1 列空格（与 STEP_GUTTER = 2 同宽），文案从第 2 列起。
        assert_eq!(grid.cell(1, 0).ch, ' ');
        assert_eq!(
            grid.cell(2, 0).ch,
            title.label().chars().next().expect("非空")
        );
        assert_eq!(grid.cell(2, 0).style, expected, "文案同色，整行一个色相");
    }
}

/// 通知的菱形与系统事件条目同为一个 `StepMark`，
/// 1 列字形 + 1 列空格，与其它步骤的标记在视觉上同一套。
#[test]
fn notice_marker_matches_step_mark_shape() {
    let area = Rect::new(0, 0, 40, 4);
    let mut grid = Grid::new(area);
    let mut row = 0;
    let notice = Notice::new(NoticeTitle::Failed, "boom");
    draw(&mut grid, &notice, area, 0, &mut row);

    // 系统事件条目的拼法：`StepMark::Failed.segment(StepKind::System, 0, false)`。
    let expected =
        crate::ui::main_content::lx::history::StepMark::Failed.segment(StepKind::System, 0, false);
    let painted: String = expected
        .chars()
        .enumerate()
        .map(|(x, _)| grid.cell(u16::try_from(x).expect("col"), 0).ch)
        .collect();
    assert_eq!(painted, expected, "通知菱形与系统事件拼法一致");
}

#[test]
fn failed_and_interrupted_reasons_are_categorized_with_details() {
    let conn = format_failed_reason(Some("connection failed"));
    assert!(conn.contains("Network error"), "{conn}");
    assert!(conn.contains("connection failed"), "{conn}");

    let dns = format_failed_reason(Some("connection failed · dns lookup failed"));
    assert!(dns.contains("Network error (dns lookup failed)"), "{dns}");

    let timeout = format_failed_reason(Some("timeout"));
    assert!(timeout.contains("Request timed out"), "{timeout}");

    let auth = format_failed_reason(Some("http 401"));
    assert!(auth.contains("Authentication error (http 401)"), "{auth}");

    let rate = format_failed_reason(Some("http 429"));
    assert!(rate.contains("Rate limited (http 429)"), "{rate}");

    let quota = format_failed_reason(Some("http 429 · insufficient_quota"));
    assert!(quota.contains("Quota or billing error"), "{quota}");

    let ctx = format_failed_reason(Some("http 400 · context_length_exceeded"));
    assert!(ctx.contains("Context limit exceeded"), "{ctx}");

    let stream = format_failed_reason(Some("stream ended without completion"));
    assert!(stream.contains("Stream interrupted"), "{stream}");

    let srv = format_failed_reason(Some("http 503"));
    assert!(srv.contains("Provider error (http 503)"), "{srv}");

    // P2-12：细分错误优先级验证（timeout/eof 优先于泛化 request failed；quota/model 优先于 http 403）。
    let req_timeout = format_failed_reason(Some("request failed: operation timed out"));
    assert!(req_timeout.contains("Request timed out"), "{req_timeout}");
    let req_eof = format_failed_reason(Some("request failed: unexpected eof while reading body"));
    assert!(req_eof.contains("Stream interrupted"), "{req_eof}");
    let quota_403 = format_failed_reason(Some("http 403 · insufficient_quota"));
    assert!(quota_403.contains("Quota or billing error"), "{quota_403}");
    let model_403 = format_failed_reason(Some("http 403 · model_not_found"));
    assert!(model_403.contains("Model unavailable"), "{model_403}");

    assert_eq!(
        format_failed_reason(None),
        crate::ui::text::LX_CHAT_NOTICE_FAILED_REASON
    );

    assert!(
        format_interrupted_reason(Some("user_cancelled")).contains("Stopped by user"),
        "用户取消应明确说明"
    );
    assert!(
        format_interrupted_reason(Some("hook_stopped")).contains("Stopped by hook"),
        "Hook 停止应明确说明"
    );
    assert!(
        format_interrupted_reason(Some("token_budget")).contains("Budget reached"),
        "Token 预算熔断应明确说明"
    );
    assert!(
        format_interrupted_reason(Some("step_limit")).contains("Step limit reached"),
        "步数上限应明确说明"
    );
    assert!(
        format_interrupted_reason(Some("repeated_read_no_progress"))
            .contains("Paused after repeated reads without progress"),
        "重复读取暂停应给出清晰英文提示"
    );
    assert!(
        format_interrupted_reason(Some("process_exited")).contains("lx exited or restarted"),
        "进程退出/重启恢复应明确说明"
    );
    assert_eq!(
        format_interrupted_reason(None),
        crate::ui::text::LX_CHAT_NOTICE_INTERRUPTED_REASON
    );
}
