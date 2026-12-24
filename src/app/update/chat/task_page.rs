//! 后台任务页（Task page）的交互与纯状态更新。
//!
//! 在所在窗格内整页显示，并请求事件层回投进程列表。
//! 页面挂在 `Lx::task` 上而非浮层：`pane.lx` 的会话、消息、草稿、滚动全部原样保留，
//! `Esc` 返回即回到离开时的 lx 页。

use crate::app::state::AppState;
use crate::tiling::PaneId;

/// 打开**后台任务页**：在所在窗格内整页显示，并请求事件层回投进程列表。
///
/// 与 `/resume` 同款数据流：`app/` 不持有进程句柄，先建页面骨架、再发效应。
/// 页面挂在 `Lx::task` 上而非浮层：`pane.lx` 的会话、消息、草稿、滚动全部原样
/// 保留，`Esc` 返回即回到离开时的 lx 页——打开它不会清理任何 lx 页状态。
/// 打开后台任务面板（`↓` 落空时进入）；返回是否打开。
///
/// **没有绑定会话时拒绝打开**：面板列的是「本会话的后台进程」，而进程运行实例挂在
/// 会话上（`ChatStreams::runtimes`）。未绑定会话的空白草稿既没有可列的进程，也
/// 发不出有效的 `ListSessionProcesses`——开了只会显示一个永远空着的列表，
/// 让人误以为"后台什么都没跑"。此时直接返回 false，按键不产生任何副作用。
pub fn open_task_page(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    // 未绑定会话或非本地对话入口（AI Web / OpenClaw）：不打开、不发效应。
    if target.lx.chat.session_id.is_none() || !target.lx.entry.uses_local_chat() {
        return false;
    }
    // 已在面板上：再次进入只刷新列表，不重置 tab 与高亮。
    let freshly_opened = target.lx.task.is_none();
    if freshly_opened {
        target.lx.task = Some(crate::app::state::TaskPage::default());
        // 面板打开期间不跑 resolve_lx_history；清掉上一帧的主历史锚点，
        // 避免关闭后、下一帧 resolve 前用过期 viewport_top 把视口拉回去。
        target.lx.chat.viewport_top = None;
        target.lx.chat.suppressed_prompt_header = None;
        target.lx.clear_text_selection();
        target.lx.clear_preview_selection();
        crate::app::update::clear_lx_selection_for(state, pane);
    }
    state
        .effects
        .push(crate::app::effects::Effect::ListSessionProcesses { pane });
    true
}

/// 从卡片的 `[open]` 打开后台任务面板，并把高亮**定位到该进程**。
///
/// `session_id` 为空（卡片没有关联进程）时退化为普通打开（高亮保持当前值）。
/// 进程已经结束的降级由 [`crate::app::state::TaskPage::resolve_focus`] 负责：
/// 请求落地时若找不到该会话就回落列表首项，面板照常打开。
pub fn open_task_page_at(state: &mut AppState, pane: PaneId, session_id: Option<u64>) -> bool {
    let opened = open_task_page(state, pane);
    let daemon_connected = state.daemon.connected;
    if let Some(session_id) = session_id
        && let Some(target) = state.pane_mut_anywhere(pane)
        && let Some(page) = target.lx.task.as_mut()
    {
        // 先登记请求。列表**已经**在时（面板本来就开着）当场落地；列表还没到时
        // 必须留着，等 `on_process_listed` 回投后再落地——否则一次性请求会被
        // 「此刻列表为空」吃掉，高亮永远落在首项。
        page.focus = Some(session_id);
        page.resolve_focus_for(
            crate::app::state::ProcessListSource::Local,
            daemon_connected,
        );
    }
    opened
}

/// 关闭后台任务页，回到 lx 页（`Esc`）；返回是否确实关闭了。
pub fn close_task_page(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let closed = target.lx.task.take().is_some();
    if closed {
        target.lx.btw.editing = false;
        target.lx.btw.search.clear();
        target.lx.btw.sync_selection_after_filter();
        target.lx.chat.viewport_top = None;
        target.lx.chat.suppressed_prompt_header = None;
        // 清掉拖拽抓取标记：面板没了还留着 grab，会让后续**所有**拖拽事件
        // （窗格分割线、选区、prompt 滚动条）都被输出区滚动条那一支吞掉。
        state.task_scroll_drag = None;
        state.task_list_scroll_drag = None;
        state.task_agents_scroll_drag = None;
        state.task_btw_scroll_drag = None;
        state.task_list_click = None;
        crate::app::update::clear_lx_selection_for(state, pane);
    }
    closed
}

/// 打开后台任务页并直接切到指定 `TaskTab`（供底部状态栏点击 `process / subagent / external / blocked` 使用）。
pub fn open_task_page_on_tab(
    state: &mut AppState,
    pane: PaneId,
    tab: crate::app::state::TaskTab,
) -> bool {
    let opened = open_task_page(state, pane);
    let pos = state.pane_anywhere(pane).and_then(|target| {
        crate::app::state::TaskTab::tabs_for(target.lx.entry)
            .iter()
            .position(|candidate| *candidate == tab)
    });
    if let Some(pos) = pos {
        select_task_tab(state, pane, pos) || opened
    } else {
        opened
    }
}

