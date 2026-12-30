//! lx 输入框浮层面板（`@` 提及、路径粘贴、快捷引用与 `/` 斜杠命令）的状态更新。

use std::path::PathBuf;

use crate::app::state::AppState;
use crate::tiling::PaneId;

/// 单一窗格的有效 `@` 扫描根：
/// - `PaneView::Lx` 仅优先取用户 `/cd` 设置的 `pane.lx.cwd_switch.mention_cwd`（Agent 自切目录不改变此值）；
/// - 否则 `pane.cwd` 优先，回退所属工作区 cwd；皆无时 None。
///
/// 不使用当前进程 cwd、右侧 prompt 根或其它 pane 的 cwd。
pub fn lx_mention_root_for_pane(state: &AppState, id: PaneId) -> Option<PathBuf> {
    if let Some(pane) = state.pane_anywhere(id)
        && pane.view == crate::app::state::PaneView::Lx
        && let Some(mention_cwd) = pane.lx.cwd_switch.mention_cwd.clone()
    {
        return Some(mention_cwd);
    }
    state.web_reference_root_for_pane(id)
}

/// `@` 面板扫描请求的归属编辑器。
///
/// 回投时按归属校验当前仍打开的编辑器，切换 QA / agent 后的迟到结果直接丢弃。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MentionScanOwner {
    /// 主输入框。
    Main,
    /// BTW 线程 composer；只有仍显示该 QA 的活动线程才接收。
    Btw(String),
    /// Agents 追问 composer；只有仍编辑该 agent 时才接收。
    Agent(String),
}

/// 为指定窗格同步 `@` 提及扫描根、启动目录镜像与引用文件夹快照；任一变化返回 true（供置脏）。
pub fn sync_lx_mention_root(state: &mut AppState, id: PaneId) -> bool {
    let root = lx_mention_root_for_pane(state, id);
    let startup = state
        .workspace_cwd_for_pane(id)
        .or_else(|| state.web_reference_root_for_pane(id));
    let project = state.chat_project_root_for_pane(id);
    let referenced = state.referenced.folders.clone();
    state.pane_mut_anywhere(id).is_some_and(|pane| {
        let startup_changed = pane.lx.cwd_switch.startup_cwd != startup;
        pane.lx.cwd_switch.startup_cwd = startup;
        let ref_changed = pane.lx.sync_referenced_folders(&referenced);
        let mention = pane.lx.set_mention_root(root.clone());
        let project_changed = pane.lx.set_project_root(project.clone());
        let composer = pane.lx.sync_btw_composer_context(root, project);
        let agent_composer = pane.lx.sync_agent_composer_context();
        startup_changed || ref_changed || mention || project_changed || composer || agent_composer
    })
}

/// 为全部 lx 视图窗格同步 `@` 提及扫描根；任一根变化返回 true。
pub fn sync_all_lx_mention_roots(state: &mut AppState) -> bool {
    let mut changed = false;
    for id in state.all_lx_pane_ids() {
        if state.is_lx_pane(id) {
            changed |= sync_lx_mention_root(state, id);
        }
    }
    changed
}

/// 把单个 `Lx`（主编辑器、BTW 全部线程与 Agents 全部追问）的 `@` 文件缓存标脏。
pub(super) fn mark_lx_mention_caches_dirty(lx: &mut crate::app::state::Lx) {
    lx.mark_mention_cache_dirty();
    let thread_ids: Vec<String> = lx.btw.threads().map(|t| t.qa_id.clone()).collect();
    for qa_id in thread_ids {
        if let Some(thread) = lx.btw.thread_mut(&qa_id) {
            thread.composer.editor_mut().mark_mention_cache_dirty();
        }
    }
    let agent_ids: Vec<String> = lx.agents.composers.keys().cloned().collect();
    for agent_id in agent_ids {
        if let Some(composer) = lx.agents.composer_mut(&agent_id) {
            composer.editor_mut().mark_mention_cache_dirty();
        }
    }
}

/// 把全部 `@` 文件缓存标记为过期（工具写盘、子 agent 结束、本地命令退出、切换工作区或重聚焦）。
///
/// 只改内存布尔位，不触发 IO；真正扫描仍由事件循环在面板打开时调度。
pub fn mark_mention_caches_dirty(state: &mut AppState) {
    state.prompt.mark_mention_cache_dirty();
    for id in state.all_lx_pane_ids() {
        if let Some(pane) = state.pane_mut_anywhere(id) {
            mark_lx_mention_caches_dirty(&mut pane.lx);
        }
    }
}

