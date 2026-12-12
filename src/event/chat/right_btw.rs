//! 右侧全局 `Btw` 的事件层调度：异步加载外部 Agent 原生上下文、流式问答与历史线程列表加载。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, watch};

use crate::app::state::right_btw::{GlobalBtwMessage, GlobalBtwTarget, GlobalBtwThreadSummary};
use crate::app::state::{AppState, FrozenModel};
use crate::chat::btw::build_external_btw_reference;
use crate::chat::btw::external_reader::{ContextOrigin, load_external_context};
use crate::chat::events::{
    ChatDelta, ChatRequest, ChatTurn, PartKind, PromptCacheOptions, RequestPurpose, StopReason,
};
use crate::db::chat::ModelSnapshot;
use crate::db::service::Persistence;
use crate::detect::AgentKind;
use crate::event::AppEvent;

/// 右侧全局 BTW 异步回投事件。
#[derive(Debug)]
pub enum RightBtwEvent {
    /// 上下文已异步加载完成（更新来源徽标与底部状态行）。
    ContextLoaded {
        origin: ContextOrigin,
        summary_line: String,
    },
    /// 模型增量文本。
    Delta { text: String },
    /// 本轮全局 BTW 结束。
    Finished {
        model_label: Option<String>,
        error: Option<String>,
    },
    /// 历史线程列表加载完成。
    HistoryLoaded { items: Vec<GlobalBtwThreadSummary> },
}

/// 发起一次右侧全局 BTW 问答（后台 `spawn_blocking` 加载原生会话 + 模型流式回投）。
pub(crate) fn send_global_btw(
    state: &AppState,
    persistence: &Persistence,
    sender: &mpsc::UnboundedSender<AppEvent>,
    target: GlobalBtwTarget,
    question: String,
) -> bool {
    let terminal_tail = target
        .pane_id
        .and_then(|id| state.pane_anywhere(id))
        .map(extract_terminal_tail);

    let kind = target.kind.unwrap_or(AgentKind::Lx);
    let session_id = target.session_id.clone();
    let workspace = PathBuf::from(&target.workspace_key);
    let tx = sender.clone();

    let resolved_model = state
        .models
        .default_selection()
        .and_then(|sel| {
            let norm = state.models.normalize_selection(sel);
            let label = state.models.model_display_name(&norm.provider, &norm.model);
            FrozenModel::resolve(&state.models, &norm).map(|frozen| (frozen, label))
        });
    let _ = persistence;

    tokio::spawn(async move {
        let ctx = tokio::task::spawn_blocking(move || {
            load_external_context(kind, session_id.as_deref(), terminal_tail.as_deref())
        })
        .await;

        let Ok(ctx) = ctx else {
            let _ = tx.send(AppEvent::RightBtw(RightBtwEvent::Finished {
                model_label: None,
                error: Some("Failed to load external agent context.".to_string()),
            }));
            return;
        };

        let _ = tx.send(AppEvent::RightBtw(RightBtwEvent::ContextLoaded {
            origin: ctx.origin,
            summary_line: ctx.summary_line(),
        }));

        let Some((frozen, display_label)) = resolved_model else {
            let _ = tx.send(AppEvent::RightBtw(RightBtwEvent::Finished {
                model_label: None,
                error: Some(
                    "No active model configured. Run /connect or select a model in an lx pane."
                        .to_string(),
                ),
            }));
            return;
        };

        let reference_xml =
            build_external_btw_reference(&ctx, &[], frozen.context_limit, 2048);

        let prompt = format!(
            "You are answering a read-only side question (/btw) about the following agent session context.\n\
             Answer concisely and accurately without modifying files.\n\n\
             {reference_xml}\n\n\
             Workspace: {}\n\
             Question: {question}",
            workspace.display()
        );

        let request = ChatRequest {
            turns: vec![ChatTurn {
                role: "user".to_string(),
                text: prompt,
                reasoning_metadata: None,
            }],
            items: Vec::new(),
            model: ModelSnapshot {
                provider: frozen.provider.clone(),
                model: frozen.model.clone(),
                variant: frozen.variant.clone(),
            },
            variant_params: frozen.variant_params.clone(),
            purpose: RequestPurpose::Btw,
            system_prompt: Some(
                "You are lx global BTW assistant. Answer read-only side questions clearly and concisely."
                    .to_string(),
            ),
            tools: Arc::new(Vec::new()),
            cache: PromptCacheOptions::default(),
        };

        let (_cancel_tx, cancel_rx) = watch::channel(false);
        let idle = Duration::from_millis(frozen.idle_timeout_ms.max(15_000));
        let delta_tx = tx.clone();
        let outcome = crate::chat::client::run_stream(
            &frozen.transport,
            &frozen.base_url,
            Some(frozen.api_key.as_str()),
            idle,
            request,
            cancel_rx,
            move |deltas| {
                for delta in deltas {
                    if let ChatDelta::Part(part) = delta
                        && part.kind == PartKind::Text
                        && !part.text.is_empty()
                    {
                        let _ = delta_tx.send(AppEvent::RightBtw(RightBtwEvent::Delta {
                            text: part.text.clone(),
                        }));
                    }
                }
            },
        )
        .await;

        let error = match outcome.stop {
            StopReason::Complete | StopReason::Cancelled => None,
            StopReason::Failed { code } => Some(code),
        };
        let _ = tx.send(AppEvent::RightBtw(RightBtwEvent::Finished {
            model_label: Some(display_label),
            error,
        }));
    });
    true
}