/// 鼠标点击面板 tab：直接切到该 tab（`position` 为当前入口 `TaskTab::tabs_for` 的索引）。
pub fn select_task_tab(state: &mut AppState, pane: PaneId, position: usize) -> bool {
    let Some(tab) = state.pane_anywhere(pane).and_then(|target| {
        crate::app::state::TaskTab::tabs_for(target.lx.entry)
            .get(position)
            .copied()
    }) else {
        return false;
    };
    let changed = {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            return false;
        };
        let Some(page) = target.lx.task.as_mut() else {
            return false;
        };
        let changed = page.select_tab(tab);
        if changed {
            page.clamp_for(&target.lx.agents, &target.lx.external_agents);
        }
        changed
    };
    if changed {
        state.task_scroll_drag = None;
        state.task_list_scroll_drag = None;
        state.task_agents_scroll_drag = None;
        state.task_btw_scroll_drag = None;
        state.task_list_click = None;
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.btw.editing = false;
            target.lx.btw.search.clear();
            target.lx.btw.sync_selection_after_filter();
            target.lx.clear_text_selection();
            target.lx.clear_preview_selection();
        }
        crate::app::update::clear_lx_selection_for(state, pane);
        super::btw::ensure_loaded(state, pane);
        super::hybrid::ensure_external_loaded(state, pane);
        if tab == crate::app::state::TaskTab::Agents {
            let session = state
                .pane_anywhere(pane)
                .and_then(|target| target.lx.chat.session_id.clone());
            let empty = state
                .pane_anywhere(pane)
                .is_some_and(|target| target.lx.agents.runs.is_empty());
            if empty && let Some(session) = session {
                if let Some(page) = state
                    .pane_mut_anywhere(pane)
                    .and_then(|target| target.lx.task.as_mut())
                {
                    page.agents_loading = true;
                }
                state
                    .effects
                    .push(crate::app::effects::Effect::ListSubagents {
                        pane,
                        parent_session: session,
                    });
            }
            if let Some(target) = state.pane_mut_anywhere(pane)
                && target.lx.agents.selected_id.is_none()
                && let Some(first) = target.lx.agents.runs.first()
            {
                target.lx.agents.selected_id = Some(first.agent_id.clone());
            }
            if let Some(target) = state.pane_mut_anywhere(pane) {
                let Some(page) = target.lx.task.as_mut() else {
                    return changed;
                };
                let visible = target
                    .lx
                    .agents
                    .visible_indices(page.agent_filter, page.agents_search.text());
                let position = target
                    .lx
                    .agents
                    .selected_id
                    .as_deref()
                    .and_then(|selected| {
                        visible.iter().position(|index| {
                            target
                                .lx
                                .agents
                                .runs
                                .get(*index)
                                .is_some_and(|run| run.agent_id == selected)
                        })
                    })
                    .unwrap_or(0);
                page.agents_window.active = position;
                page.agents_window.anchor = position;
                page.agents_window.viewport = None;
                crate::app::state::lx::task::clamp_task_window_visible(
                    &mut page.agents_window,
                    visible.len(),
                    crate::ui::main_content::lx::task::LIST_MAX_SEARCH,
                );
            }
        }
    }
    changed
}

/// 后台进程列表回投（兼容单源本地调用）。
pub fn on_process_listed(
    state: &mut AppState,
    pane: PaneId,
    processes: Vec<crate::app::state::ProcessEntry>,
) -> bool {
    on_process_listed_for(
        state,
        pane,
        crate::app::state::ProcessListSource::Local,
        processes,
    )
}

/// 按来源（本地 / Daemon）回投后台进程列表并合并展示，杜绝两路轮询互相清空闪烁。
pub fn on_process_listed_for(
    state: &mut AppState,
    pane: PaneId,
    source: crate::app::state::ProcessListSource,
    processes: Vec<crate::app::state::ProcessEntry>,
) -> bool {
    let daemon_connected = state.daemon.connected;
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(page) = target.lx.task.as_mut() else {
        return false;
    };
    let changed = page.set_processes_for_source(source, processes, crate::db::now_ms());
    // 列表到了才落地后台任务页的一次性定位请求（见 `open_task_page_at`）。
    page.resolve_focus_for(source, daemon_connected);
    changed
}

/// 回投高亮任务的输出尾部（与进程列表同一次快照，保证上下同步）。
///
/// 内容没变返回 false（不置脏、不重绘）。内容变了**不**无条件贴尾：只在原本
/// 贴尾（跟随最新）时继续跟随，用户手动上翻过就保持阅读位置——否则面板每轮
/// 重拉一次输出就会把上翻的用户拽回底部（用户报过的 bug）。
pub fn on_task_output(state: &mut AppState, pane: PaneId, output: Vec<String>) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(page) = target.lx.task.as_mut() else {
        return false;
    };
    page.set_output(output)
}

