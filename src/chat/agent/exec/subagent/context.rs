//! 无头子轮上下文装配：已完成/被中断/失败轮次回放、`<turn_aborted>` / `<turn_failed>` 标记、
//! `RoleCapabilities` 能力裁剪与后续 `send_input` 的结构化信封。
//!
//! 由 [`super::ExecSubagentPool`] 的子轮启动路径调用；所有方法直接读写 Database，
//! 不接触事件层状态。

use std::path::Path;
use std::sync::Arc;

use super::*;
use crate::chat::agent::ToolSurface;
use crate::chat::agent_loop::ModelContext;
use crate::chat::events::{ChatRequest, ChatTurn, ModelItem, RequestPurpose};
use crate::chat::prompt::PromptParts;
use crate::db::Database;
use crate::db::chat::PersistedInputItem;

impl ExecSubagentPool {
    /// 子轮请求：历史按已完成/被中断/失败轮次回放（工具步骤与历史图片保留），末尾接当前输入。
    // 子轮上下文需要工作区库、标识、角色、当前输入项与深度/预算护栏参数；保持显式传参比额外包装结构更直观。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn child_context(
        &self,
        db: &Database,
        agent_id: &str,
        parent_session_id: &str,
        child_session_id: &str,
        child_user_message_id: &str,
        role: AgentRole,
        current_items: &[PersistedInputItem],
        depth: usize,
        max_depth: usize,
        max_tokens: Option<u64>,
    ) -> Result<ModelContext, String> {
        let child_model = self
            .child_models
            .get(child_session_id)
            .unwrap_or(&self.model);
        let supports_image_input = child_model.supports_image_input;
        let role_spec = self.subagents_config.resolve_role(role.as_str());
        let capabilities = role_spec
            .as_ref()
            .map(|spec| spec.capabilities)
            .unwrap_or_default();
        let (mut turns, mut items) = (Vec::new(), Vec::new());
        let checkpoint = db
            .active_checkpoint(&self.workspace, child_session_id)
            .map_err(|error| error.code().to_string())?;
        let start_after = checkpoint.as_ref().map_or(i64::MIN, |cp| cp.end_sequence);
        let messages: Vec<_> = db
            .load_chat_session(&self.workspace, child_session_id)
            .map_err(|error| error.code().to_string())?
            .unwrap_or_default()
            .into_iter()
            .filter(|message| message.sequence > start_after)
            .collect();
        let turn_items = db
            .load_subagent_turn_items(&self.workspace, parent_session_id, agent_id)
            .unwrap_or_default();
        let turn_envelopes = db
            .load_subagent_turn_envelopes(&self.workspace, parent_session_id, agent_id)
            .unwrap_or_default();
        // 非克隆子轮来自 `agent_subagent_input`（当前轮已 claim 并计入）；> 1 即第 2 轮及
        // 之后的 `send_input` 跟进（fork 克隆的父历史没有输入记录，不会误判）。
        let is_follow_up = turn_items.len() > 1;
        let mut historical_turn_contexts: Vec<&str> = Vec::new();
        let mut index = 0;
        while index < messages.len() {
            let turn_index = messages[index].turn_index;
            let (mut user, mut assistant) = (None, None);
            while index < messages.len() && messages[index].turn_index == turn_index {
                let message = &messages[index];
                match message.role.as_str() {
                    "user" if user.is_none() => user = Some(message),
                    "assistant" if assistant.is_none() => assistant = Some(message),
                    _ => {}
                }
                index += 1;
            }
            let (Some(user), Some(assistant)) = (user, assistant) else {
                continue;
            };
            if user.external_id == child_user_message_id {
                continue;
            }
            if user.status != "complete"
                || !crate::chat::context::is_replayable_assistant_status(&assistant.status)
            {
                continue;
            }
            let status_marker = crate::chat::context::turn_status_marker(assistant);
            if let Some(ctx) = user
                .turn_context
                .as_deref()
                .filter(|text| !text.trim().is_empty())
            {
                historical_turn_contexts.push(ctx);
                items.push(ModelItem::UserText(ctx.to_string()));
            }
            let user_text = message_text(user);
            turns.push(ChatTurn {
                role: "user".into(),
                text: user_text.clone(),
                reasoning_metadata: None,
            });
            let mut assistant_text = message_text(assistant);
            if let Some(marker) = status_marker.as_deref() {
                if !assistant_text.is_empty() {
                    assistant_text.push('\n');
                }
                assistant_text.push_str(marker);
            }
            turns.push(ChatTurn {
                role: "assistant".into(),
                text: assistant_text,
                reasoning_metadata: None,
            });
            match turn_items.get(&user.external_id) {
                Some(stored) if has_images(stored) => {
                    items.extend(replay_input_items(
                        child_session_id,
                        supports_image_input,
                        false,
                        stored,
                    )?);
                }
                None if supports_image_input => {
                    // fork 克隆的历史轮次没有子输入项记录：回放消息附件里仍在磁盘上的图片。
                    let attachments: Vec<&crate::db::chat::MessageAttachmentMeta> = user
                        .attachments
                        .iter()
                        .filter(|att| {
                            att.kind == crate::db::chat::MessageAttachmentKind::Image
                                && att
                                    .source_path
                                    .as_deref()
                                    .is_some_and(|path| Path::new(path).is_file())
                        })
                        .collect();
                    if attachments.is_empty() {
                        items.push(ModelItem::UserText(user_text));
                    } else {
                        items.extend(replay_message_attachments(
                            db,
                            &self.workspace,
                            child_session_id,
                            user_text,
                            &attachments,
                        ));
                    }
                }
                _ => items.push(ModelItem::UserText(user_text)),
            }
            let mut assistant_items = crate::chat::context::assistant_items_for_model(
                assistant,
                Some(crate::chat::context::ReplayModel::new(
                    &child_model.provider,
                    &child_model.model,
                )),
            );
            if let Some(marker) = status_marker {
                assistant_items.retain(|item| {
                    !matches!(item, ModelItem::AssistantText(text) if text.trim().is_empty())
                });
                assistant_items.push(ModelItem::UserText(marker));
            }
            items.extend(assistant_items);
        }
        let raw_current_text = PersistedInputItem::joined_text(current_items);
        let latest_meta = turn_envelopes.values().max_by_key(|m| m.position);
        let current_msg_type = latest_meta
            .map_or(crate::chat::agent::InterAgentMessageType::NewTask, |meta| {
                crate::chat::agent::InterAgentMessageType::from_trigger_turn(meta.trigger_turn)
            });
        let (child_path, sender_path) = envelope_paths(
            db,
            &self.workspace,
            parent_session_id,
            agent_id,
            latest_meta.and_then(|meta| meta.caller_session_id.as_deref()),
        );
        let remote_text_for_refs = raw_current_text.clone();
        let current_text = if is_follow_up {
            crate::chat::agent::format_inter_agent_envelope(
                current_msg_type,
                &child_path,
                &sender_path,
                &raw_current_text,
            )
        } else {
            raw_current_text
        };
        turns.push(ChatTurn {
            role: "user".into(),
            text: current_text,
            reasoning_metadata: None,
        });
        let mut current_model_items =
            replay_input_items(child_session_id, supports_image_input, true, current_items)?;
        if is_follow_up {
            current_model_items = wrap_envelope_items(
                current_model_items,
                current_msg_type,
                &child_path,
                &sender_path,
            );
        }
        if remote_text_for_refs.contains("@[refer-remote](")
            && let Ok(remote_cfg) = crate::config::remote::load_remote()
        {
            for block in crate::chat::prepare::remote_reference_blocks_from_text(
                &remote_text_for_refs,
                &remote_cfg,
            ) {
                current_model_items.push(ModelItem::UserText(block));
            }
        }
        let root_session = db
            .resolve_session_tree_root(&self.workspace, parent_session_id)
            .map(|(root, _, _)| root)
            .unwrap_or_else(|_| parent_session_id.to_string());
        let mut sandbox_settings = crate::config::sandbox::load_sandbox_or_default();
        sandbox_settings.escalation = crate::config::sandbox::EscalationPolicy::Never;
        if let Some(mode) = db
            .session_sandbox_mode(&self.workspace, &root_session)
            .ok()
            .flatten()
            .and_then(|text| crate::config::sandbox::SandboxMode::parse(&text))
        {
            sandbox_settings.mode = mode;
        }
        let environment = crate::chat::prompt::environment_snapshot_with_sandbox(
            &crate::platform::EnvironmentFacts::capture(),
            Some(&self.workspace),
            Some(&self.cwd),
            &[],
            &sandbox_settings,
        );
        let (prev_env, prev_runtime) =
            crate::chat::context::turn_env::latest_turn_context_baseline(historical_turn_contexts);
        let current_turn_context = crate::chat::context::turn_env::build_turn_context_delta(
            prev_env.as_deref(),
            Some(&environment),
            prev_runtime.as_deref(),
            None,
        );
        if !child_user_message_id.is_empty()
            && let Err(error) = db.set_user_message_turn_context(
                &self.workspace,
                child_user_message_id,
                current_turn_context.as_deref(),
            )
        {
            tracing::warn!(
                target: "lx::exec",
                code = error.code(),
                "failed to persist exec subagent turn context"
            );
        }
        if let Some(context) = current_turn_context {
            items.push(ModelItem::UserText(context));
        }
        items.extend(current_model_items);
        let identity = crate::chat::agent::ModelIdentity {
            display_name: child_model.display_name.clone(),
            provider_id: child_model.provider.clone(),
            model_id: child_model.model.clone(),
            variant: child_model.variant.clone(),
            supports_image_input: child_model.supports_image_input,
        }
        .render_prompt_section();
        let instructions = crate::chat::agent::load_instructions(
            crate::config::user_data_root().ok().as_deref(),
            Some(&self.workspace),
            Some(&self.startup_cwd),
            true,
        )
        .render_prompt_section();
        let skills = if capabilities.allow_skills {
            super::super::skills_catalog_prompt(&self.workspace, true)
        } else {
            None
        };
        let empty_mcp = crate::mcp::McpToolSnapshot::default();
        let mcp = if capabilities.allow_mcp {
            self.mcp_snapshot.as_ref()
        } else {
            &empty_mcp
        };
        let mcp_prompt = mcp.instructions_prompt();
        let custom_prompt = role_spec.and_then(|spec| spec.system_prompt_override);
        let system_prompt = crate::chat::agent::compose_subagent_prompt_with_capabilities(
            role,
            custom_prompt.as_deref(),
            capabilities,
            PromptParts {
                model_identity: Some(&identity),
                environment: None,
                instructions: instructions.as_deref(),
                skills: skills.as_deref(),
                mcp: mcp_prompt.as_deref(),
                compact: None,
            },
        );
        let tools = crate::chat::tools::turn_tools_for_subagent_model(
            ToolSurface::from_role_at_depth(role, depth, max_depth),
            capabilities,
            mcp,
            Some(&self.subagents_config),
            Some((&child_model.provider, &child_model.model)),
        );
        let request = ChatRequest {
            turns,
            items,
            model: child_model.snapshot(),
            variant_params: child_model.variant_params.clone(),
            purpose: RequestPurpose::Subagent(role),
            system_prompt: Some(system_prompt),
            tools: Arc::new(tools),
            cache: Default::default(),
        };
        let ai_settings = crate::config::ai::ai_config_path()
            .ok()
            .and_then(|path| {
                crate::config::ai::connect::load_runtime_ai(&path)
                    .ok()
                    .flatten()
            })
            .unwrap_or_else(crate::config::ai::AiSettings::empty);
        let cache_policy = ai_settings.prompt_cache_policy(
            &child_model.provider,
            &child_model.model,
            &child_model.transport,
            &child_model.base_url,
        );
        let mut context = ModelContext::new(request, self.cwd.clone())
            .with_prompt_cache_policy(
                child_session_id,
                cache_policy.explicit_breakpoints,
                cache_policy.send_openai_cache_key,
                cache_policy.force_openai_cache_key,
            )
            .with_context_limit(child_model.context_limit)
            .with_subagent_depth(depth, max_depth)
            .with_token_budget(max_tokens);
        if role == crate::chat::agent::AgentRole::Explorer {
            let level = self
                .agent_thoroughness
                .get(agent_id)
                .copied()
                .unwrap_or_default();
            context = context.with_explorer_budget(level);
        }
        Ok(match checkpoint {
            Some(checkpoint) => context.with_compact_summary(Some(checkpoint.summary_text)),
            None => context,
        })
    }
}

