//! 会话工作目录切换（`change_directory` / `/cd`）的状态更新：切路径同步、
//! 时间线回填、跨窗格广播、撤销同步与系统卡片展开/折叠切换。

use std::path::Path;

use crate::app::state::{AppState, CwdSwitchNoticeView, Lx};
use crate::chat::tools::cwd::{canonical_or_self, paths_same};
use crate::db::chat::{CwdSwitchRecord, CwdSwitchSource};
use crate::tiling::PaneId;

/// 替换窗格的目录切换记录列表（会话加载、切目录落库或撤销重载时调用）。
pub fn set_cwd_switches(state: &mut AppState, pane: PaneId, records: &[CwdSwitchRecord]) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let next: Vec<CwdSwitchNoticeView> = records
        .iter()
        .map(CwdSwitchNoticeView::from_record)
        .collect();
    target.lx.cwd_switch.set_switches(next)
}

/// 将一次工作目录切换结果同步到目标窗格（及同会话全部绑定窗格）：
/// - `update_mention = true`（用户 `/cd`）：同步更新 `active_cwd` 与 `mention_cwd`；
/// - `update_mention = false`（Agent `change_directory` / 写前自动切换 / 失效目录回退）：只更新 `active_cwd`，保持 `mention_cwd` 不变。
#[allow(clippy::too_many_arguments)]
pub fn apply_session_cwd_switched(
    state: &mut AppState,
    pane: PaneId,
    session_id: Option<&str>,
    new_cwd: &Path,
    records: Option<&[CwdSwitchRecord]>,
    approve: bool,
    update_mention: bool,
) -> bool {
    let resolved = canonical_or_self(new_cwd);
    let panes: Vec<PaneId> = match session_id {
        Some(sid) => state
            .all_pane_ids()
            .into_iter()
            .filter(|&id| {
                state
                    .pane_anywhere(id)
                    .is_some_and(|target| target.lx.chat.session_id.as_deref() == Some(sid))
            })
            .collect(),
        None => state
            .pane_anywhere(pane)
            .map(|_| pane)
            .into_iter()
            .collect(),
    };
    let mut changed = false;
    for target_pane in panes {
        let startup_cwd = state.workspace_cwd_for_pane(target_pane);
        let next_active = if startup_cwd
            .as_deref()
            .is_some_and(|start| paths_same(&resolved, start))
        {
            None
        } else {
            Some(resolved.clone())
        };
        if let Some(target) = state.pane_mut_anywhere(target_pane) {
            let prev_cwd = target
                .lx
                .cwd_switch
                .active_cwd
                .clone()
                .or_else(|| startup_cwd.clone());
            if let Some(prev) = prev_cwd
                && !paths_same(&prev, &resolved)
            {
                target.lx.cwd_switch.record_visited_cwd(prev);
            }
            target.lx.cwd_switch.record_visited_cwd(resolved.clone());
            if target.lx.cwd_switch.active_cwd != next_active {
                target.lx.cwd_switch.active_cwd = next_active.clone();
                changed = true;
            }
            if update_mention && target.lx.cwd_switch.mention_cwd != next_active {
                target.lx.cwd_switch.mention_cwd = next_active.clone();
                changed = true;
            }
            if approve && next_active.is_some() {
                let prev_len = target.lx.cwd_switch.approved_external_dirs.len();
                target.lx.cwd_switch.approve_external_dir(resolved.clone());
                changed |= target.lx.cwd_switch.approved_external_dirs.len() != prev_len;
            }
        }
        if let Some(records) = records {
            changed |= set_cwd_switches(state, target_pane, records);
        }
        changed |= crate::app::update::sync_lx_mention_root(state, target_pane);
        changed |= super::slash_cd::refresh_open_cd_panel(state, target_pane);
        super::refresh_lx_status(state, target_pane);
        crate::app::update::mark_pane_layout_dirty(state, target_pane);
    }
    changed
}

