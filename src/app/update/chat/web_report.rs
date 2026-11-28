//! AI Web `/report [note]` 状态机：预检、目标选择面板（Native / Hybrid）、生成中态与完成后切页填芯片。

use std::time::Instant;

use crate::app::effects::Effect;
use crate::app::paste::FoldedKind;
use crate::app::state::lx::slash::{SlashPanel, parse_report_command};
use crate::app::state::{AppState, LxEntry, WebReportPanel, WebReportRunning, WebReportTarget};
use crate::app::toast::{Toast, ToastKind};
use crate::tiling::PaneId;
use crate::ui::text;

fn show_toast(state: &mut AppState, pane: PaneId, kind: ToastKind, message: impl Into<String>) {
    crate::app::update::show_lx_toast(
        state,
        pane,
        Toast::new(kind, message.into(), Some(pane), Instant::now()),
    );
}

/// 尝试将 Web 主输入框草稿作为 `/report [note]` 命令提交；命中返回 `true`。
pub(super) fn try_submit(state: &mut AppState, pane: PaneId, draft: &str) -> bool {
    let Some(note) = parse_report_command(draft) else {
        return false;
    };
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if target.lx.entry != LxEntry::AiWeb {
        return false;
    }
    if target.lx.chat.loading_session || target.lx.chat.request.is_busy() {
        show_toast(
            state,
            pane,
            ToastKind::Warning,
            text::detail::LX_WEB_REPORT_BUSY,
        );
        return true;
    }
    if target.lx.web_report.is_some() {
        show_toast(
            state,
            pane,
            ToastKind::Warning,
            text::detail::LX_WEB_REPORT_RUNNING,
        );
        return true;
    }
    if note.len() > crate::db::chat::MAX_MESSAGE_BYTES {
        show_toast(
            state,
            pane,
            ToastKind::Warning,
            text::detail::LX_REPORT_NOTE_LIMIT,
        );
        return true;
    }
    if crate::chat::compact::web_report_transcript(&target.lx.chat.messages).is_none() {
        show_toast(
            state,
            pane,
            ToastKind::Warning,
            text::detail::LX_WEB_REPORT_EMPTY,
        );
        return true;
    }
    let note = note.to_string();
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.clear();
        target.lx.slash = Some(SlashPanel::WebReport(Box::new(WebReportPanel::new(note))));
    }
    true
}

/// 确认 Web `/report` 目标选择面板（Native / Hybrid / Cancel）。
pub(super) fn apply_enter(state: &mut AppState, pane: PaneId) -> bool {
    let panel = {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            return false;
        };
        let Some(SlashPanel::WebReport(panel)) = target.lx.slash.take() else {
            return false;
        };
        panel
    };

    let target_entry = match panel.active_target() {
        WebReportTarget::Native => LxEntry::Native,
        WebReportTarget::Hybrid => LxEntry::Hybrid,
        WebReportTarget::Cancel => return true,
    };

    let snapshot = {
        let Some(target) = state.pane_anywhere(pane) else {
            return false;
        };
        if target.lx.entry != LxEntry::AiWeb {
            return true;
        }
        if target.lx.chat.loading_session || target.lx.chat.request.is_busy() {
            show_toast(
                state,
                pane,
                ToastKind::Warning,
                text::detail::LX_WEB_REPORT_BUSY,
            );
            return true;
        }
        if target.lx.web_report.is_some() {
            show_toast(
                state,
                pane,
                ToastKind::Warning,
                text::detail::LX_WEB_REPORT_RUNNING,
            );
            return true;
        }
        let Some(transcript) =
            crate::chat::compact::web_report_transcript(&target.lx.chat.messages)
        else {
            show_toast(
                state,
                pane,
                ToastKind::Warning,
                text::detail::LX_WEB_REPORT_EMPTY,
            );
            return true;
        };
        (
            target.lx.ai_web_site,
            target.lx.chat.session_id.clone(),
            target.lx.chat.session_title.clone(),
            transcript,
        )
    };
    let (site, source_session_id, session_title, transcript) = snapshot;
    let operation_id = crate::db::new_external_id("web-report");
    let started_at_ms = crate::db::now_ms();
    let source_workspace = state.active_workspace;
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.web_report = Some(WebReportRunning {
            operation_id: operation_id.clone(),
            source_session_id,
            source_workspace,
            site,
            target_entry,
            started_at_ms,
            elapsed_ms: Some(0),
        });
    }
    show_toast(
        state,
        pane,
        ToastKind::Default,
        text::detail::LX_REPORT_GENERATING,
    );
    state.effects.push(Effect::GenerateWebReport {
        pane,
        operation_id,
        site,
        session_title,
        note: panel.note,
        transcript,
    });
    true
}

