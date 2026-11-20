//! OpenClaw 3 标签 `/tasks` 面板与顶部应用内提醒横幅（`OpenClawAlert`）。
//!
//! 纯只读渲染与几何命中：不修改状态、不执行 IO；所有浮层在绘制前统一经
//! `ui::widgets::clear` 清底，避免底层宽字符残影。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::{Block, Widget};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::state::openclaw::is_active_task_status;
use crate::app::state::{
    AppState, Lx, OpenClawAlert, OpenClawRuntimeState, OpenClawTaskPanel, OpenClawTaskScope,
    OpenClawTaskTab, SlashPanel,
};
use crate::config::openclaw::OpenClawSettings;
use crate::openclaw::{OpenClawAgentInfo, OpenClawCronJob, OpenClawTaskRow};
use crate::ui::widgets::clear;
use crate::ui::{style, text};

/// `/tasks` 面板最大期望高度（含边框）。
const PANEL_MAX_HEIGHT: u16 = 14;
/// `/tasks` 面板最小可用高度。
const PANEL_MIN_HEIGHT: u16 = 5;
/// `/tasks` 面板最小可用宽度。
const PANEL_MIN_WIDTH: u16 = 16;

/// `/tasks` 面板鼠标命中目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenClawTaskHit {
    Tab(OpenClawTaskTab),
    ToggleScope,
    Row(usize),
}

/// `/tasks` 面板单帧几何快照（供绘制与点击共用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenClawTaskHits {
    pub panel: Rect,
    pub tabs: [(OpenClawTaskTab, Rect); 3],
    pub scope: Rect,
    pub rows: Vec<(Rect, usize)>,
}

/// 顶部应用内提醒横幅可点击动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenClawAlertAction {
    Open,
    Dismiss,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AlertLayout {
    box_rect: Rect,
    open_button: Rect,
    dismiss_button: Rect,
    body_rows: usize,
}

/// `/tasks` 面板外框矩形（贴在输入框上方、与输入框等宽）；未打开或空间不足返回 None。
pub(crate) fn panel_rect(area: Rect, lx: &Lx) -> Option<Rect> {
    if super::approval::visible(lx) {
        return None;
    }
    let Some(SlashPanel::OpenClawTask(_)) = lx.active_editor().slash.as_ref() else {
        return None;
    };
    let input = super::input_rect(area, lx)?;
    let above = input.y.saturating_sub(area.y);
    if above < PANEL_MIN_HEIGHT || input.width < PANEL_MIN_WIDTH {
        return None;
    }
    let height = above.min(PANEL_MAX_HEIGHT);
    Some(Rect::new(
        input.x,
        input.y.saturating_sub(height),
        input.width,
        height,
    ))
}

fn resolved_agent_id(
    lx: &Lx,
    openclaw: &OpenClawRuntimeState,
    config: &OpenClawSettings,
) -> String {
    let selected = lx.openclaw.selected_agent.trim();
    if !selected.is_empty() {
        selected.to_string()
    } else {
        openclaw.default_agent_id(config)
    }
}

fn filtered_tasks<'a>(
    openclaw: &'a OpenClawRuntimeState,
    agent: &str,
    scope: OpenClawTaskScope,
) -> Vec<&'a OpenClawTaskRow> {
    openclaw
        .tasks
        .iter()
        .filter(|task| scope == OpenClawTaskScope::All || task.agent_id.as_deref() == Some(agent))
        .collect()
}

fn filtered_jobs<'a>(
    openclaw: &'a OpenClawRuntimeState,
    agent: &str,
    scope: OpenClawTaskScope,
) -> Vec<&'a OpenClawCronJob> {
    openclaw
        .cron_jobs
        .iter()
        .filter(|job| scope == OpenClawTaskScope::All || job.agent_id.as_deref() == Some(agent))
        .collect()
}

fn filtered_agents<'a>(
    openclaw: &'a OpenClawRuntimeState,
    agent: &str,
    scope: OpenClawTaskScope,
) -> Vec<&'a OpenClawAgentInfo> {
    openclaw
        .agents
        .iter()
        .filter(|item| scope == OpenClawTaskScope::All || item.id == agent)
        .collect()
}