/// 加载当前工作区的全局外部 BTW 历史线程列表。
pub(crate) fn load_history(
    persistence: &Persistence,
    sender: &mpsc::UnboundedSender<AppEvent>,
    workspace_key: &str,
) -> bool {
    let Some(db) = persistence.database() else {
        return false;
    };
    let rows = db
        .list_external_btw_by_workspace(workspace_key, 50)
        .unwrap_or_default();
    let items: Vec<GlobalBtwThreadSummary> = rows
        .into_iter()
        .map(|row| GlobalBtwThreadSummary {
            thread_id: row.id,
            child_session_id: row.child_session_id,
            target_kind: row.target_kind,
            target_session_id: row.target_session_id,
            title: row.title,
            origin: ContextOrigin::from_db(&row.context_origin),
            updated_at_ms: row.updated_at_ms,
        })
        .collect();
    let _ = sender.send(AppEvent::RightBtw(RightBtwEvent::HistoryLoaded { items }));
    true
}

/// 将 `RightBtwEvent` 归并回 `AppState.right_btw`。
pub(crate) fn apply_event_to_state(state: &mut AppState, event: RightBtwEvent) -> bool {
    match event {
        RightBtwEvent::ContextLoaded {
            origin,
            summary_line,
        } => {
            if let Some(target) = state.right_btw.pinned_target.as_mut() {
                target.origin = origin;
            } else if let Some(target) = state.right_btw.active_target.as_mut() {
                target.origin = origin;
            }
            state.right_btw.context_summary = Some(summary_line);
            true
        }
        RightBtwEvent::Delta { text } => {
            if let Some(last) = state.right_btw.messages.last_mut()
                && last.role == "assistant"
            {
                last.text.push_str(&text);
            } else {
                state.right_btw.messages.push(GlobalBtwMessage {
                    role: "assistant".to_string(),
                    text,
                    model_label: None,
                    streaming: true,
                });
            }
            true
        }
        RightBtwEvent::Finished { model_label, error } => {
            state.right_btw.streaming = false;
            if let Some(last) = state.right_btw.messages.last_mut()
                && last.role == "assistant"
            {
                last.streaming = false;
                last.model_label = model_label;
                if let Some(err) = error {
                    if last.text.is_empty() {
                        last.text = format!("Error: {err}");
                    } else {
                        last.text.push_str(&format!("\n\nError: {err}"));
                    }
                }
            }
            true
        }
        RightBtwEvent::HistoryLoaded { items } => {
            state.right_btw.history_list = items;
            state.right_btw.selected_history = 0;
            true
        }
    }
}

fn extract_terminal_tail(pane: &crate::app::state::Pane) -> String {
    pane.terminal.tail_lines(200).join("\n")
}