/// 取走当前可见窗格待发起的提及扫描请求（窗格、编辑器归属、代号、根）；仅事件层调用。
///
/// 回投时按归属校验编辑器仍然打开：主输入框无条件接收，BTW 只在仍是该 QA 的活动线程时
/// 接收，Agents 追问只在仍编辑该 agent 时接收；其余归属的迟到结果直接丢弃。
pub fn take_lx_mention_scan_requests(
    state: &mut AppState,
) -> Vec<(PaneId, MentionScanOwner, u64, PathBuf)> {
    let mut visible = state.active_tab().layout.pane_ids();
    if state.is_right_web_visible() {
        visible.push(state.right_web_id);
    }
    let mut requests = Vec::new();
    for id in visible {
        if !state.is_lx_pane(id) {
            continue;
        }
        let Some(pane) = state.pane_mut_anywhere(id) else {
            continue;
        };
        let active_qa = pane.lx.btw.active.clone();
        if let Some((generation, root)) = pane.lx.take_mention_scan_request() {
            requests.push((id, MentionScanOwner::Main, generation, root));
        }
        if pane.lx.btw_editing()
            && let Some(composer) = pane.lx.btw.active_composer_mut()
            && let Some((generation, root)) = composer.take_mention_scan_request()
            && let Some(qa_id) = active_qa
        {
            requests.push((id, MentionScanOwner::Btw(qa_id), generation, root));
        }
        if pane.lx.agents_editing()
            && let Some(agent_id) = pane.lx.agent_edit_id().map(str::to_string)
            && let Some(composer) = pane.lx.agents.composer_mut(&agent_id)
            && let Some((generation, root)) = composer.editor_mut().take_mention_scan_request()
        {
            requests.push((id, MentionScanOwner::Agent(agent_id), generation, root));
        }
    }
    requests
}

/// 写入指定窗格的提及扫描结果；窗格已删除、编辑器已切换或结果过期时丢弃。
///
/// BTW 结果只落到仍显示同一 QA 的 composer，Agents 结果只落到仍编辑该 agent 的 composer；
/// 主输入框结果按原语义落到主编辑器。
pub fn apply_lx_mention_entries(
    state: &mut AppState,
    id: PaneId,
    owner: MentionScanOwner,
    generation: u64,
    root: &std::path::Path,
    entries: Vec<crate::app::markdown::MentionEntry>,
) {
    let Some(pane) = state.pane_mut_anywhere(id) else {
        return;
    };
    match owner {
        MentionScanOwner::Main => {
            pane.lx.apply_mention_entries(generation, root, entries);
        }
        MentionScanOwner::Btw(qa_id) => {
            let active = pane.lx.btw.active.as_deref() == Some(qa_id.as_str());
            if let Some(thread) = pane.lx.btw.thread_mut(&qa_id) {
                let composer = thread.composer.editor_mut();
                if active {
                    composer.apply_mention_entries(generation, root, entries);
                } else {
                    // 迟到结果被丢弃时必须清掉在途标记，否则该线程的 Files Tab 永久 Loading。
                    composer.abandon_mention_scan(generation, root);
                }
            }
        }
        MentionScanOwner::Agent(agent_id) => {
            let editing = pane.lx.agent_edit_id() == Some(agent_id.as_str());
            if let Some(composer) = pane.lx.agents.composer_mut(&agent_id) {
                let editor = composer.editor_mut();
                if editing {
                    editor.apply_mention_entries(generation, root, entries);
                } else {
                    editor.abandon_mention_scan(generation, root);
                }
            }
        }
    }
}

/// 鼠标悬停 `@` 提及候选：更新高亮（窗口不滚动）；返回是否变化。
pub fn hover_lx_mention(state: &mut AppState, id: PaneId, index: usize) -> bool {
    let referenced = state.referenced.folders.clone();
    state.pane_mut_anywhere(id).is_some_and(|pane| {
        pane.lx.sync_referenced_folders(&referenced);
        pane.lx
            .with_active_editor(|lx| lx.mention_set_active(index))
    })
}

/// 鼠标悬停 `lx` Markdown 命令面板候选：更新高亮（窗口不滚动）；返回是否变化。
pub fn hover_lx_panel(state: &mut AppState, id: PaneId, index: usize) -> bool {
    state
        .pane_mut_anywhere(id)
        .is_some_and(|pane| pane.lx.with_active_editor(|lx| lx.panel_set_active(index)))
}

/// 鼠标点击 `lx` Markdown 命令面板候选：高亮并采纳插入；返回是否消费。
pub fn select_lx_panel(state: &mut AppState, id: PaneId, index: usize) -> bool {
    state.pane_mut_anywhere(id).is_some_and(|pane| {
        pane.lx.with_active_editor(|lx| {
            lx.panel_set_active(index);
            lx.panel_accept()
        })
    })
}