fn header_layout(
    rect: Rect,
    panel: &OpenClawTaskPanel,
    counts: (usize, usize, usize),
    agent: &str,
) -> ([(OpenClawTaskTab, Rect); 3], Rect, String) {
    let header_y = rect.y.saturating_add(1);
    let inner_left = rect.x.saturating_add(2);
    let inner_right = rect.right().saturating_sub(2);

    let scope_text = match panel.scope {
        OpenClawTaskScope::CurrentAgent => {
            format!("[{}]", text::openclaw_current_agent_scope(agent))
        }
        OpenClawTaskScope::All => format!("[{}]", text::OPENCLAW_SCOPE_ALL),
    };
    let scope_w = u16::try_from(scope_text.width()).unwrap_or(u16::MAX);
    let max_scope_w = inner_right.saturating_sub(inner_left) / 2;
    let clamped_scope_w = scope_w.min(max_scope_w);
    let scope_x = inner_right.saturating_sub(clamped_scope_w);
    let scope_rect = Rect::new(scope_x, header_y, clamped_scope_w, 1);

    let tabs_limit = scope_x.saturating_sub(1).max(inner_left);
    let labels = [
        (
            OpenClawTaskTab::Tasks,
            format!("[{} ({})]", text::OPENCLAW_TAB_TASKS, counts.0),
        ),
        (
            OpenClawTaskTab::Schedule,
            format!("[{} ({})]", text::OPENCLAW_TAB_SCHEDULE, counts.1),
        ),
        (
            OpenClawTaskTab::Agents,
            format!("[{} ({})]", text::OPENCLAW_TAB_AGENTS, counts.2),
        ),
    ];
    let mut tab_rects = [
        (OpenClawTaskTab::Tasks, Rect::default()),
        (OpenClawTaskTab::Schedule, Rect::default()),
        (OpenClawTaskTab::Agents, Rect::default()),
    ];
    let mut x = inner_left;
    for (idx, (tab, label)) in labels.iter().enumerate() {
        let avail = tabs_limit.saturating_sub(x);
        if avail == 0 {
            break;
        }
        let w = u16::try_from(label.width()).unwrap_or(u16::MAX).min(avail);
        tab_rects[idx] = (*tab, Rect::new(x, header_y, w, 1));
        x = x.saturating_add(w).saturating_add(2);
    }

    (tab_rects, scope_rect, scope_text)
}

#[derive(Clone)]
struct VisualRow {
    item_index: Option<usize>,
    selected: bool,
    row_style: Option<Style>,
    lead: &'static str,
    lead_style: Style,
    main: String,
    main_style: Style,
    meta: String,
    meta_style: Style,
}

