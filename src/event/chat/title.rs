//! 后台轻量流式请求：执行会话标题与模板块标题生成并回投 `AppEvent`。

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::sync::mpsc;

use crate::app::effects::Effect;
use crate::app::prompt::{PromptEditing, PromptPageId};
use crate::app::state::{AppState, FrozenModel};
use crate::app::update;
use crate::chat::client;
use crate::chat::events::{ChatDelta, PartKind, StopReason};
use crate::chat::title::{self, TITLE_MAX_OUTPUT_BYTES, TITLE_TIMEOUT_SECS};
use crate::db::chat::ModelSnapshot;
use crate::db::service::Persistence;
use crate::event::AppEvent;

/// 会话自动标题与 Prompt 模板块 `/title` 生成完成事件载荷。
#[derive(Debug, Clone)]
pub enum TitleGeneratedEvent {
    /// `lx` 新会话后台自动生成标题完成。
    Session {
        workspace: PathBuf,
        session_id: String,
        initial_title: String,
        title: Option<String>,
    },
    /// Prompt 模板块 `/title` 后台生成标题完成。
    PromptBlock {
        request_id: u64,
        workspace_index: usize,
        editing: PromptEditing,
        page_id: PromptPageId,
        block_start_line: usize,
        original_title: Option<String>,
        title: Option<String>,
    },
}

/// 抽取并后台执行标题生成效应（不阻塞主对话流或事件循环）。
pub fn apply_title_effects(state: &mut AppState, sender: &mpsc::UnboundedSender<AppEvent>) -> bool {
    let effects: Vec<Effect> = state
        .effects
        .iter()
        .filter(|effect| {
            matches!(
                effect,
                Effect::GenerateSessionTitle { .. } | Effect::GeneratePromptBlockTitle { .. }
            )
        })
        .cloned()
        .collect();
    if effects.is_empty() {
        return false;
    }
    state.effects.retain(|effect| {
        !matches!(
            effect,
            Effect::GenerateSessionTitle { .. } | Effect::GeneratePromptBlockTitle { .. }
        )
    });

    for effect in effects {
        match effect {
            Effect::GenerateSessionTitle {
                workspace,
                session_id,
                initial_title,
                prompt,
                model,
            } => {
                let sender = sender.clone();
                let title_session = Some(session_id.clone());
                tokio::spawn(async move {
                    let title = execute_title_stream(
                        &prompt,
                        &model,
                        "title",
                        title_session,
                        Some(&sender),
                    )
                    .await;
                    let _ = sender.send(AppEvent::TitleGenerated(TitleGeneratedEvent::Session {
                        workspace,
                        session_id,
                        initial_title,
                        title,
                    }));
                });
            }
            Effect::GeneratePromptBlockTitle {
                request_id,
                workspace_index,
                editing,
                page_id,
                block_start_line,
                original_title,
                prompt,
                model,
            } => {
                let sender = sender.clone();
                tokio::spawn(async move {
                    let title =
                        execute_title_stream(&prompt, &model, "title_block", None, None).await;
                    let _ =
                        sender.send(AppEvent::TitleGenerated(TitleGeneratedEvent::PromptBlock {
                            request_id,
                            workspace_index,
                            editing,
                            page_id,
                            block_start_line,
                            original_title,
                            title,
                        }));
                });
            }
            _ => {}
        }
    }
    true
}

/// 统一分发会话与模板块标题生成完成事件。
pub fn handle_title_generated(
    state: &mut AppState,
    persistence: &Persistence,
    event: TitleGeneratedEvent,
) -> bool {
    match event {
        TitleGeneratedEvent::Session {
            workspace,
            session_id,
            initial_title,
            title,
        } => handle_session_title_generated(
            state,
            persistence,
            &workspace,
            &session_id,
            &initial_title,
            title.as_deref(),
        ),
        TitleGeneratedEvent::PromptBlock {
            request_id,
            workspace_index,
            editing,
            page_id,
            block_start_line,
            original_title,
            title,
        } => handle_prompt_block_title_generated(
            state,
            request_id,
            workspace_index,
            editing,
            page_id,
            block_start_line,
            original_title.as_deref(),
            title.as_deref(),
        ),
    }
}

/// 处理新会话后台自动标题生成完成事件，同时返回是否真正通过 DB 防覆盖校验落库了新标题。
///
/// Daemon 仅在第二项返回 `Some(new_title)` 时向已连接终端广播 `SessionMetadataChanged`：
/// - 即使 Daemon 侧虚拟窗格已释放，只要 DB 匹配更新成功仍能通知客户端刷新；
/// - 若生成失败走 `initial_title` 兜底或因用户手动改名被 DB 拒写，返回 `None` 绝不广播覆盖。
pub fn handle_session_title_generated_persisted(
    state: &mut AppState,
    persistence: &Persistence,
    workspace: &Path,
    session_id: &str,
    initial_title: &str,
    title: Option<&str>,
) -> (bool, Option<String>) {
    // 1. 内存级校验：若已不在 pending 集合中，说明用户期间手动改过名或已删除会话。
    if !update::take_pending_session_title(state, session_id) {
        return (false, None);
    }
    let Some(new_title) = title.filter(|value| !value.trim().is_empty()) else {
        // 模型失败或拒答被过滤时，仅在本地回退使用首轮干净预览标题更新窗格顶边框胶囊，不落库也不广播。
        let changed = title::parse_generated_title(initial_title).is_some_and(|fallback| {
            update::apply_generated_session_title(state, session_id, &fallback)
        });
        return (changed, None);
    };
    // 2. 数据库级校验：仅当当前标题仍等于首轮初始兜底标题时更新。
    if !persistence.rename_chat_session_if_title_matches(
        workspace,
        session_id,
        initial_title,
        new_title,
    ) {
        return (false, None);
    }
    let changed = update::apply_generated_session_title(state, session_id, new_title);
    (changed, Some(new_title.to_string()))
}