/// 滚轮滚动 `lx` Markdown 命令面板视口；返回是否变化。
pub fn scroll_lx_panel(state: &mut AppState, id: PaneId, delta: isize, base: usize) -> bool {
    state.pane_mut_anywhere(id).is_some_and(|pane| {
        pane.lx
            .with_active_editor(|lx| lx.panel_scroll(delta, base))
    })
}

/// 鼠标悬停 `lx` 粘贴面板操作项：仅接受可用项；返回是否变化。
pub fn hover_lx_paste(state: &mut AppState, id: PaneId, index: usize) -> bool {
    state.pane_mut_anywhere(id).is_some_and(|pane| {
        pane.lx.with_active_editor(|lx| {
            if lx.text_paste_panel().is_some() {
                return lx.text_paste_set_active(index);
            }
            lx.paste_set_active(index)
        })
    })
}

/// 滚轮在 `lx` 文本粘贴面板上滚动可见窗口：`base` 为当前窗口起点、`visible` 为可视行数，高亮不动。
pub fn scroll_lx_text_paste(
    state: &mut AppState,
    id: PaneId,
    delta: isize,
    base: usize,
    visible: usize,
) -> bool {
    state.pane_mut_anywhere(id).is_some_and(|pane| {
        pane.lx
            .with_active_editor(|lx| lx.text_paste_scroll(delta, base, visible))
    })
}

/// 鼠标点选 `lx` 粘贴面板操作项：按该项确认；返回是否消费。
pub fn select_lx_paste(state: &mut AppState, id: PaneId, index: usize) -> bool {
    let Some(pane) = state.pane_mut_anywhere(id) else {
        return false;
    };
    pane.lx.with_active_editor(|lx| {
        if let Some(panel) = lx.text_paste_panel() {
            let Some(action) = panel.action_at(index).cloned() else {
                return false;
            };
            return lx.text_paste_confirm(action);
        }
        let Some(action) = crate::app::paste::PasteAction::ALL.get(index).copied() else {
            return false;
        };
        lx.paste_confirm(action)
    })
}

/// 鼠标点击 `@` 提及面板顶部 Tab：切换当前 Tab；返回是否变化。
pub fn switch_lx_mention_tab(state: &mut AppState, id: PaneId, tab: usize) -> bool {
    let referenced = state.referenced.folders.clone();
    let remote_hosts = crate::app::prompt::remote_mention_entries(&state.remote_config);
    state.pane_mut_anywhere(id).is_some_and(|pane| {
        pane.lx.sync_referenced_folders(&referenced);
        pane.lx.set_mention_remote_hosts(remote_hosts.clone());
        pane.lx.with_active_editor(|lx| {
            lx.set_mention_remote_hosts(remote_hosts);
            let Some(tab) = lx.mention_tabs().get(tab).copied() else {
                return false;
            };
            lx.mention_set_tab(tab)
        })
    })
}

/// 鼠标点选 `@` 提及候选：设置高亮并按 `Enter` 规则采纳；返回是否消费。
pub fn select_lx_mention(state: &mut AppState, id: PaneId, index: usize) -> bool {
    let referenced = state.referenced.folders.clone();
    let remote_hosts = crate::app::prompt::remote_mention_entries(&state.remote_config);
    let (confirmed, unavailable) = {
        let Some(pane) = state.pane_mut_anywhere(id) else {
            return false;
        };
        pane.lx.sync_referenced_folders(&referenced);
        pane.lx.set_mention_remote_hosts(remote_hosts.clone());
        pane.lx.with_active_editor(|lx| {
            lx.set_mention_remote_hosts(remote_hosts);
            if !lx.mention_set_active(index) && !lx.mention_open() {
                return (false, None);
            }
            let unavailable = lx.mention().selected_unavailable_external_hint();
            let confirmed = lx.mention_confirm();
            (confirmed, unavailable)
        })
    };
    super::drain_pending_external_model(state);
    if !confirmed && let Some(hint) = unavailable {
        crate::app::update::chat::show_lx_hint(
            state,
            id,
            crate::app::state::InputHintLevel::Warning,
            hint,
        );
        return true;
    }
    confirmed
}

/// 滚轮在 `@` 提及面板上滚动候选视口；`base` 为当前窗口起点，高亮不动。
pub fn scroll_lx_mention(state: &mut AppState, id: PaneId, delta: isize, base: usize) -> bool {
    state.pane_mut_anywhere(id).is_some_and(|pane| {
        pane.lx
            .with_active_editor(|lx| lx.mention_scroll(delta, base))
    })
}

/// 鼠标悬停快捷引用面板条目：更新高亮（窗口不滚动）；返回是否变化。
pub fn hover_lx_refer(state: &mut AppState, id: PaneId, index: usize) -> bool {
    state
        .pane_mut_anywhere(id)
        .is_some_and(|pane| pane.lx.with_active_editor(|lx| lx.refer_set_active(index)))
}

