//! lx 运行时 Hook 状态更新：300ms/600ms 防闪烁、卡片展开、`/hooks` 面板与 `HookReview` 弹窗。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::app::actions::OverlayKey;
use crate::app::effects::Effect;
use crate::app::overlay::{HookReviewButton, HookReviewDialog, HookReviewItem, Overlay};
use crate::app::state::lx::slash::SlashPanel;
use crate::app::state::{
    AppState, FocusedContainer, HookEventView, HooksCatalogSnapshot, HooksPanel, LxEntry, PaneView,
};
use crate::app::toast::{Toast, ToastKind};
use crate::chat::hooks::HookRunSummary;
use crate::config::hooks::{HookListEntry, HookSource, HookTrustStatus};
use crate::db::chat::HookEventRecord;
use crate::tiling::PaneId;
use crate::ui::text;

fn now_ms_u64() -> u64 {
    u64::try_from(crate::db::now_ms()).unwrap_or(0)
}

/// 解析窗格对应的 Hook 根目录（仓库主 checkout 优先，回退工作区 cwd，无工作区时用空路径键）。
pub fn hooks_root_for_pane(state: &AppState, pane: PaneId) -> PathBuf {
    state
        .chat_session_key_for_pane(pane)
        .or_else(|| state.workspace_cwd_for_pane(pane))
        .unwrap_or_default()
}

/// 将数据库加载的 Hook 事件投影到指定 `lx` 窗格（消息内锚定项内联进 `steps`，其余入 `hooks.events`）。
pub fn set_hook_events(state: &mut AppState, pane: PaneId, records: &[HookEventRecord]) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let mut changed = false;
    let mut top_level = Vec::new();
    for record in records {
        let view = HookEventView::from_record(record);
        if let Some(message_id) = record.message_id.as_deref()
            && let Some(message) = target
                .lx
                .chat
                .messages
                .iter_mut()
                .find(|msg| msg.id == message_id)
        {
            let pos = record
                .step_position
                .unwrap_or_else(|| message.next_position());
            changed |= message.upsert_hook(pos, view);
        } else {
            top_level.push(view);
        }
    }
    top_level.sort_by_key(|event| event.sequence);
    if target.lx.hooks.events != top_level {
        target.lx.hooks.replace_events(top_level);
        changed = true;
    }
    target.lx.hooks.expanded.retain(|id| {
        if let Some(call_id) = id.strip_prefix(crate::app::state::LxHooksState::TOOL_HOOKS_PREFIX) {
            target
                .lx
                .chat
                .messages
                .iter()
                .any(|m| m.has_visible_tool_hooks(call_id))
        } else {
            target.lx.hooks.events.iter().any(|e| &e.id == id)
                || target.lx.chat.messages.iter().any(|m| m.has_hook(id))
        }
    });
    changed
}

/// Hook 开始执行时登记运行态条目（仅同步 Hook 进入 300ms 防闪烁状态机）。
pub fn on_hook_started(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    summary: &HookRunSummary,
) -> bool {
    on_hook_started_at(state, pane, session_id, summary, now_ms_u64())
}

/// 带显式时间戳的 `on_hook_started`（供纯状态单测使用）。
pub fn on_hook_started_at(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    summary: &HookRunSummary,
    now_ms: u64,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if target.view != PaneView::Lx || target.lx.chat.session_id.as_deref() != Some(session_id) {
        return false;
    }
    target.lx.hooks.start_run(summary, now_ms)
}

/// Hook 结束时更新运行态状态机（<300ms 静默直接移除，已露出则保留至 600ms）。
pub fn on_hook_completed(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    summary: &HookRunSummary,
) -> bool {
    on_hook_completed_at(state, pane, session_id, summary, now_ms_u64())
}

/// 带显式时间戳的 `on_hook_completed`（供纯状态单测使用）。
pub fn on_hook_completed_at(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    summary: &HookRunSummary,
    now_ms: u64,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if target.view != PaneView::Lx || target.lx.chat.session_id.as_deref() != Some(session_id) {
        return false;
    }
    target.lx.hooks.complete_run(summary, now_ms)
}