/// 子 agent 与发送者的规范路径（用于后续 `send_input` 轮次的结构化信封）。
fn envelope_paths(
    db: &Database,
    workspace: &Path,
    parent_session_id: &str,
    agent_id: &str,
    caller_session: Option<&str>,
) -> (String, String) {
    let child_path = db
        .owned_subagent(workspace, parent_session_id, agent_id)
        .ok()
        .flatten()
        .map(|record| record.agent_path)
        .filter(|path| !path.trim().is_empty())
        .unwrap_or_else(|| "/root/subagent".to_string());
    let sender_session = caller_session
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(parent_session_id);
    let sender_path = db
        .resolve_session_tree_root(workspace, sender_session)
        .map(|(_, _, path)| path)
        .unwrap_or_else(|_| crate::chat::agent::ROOT_AGENT_PATH.to_string());
    (child_path, sender_path)
}

/// 只在模型请求侧包裹后续 `send_input` 的用户文本（DB 与 TUI 保持原文）。
fn wrap_envelope_items(
    items: Vec<ModelItem>,
    message_type: crate::chat::agent::InterAgentMessageType,
    child_path: &str,
    sender_path: &str,
) -> Vec<ModelItem> {
    let mut wrapped = false;
    items
        .into_iter()
        .map(|item| match item {
            ModelItem::UserText(text) if !wrapped => {
                wrapped = true;
                ModelItem::UserText(crate::chat::agent::format_inter_agent_envelope(
                    message_type,
                    child_path,
                    sender_path,
                    &text,
                ))
            }
            ModelItem::UserContent { text, images } if !wrapped => {
                wrapped = true;
                let payload = if text.trim().is_empty() {
                    format!("[{} image(s)]", images.len())
                } else {
                    text
                };
                ModelItem::UserContent {
                    text: crate::chat::agent::format_inter_agent_envelope(
                        message_type,
                        child_path,
                        sender_path,
                        &payload,
                    ),
                    images,
                }
            }
            other => other,
        })
        .collect()
}

