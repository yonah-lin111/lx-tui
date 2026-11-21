//! OpenClaw 3 标签管控居中模态（Tasks / Schedule / Agents）：
//! 几何计算、精确命中测试与纯只读渲染。
//!
//! 视觉遵循 `docs/standards/tui-design-requirements.md`（与 Notice 模态一致）：
//! 底层 `DIM` 压暗、`clear::render_buffer` 清底、直角 `style::accent()` 边框、
//! 顶栏标签与作用域胶囊 + 1 行呼吸区、右侧仅绘制 `▐` 滑块、底栏单行快捷键提示。
//! 滚动机制对齐 `@` 命令面板 `PanelWindow`：滚轮/滚动条仅移动 `viewport` 不拖动选中项，
//! 悬停仅轻高亮不滚动视口，键盘移动清空 `viewport` 跟随选中项。

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::Block;
use unicode_width::UnicodeWidthStr;

use crate::app::overlay::openclaw_tasks::OpenClawTasksDialog;
use crate::app::state::openclaw::is_active_task_status;
use crate::app::state::{AppState, OpenClawTaskScope, OpenClawTaskTab};
use crate::openclaw::{OpenClawAgentInfo, OpenClawCronJob, OpenClawTaskRow};
use crate::ui::widgets;
use crate::ui::{style, text};

/// OpenClaw 管控模态鼠标命中结果。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TasksModalHit {
    /// 点击在模态外（关闭模态）。
    Outside,
    /// 点击在模态内空白、边框或不可点子行（保持打开）。
    InsideBlank,
    /// 点击顶栏标签页。
    Tab(OpenClawTaskTab),
    /// 点击右上角作用域切换胶囊。
    ToggleScope,
    /// 点击可见列表条目行（携带过滤后的条目索引）。
    Row(usize),
    /// 点击右侧滚动条槽位（按相对比例 `0.0..=1.0` 定位视口）。
    ScrollbarTrack { ratio: f32 },
}

/// 单帧布局几何快照（渲染、点击、悬停、滚轮共用唯一真源）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TasksModalLayout {
    pub area: Rect,
    pub list_area: Rect,
    pub content_area: Rect,
    pub tabs: [(OpenClawTaskTab, Rect); 3],
    pub scope: Rect,
    pub rows: Vec<(Rect, usize)>,
    pub total_rows: usize,
    pub visible_rows: usize,
    pub start: usize,
    pub max_scroll: usize,
    pub scrollbar: Option<widgets::scrollbar::ScrollbarLayout>,
}

#[derive(Clone)]
struct VisualRow {
    item_index: Option<usize>,
    selected: bool,
    hovered: bool,
    row_style: Option<Style>,
    lead: &'static str,
    lead_style: Style,
    main: String,
    main_style: Style,
    meta: String,
    meta_style: Style,
}

/// 计算大尺寸居中管控模态外框矩形；屏幕过小（`< 32×10`）返回 `None`。
pub fn tasks_modal_rect(screen: Rect) -> Option<Rect> {
    if screen.width < 32 || screen.height < 10 {
        return None;
    }
    let max_w = screen.width.saturating_sub(4);
    let max_h = screen.height.saturating_sub(4);
    let w = (u32::from(screen.width) * 85 / 100)
        .clamp(64, 112)
        .min(u32::from(max_w)) as u16;
    let h = (u32::from(screen.height) * 75 / 100)
        .clamp(16, 36)
        .min(u32::from(max_h)) as u16;
    let x = screen.x.saturating_add(screen.width.saturating_sub(w) / 2);
    let y = screen.y.saturating_add(screen.height.saturating_sub(h) / 2);
    Some(Rect::new(x, y, w, h))
}

fn resolved_target(state: &AppState, dialog: &OpenClawTasksDialog) -> (String, String) {
    let gw = state
        .pane_anywhere(dialog.source_pane)
        .map(|p| p.lx.openclaw.selected_gateway.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| state.openclaw.default_gateway_id(&state.openclaw_config));
    let agent = state
        .pane_anywhere(dialog.source_pane)
        .map(|p| p.lx.openclaw.selected_agent.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            state
                .openclaw
                .default_agent_id_for(&gw, &state.openclaw_config)
        });
    (gw, agent)
}