/// 鼠标点选快捷引用候选：设置高亮并采纳；返回是否消费。
pub fn select_lx_refer(state: &mut AppState, id: PaneId, index: usize) -> bool {
    let Some(pane) = state.pane_mut_anywhere(id) else {
        return false;
    };
    pane.lx.with_active_editor(|lx| {
        if !lx.refer_set_active(index) && !lx.refer_active() {
            return false;
        }
        lx.refer_confirm()
    })
}

/// 滚轮在快捷引用面板上滚动候选视口；`base` 为当前窗口起点，高亮不动。
pub fn scroll_lx_refer(state: &mut AppState, id: PaneId, delta: isize, base: usize) -> bool {
    state.pane_mut_anywhere(id).is_some_and(|pane| {
        pane.lx
            .with_active_editor(|lx| lx.refer_scroll(delta, base))
    })
}

/// 鼠标悬停 `/` 命令面板条目：更新高亮（窗口不滚动）；返回是否变化。
/// `BuildReview` 面板禁止 hover 修改选中项，防止鼠标路过导致 Enter 误批。
pub fn hover_lx_slash(state: &mut AppState, id: PaneId, index: usize) -> bool {
    state.pane_mut_anywhere(id).is_some_and(|pane| {
        pane.lx.with_active_editor(|lx| {
            lx.slash.as_mut().is_some_and(|panel| {
                if matches!(panel, crate::app::state::SlashPanel::BuildReview(_)) {
                    return false;
                }
                panel.set_active(index)
            })
        })
    })
}

/// 鼠标点选 `/` 命令面板条目：按该条目的 Enter 语义采纳；返回是否消费。
pub fn select_lx_slash(state: &mut AppState, id: PaneId, index: usize) -> bool {
    let valid = state.pane_mut_anywhere(id).is_some_and(|pane| {
        pane.lx.with_active_editor(|lx| {
            lx.slash.as_mut().is_some_and(|panel| {
                if index >= panel.item_count() {
                    return false;
                }
                let _ = panel.set_active(index);
                true
            })
        })
    });
    if !valid {
        return false;
    }
    super::super::chat::apply_slash_enter(state, id)
}

/// 滚轮在 `/` 命令面板上滚动窗口；`base` 为当前窗口起点，高亮不动。
/// `BuildReview` 面板实际滚动时撤销之前的执行选择并重置为 `Stay in plan`，防止 Enter 误批屏幕外选项。
pub fn scroll_lx_slash(state: &mut AppState, id: PaneId, delta: isize, base: usize) -> bool {
    state.pane_mut_anywhere(id).is_some_and(|pane| {
        pane.lx.with_active_editor(|lx| {
            lx.slash.as_mut().is_some_and(|panel| {
                let moved = panel.scroll_viewport(delta, base);
                if moved && let crate::app::state::SlashPanel::BuildReview(review) = panel {
                    review.reset_active_to_stay_keeping_viewport();
                }
                moved
            })
        })
    })
}

/// 鼠标点击 `/move` 面板顶部 Tab：切换当前 Tab；返回是否变化。
pub fn switch_lx_move_tab(state: &mut AppState, id: PaneId, tab: usize) -> bool {
    super::super::chat::select_move_tab(state, id, tab)
}

/// 处理粘贴参照面板与长文本折叠面板的独占按键；已消费返回 `true`。
pub(super) fn handle_paste_panel_input(
    lx: &mut crate::app::state::Lx,
    command: crate::app::actions::LxInput,
) -> bool {
    use crate::app::actions::LxInput;
    if lx.text_paste_panel().is_some() {
        match command {
            LxInput::Up => {
                lx.text_paste_move(-1);
            }
            LxInput::Down => {
                lx.text_paste_move(1);
            }
            LxInput::Enter => match lx
                .text_paste_panel()
                .and_then(|panel| panel.active_action())
            {
                Some(action) => {
                    lx.text_paste_confirm(action);
                }
                None => {
                    lx.text_paste_cancel();
                }
            },
            LxInput::Escape => {
                lx.text_paste_cancel();
            }
            _ => {}
        }
        return true;
    }
    if lx.paste_panel().is_some() {
        match command {
            LxInput::Up => {
                lx.paste_move(-1);
            }
            LxInput::Down => {
                lx.paste_move(1);
            }
            LxInput::Enter => match lx.paste_panel().and_then(|panel| panel.active_action()) {
                Some(action) => {
                    lx.paste_confirm(action);
                }
                None => {
                    lx.paste_cancel();
                }
            },
            LxInput::Escape => {
                lx.paste_cancel();
            }
            _ => {}
        }
        return true;
    }
    false
}