/// 持久化输入 → 模型项：当前输入加载失败即拒绝，历史轮次降级为可读占位文本。
pub(super) fn replay_input_items(
    child_session_id: &str,
    supports_image_input: bool,
    is_current_input: bool,
    items: &[PersistedInputItem],
) -> Result<Vec<ModelItem>, String> {
    if has_images(items) && !supports_image_input {
        if is_current_input {
            return Err("current model does not support image input".to_string());
        }
        let mut lines = Vec::new();
        for item in items {
            match item {
                PersistedInputItem::Text { text } => {
                    if !text.is_empty() {
                        lines.push(text.clone());
                    }
                }
                PersistedInputItem::Image { label, .. } => lines.push(format!(
                    "ERROR: Cannot read \"{label}\" (this model does not support image input). Inform the user."
                )),
            }
        }
        return Ok(vec![ModelItem::UserText(lines.join("\n"))]);
    }
    if !has_images(items) {
        return Ok(vec![ModelItem::UserText(PersistedInputItem::joined_text(
            items,
        ))]);
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        match item {
            PersistedInputItem::Text { text } => out.push(ModelItem::UserContent {
                text: text.clone(),
                images: Vec::new(),
            }),
            PersistedInputItem::Image {
                archive_path,
                mime,
                content_hash,
                width,
                height,
                ..
            } => {
                let bytes = crate::platform::verify_archived_image(
                    child_session_id,
                    Path::new(archive_path),
                    mime,
                    content_hash,
                    *width,
                    *height,
                )
                .map_err(|_| crate::chat::agent::IMAGE_MISSING_CODE.to_string())?;
                out.push(ModelItem::UserContent {
                    text: String::new(),
                    images: vec![crate::chat::events::ModelImage {
                        mime: mime.clone(),
                        bytes: Arc::new(bytes),
                    }],
                });
            }
        }
    }
    Ok(out)
}