/// `/rewind` 成功后把持久化的会话工作目录、最近一次用户 `/cd` 目录与切换记录同步到所有绑定该会话的窗格，
/// 同时清空内存态已批准外部目录列表并刷新 `@` 提及根与 `project_root`。
/// `persisted_mention_cwd` 由调用方（事件层/服务层）校验 `is_dir()` 后传入，`app/` 保持纯内存无 IO。
pub fn sync_session_cwd_after_rewind(
    state: &mut AppState,
    session_id: &str,
    persisted_cwd: Option<&Path>,
    persisted_mention_cwd: Option<&Path>,
    records: &[CwdSwitchRecord],
) -> bool {
    let resolved_persisted = persisted_cwd.map(canonical_or_self);
    let resolved_mention = persisted_mention_cwd.map(canonical_or_self);
    let mut changed = false;
    for target_pane in state.all_pane_ids() {
        let matches = state
            .pane_anywhere(target_pane)
            .is_some_and(|target| target.lx.chat.session_id.as_deref() == Some(session_id));
        if !matches {
            continue;
        }
        let startup_cwd = state.workspace_cwd_for_pane(target_pane);
        let next_active = resolved_persisted.as_ref().and_then(|saved| {
            if startup_cwd
                .as_deref()
                .is_some_and(|start| paths_same(saved, start))
            {
                None
            } else {
                Some(saved.clone())
            }
        });
        let next_mention = resolved_mention.as_ref().and_then(|saved| {
            if startup_cwd
                .as_deref()
                .is_some_and(|start| paths_same(saved, start))
            {
                None
            } else {
                Some(saved.clone())
            }
        });
        if let Some(target) = state.pane_mut_anywhere(target_pane) {
            if target.lx.cwd_switch.active_cwd != next_active {
                target.lx.cwd_switch.active_cwd = next_active;
                changed = true;
            }
            if target.lx.cwd_switch.mention_cwd != next_mention {
                target.lx.cwd_switch.mention_cwd = next_mention;
                changed = true;
            }
            if !target.lx.cwd_switch.approved_external_dirs.is_empty() {
                target.lx.cwd_switch.clear_approved_external_dirs();
                changed = true;
            }
            if !target.lx.cwd_switch.draft_history.is_empty() {
                target.lx.cwd_switch.draft_history.clear();
                changed = true;
            }
        }
        changed |= set_cwd_switches(state, target_pane, records);
        changed |= crate::app::update::sync_lx_mention_root(state, target_pane);
        changed |= super::slash_cd::refresh_open_cd_panel(state, target_pane);
        super::refresh_lx_status(state, target_pane);
        crate::app::update::mark_pane_layout_dirty(state, target_pane);
    }
    changed
}

/// 切换一条（或其所在连续合并区间）目录切换系统提示的展开/折叠状态。
pub fn toggle_cwd_switch(state: &mut AppState, pane: PaneId, switch_id: &str) -> bool {
    let Some(group_ids) = state
        .pane_anywhere(pane)
        .map(|target| contiguous_cwd_group(&target.lx, switch_id))
        .filter(|ids| !ids.is_empty())
    else {
        return false;
    };
    super::pin_lx_viewport(state, pane);
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.cwd_switch.toggle_range(&group_ids)
}

/// 找出 `switch_id` 所属的连续合并目录切换/会话迁移区间（支持 `User` 与 `Move`，仅同来源合并）。
fn contiguous_cwd_group(lx: &Lx, switch_id: &str) -> Vec<String> {
    let Some(target_source) = lx
        .cwd_switch
        .switches
        .iter()
        .find(|switch| switch.id == switch_id)
        .map(|switch| switch.source)
        .filter(|source| matches!(source, CwdSwitchSource::User | CwdSwitchSource::Move))
    else {
        return Vec::new();
    };
    // 手动 `/cd`（`User`）逐条独立展示与折叠，不与相邻手动切换合并。
    if target_source == CwdSwitchSource::User {
        return vec![switch_id.to_string()];
    }
    let same_source: Vec<(usize, &CwdSwitchNoticeView)> = lx
        .cwd_switch
        .switches
        .iter()
        .enumerate()
        .filter(|(_, switch)| switch.source == target_source)
        .collect();
    let Some(idx) = same_source
        .iter()
        .position(|(_, switch)| switch.id == switch_id)
    else {
        return Vec::new();
    };
    let mut blocking = Vec::new();
    let messages = &lx.chat.messages;
    for message in messages {
        let is_legacy_report = message.role == "user"
            && !message.reports.is_empty()
            && !messages
                .iter()
                .any(|other| other.turn_index == message.turn_index && other.role == "assistant");
        if !is_legacy_report {
            blocking.push(message.sequence);
        }
    }
    for notice in &lx.chat.notices {
        blocking.push(notice.sequence);
    }
    for checkpoint in &lx.compact.checkpoints {
        blocking.push(checkpoint.sequence);
    }
    for switch in &lx.model_switch.switches {
        blocking.push(switch.sequence);
    }
    let streaming_seq = lx
        .chat
        .request
        .is_busy()
        .then(|| lx.chat.streaming_message().map(|m| m.sequence))
        .flatten();
    for switch in &lx.permission_switch.switches {
        if streaming_seq.is_some_and(|seq| switch.sequence > seq) {
            continue;
        }
        blocking.push(switch.sequence);
    }
    for hook in &lx.hooks.events {
        if !hook.visible {
            continue;
        }
        if streaming_seq.is_some_and(|seq| hook.message_id.is_none() && hook.sequence > seq) {
            continue;
        }
        blocking.push(hook.sequence);
    }
    for switch in &lx.cwd_switch.switches {
        if switch.source != target_source {
            blocking.push(switch.sequence);
        }
    }
    let has_blocker = |prev_seq: i64, next_seq: i64| -> bool {
        blocking
            .iter()
            .any(|&seq| seq > prev_seq && seq <= next_seq)
    };
    let is_adjacent_group = |left: usize, right: usize| -> bool {
        let (left_raw, left_item) = same_source[left];
        let (right_raw, right_item) = same_source[right];
        left_raw + 1 == right_raw && !has_blocker(left_item.sequence, right_item.sequence)
    };
    let mut start = idx;
    while start > 0 && is_adjacent_group(start - 1, start) {
        start -= 1;
    }
    let mut end = idx;
    while end + 1 < same_source.len() && is_adjacent_group(end, end + 1) {
        end += 1;
    }
    same_source[start..=end]
        .iter()
        .map(|(_, switch)| switch.id.clone())
        .collect()
}