/// Web `/report` 后台一次性总结回投：成功则切到目标入口并填入折叠芯片，失败则留在原 Web 页提示。
pub fn on_web_report_finished(
    state: &mut AppState,
    pane: PaneId,
    operation_id: &str,
    result: Result<String, String>,
) -> bool {
    let (pending, context_valid) = {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            return false;
        };
        let same_op = target
            .lx
            .web_report
            .as_ref()
            .is_some_and(|running| running.operation_id == operation_id);
        if !same_op {
            return false;
        }
        // 命中当前在途任务：后台协程已经结束且不会再次回投，无论上下文是否漂移都必须先解除 loading。
        let Some(pending) = target.lx.web_report.take() else {
            return false;
        };
        let context_valid = target.lx.entry == LxEntry::AiWeb
            && target.lx.ai_web_site == pending.site
            && target.lx.chat.session_id == pending.source_session_id
            && !target.lx.chat.loading_session
            && !target.lx.chat.request.is_busy();
        if !context_valid
            && target
                .lx
                .toast
                .as_ref()
                .is_some_and(|toast| toast.message == text::detail::LX_REPORT_GENERATING)
        {
            target.lx.toast = None;
        }
        (pending, context_valid)
    };
    if !context_valid {
        return true;
    }

    match result {
        Err(message) => {
            let kind = if message == text::LX_CHAT_NO_MODEL {
                ToastKind::Warning
            } else {
                ToastKind::Danger
            };
            show_toast(state, pane, kind, message);
            true
        }
        Ok(body) => {
            if body.trim().is_empty() {
                show_toast(
                    state,
                    pane,
                    ToastKind::Warning,
                    text::detail::LX_REPORT_UNAVAILABLE,
                );
                return true;
            }
            let site_slug = text::ai_web_site_label(pending.site).to_ascii_lowercase();
            let source = format!(
                "{site_slug}:{}",
                pending.source_session_id.as_deref().unwrap_or("session")
            );
            if state.is_right_web_pane(pane) {
                state.effects.push(Effect::LaunchWebReportTab {
                    pane,
                    workspace: pending.source_workspace,
                    target_entry: pending.target_entry,
                    source,
                    body,
                });
                return true;
            }
            let can_insert = state
                .pane_anywhere(pane)
                .is_some_and(|target| !target.lx.is_plain());
            if !can_insert {
                show_toast(
                    state,
                    pane,
                    ToastKind::Warning,
                    text::detail::LX_REPORT_UNAVAILABLE,
                );
                return true;
            }
            crate::app::update::set_lx_entry(state, pane, pending.target_entry);
            let inserted = state.pane_mut_anywhere(pane).is_some_and(|target| {
                target.lx.exit_shell_mode();
                target
                    .lx
                    .insert_report_chip(FoldedKind::WebReport, &source, &body)
            });
            if inserted {
                show_toast(
                    state,
                    pane,
                    ToastKind::Default,
                    text::detail::LX_REPORT_FILLED,
                );
            } else {
                show_toast(
                    state,
                    pane,
                    ToastKind::Warning,
                    text::detail::LX_REPORT_UNAVAILABLE,
                );
            }
            crate::app::update::mark_pane_layout_dirty(state, pane);
            true
        }
    }
}

#[cfg(test)]
mod tests;