fn has_images(items: &[PersistedInputItem]) -> bool {
    items
        .iter()
        .any(|item| matches!(item, PersistedInputItem::Image { .. }))
}

/// 回放 fork 克隆历史轮的图片附件（这些消息没有 `agent_subagent_input` 记录）。
fn replay_message_attachments(
    db: &Database,
    workspace: &Path,
    child_session_id: &str,
    text: String,
    attachments: &[&crate::db::chat::MessageAttachmentMeta],
) -> Vec<ModelItem> {
    let ids: Vec<&str> = attachments.iter().map(|att| att.id.as_str()).collect();
    let payloads = db
        .load_image_payloads(workspace, child_session_id, &ids)
        .unwrap_or_default();
    let mut images = Vec::new();
    for att in attachments {
        if let Some(bytes) = payloads.get(&att.id) {
            images.push(crate::chat::events::ModelImage {
                mime: att.mime.clone().unwrap_or_else(|| "image/png".to_string()),
                bytes: Arc::new(bytes.clone()),
            });
        }
    }
    if images.is_empty() {
        return vec![ModelItem::UserText(text)];
    }
    vec![ModelItem::UserContent { text, images }]
}

fn message_text(message: &crate::db::chat::ChatMessage) -> String {
    message
        .parts
        .iter()
        .filter(|part| part.kind == "text")
        .map(|part| part.content.as_str())
        .collect::<Vec<_>>()
        .join("")
}