fn filtered_tasks<'a>(
    state: &'a AppState,
    gateway_id: &str,
    agent: &str,
    scope: OpenClawTaskScope,
) -> Vec<(&'a str, &'a OpenClawTaskRow)> {
    state
        .openclaw
        .scoped_tasks(&state.openclaw_config, scope, gateway_id, agent)
}

fn filtered_jobs<'a>(
    state: &'a AppState,
    gateway_id: &str,
    agent: &str,
    scope: OpenClawTaskScope,
) -> Vec<(&'a str, &'a OpenClawCronJob)> {
    state
        .openclaw
        .scoped_cron_jobs(&state.openclaw_config, scope, gateway_id, agent)
}

fn filtered_agents<'a>(
    state: &'a AppState,
    gateway_id: &str,
    agent: &str,
    scope: OpenClawTaskScope,
) -> Vec<(&'a str, &'a OpenClawAgentInfo)> {
    state
        .openclaw
        .scoped_agents(&state.openclaw_config, scope, gateway_id, agent)
}

/// 标签之间的固定间隔列数。
const TAB_GAP: u16 = 2;

fn header_layout(
    area: Rect,
    dialog: &OpenClawTasksDialog,
    counts: (usize, usize, usize),
    state: &AppState,
    gateway_id: &str,
    agent: &str,
) -> ([(OpenClawTaskTab, Rect); 3], Rect, String, [String; 3]) {
    let header_y = area.y.saturating_add(2);
    let inner_left = area.x.saturating_add(2);
    let inner_right = area.right().saturating_sub(2);
    let available_w = inner_right.saturating_sub(inner_left);

    let multi_host = state
        .openclaw
        .is_multi_host(&state.openclaw_config, gateway_id);
    let scope_text = match dialog.scope {
        OpenClawTaskScope::CurrentAgent if multi_host => {
            let host = state
                .openclaw
                .gateway_name_for(gateway_id, &state.openclaw_config);
            format!(
                "[{}]",
                text::openclaw_current_host_agent_scope(&host, agent)
            )
        }
        OpenClawTaskScope::CurrentAgent => {
            format!("[{}]", text::openclaw_current_agent_scope(agent))
        }
        OpenClawTaskScope::All if multi_host => format!("[{}]", text::OPENCLAW_SCOPE_ALL_HOSTS),
        OpenClawTaskScope::All => format!("[{}]", text::OPENCLAW_SCOPE_ALL),
    };
    let scope_w = u16::try_from(scope_text.width()).unwrap_or(u16::MAX);

    let full_labels = [
        format!("[{} ({})]", text::OPENCLAW_TAB_TASKS, counts.0),
        format!("[{} ({})]", text::OPENCLAW_TAB_SCHEDULE, counts.1),
        format!("[{} ({})]", text::OPENCLAW_TAB_AGENTS, counts.2),
    ];
    let compact_labels = [
        format!("[{}]", text::OPENCLAW_TAB_TASKS),
        format!("[{}]", text::OPENCLAW_TAB_SCHEDULE),
        format!("[{}]", text::OPENCLAW_TAB_AGENTS),
    ];
    let tabs_w = |labels: &[String; 3]| -> u16 {
        labels
            .iter()
            .fold(0u16, |acc, label| {
                acc.saturating_add(u16::try_from(label.width()).unwrap_or(u16::MAX))
            })
            .saturating_add(TAB_GAP * 2)
    };

    // 窄宽降级顺序：完整标签 + 作用域 → 完整标签（省略作用域）→ 紧凑标签 + 作用域
    // → 紧凑标签（省略作用域）；作用域胶囊是可选项，永远优先为标签让位。
    let full_w = tabs_w(&full_labels);
    let compact_w = tabs_w(&compact_labels);
    let (labels, scope_rect) = if available_w >= full_w.saturating_add(1).saturating_add(scope_w) {
        let x = inner_right.saturating_sub(scope_w);
        (full_labels, Rect::new(x, header_y, scope_w, 1))
    } else if available_w >= full_w {
        (full_labels, Rect::default())
    } else if available_w >= compact_w.saturating_add(1).saturating_add(scope_w) {
        let x = inner_right.saturating_sub(scope_w);
        (compact_labels, Rect::new(x, header_y, scope_w, 1))
    } else {
        (compact_labels, Rect::default())
    };

    let tabs_limit = if scope_rect.width > 0 {
        scope_rect.x.saturating_sub(1).max(inner_left)
    } else {
        inner_right
    };
    let tabs = layout_tab_rects(&labels, dialog.active_tab, inner_left, tabs_limit, header_y);
    (tabs, scope_rect, scope_text, labels)
}