fn build_visual_rows(
    panel: &OpenClawTaskPanel,
    openclaw: &OpenClawRuntimeState,
    resolved_agent: &str,
    now_ms: i64,
) -> Vec<VisualRow> {
    match panel.active_tab {
        OpenClawTaskTab::Tasks => {
            let tasks = filtered_tasks(openclaw, resolved_agent, panel.scope);
            let mut rows = Vec::with_capacity(tasks.len());
            for (idx, task) in tasks.iter().enumerate() {
                let active = is_active_task_status(&task.status);
                let lower = task.status.to_ascii_lowercase();
                let failed = lower.contains("fail") || lower.contains("error");
                let lead = if active {
                    text::OPENCLAW_DOT_CONNECTED
                } else if failed {
                    text::OPENCLAW_TASK_FAILED_MARK
                } else {
                    text::OPENCLAW_TASK_DONE_MARK
                };
                let mut main = task.title.clone();
                if panel.scope == OpenClawTaskScope::All
                    && let Some(aid) = task.agent_id.as_deref()
                {
                    main.push_str(&format!(" [{aid}]"));
                }
                let mut meta_parts = Vec::new();
                if let Some(started) = task.started_at_ms {
                    meta_parts.push(text::format_duration_seconds(
                        now_ms.saturating_sub(started),
                    ));
                }
                if let Some(progress) = task.progress.as_deref().filter(|s| !s.trim().is_empty()) {
                    meta_parts.push(progress.trim().to_string());
                } else if let Some(summary) =
                    task.summary.as_deref().filter(|s| !s.trim().is_empty())
                {
                    meta_parts.push(summary.trim().to_string());
                } else {
                    meta_parts.push(task.status.clone());
                }
                rows.push(VisualRow {
                    item_index: Some(idx),
                    selected: idx == panel.selected,
                    row_style: None,
                    lead,
                    lead_style: style::openclaw_tasks_row_status(active, failed),
                    main,
                    main_style: style::text(),
                    meta: meta_parts.join(" · "),
                    meta_style: style::muted(),
                });
            }
            rows
        }
        OpenClawTaskTab::Schedule => {
            let jobs = filtered_jobs(openclaw, resolved_agent, panel.scope);
            let mut rows = Vec::with_capacity(jobs.len());
            for (idx, job) in jobs.iter().enumerate() {
                let confirming = panel.confirm_delete_cron_id.as_deref() == Some(job.id.as_str());
                if confirming {
                    rows.push(VisualRow {
                        item_index: Some(idx),
                        selected: idx == panel.selected,
                        row_style: Some(style::menu_confirm()),
                        lead: text::OPENCLAW_TASK_FAILED_MARK,
                        lead_style: style::menu_confirm(),
                        main: job.name.clone(),
                        main_style: style::menu_confirm(),
                        meta: text::OPENCLAW_CRON_DELETE_CONFIRM.to_string(),
                        meta_style: style::menu_confirm(),
                    });
                } else {
                    let lead = if job.enabled {
                        text::OPENCLAW_DOT_CONNECTED
                    } else {
                        text::OPENCLAW_TASK_DONE_MARK
                    };
                    let mut meta_parts = vec![job.schedule_label.clone()];
                    if job.enabled {
                        if let Some(next_ms) = job.next_run_at_ms.filter(|&ts| ts >= now_ms) {
                            meta_parts.push(text::openclaw_cron_in_label(next_ms - now_ms));
                        }
                    } else {
                        meta_parts.push(text::OPENCLAW_CRON_PAUSED.to_string());
                    }
                    if let Some(last) = job.last_status.as_deref().filter(|s| !s.is_empty()) {
                        meta_parts.push(last.to_string());
                    }
                    if let Some(summary) =
                        job.last_summary.as_deref().filter(|s| !s.trim().is_empty())
                    {
                        meta_parts.push(summary.trim().to_string());
                    }
                    rows.push(VisualRow {
                        item_index: Some(idx),
                        selected: idx == panel.selected,
                        row_style: None,
                        lead,
                        lead_style: style::openclaw_tasks_row_status(job.enabled, false),
                        main: job.name.clone(),
                        main_style: style::text(),
                        meta: meta_parts.join(" · "),
                        meta_style: style::muted(),
                    });
                }

                if panel.expanded_cron_job_id.as_deref() == Some(job.id.as_str()) {
                    let runs = openclaw
                        .cron_runs
                        .get(&job.id)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    if runs.is_empty() {
                        rows.push(VisualRow {
                            item_index: None,
                            selected: false,
                            row_style: None,
                            lead: " ",
                            lead_style: style::muted(),
                            main: format!("└─ {}", text::OPENCLAW_CRON_NO_RUNS),
                            main_style: style::muted(),
                            meta: String::new(),
                            meta_style: style::muted(),
                        });
                    } else {
                        for run in runs.iter().take(3) {
                            let summary = run
                                .summary
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or("");
                            let detail = if summary.is_empty() {
                                format!("└─ {}", run.status)
                            } else {
                                format!("└─ {} · {summary}", run.status)
                            };
                            rows.push(VisualRow {
                                item_index: None,
                                selected: false,
                                row_style: None,
                                lead: " ",
                                lead_style: style::muted(),
                                main: detail,
                                main_style: style::muted(),
                                meta: String::new(),
                                meta_style: style::muted(),
                            });
                        }
                    }
                }
            }
            rows
        }
        OpenClawTaskTab::Agents => {
            let agents = filtered_agents(openclaw, resolved_agent, panel.scope);
            let mut rows = Vec::with_capacity(agents.len());
            for (idx, agent) in agents.iter().enumerate() {
                let active_runs: usize = openclaw
                    .sessions
                    .iter()
                    .filter(|s| {
                        s.agent_id.as_deref() == Some(agent.id.as_str()) && s.has_active_run
                    })
                    .map(|s| s.active_run_ids.len().max(1))
                    .sum();
                let working = active_runs > 0;
                let lead = if working {
                    text::OPENCLAW_DOT_CONNECTED
                } else {
                    text::OPENCLAW_TASK_DONE_MARK
                };
                let display_name = if agent.name.trim().is_empty() {
                    agent.id.clone()
                } else {
                    agent.name.clone()
                };
                let mut main = display_name;
                if agent.id == resolved_agent {
                    main.push_str(&format!(" [{}]", text::OPENCLAW_AGENT_ACTIVE_TAG));
                }
                let mut meta_parts = Vec::new();
                if working {
                    meta_parts.push(format!(
                        "{} ({active_runs})",
                        text::OPENCLAW_AGENT_STATE_WORKING
                    ));
                } else {
                    meta_parts.push(text::OPENCLAW_AGENT_STATE_IDLE.to_string());
                }
                if let Some(model) = agent.model.as_deref().filter(|m| !m.is_empty()) {
                    meta_parts.push(model.to_string());
                }
                rows.push(VisualRow {
                    item_index: Some(idx),
                    selected: idx == panel.selected,
                    row_style: None,
                    lead,
                    lead_style: style::openclaw_tasks_row_status(working, false),
                    main,
                    main_style: style::text(),
                    meta: meta_parts.join(" · "),
                    meta_style: style::muted(),
                });

                // 派生子 Agent 会话附着在所属 Agent 下方展示。
                for sub in openclaw.sessions.iter().filter(|s| {
                    s.spawned_by.is_some() && s.agent_id.as_deref() == Some(agent.id.as_str())
                }) {
                    let sub_title = sub
                        .label
                        .as_deref()
                        .or(sub.derived_title.as_deref())
                        .unwrap_or(sub.key.as_str());
                    let state_label = if sub.has_active_run {
                        text::OPENCLAW_AGENT_STATE_WORKING
                    } else {
                        text::OPENCLAW_AGENT_STATE_IDLE
                    };
                    rows.push(VisualRow {
                        item_index: None,
                        selected: false,
                        row_style: None,
                        lead: " ",
                        lead_style: style::muted(),
                        main: format!("└─ {} {sub_title}", text::OPENCLAW_SUBAGENT_PREFIX),
                        main_style: style::muted(),
                        meta: state_label.to_string(),
                        meta_style: style::muted(),
                    });
                }
            }
            rows
        }
    }
}