/// 按来源（本地 / Daemon）回投高亮任务输出尾部；仅当高亮项归属该来源（或列表为空）时生效。
pub fn on_task_output_for(
    state: &mut AppState,
    pane: PaneId,
    source: crate::app::state::ProcessListSource,
    output: Vec<String>,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(page) = target.lx.task.as_mut() else {
        return false;
    };
    page.set_output_for_source(source, output)
}

/// 滚动后台任务面板的 item 列表视口（鼠标滚轮）；返回视口是否移动。
pub fn scroll_task_list(state: &mut AppState, pane: PaneId, delta: isize) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(page) = target.lx.task.as_mut() else {
        return false;
    };
    match page.tab {
        crate::app::state::TaskTab::Processes => {
            let len = page.processes.len();
            crate::app::state::lx::task::scroll_window(
                &mut page.window,
                len,
                delta,
                crate::ui::main_content::lx::task::LIST_MAX,
            )
        }
        crate::app::state::TaskTab::Agents => {
            let visible = crate::ui::main_content::lx::task::LIST_MAX_SEARCH;
            let len = target
                .lx
                .agents
                .visible_indices(page.agent_filter, page.agents_search.text())
                .len();
            crate::app::state::lx::task::scroll_window(&mut page.agents_window, len, delta, visible)
        }
        crate::app::state::TaskTab::External => {
            let visible = crate::ui::main_content::lx::task::LIST_MAX_SEARCH;
            let len = page
                .filtered_external_indices(&target.lx.external_agents)
                .len();
            page.scroll_external_window(delta, visible, len)
        }
        crate::app::state::TaskTab::Btw => {
            let visible = crate::ui::main_content::lx::task::LIST_MAX_SEARCH;
            let len = target.lx.btw.filtered_qa_indices().len();
            crate::app::state::lx::task::scroll_window(
                &mut target.lx.btw.qa_window,
                len,
                delta,
                visible,
            )
        }
    }
}

/// 直接设置 item 列表视口起点（滚动条轨道点击/thumb 拖拽）；返回是否变化。
pub fn set_task_list_scroll(state: &mut AppState, pane: PaneId, offset: usize) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(page) = target.lx.task.as_mut() else {
        return false;
    };
    match page.tab {
        crate::app::state::TaskTab::Processes => {
            page.set_window_scroll(offset, crate::ui::main_content::lx::task::LIST_MAX)
        }
        crate::app::state::TaskTab::Agents => {
            let visible = crate::ui::main_content::lx::task::LIST_MAX_SEARCH;
            let len = target
                .lx
                .agents
                .visible_indices(page.agent_filter, page.agents_search.text())
                .len();
            page.set_agents_window_scroll(offset, visible, len)
        }
        crate::app::state::TaskTab::External => {
            let visible = crate::ui::main_content::lx::task::LIST_MAX_SEARCH;
            let len = page
                .filtered_external_indices(&target.lx.external_agents)
                .len();
            page.set_external_window_scroll(offset, visible, len)
        }
        crate::app::state::TaskTab::Btw => {
            let visible = crate::ui::main_content::lx::task::LIST_MAX_SEARCH;
            let max = target
                .lx
                .btw
                .filtered_qa_indices()
                .len()
                .saturating_sub(visible);
            let next = offset.min(max);
            let before = target.lx.btw.qa_window.viewport;
            target.lx.btw.qa_window.viewport = Some(next);
            before != Some(next)
        }
    }
}

/// 直接设置输出视口顶部偏移（滚动条轨道点击/thumb 拖拽）；返回是否变化。
///
/// 上限由滚动条几何给出（与绘制同源），不读可能滞后一帧的 `output_visible`。
pub fn set_task_output_scroll(
    state: &mut AppState,
    pane: PaneId,
    offset: usize,
    total: usize,
    visible: usize,
) -> bool {
    let Some(page) = state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.task.as_mut())
    else {
        return false;
    };
    let next = offset.min(total.saturating_sub(visible));
    if page.output_scroll == next {
        return false;
    }
    page.output_scroll = next;
    true
}

/// 滚动后台任务面板的输出视口（滚轮/翻页共用）；返回视口是否移动。
pub fn scroll_task_output(state: &mut AppState, pane: PaneId, delta: isize) -> bool {
    let Some(page) = state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.task.as_mut())
    else {
        return false;
    };
    page.scroll_output(delta)
}

/// 停止后台任务页高亮的那个进程（`^d`）。
///
/// 只发效应，不改页面：进程真正退出后由终态事件把它从列表里摘掉，页面因此
/// 不会出现"点了没反应"或"已经停了还挂着"的错觉。
pub fn stop_selected_process(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    let Some(process_session_id) = target
        .lx
        .task
        .as_ref()
        .and_then(|page| page.selected())
        .map(|process| process.session_id)
    else {
        return false;
    };
    state
        .effects
        .push(crate::app::effects::Effect::StopSessionProcess {
            pane,
            process_session_id,
        });
    true
}