/// 处理新会话后台自动标题生成完成事件（双重防覆盖校验后静默落库并更新 `/resume` 列表与顶边框胶囊）。
pub fn handle_session_title_generated(
    state: &mut AppState,
    persistence: &Persistence,
    workspace: &Path,
    session_id: &str,
    initial_title: &str,
    title: Option<&str>,
) -> bool {
    handle_session_title_generated_persisted(
        state,
        persistence,
        workspace,
        session_id,
        initial_title,
        title,
    )
    .0
}

/// 处理 Prompt 模板块 `/title` 生成完成事件。
#[allow(clippy::too_many_arguments)]
pub fn handle_prompt_block_title_generated(
    state: &mut AppState,
    request_id: u64,
    workspace_index: usize,
    editing: PromptEditing,
    page_id: PromptPageId,
    block_start_line: usize,
    original_title: Option<&str>,
    title: Option<&str>,
) -> bool {
    update::on_prompt_block_title_generated(
        state,
        request_id,
        workspace_index,
        editing,
        page_id,
        block_start_line,
        original_title,
        title,
    )
}

async fn execute_title_stream(
    prompt: &str,
    model: &FrozenModel,
    kind: &'static str,
    session_id: Option<String>,
    cost_sender: Option<&mpsc::UnboundedSender<AppEvent>>,
) -> Option<String> {
    let snapshot = ModelSnapshot {
        provider: model.provider.clone(),
        model: model.model.clone(),
        variant: model.variant.clone(),
    };
    let chat_request = title::build_title_request(prompt, &snapshot);
    let (_cancel_sender, cancel) = client::uncancellable();
    let session_for_cost = session_id.clone();
    let stream_log = client::StreamLog {
        kind,
        session_id,
        on_usage_committed: cost_sender.map(super::usage_committed_notifier),
        ..client::StreamLog::default()
    };
    let idle_timeout =
        Duration::from_millis(model.idle_timeout_ms).min(Duration::from_secs(TITLE_TIMEOUT_SECS));
    let stream_fut = client::run_stream_with_log(
        &model.transport,
        &model.base_url,
        Some(model.api_key.as_str()),
        idle_timeout,
        chat_request,
        &stream_log,
        cancel,
        |deltas| {
            let Some(tx) = cost_sender else {
                return;
            };
            let Some(sid) = session_for_cost.as_ref() else {
                return;
            };
            for delta in deltas {
                if let crate::chat::events::ChatDelta::StepCost(cost_usd) = delta {
                    let _ = tx.send(AppEvent::ChatNet(super::ChatNetEvent::SessionCost {
                        session_id: sid.clone(),
                        cost_usd: *cost_usd,
                    }));
                }
            }
        },
    );
    let outcome =
        match tokio::time::timeout(Duration::from_secs(TITLE_TIMEOUT_SECS), stream_fut).await {
            Ok(outcome) => outcome,
            Err(_) => {
                tracing::warn!(
                    target: "lx::agent::title",
                    kind,
                    provider = %model.provider,
                    model = %model.model,
                    timeout_secs = TITLE_TIMEOUT_SECS,
                    "title generation timed out"
                );
                return None;
            }
        };
    if outcome.stop != StopReason::Complete {
        tracing::warn!(
            target: "lx::agent::title",
            kind,
            provider = %model.provider,
            model = %model.model,
            stop = ?outcome.stop,
            "title generation stopped early"
        );
        return None;
    }
    let mut raw_text = String::new();
    let mut reasoning_deltas = 0usize;
    for delta in outcome.deltas {
        if let ChatDelta::Part(part) = delta {
            match part.kind {
                PartKind::Text => {
                    let remaining = TITLE_MAX_OUTPUT_BYTES.saturating_sub(raw_text.len());
                    if remaining > 0 {
                        raw_text.push_str(title::truncate_utf8_bytes(&part.text, remaining));
                    }
                }
                PartKind::Reasoning => {
                    reasoning_deltas += 1;
                }
            }
        }
    }
    let parsed = title::parse_generated_title(&raw_text);
    if parsed.is_none() {
        let preview: String = raw_text
            .chars()
            .take(120)
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .collect();
        tracing::warn!(
            target: "lx::agent::title",
            kind,
            provider = %model.provider,
            model = %model.model,
            raw_bytes = raw_text.len(),
            reasoning_deltas,
            raw_preview = %preview,
            "title generation response rejected or empty"
        );
    }
    parsed
}

#[cfg(test)]
mod tests;