fn compute_window(rows: &[VisualRow], visible: usize) -> usize {
    if rows.len() <= visible || visible == 0 {
        return 0;
    }
    let selected_pos = rows.iter().position(|r| r.selected).unwrap_or(0);
    if selected_pos < visible {
        0
    } else {
        (selected_pos + 1).saturating_sub(visible)
    }
}

fn compute_panel_layout(
    area: Rect,
    lx: &Lx,
    openclaw: &OpenClawRuntimeState,
    config: &OpenClawSettings,
    now_ms: i64,
) -> Option<(OpenClawTaskHits, Vec<VisualRow>, usize, String, u16)> {
    let rect = panel_rect(area, lx)?;
    let SlashPanel::OpenClawTask(panel) = lx.active_editor().slash.as_ref()? else {
        return None;
    };
    let agent = resolved_agent_id(lx, openclaw, config);
    let tasks = filtered_tasks(openclaw, &agent, panel.scope);
    let jobs = filtered_jobs(openclaw, &agent, panel.scope);
    let agents = filtered_agents(openclaw, &agent, panel.scope);
    let (tabs, scope, scope_text) =
        header_layout(rect, panel, (tasks.len(), jobs.len(), agents.len()), &agent);

    let has_sep = rect.height >= 6;
    let content_y = rect.y.saturating_add(if has_sep { 3 } else { 2 });
    let footer_y = rect.bottom().saturating_sub(2);
    let visible = usize::from(footer_y.saturating_sub(content_y));
    let visual_rows = build_visual_rows(panel, openclaw, &agent, now_ms);
    let start = compute_window(&visual_rows, visible);

    let mut row_hits = Vec::new();
    for (offset, vrow) in visual_rows.iter().skip(start).take(visible).enumerate() {
        let Some(item_idx) = vrow.item_index else {
            continue;
        };
        let y = content_y.saturating_add(u16::try_from(offset).unwrap_or(0));
        row_hits.push((
            Rect::new(rect.x.saturating_add(1), y, rect.width.saturating_sub(2), 1),
            item_idx,
        ));
    }

    let hits = OpenClawTaskHits {
        panel: rect,
        tabs,
        scope,
        rows: row_hits,
    };
    Some((hits, visual_rows, start, scope_text, content_y))
}