/// Hook 事件写入数据库后同步投影进对应消息步骤或窗格时间线列表。
pub fn on_hook_persisted(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    record: &HookEventRecord,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if target.view != PaneView::Lx || target.lx.chat.session_id.as_deref() != Some(session_id) {
        return false;
    }
    let view = HookEventView::from_record(record);
    if let Some(message_id) = record.message_id.as_deref()
        && let Some(message) = target
            .lx
            .chat
            .messages
            .iter_mut()
            .find(|msg| msg.id == message_id)
    {
        let pos = record
            .step_position
            .unwrap_or_else(|| message.next_position());
        return message.upsert_hook(pos, view);
    }
    target.lx.hooks.upsert_persisted_event(view)
}

/// 更新窗格待审查仓库 Hook 数量与聚合指纹。
pub fn sync_hooks_review_count(
    state: &mut AppState,
    pane: PaneId,
    count: usize,
    fingerprint: Option<String>,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if target.lx.hooks.pending_review_count == count
        && target.lx.hooks.pending_review_fingerprint == fingerprint
    {
        return false;
    }
    target.lx.hooks.pending_review_count = count;
    target.lx.hooks.pending_review_fingerprint = fingerprint;
    true
}

/// 推进全部 `lx` 窗格的 Hook 防闪烁状态机（300ms 显露 / 600ms 退场）。
pub fn tick_hooks(state: &mut AppState, now_ms: u64) -> bool {
    let mut changed = false;
    for pane in state.all_pane_ids() {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            continue;
        };
        if target.view != PaneView::Lx || !target.lx.hooks.has_active_timers() {
            continue;
        }
        changed |= target.lx.hooks.tick(now_ms);
    }
    changed
}

/// 计算全部 `lx` 窗格 Hook 状态机最近一次需要唤醒的 `Instant`。
pub fn next_hooks_deadline(state: &AppState, now: Instant, now_ms: u64) -> Option<Instant> {
    let min_ms = state
        .all_pane_ids()
        .into_iter()
        .filter_map(|pane| state.pane_anywhere(pane))
        .filter(|target| target.view == PaneView::Lx)
        .filter_map(|target| target.lx.hooks.next_deadline_ms())
        .min()?;
    let delta_ms = min_ms.saturating_sub(now_ms);
    Some(now + Duration::from_millis(delta_ms))
}

/// 切换持久化 Hook 卡片的展开/折叠状态（遵循锚定视口语义；支持消息内联与顶层卡片）。
pub fn toggle_hook_event(state: &mut AppState, pane: PaneId, event_id: &str) -> bool {
    let exists = state.pane_anywhere(pane).is_some_and(|target| {
        target
            .lx
            .hooks
            .events
            .iter()
            .any(|event| event.visible && event.id == event_id)
            || target
                .lx
                .chat
                .messages
                .iter()
                .any(|message| message.has_hook(event_id))
    });
    if !exists {
        return false;
    }
    super::pin_lx_viewport(state, pane);
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.hooks.toggle_expanded_unchecked(event_id);
    true
}

/// 切换指定工具卡片上挂载 Hook 子树的展开/折叠状态（遵循锚定视口语义，独立于工具正文折叠）。
pub fn toggle_tool_hooks(state: &mut AppState, pane: PaneId, call_id: &str) -> bool {
    let exists = state.pane_anywhere(pane).is_some_and(|target| {
        target
            .lx
            .chat
            .messages
            .iter()
            .any(|message| message.has_visible_tool_hooks(call_id))
    });
    if !exists {
        return false;
    }
    super::pin_lx_viewport(state, pane);
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.hooks.toggle_tool_hooks(call_id);
    true
}

/// 同步指定根目录的 Hook 目录快照到 `AppState`，并刷新匹配窗格与已打开的 `/hooks` 面板。
pub fn sync_hooks_catalog_for_root(
    state: &mut AppState,
    root: &Path,
    snapshot: HooksCatalogSnapshot,
) -> bool {
    let key = root.to_path_buf();
    let mut changed = state.hooks_catalog.get(&key) != Some(&snapshot);
    let count = snapshot.pending_review_count;
    let fingerprint = snapshot.pending_review_fingerprint.clone();
    state.hooks_catalog.insert(key.clone(), snapshot);

    for pane in state.all_pane_ids() {
        if hooks_root_for_pane(state, pane) != key {
            continue;
        }
        changed |= sync_hooks_review_count(state, pane, count, fingerprint.clone());
        changed |= refresh_pane_hooks_panel(state, pane);
    }
    changed
}