/// 在 `left..limit` 内按顺序排布三个标签：激活标签永远优先占满自身宽度，
/// 其余标签按剩余列截断（0 宽标签直接跳过），确保窄宽下激活项不会被挤没。
fn layout_tab_rects(
    labels: &[String; 3],
    active: OpenClawTaskTab,
    left: u16,
    limit: u16,
    y: u16,
) -> [(OpenClawTaskTab, Rect); 3] {
    let tabs = [
        OpenClawTaskTab::Tasks,
        OpenClawTaskTab::Schedule,
        OpenClawTaskTab::Agents,
    ];
    let mut rects = [
        (OpenClawTaskTab::Tasks, Rect::default()),
        (OpenClawTaskTab::Schedule, Rect::default()),
        (OpenClawTaskTab::Agents, Rect::default()),
    ];
    let avail = usize::from(limit.saturating_sub(left));
    if avail == 0 {
        return rects;
    }
    let desired: [usize; 3] = std::array::from_fn(|idx| labels[idx].width());
    let gaps = usize::from(TAB_GAP) * (tabs.len() - 1);
    let mut widths = desired;
    if desired.iter().sum::<usize>().saturating_add(gaps) > avail {
        let active_idx = tabs
            .iter()
            .position(|tab| *tab == active)
            .unwrap_or_default();
        widths = [0; 3];
        widths[active_idx] = desired[active_idx].min(avail);
        let mut budget = avail
            .saturating_sub(widths[active_idx])
            .saturating_sub(gaps);
        for (idx, desired_w) in desired.iter().enumerate() {
            if idx == active_idx {
                continue;
            }
            widths[idx] = (*desired_w).min(budget);
            budget = budget.saturating_sub(widths[idx]);
        }
    }
    let mut x = left;
    for (idx, width) in widths.iter().enumerate() {
        if *width == 0 {
            continue;
        }
        let rect_w = u16::try_from(*width).unwrap_or(u16::MAX).min(avail as u16);
        rects[idx] = (tabs[idx], Rect::new(x, y, rect_w, 1));
        x = x.saturating_add(rect_w).saturating_add(TAB_GAP);
    }
    rects
}

fn format_task_meta(task: &OpenClawTaskRow, active: bool, now_ms: i64) -> String {
    let mut meta_parts = Vec::new();
    if active {
        if let Some(started) = task.started_at_ms {
            meta_parts.push(text::format_duration_seconds(
                now_ms.saturating_sub(started),
            ));
        }
        if let Some(progress) = task.progress.as_deref().filter(|s| !s.trim().is_empty()) {
            meta_parts.push(progress.trim().to_string());
        } else if let Some(summary) = task.summary.as_deref().filter(|s| !s.trim().is_empty()) {
            meta_parts.push(summary.trim().to_string());
        } else {
            meta_parts.push(task.status.clone());
        }
    } else {
        if let Some(ts) = task.updated_at_ms.or(task.started_at_ms) {
            meta_parts.push(super::openclaw_notice::format_relative_time_ms(ts, now_ms));
        }
        if let (Some(started), Some(ended)) = (task.started_at_ms, task.updated_at_ms) {
            let dur = ended.saturating_sub(started);
            if dur >= 1_000 {
                meta_parts.push(text::format_duration_seconds(dur));
            }
        }
        if let Some(summary) = task.summary.as_deref().filter(|s| !s.trim().is_empty()) {
            meta_parts.push(summary.trim().to_string());
        } else {
            meta_parts.push(task.status.clone());
        }
    }
    meta_parts.join(" · ")
}