/// 绘制 3 标签 OpenClaw `/tasks` 面板，并返回可点击命中几何。
pub(crate) fn draw_panel(
    area: Rect,
    buf: &mut Buffer,
    lx: &Lx,
    openclaw: &OpenClawRuntimeState,
    config: &OpenClawSettings,
    now_ms: i64,
) -> Option<OpenClawTaskHits> {
    let (hits, visual_rows, start, scope_text, content_y) =
        compute_panel_layout(area, lx, openclaw, config, now_ms)?;
    let SlashPanel::OpenClawTask(panel) = lx.active_editor().slash.as_ref()? else {
        return None;
    };
    let rect = hits.panel;
    clear::render_buffer(buf, rect);
    Block::bordered()
        .border_style(style::accent())
        .render(rect, buf);

    // 顶栏 Tabs 与右对齐作用域切换胶囊。
    let tasks_n = filtered_tasks(
        openclaw,
        &resolved_agent_id(lx, openclaw, config),
        panel.scope,
    )
    .len();
    let jobs_n = filtered_jobs(
        openclaw,
        &resolved_agent_id(lx, openclaw, config),
        panel.scope,
    )
    .len();
    let agents_n = filtered_agents(
        openclaw,
        &resolved_agent_id(lx, openclaw, config),
        panel.scope,
    )
    .len();
    let tab_labels = [
        format!("[{} ({tasks_n})]", text::OPENCLAW_TAB_TASKS),
        format!("[{} ({jobs_n})]", text::OPENCLAW_TAB_SCHEDULE),
        format!("[{} ({agents_n})]", text::OPENCLAW_TAB_AGENTS),
    ];
    for ((tab, tab_rect), label) in hits.tabs.iter().zip(tab_labels.iter()) {
        if tab_rect.width == 0 {
            continue;
        }
        let clipped = text::truncate_to_width(label, usize::from(tab_rect.width));
        buf.set_stringn(
            tab_rect.x,
            tab_rect.y,
            &clipped,
            usize::from(tab_rect.width),
            style::openclaw_tasks_tab(*tab == panel.active_tab),
        );
    }
    if hits.scope.width > 0 {
        let clipped = text::truncate_to_width(&scope_text, usize::from(hits.scope.width));
        buf.set_stringn(
            hits.scope.x,
            hits.scope.y,
            &clipped,
            usize::from(hits.scope.width),
            style::openclaw_tasks_scope_pill(),
        );
    }

    // 分隔线。
    if rect.height >= 6 {
        let sep_y = rect.y.saturating_add(2);
        if let Some(cell) = buf.cell_mut((rect.x, sep_y)) {
            cell.set_char('├');
            cell.set_style(style::accent());
        }
        for x in (rect.x + 1)..rect.right().saturating_sub(1) {
            if let Some(cell) = buf.cell_mut((x, sep_y)) {
                cell.set_char('─');
                cell.set_style(style::accent());
            }
        }
        if let Some(cell) = buf.cell_mut((rect.right().saturating_sub(1), sep_y)) {
            cell.set_char('┤');
            cell.set_style(style::accent());
        }
    }

    let footer_y = rect.bottom().saturating_sub(2);
    let visible = usize::from(footer_y.saturating_sub(content_y));
    let inner_x = rect.x.saturating_add(2);
    let inner_w = rect.width.saturating_sub(4);

    if visual_rows.is_empty() && visible > 0 && inner_w > 0 {
        let empty = match panel.active_tab {
            OpenClawTaskTab::Tasks => text::OPENCLAW_TASKS_EMPTY,
            OpenClawTaskTab::Schedule => text::OPENCLAW_SCHEDULE_EMPTY,
            OpenClawTaskTab::Agents => text::OPENCLAW_AGENTS_EMPTY,
        };
        let clipped = text::truncate_to_width(empty, usize::from(inner_w));
        let empty_w = u16::try_from(clipped.width()).unwrap_or(0);
        let cx = inner_x.saturating_add(inner_w.saturating_sub(empty_w) / 2);
        let cy = content_y.saturating_add(u16::try_from(visible / 2).unwrap_or(0));
        buf.set_stringn(cx, cy, &clipped, usize::from(inner_w), style::muted());
    } else if inner_w > 0 {
        for (offset, vrow) in visual_rows.iter().skip(start).take(visible).enumerate() {
            let y = content_y.saturating_add(u16::try_from(offset).unwrap_or(0));
            let row_rect = Rect::new(rect.x.saturating_add(1), y, rect.width.saturating_sub(2), 1);
            let bg_style = vrow
                .row_style
                .or_else(|| vrow.selected.then(style::overlay_selection));
            if let Some(bg) = bg_style {
                buf.set_style(row_rect, bg);
            }

            let mut x = inner_x;
            let limit = inner_x.saturating_add(inner_w);
            // 行首选中标记。
            let marker = if vrow.selected {
                text::CURRENT_ITEM_MARKER
            } else {
                " "
            };
            let marker_style = bg_style.unwrap_or_else(style::text);
            buf.set_stringn(x, y, marker, 1, marker_style);
            x = x.saturating_add(2);

            if x < limit {
                let lead_style = vrow.row_style.unwrap_or_else(|| {
                    bg_style.map_or(vrow.lead_style, |b| b.patch(vrow.lead_style))
                });
                let lead_w = u16::try_from(vrow.lead.width()).unwrap_or(1);
                buf.set_stringn(x, y, vrow.lead, usize::from(limit - x), lead_style);
                x = x.saturating_add(lead_w).saturating_add(1);
            }

            if x < limit {
                let avail = limit.saturating_sub(x);
                let main_budget = if vrow.meta.is_empty() {
                    avail
                } else {
                    avail.min(avail / 2 + 12)
                };
                let clipped_main = text::truncate_to_width(&vrow.main, usize::from(main_budget));
                let main_w = u16::try_from(clipped_main.width()).unwrap_or(0);
                let main_style = bg_style.map_or(vrow.main_style, |b| b.patch(vrow.main_style));
                buf.set_stringn(x, y, &clipped_main, usize::from(avail), main_style);
                x = x.saturating_add(main_w).saturating_add(2);
            }

            if x < limit && !vrow.meta.is_empty() {
                let avail = limit.saturating_sub(x);
                let clipped_meta = text::truncate_to_width(&vrow.meta, usize::from(avail));
                let meta_style = bg_style.map_or(vrow.meta_style, |b| b.patch(vrow.meta_style));
                buf.set_stringn(x, y, &clipped_meta, usize::from(avail), meta_style);
            }
        }
    }

    // 底栏按键提示。
    if footer_y >= content_y && inner_w > 0 {
        let footer = match panel.active_tab {
            OpenClawTaskTab::Tasks => text::OPENCLAW_TASKS_FOOTER_TASKS,
            OpenClawTaskTab::Schedule => text::OPENCLAW_TASKS_FOOTER_SCHEDULE,
            OpenClawTaskTab::Agents => text::OPENCLAW_TASKS_FOOTER_AGENTS,
        };
        let clipped = text::truncate_to_width(footer, usize::from(inner_w));
        buf.set_stringn(
            inner_x,
            footer_y,
            &clipped,
            usize::from(inner_w),
            style::muted(),
        );
    }

    Some(hits)
}