/// 生成无头 `exec` 会话树下已知子 agent 的 `<subagents>` 结构化摘要（上限 8 条 / 1024 B）。
pub(in crate::chat::agent::exec) fn known_subagent_lines(
    db: &Database,
    workspace: &Path,
    parent_session: &str,
) -> Vec<String> {
    let Ok((root_session, _, _)) = db.resolve_session_tree_root(workspace, parent_session) else {
        return Vec::new();
    };
    let Ok(records) = db.list_subagent_tree(workspace, &root_session) else {
        return Vec::new();
    };
    if records.is_empty() {
        return Vec::new();
    }
    let mut entries = Vec::new();
    for record in records {
        let queue = db
            .subagent_queue_states(workspace, &record.parent_session_id)
            .ok()
            .and_then(|mut map| map.remove(&record.agent_id));
        let resumed_or_paused = record.status != "failed"
            && queue
                .as_ref()
                .is_some_and(|q| q.queued_count > 0 && q.head_error_code.is_none());
        let has_blocked_head = queue
            .as_ref()
            .and_then(|q| q.head_error_code.as_ref())
            .is_some();
        let mut status = crate::chat::agent::projected_agent_status(
            record.status == "running",
            resumed_or_paused,
            has_blocked_head,
            &record.status,
        )
        .as_str()
        .to_string();
        if status == "cancelled"
            && queue.as_ref().and_then(|q| q.last_input_status.as_deref()) == Some("interrupted")
        {
            status = "interrupted".to_string();
        }
        if status == "cancelled" {
            continue;
        }
        entries.push((record, status));
    }
    if entries.is_empty() {
        return Vec::new();
    }
    entries.sort_by(|(left_rec, left_st), (right_rec, right_st)| {
        exec_status_priority(left_st)
            .cmp(&exec_status_priority(right_st))
            .then(right_rec.created_at_ms.cmp(&left_rec.created_at_ms))
    });
    let header = "<subagents>";
    let footer = "</subagents>";
    let mut bytes = header.len() + footer.len() + 2;
    let mut lines = vec![header.to_string()];
    for (record, status) in entries.into_iter().take(8) {
        let nick = record
            .nickname
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("-");
        let title = record.title.lines().next().unwrap_or("").trim();
        let line = if title.is_empty() {
            format!(
                "- path={} id={} nickname={} role={} status={}",
                record.agent_path,
                record.agent_id,
                nick,
                record.role.as_str(),
                status
            )
        } else {
            format!(
                "- path={} id={} nickname={} role={} status={} · {}",
                record.agent_path,
                record.agent_id,
                nick,
                record.role.as_str(),
                status,
                title
            )
        };
        let extra = line.len() + 1;
        if bytes.saturating_add(extra) > 1024 {
            continue;
        }
        bytes = bytes.saturating_add(extra);
        lines.push(line);
    }
    if lines.len() == 1 {
        return Vec::new();
    }
    lines.push(footer.to_string());
    lines
}

fn exec_status_priority(status: &str) -> u8 {
    match crate::chat::agent::AgentStatus::parse(status) {
        Some(crate::chat::agent::AgentStatus::Running) => 0,
        Some(crate::chat::agent::AgentStatus::Blocked) => 1,
        Some(crate::chat::agent::AgentStatus::Idle) => 2,
        Some(crate::chat::agent::AgentStatus::Interrupted) => 3,
        Some(crate::chat::agent::AgentStatus::Failed) => 4,
        Some(crate::chat::agent::AgentStatus::Completed) => 5,
        Some(crate::chat::agent::AgentStatus::Cancelled) | None => 6,
    }
}