/// 刷新单个窗格已打开的 `SlashPanel::Hooks`。
pub fn refresh_pane_hooks_panel(state: &mut AppState, pane: PaneId) -> bool {
    let root = hooks_root_for_pane(state, pane);
    let Some(snapshot) = state.hooks_catalog.get(&root).cloned() else {
        return false;
    };
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(SlashPanel::Hooks(panel)) = target.lx.slash.as_mut() else {
        return false;
    };
    let before = panel.clone();
    panel.sync_catalog(snapshot.entries, snapshot.warnings);
    *panel != before
}

/// `/hooks` 打开两级 Hook 浏览与管理面板。
pub fn open_hooks_panel(state: &mut AppState, pane: PaneId) -> bool {
    if !state
        .pane_anywhere(pane)
        .is_some_and(|target| target.view == PaneView::Lx)
    {
        return false;
    }
    let root = hooks_root_for_pane(state, pane);
    let snapshot = state.hooks_catalog.get(&root).cloned().unwrap_or_default();
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.mention_escape();
    target.lx.panel = None;
    target.lx.refer = None;
    target.lx.slash = Some(SlashPanel::Hooks(Box::new(HooksPanel::new(
        snapshot.entries,
        snapshot.warnings,
    ))));
    state.effects.push(Effect::RefreshHooksCatalog { pane });
    true
}

/// `/hooks` 面板 `Enter`：第一级进入该事件列表，第二级切换高亮条目的启用状态。
pub fn apply_hooks_panel_enter(state: &mut AppState, pane: PaneId) -> bool {
    let is_events = state.pane_anywhere(pane).is_some_and(|target| {
        matches!(
            target.lx.slash.as_ref(),
            Some(SlashPanel::Hooks(panel)) if panel.stage == crate::app::state::HooksPanelStage::Events
        )
    });
    if is_events {
        if let Some(target) = state.pane_mut_anywhere(pane)
            && let Some(SlashPanel::Hooks(panel)) = target.lx.slash.as_mut()
        {
            return panel.enter_selected_event();
        }
        return false;
    }
    toggle_hooks_panel_enabled(state, pane)
}

/// `/hooks` 第二级 `Space`：原地切换高亮 Hook 的启用/禁用并持久化到 `hooks_state.json`。
pub fn toggle_hooks_panel_enabled(state: &mut AppState, pane: PaneId) -> bool {
    let Some(active) =
        state
            .pane_anywhere(pane)
            .and_then(|target| match target.lx.slash.as_ref() {
                Some(SlashPanel::Hooks(panel)) => panel.active_handler().cloned(),
                _ => None,
            })
    else {
        return false;
    };
    let next_enabled = !active.enabled;
    let root = hooks_root_for_pane(state, pane);
    mutate_catalog_entry(state, &root, &active.key, |entry| {
        entry.enabled = next_enabled;
        entry.runnable = entry.enabled && entry.trust_status == HookTrustStatus::Trusted;
    });
    refresh_pane_hooks_panel(state, pane);
    state.effects.push(Effect::ToggleHookEnabled {
        pane,
        key: active.key,
        enabled: next_enabled,
    });
    true
}

/// `/hooks` 第二级 `t`：批准或撤销仓库级 Hook 的内容哈希信任。
pub fn toggle_hooks_panel_trust(state: &mut AppState, pane: PaneId) -> bool {
    let Some(active) =
        state
            .pane_anywhere(pane)
            .and_then(|target| match target.lx.slash.as_ref() {
                Some(SlashPanel::Hooks(panel)) => panel.active_handler().cloned(),
                _ => None,
            })
    else {
        return false;
    };
    if active.source != HookSource::Repo {
        crate::app::update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Warning,
                text::LX_HOOK_ONLY_REPO_TRUST,
                Some(pane),
                Instant::now(),
            ),
        );
        return true;
    }

    let approve = active.trust_status != HookTrustStatus::Trusted;
    let trusted_hash = approve.then(|| active.content_hash.clone());
    let root = hooks_root_for_pane(state, pane);
    mutate_catalog_entry(state, &root, &active.key, |entry| {
        entry.trust_status = if approve {
            HookTrustStatus::Trusted
        } else {
            HookTrustStatus::Untrusted
        };
        entry.runnable = entry.enabled && entry.trust_status == HookTrustStatus::Trusted;
    });
    recompute_catalog_review_summary(state, &root);
    sync_root_review_count_to_panes(state, &root);
    refresh_pane_hooks_panel(state, pane);
    state.effects.push(Effect::SetHookTrust {
        pane,
        key: active.key,
        trusted_hash,
    });
    true
}