/// `/tasks` 面板鼠标点击命中测试。
#[allow(dead_code)]
pub(crate) fn panel_hit(
    area: Rect,
    lx: &Lx,
    openclaw: &OpenClawRuntimeState,
    config: &OpenClawSettings,
    now_ms: i64,
    column: u16,
    row: u16,
) -> Option<OpenClawTaskHit> {
    let (hits, _, _, _, _) = compute_panel_layout(area, lx, openclaw, config, now_ms)?;
    let pos = (column, row).into();
    for (tab, tab_rect) in hits.tabs {
        if tab_rect.contains(pos) {
            return Some(OpenClawTaskHit::Tab(tab));
        }
    }
    if hits.scope.contains(pos) {
        return Some(OpenClawTaskHit::ToggleScope);
    }
    for (row_rect, index) in hits.rows {
        if row_rect.contains(pos) {
            return Some(OpenClawTaskHit::Row(index));
        }
    }
    None
}

// ===== 顶部应用内提醒横幅（OpenClawAlert） =====

fn alert_open_label() -> String {
    format!("[ {} {} ]", text::key::ENTER, text::OPENCLAW_ALERT_OPEN)
}

fn alert_dismiss_label() -> String {
    format!("[ {} ]", text::OPENCLAW_ALERT_DISMISS_GLYPH)
}