fn build_visual_rows(
    dialog: &OpenClawTasksDialog,
    state: &AppState,
    gateway_id: &str,
    resolved_agent: &str,
    now_ms: i64,
) -> Vec<VisualRow> {
    let openclaw = &state.openclaw;
    let config = &state.openclaw_config;
    let multi_host = openclaw.is_multi_host(config, gateway_id);
    match dialog.active_tab {
        OpenClawTaskTab::Tasks => {
            let tasks = filtered_tasks(state, gateway_id, resolved_agent, dialog.scope);
            let mut rows = Vec::with_capacity(tasks.len());
            for (idx, (gw_id, task)) in tasks.iter().enumerate() {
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
                if dialog.scope == OpenClawTaskScope::All {
                    let host_name = openclaw.gateway_name_for(gw_id, config);
                    match (multi_host, task.agent_id.as_deref()) {
                        (true, Some(aid)) => main.push_str(&format!(" [{host_name}/{aid}]")),
                        (true, None) => main.push_str(&format!(" [{host_name}]")),
                        (false, Some(aid)) => main.push_str(&format!(" [{aid}]")),
                        (false, None) => {}
                    }
                }
                rows.push(VisualRow {
                    item_index: Some(idx),
                    selected: idx == dialog.selected,
                    hovered: dialog.hovered_row == Some(idx),
                    row_style: None,
                    lead,
                    lead_style: style::openclaw_tasks_row_status(active, failed),
                    main,
                    main_style: style::text(),
                    meta: format_task_meta(task, active, now_ms),
                    meta_style: style::muted(),
                });
            }
            rows
        }
        OpenClawTaskTab::Schedule => {
            let jobs = filtered_jobs(state, gateway_id, resolved_agent, dialog.scope);
            let mut rows = Vec::with_capacity(jobs.len());
            for (idx, (gw_id, job)) in jobs.iter().enumerate() {
                let host_name = openclaw.gateway_name_for(gw_id, config);
                let display_name = if multi_host && dialog.scope == OpenClawTaskScope::All {
                    format!("{} [{host_name}]", job.name)
                } else {
                    job.name.clone()
                };
                let confirming = dialog.confirm_delete_cron_id.as_deref() == Some(job.id.as_str());
                if confirming {
                    rows.push(VisualRow {
                        item_index: Some(idx),
                        selected: idx == dialog.selected,
                        hovered: dialog.hovered_row == Some(idx),
                        row_style: Some(style::menu_confirm()),
                        lead: text::OPENCLAW_TASK_FAILED_MARK,
                        lead_style: style::menu_confirm(),
                        main: display_name,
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
                        selected: idx == dialog.selected,
                        hovered: dialog.hovered_row == Some(idx),
                        row_style: None,
                        lead,
                        lead_style: style::openclaw_tasks_row_status(job.enabled, false),
                        main: display_name,
                        main_style: style::text(),
                        meta: meta_parts.join(" · "),
                        meta_style: style::muted(),
                    });
                }

                if dialog.expanded_cron_job_id.as_deref() == Some(job.id.as_str()) {
                    let runs = openclaw
                        .gateway(gw_id)
                        .and_then(|gw| gw.cron_runs.get(&job.id))
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    if runs.is_empty() {
                        rows.push(VisualRow {
                            item_index: None,
                            selected: false,
                            hovered: false,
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
                                hovered: false,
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
            let agents = filtered_agents(state, gateway_id, resolved_agent, dialog.scope);
            let mut rows = Vec::with_capacity(agents.len());
            for (idx, (gw_id, agent)) in agents.iter().enumerate() {
                let sessions = openclaw
                    .gateway(gw_id)
                    .map(|gw| gw.sessions.as_slice())
                    .unwrap_or(&[]);
                let active_runs: usize = sessions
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
                if multi_host && dialog.scope == OpenClawTaskScope::All {
                    let host_name = openclaw.gateway_name_for(gw_id, config);
                    main.push_str(&format!(" [{host_name}]"));
                }
                if *gw_id == gateway_id && agent.id == resolved_agent {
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
                    selected: idx == dialog.selected,
                    hovered: dialog.hovered_row == Some(idx),
                    row_style: None,
                    lead,
                    lead_style: style::openclaw_tasks_row_status(working, false),
                    main,
                    main_style: style::text(),
                    meta: meta_parts.join(" · "),
                    meta_style: style::muted(),
                });

                for sub in sessions.iter().filter(|s| {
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
                        hovered: false,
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

/// 对齐 `@` 命令面板 `PanelWindow` 的视口起点计算：
/// - 存在显式 `viewport`（滚轮/滚动条/点击）时严格按 `viewport` 渲染（高亮可滚出视口）；
/// - 否则以当前选中项（含紧随其后的附属子行）为窗口锚点做最小跟随。
fn compute_window_start(rows: &[VisualRow], visible: usize, viewport: Option<usize>) -> usize {
    let total = rows.len();
    if visible == 0 || total <= visible {
        return 0;
    }
    let max_scroll = total.saturating_sub(visible);
    if let Some(start) = viewport {
        return start.min(max_scroll);
    }
    let sel_start = rows.iter().position(|r| r.selected).unwrap_or(0);
    let mut sel_end = sel_start;
    while sel_end + 1 < total && rows[sel_end + 1].item_index.is_none() {
        sel_end += 1;
    }
    let anchor = sel_end.min(sel_start.saturating_add(visible.saturating_sub(1)));
    if anchor < visible {
        0
    } else {
        (anchor + 1).saturating_sub(visible).min(max_scroll)
    }
}

struct TasksModalRenderData {
    layout: TasksModalLayout,
    visual_rows: Vec<VisualRow>,
    tab_labels: [String; 3],
    scope_text: String,
    footer_y: u16,
}

fn compute_internal(
    screen: Rect,
    state: &AppState,
    dialog: &OpenClawTasksDialog,
    now_ms: i64,
) -> Option<TasksModalRenderData> {
    let area = tasks_modal_rect(screen)?;
    // 顶边框(1) + 粗体标题(1) + 标签行(1) + 呼吸行(1) 之下的内容区，底边框归内框末端。
    let inner = Rect::new(
        area.x.saturating_add(1),
        area.y.saturating_add(4),
        area.width.saturating_sub(2),
        area.height.saturating_sub(5),
    );
    if inner.width == 0 || inner.height == 0 {
        return None;
    }

    let footer_reserved = if inner.height >= 4 { 2 } else { 1 };
    let list_h = inner.height.saturating_sub(footer_reserved);
    let list_area = Rect::new(inner.x, inner.y, inner.width, list_h);
    let content_area = Rect::new(
        list_area.x,
        list_area.y,
        list_area.width.saturating_sub(1),
        list_area.height,
    );
    let footer_y = inner.bottom().saturating_sub(1);

    let (gateway_id, agent) = resolved_target(state, dialog);
    let counts = (
        filtered_tasks(state, &gateway_id, &agent, dialog.scope).len(),
        filtered_jobs(state, &gateway_id, &agent, dialog.scope).len(),
        filtered_agents(state, &gateway_id, &agent, dialog.scope).len(),
    );
    let (tabs, scope_rect, scope_text, tab_labels) =
        header_layout(area, dialog, counts, state, &gateway_id, &agent);
    let visual_rows = build_visual_rows(dialog, state, &gateway_id, &agent, now_ms);

    let visible_rows = usize::from(list_area.height);
    let total_rows = visual_rows.len();
    let max_scroll = total_rows.saturating_sub(visible_rows);
    let start = compute_window_start(&visual_rows, visible_rows, dialog.viewport);
    let scrollbar = if visible_rows > 0 && total_rows > visible_rows {
        widgets::scrollbar::layout(list_area, total_rows, visible_rows, start)
    } else {
        None
    };

    let mut row_hits = Vec::new();
    for (offset, row) in visual_rows
        .iter()
        .skip(start)
        .take(visible_rows)
        .enumerate()
    {
        let y = list_area.y.saturating_add(offset as u16);
        if let Some(index) = row.item_index {
            row_hits.push((Rect::new(content_area.x, y, content_area.width, 1), index));
        }
    }

    let layout = TasksModalLayout {
        area,
        list_area,
        content_area,
        tabs,
        scope: scope_rect,
        rows: row_hits,
        total_rows,
        visible_rows,
        start,
        max_scroll,
        scrollbar,
    };
    Some(TasksModalRenderData {
        layout,
        visual_rows,
        tab_labels,
        scope_text,
        footer_y,
    })
}

/// 纯函数计算 OpenClaw 管控模态的完整几何布局。
pub fn compute_tasks_layout(
    screen: Rect,
    state: &AppState,
    dialog: &OpenClawTasksDialog,
    now_ms: i64,
) -> Option<TasksModalLayout> {
    compute_internal(screen, state, dialog, now_ms).map(|data| data.layout)
}

/// 精确坐标命中测试（与渲染共用 `compute_internal` 唯一几何真源）。
pub fn tasks_hit_at(
    screen: Rect,
    state: &AppState,
    dialog: &OpenClawTasksDialog,
    now_ms: i64,
    col: u16,
    row: u16,
) -> TasksModalHit {
    let Some(layout) = compute_tasks_layout(screen, state, dialog, now_ms) else {
        return TasksModalHit::Outside;
    };
    let pos = (col, row).into();
    if !layout.area.contains(pos) {
        return TasksModalHit::Outside;
    }
    for (tab, rect) in layout.tabs {
        if rect.width > 0 && rect.contains(pos) {
            return TasksModalHit::Tab(tab);
        }
    }
    if layout.scope.width > 0 && layout.scope.contains(pos) {
        return TasksModalHit::ToggleScope;
    }
    if let Some(bar) = layout.scrollbar
        && bar.track.contains(pos)
    {
        let track_h = usize::from(bar.track.height);
        let rel = usize::from(row.saturating_sub(bar.track.y));
        let ratio = if track_h <= 1 {
            0.0
        } else {
            (rel as f32 / (track_h - 1) as f32).clamp(0.0, 1.0)
        };
        return TasksModalHit::ScrollbarTrack { ratio };
    }
    for (rect, index) in &layout.rows {
        if rect.contains(pos) {
            return TasksModalHit::Row(*index);
        }
    }
    TasksModalHit::InsideBlank
}

/// 渲染大尺寸居中 OpenClaw 3 标签管控模态。
pub fn render_openclaw_tasks(
    frame: &mut Frame<'_>,
    screen: Rect,
    state: &AppState,
    dialog: &OpenClawTasksDialog,
    now_ms: i64,
) {
    let Some(TasksModalRenderData {
        layout,
        visual_rows,
        tab_labels,
        scope_text,
        footer_y,
    }) = compute_internal(screen, state, dialog, now_ms)
    else {
        super::openclaw_notice::render_modal_too_small(frame, screen);
        return;
    };

    widgets::modal::dim_background(frame, screen);
    widgets::clear::render_buffer(frame.buffer_mut(), layout.area);
    frame.render_widget(Block::bordered().border_style(style::accent()), layout.area);

    let buf = frame.buffer_mut();

    // 顶边框内首行粗体标题，次行为 3 标签 + 右侧作用域胶囊。
    let title_avail = usize::from(layout.area.width.saturating_sub(4));
    if title_avail > 0 {
        let title = text::truncate_to_width(text::OPENCLAW_TASKS_PANEL_TITLE, title_avail);
        buf.set_stringn(
            layout.area.x.saturating_add(2),
            layout.area.y.saturating_add(1),
            &title,
            title_avail,
            style::strong(),
        );
    }
    for ((tab, rect), label) in layout.tabs.iter().zip(tab_labels.iter()) {
        if rect.width == 0 {
            continue;
        }
        let tab_style = if *tab == dialog.active_tab {
            style::openclaw_tasks_tab(true)
        } else if dialog.hovered_tab == Some(*tab) {
            style::openclaw_tasks_row_hover().patch(style::text())
        } else {
            style::openclaw_tasks_tab(false)
        };
        let clipped = text::truncate_to_width(label, usize::from(rect.width));
        buf.set_stringn(rect.x, rect.y, &clipped, usize::from(rect.width), tab_style);
    }
    if layout.scope.width > 0 {
        let scope_style = if dialog.hovered_scope {
            style::openclaw_tasks_row_hover().patch(style::openclaw_tasks_scope_pill())
        } else {
            style::openclaw_tasks_scope_pill()
        };
        let clipped = text::truncate_to_width(&scope_text, usize::from(layout.scope.width));
        buf.set_stringn(
            layout.scope.x,
            layout.scope.y,
            &clipped,
            usize::from(layout.scope.width),
            scope_style,
        );
    }

    // 列表区域
    if visual_rows.is_empty() {
        let empty = match dialog.active_tab {
            OpenClawTaskTab::Tasks => text::OPENCLAW_TASKS_EMPTY,
            OpenClawTaskTab::Schedule => text::OPENCLAW_SCHEDULE_EMPTY,
            OpenClawTaskTab::Agents => text::OPENCLAW_AGENTS_EMPTY,
        };
        if layout.content_area.width > 0 && layout.content_area.height > 0 {
            let clipped = text::truncate_to_width(empty, usize::from(layout.content_area.width));
            let text_w = u16::try_from(clipped.width()).unwrap_or(0);
            let x = layout
                .content_area
                .x
                .saturating_add(layout.content_area.width.saturating_sub(text_w) / 2);
            let y = layout
                .content_area
                .y
                .saturating_add(layout.content_area.height.saturating_sub(1) / 2);
            buf.set_stringn(
                x,
                y,
                &clipped,
                usize::from(layout.content_area.width),
                style::muted(),
            );
        }
    } else {
        for (offset, row) in visual_rows
            .iter()
            .skip(layout.start)
            .take(layout.visible_rows)
            .enumerate()
        {
            let y = layout.content_area.y.saturating_add(offset as u16);
            let row_rect = Rect::new(layout.content_area.x, y, layout.content_area.width, 1);
            let row_bg = if let Some(forced) = row.row_style {
                Some(forced)
            } else if row.selected {
                Some(style::overlay_selection())
            } else if row.hovered {
                Some(style::openclaw_tasks_row_hover())
            } else {
                None
            };
            if let Some(bg) = row_bg {
                buf.set_style(row_rect, bg);
            }
            let bg_patch = row_bg.unwrap_or_default();
            let mut x = row_rect.x.saturating_add(1);
            let limit = row_rect.right().saturating_sub(1);

            let marker = if row.selected {
                format!("{} ", text::AGENT_SELECTED_MARKER)
            } else {
                "  ".to_string()
            };
            let marker_style = if row.selected {
                bg_patch.patch(style::text())
            } else {
                bg_patch.patch(style::muted())
            };
            let marker_w = u16::try_from(marker.width()).unwrap_or(2);
            if x < limit {
                let avail = usize::from(limit.saturating_sub(x));
                buf.set_stringn(x, y, &marker, avail, marker_style);
                x = x.saturating_add(marker_w);
            }

            if x < limit {
                let lead_text = format!("{} ", row.lead);
                let avail = usize::from(limit.saturating_sub(x));
                let lead_style = if row.row_style.is_some() {
                    row.lead_style
                } else {
                    bg_patch.patch(row.lead_style)
                };
                buf.set_stringn(x, y, &lead_text, avail, lead_style);
                x = x.saturating_add(u16::try_from(lead_text.width()).unwrap_or(2));
            }

            if x < limit {
                let avail = usize::from(limit.saturating_sub(x));
                let main_text = text::truncate_to_width(&row.main, avail);
                let main_style = if row.row_style.is_some() {
                    row.main_style
                } else if row.selected {
                    bg_patch.patch(style::overlay_selection())
                } else {
                    bg_patch.patch(row.main_style)
                };
                buf.set_stringn(x, y, &main_text, avail, main_style);
                x = x.saturating_add(u16::try_from(main_text.width()).unwrap_or(0));
            }

            if !row.meta.is_empty() && x.saturating_add(2) < limit {
                x = x.saturating_add(2);
                let avail = usize::from(limit.saturating_sub(x));
                let meta_text = text::truncate_to_width(&row.meta, avail);
                let meta_style = if row.row_style.is_some() {
                    row.meta_style
                } else {
                    bg_patch.patch(row.meta_style)
                };
                buf.set_stringn(x, y, &meta_text, avail, meta_style);
            }
        }
    }

    // 右侧滚动条（仅渲染 `▐` 滑块）
    if let Some(bar) = layout.scrollbar {
        widgets::scrollbar::render(frame, &bar);
    }

    // 底栏快捷键提示：左侧动作提示占用剩余空间并截断，右侧动态 Esc 提示固定右对齐。
    let left_hint = match dialog.active_tab {
        OpenClawTaskTab::Tasks => text::OPENCLAW_TASKS_FOOTER_TASKS,
        OpenClawTaskTab::Schedule => text::OPENCLAW_TASKS_FOOTER_SCHEDULE,
        OpenClawTaskTab::Agents => text::OPENCLAW_TASKS_FOOTER_AGENTS,
    };
    let esc_hint = if dialog.confirm_delete_cron_id.is_some() {
        text::OPENCLAW_TASKS_ESC_CANCEL
    } else if dialog.expanded_cron_job_id.is_some() {
        text::OPENCLAW_TASKS_ESC_COLLAPSE
    } else {
        text::OPENCLAW_TASKS_ESC_CLOSE
    };
    let footer_left = layout.area.x.saturating_add(2);
    let footer_right = layout.area.right().saturating_sub(2);
    let footer_w = footer_right.saturating_sub(footer_left);
    if footer_w > 0 && footer_y < layout.area.bottom().saturating_sub(1) {
        let esc_w = u16::try_from(esc_hint.width())
            .unwrap_or(u16::MAX)
            .min(footer_w);
        let esc_x = footer_right.saturating_sub(esc_w);
        // Esc 提示左侧保留 2 列间隔；左侧提示只在剩余空间内按分段截断。
        let left_limit = esc_x.saturating_sub(footer_left).saturating_sub(2);
        if left_limit > 0 {
            let clipped = fit_hint_segments(left_hint, usize::from(left_limit));
            frame.buffer_mut().set_stringn(
                footer_left,
                footer_y,
                &clipped,
                usize::from(left_limit),
                style::muted(),
            );
        }
        let esc_clipped = text::truncate_to_width(esc_hint, usize::from(esc_w));
        frame.buffer_mut().set_stringn(
            esc_x,
            footer_y,
            &esc_clipped,
            usize::from(esc_w),
            style::muted(),
        );
    }
}

/// 按 ` · ` 分段截断快捷键提示，避免把单个说明切成半个词。
fn fit_hint_segments(hint: &str, max: usize) -> String {
    if hint.width() <= max {
        return hint.to_string();
    }
    let mut out = String::new();
    for segment in hint.split(" · ") {
        let candidate = if out.is_empty() {
            segment.to_string()
        } else {
            format!("{out} · {segment}")
        };
        if candidate.width() > max {
            break;
        }
        out = candidate;
    }
    if out.is_empty() {
        text::truncate_to_width(hint, max)
    } else {
        out
    }
}

#[cfg(test)]
mod tests;