/// `/hooks` 面板 `r`：主动重新加载磁盘 Hook 配置。
pub fn reload_hooks_panel(state: &mut AppState, pane: PaneId) -> bool {
    if !state
        .pane_anywhere(pane)
        .is_some_and(|target| matches!(target.lx.slash, Some(SlashPanel::Hooks(_))))
    {
        return false;
    }
    state.effects.push(Effect::RefreshHooksCatalog { pane });
    crate::app::update::show_lx_toast(
        state,
        pane,
        Toast::new(
            ToastKind::Default,
            text::LX_HOOK_RELOADED_TOAST,
            Some(pane),
            Instant::now(),
        ),
    );
    true
}

/// `/hooks` 第二级 `Backspace` / `←`：退回 `Events` 一级列表。
pub fn back_hooks_panel(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(SlashPanel::Hooks(panel)) = target.lx.slash.as_mut() else {
        return false;
    };
    panel.back_to_events()
}

/// 检查当前聚焦 `lx` 窗格是否存在尚未审查的 `.lx/hooks.json` 变更；每个指纹会话内仅自动弹出一次。
pub fn maybe_open_hook_review_for_focused_pane(state: &mut AppState) -> bool {
    if state.overlay.is_some() || state.focused != FocusedContainer::Panes {
        return false;
    }
    let pane = state.active_tab().layout.focus();
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if target.view != PaneView::Lx || !matches!(target.lx.entry, LxEntry::Native | LxEntry::Hybrid)
    {
        return false;
    }
    let root = hooks_root_for_pane(state, pane);
    let Some(snapshot) = state.hooks_catalog.get(&root) else {
        return false;
    };
    let Some(fingerprint) = snapshot.pending_review_fingerprint.clone() else {
        return false;
    };
    if snapshot.pending_review_count == 0 {
        return false;
    }
    let repo_root = snapshot.repo_root.clone().unwrap_or(root);
    let dedup_key = (repo_root.clone(), fingerprint.clone());
    if state.reviewed_hook_fingerprints.contains(&dedup_key) {
        return false;
    }
    let items: Vec<HookReviewItem> = snapshot
        .entries
        .iter()
        .filter_map(HookReviewItem::from_entry)
        .collect();
    if items.is_empty() {
        return false;
    }
    state.reviewed_hook_fingerprints.insert(dedup_key);
    state.overlay = Some(Overlay::HookReview(HookReviewDialog::new(
        pane,
        repo_root,
        fingerprint,
        items,
    )));
    true
}