fn alert_body_lines(body: &str, inner_w: usize) -> Vec<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() || inner_w == 0 {
        return Vec::new();
    }
    let mut lines = text::wrap(trimmed, inner_w);
    if lines.len() > 2 {
        lines.truncate(2);
        if let Some(last) = lines.last_mut() {
            let clipped = text::truncate_to_width(last, inner_w.saturating_sub(1));
            *last = format!("{clipped}…");
        }
    }
    lines
}

fn alert_layout(frame_area: Rect, alert: &OpenClawAlert) -> Option<AlertLayout> {
    if frame_area.width < 20 || frame_area.height < 3 {
        return None;
    }
    let box_w = frame_area
        .width
        .saturating_sub(4)
        .clamp(24.min(frame_area.width), 76.min(frame_area.width));
    let box_x = frame_area
        .x
        .saturating_add(frame_area.width.saturating_sub(box_w) / 2);
    let box_y = if frame_area.height >= 6 {
        frame_area.y.saturating_add(1)
    } else {
        frame_area.y
    };
    let inner_w = usize::from(box_w.saturating_sub(4));
    let body_lines = alert_body_lines(&alert.body, inner_w);
    let max_h = frame_area.bottom().saturating_sub(box_y);
    let ideal_h = 3u16.saturating_add(u16::try_from(body_lines.len()).unwrap_or(0));
    let box_h = ideal_h.min(max_h);
    if box_h < 3 {
        return None;
    }
    let box_rect = Rect::new(box_x, box_y, box_w, box_h);

    let header_y = box_y.saturating_add(1);
    let inner_right = box_rect.right().saturating_sub(2);
    let dismiss_label = alert_dismiss_label();
    let open_label = alert_open_label();
    let dismiss_w = u16::try_from(dismiss_label.width()).unwrap_or(5);
    let open_w = u16::try_from(open_label.width()).unwrap_or(10);

    let dismiss_x = inner_right.saturating_sub(dismiss_w);
    let open_x = dismiss_x.saturating_sub(1).saturating_sub(open_w);
    let dismiss_button = Rect::new(dismiss_x, header_y, dismiss_w, 1);
    let open_button = if open_x >= box_rect.x.saturating_add(2) {
        Rect::new(open_x, header_y, open_w, 1)
    } else {
        Rect::default()
    };

    Some(AlertLayout {
        box_rect,
        open_button,
        dismiss_button,
        body_rows: usize::from(box_h.saturating_sub(3)),
    })
}

/// 返回顶部应用内提醒横幅的外框矩形（供 hover 检测与点击防穿透）。
#[allow(dead_code)]
pub fn openclaw_alert_rect(frame_area: Rect, state: &AppState) -> Option<Rect> {
    let alert = state.openclaw_alert.as_ref()?;
    alert_layout(frame_area, alert).map(|lay| lay.box_rect)
}

/// 顶部应用内提醒横幅鼠标按钮命中测试。
#[allow(dead_code)]
pub fn openclaw_alert_hit(
    frame_area: Rect,
    state: &AppState,
    col: u16,
    row: u16,
) -> Option<OpenClawAlertAction> {
    let alert = state.openclaw_alert.as_ref()?;
    let lay = alert_layout(frame_area, alert)?;
    let pos = (col, row).into();
    if lay.open_button.width > 0 && lay.open_button.contains(pos) {
        return Some(OpenClawAlertAction::Open);
    }
    if lay.dismiss_button.width > 0 && lay.dismiss_button.contains(pos) {
        return Some(OpenClawAlertAction::Dismiss);
    }
    None
}

/// 绘制全屏顶部应用内提醒横幅（跨 Native / Web / Terminal / Automation 所有界面可见）。
pub fn draw_alert_banner(frame_area: Rect, buf: &mut Buffer, state: &AppState) -> Option<Rect> {
    let alert = state.openclaw_alert.as_ref()?;
    let lay = alert_layout(frame_area, alert)?;
    clear::render_buffer(buf, lay.box_rect);
    Block::bordered()
        .border_style(style::openclaw_alert_border())
        .render(lay.box_rect, buf);

    let header_y = lay.box_rect.y.saturating_add(1);
    let title_x = lay.box_rect.x.saturating_add(2);
    let title_limit = if lay.open_button.width > 0 {
        lay.open_button.x.saturating_sub(1)
    } else {
        lay.dismiss_button.x.saturating_sub(1)
    };
    let title_avail = usize::from(title_limit.saturating_sub(title_x));
    if title_avail > 0 {
        let title_text = format!("{} {}", text::OPENCLAW_ALERT_ICON, alert.title);
        let clipped = text::truncate_to_width(&title_text, title_avail);
        buf.set_stringn(
            title_x,
            header_y,
            &clipped,
            title_avail,
            style::openclaw_alert_title(),
        );
    }

    if lay.open_button.width > 0 {
        let open_label = alert_open_label();
        buf.set_stringn(
            lay.open_button.x,
            lay.open_button.y,
            &open_label,
            usize::from(lay.open_button.width),
            style::openclaw_alert_button_primary(),
        );
    }
    if lay.dismiss_button.width > 0 {
        let dismiss_label = alert_dismiss_label();
        buf.set_stringn(
            lay.dismiss_button.x,
            lay.dismiss_button.y,
            &dismiss_label,
            usize::from(lay.dismiss_button.width),
            style::openclaw_alert_button_secondary(),
        );
    }

    let inner_w = usize::from(lay.box_rect.width.saturating_sub(4));
    for (idx, line) in alert_body_lines(&alert.body, inner_w)
        .into_iter()
        .take(lay.body_rows)
        .enumerate()
    {
        let y = header_y
            .saturating_add(1)
            .saturating_add(u16::try_from(idx).unwrap_or(0));
        let clipped = clip_str(&line, inner_w);
        buf.set_stringn(title_x, y, &clipped, inner_w, style::openclaw_alert_body());
    }

    Some(lay.box_rect)
}

fn clip_str(s: &str, max_width: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for ch in s.chars() {
        let w = ch.width().unwrap_or(0);
        if used.saturating_add(w) > max_width {
            break;
        }
        out.push(ch);
        used = used.saturating_add(w);
    }
    out
}

#[cfg(test)]
mod tests;