/// `Overlay::HookReview` 键盘事件分派。
pub fn apply_hook_review_key(state: &mut AppState, key: OverlayKey) -> bool {
    let Some(Overlay::HookReview(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    match key {
        OverlayKey::Up | OverlayKey::Char('k') => {
            dialog.scroll = dialog.scroll.saturating_sub(1);
            true
        }
        OverlayKey::Down | OverlayKey::Char('j') => {
            let max_scroll = dialog.items.len().saturating_sub(1);
            dialog.scroll = (dialog.scroll + 1).min(max_scroll);
            true
        }
        OverlayKey::PageUp => {
            dialog.scroll = dialog.scroll.saturating_sub(5);
            true
        }
        OverlayKey::PageDown => {
            let max_scroll = dialog.items.len().saturating_sub(1);
            dialog.scroll = (dialog.scroll + 5).min(max_scroll);
            true
        }
        OverlayKey::Home => {
            dialog.scroll = 0;
            true
        }
        OverlayKey::End => {
            dialog.scroll = dialog.items.len().saturating_sub(1);
            true
        }
        OverlayKey::Enter => apply_hook_review_button(state, HookReviewButton::ReviewInHooks),
        OverlayKey::Char('t') | OverlayKey::Char('T') => {
            apply_hook_review_button(state, HookReviewButton::TrustAll)
        }
        OverlayKey::Esc => {
            if dialog.confirming_trust_all {
                dialog.confirming_trust_all = false;
                return true;
            }
            apply_hook_review_button(state, HookReviewButton::SkipUntrusted)
        }
        _ => false,
    }
}

/// `Overlay::HookReview` 按钮执行（键盘快捷键与鼠标点击共用）。
pub fn apply_hook_review_button(state: &mut AppState, button: HookReviewButton) -> bool {
    match button {
        HookReviewButton::ReviewInHooks => {
            let Some(Overlay::HookReview(dialog)) = state.overlay.take() else {
                return false;
            };
            crate::app::update::focus_pane(state, dialog.source_pane);
            open_hooks_panel(state, dialog.source_pane);
            true
        }
        HookReviewButton::TrustAll => {
            let confirming = matches!(
                state.overlay.as_ref(),
                Some(Overlay::HookReview(dialog)) if dialog.confirming_trust_all
            );
            if !confirming {
                if let Some(Overlay::HookReview(dialog)) = state.overlay.as_mut() {
                    dialog.confirming_trust_all = true;
                }
                return true;
            }
            let Some(Overlay::HookReview(dialog)) = state.overlay.take() else {
                return false;
            };
            let source_pane = dialog.source_pane;
            let root = hooks_root_for_pane(state, source_pane);
            let pairs: Vec<(String, String)> = dialog
                .items
                .iter()
                .map(|item| (item.key.clone(), item.content_hash.clone()))
                .collect();
            for (key, _) in &pairs {
                mutate_catalog_entry(state, &root, key, |entry| {
                    entry.trust_status = HookTrustStatus::Trusted;
                    entry.runnable = entry.enabled;
                });
            }
            recompute_catalog_review_summary(state, &root);
            sync_root_review_count_to_panes(state, &root);
            state.effects.push(Effect::TrustAllRepoHooks {
                pane: source_pane,
                items: pairs,
            });
            crate::app::update::show_toast_at(
                state,
                Some(source_pane),
                Toast::new(
                    ToastKind::Default,
                    text::LX_HOOK_TRUSTED_ALL_TOAST,
                    Some(source_pane),
                    Instant::now(),
                ),
            );
            true
        }
        HookReviewButton::SkipUntrusted => {
            let Some(Overlay::HookReview(dialog)) = state.overlay.take() else {
                return false;
            };
            let source_pane = dialog.source_pane;
            crate::app::update::show_toast_at(
                state,
                Some(source_pane),
                Toast::new(
                    ToastKind::Warning,
                    text::LX_HOOK_SKIPPED_UNTRUSTED_TOAST,
                    Some(source_pane),
                    Instant::now(),
                ),
            );
            true
        }
    }
}

/// 滚动 `Overlay::HookReview` 清单。
pub fn scroll_hook_review(state: &mut AppState, delta: isize, max_scroll: usize) -> bool {
    let Some(Overlay::HookReview(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    let next = if delta.is_negative() {
        dialog.scroll.saturating_sub(delta.unsigned_abs())
    } else {
        dialog.scroll.saturating_add(delta as usize)
    }
    .min(max_scroll);
    if next == dialog.scroll {
        return false;
    }
    dialog.scroll = next;
    true
}

/// 设置 `Overlay::HookReview` 悬停按钮。
pub fn hover_hook_review(state: &mut AppState, button: Option<HookReviewButton>) -> bool {
    let Some(Overlay::HookReview(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    if dialog.hovered_button == button {
        return false;
    }
    dialog.hovered_button = button;
    true
}

fn mutate_catalog_entry(
    state: &mut AppState,
    root: &Path,
    key: &str,
    mutator: impl FnOnce(&mut HookListEntry),
) {
    if let Some(snapshot) = state.hooks_catalog.get_mut(root)
        && let Some(entry) = snapshot.entries.iter_mut().find(|entry| entry.key == key)
    {
        mutator(entry);
    }
}

fn recompute_catalog_review_summary(state: &mut AppState, root: &Path) {
    if let Some(snapshot) = state.hooks_catalog.get_mut(root) {
        snapshot.pending_review_count = snapshot
            .entries
            .iter()
            .filter(|entry| {
                entry.source == HookSource::Repo && entry.trust_status != HookTrustStatus::Trusted
            })
            .count();
        if snapshot.pending_review_count == 0 {
            snapshot.pending_review_fingerprint = None;
        }
    }
}

fn sync_root_review_count_to_panes(state: &mut AppState, root: &Path) {
    let Some(snapshot) = state.hooks_catalog.get(root).cloned() else {
        return;
    };
    for pane in state.all_pane_ids() {
        if hooks_root_for_pane(state, pane) == root {
            sync_hooks_review_count(
                state,
                pane,
                snapshot.pending_review_count,
                snapshot.pending_review_fingerprint.clone(),
            );
        }
    }
}
