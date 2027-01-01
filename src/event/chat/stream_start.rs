//! 启动一次聊天网络流：校验在途请求、装配上下文并 spawn agent loop。
//!
//! 与事件分发分离，避免 `event/chat/mod.rs` 继续膨胀。

use super::*;

/// 用 DB 持久化的权威消息回填视图重建出来的历史消息元数据与 Micro-Compact 清理标记。
///
/// `provider_metadata_json` 与 `context_cleared_at_ms` 解耦恢复：即使视图或元数据已非空，
/// 仍按 `(external_id, call_id)` 恢复首次清理标记，防止已清理工具正文跨轮复活。
pub(super) fn backfill_db_history_metadata(
    db_messages: &mut [crate::db::chat::ChatMessage],
    stored: &[crate::db::chat::ChatMessage],
) {
    let mut meta_by_msg: std::collections::HashMap<&str, &crate::db::chat::ChatMessage> =
        std::collections::HashMap::with_capacity(stored.len());
    for row in stored {
        meta_by_msg.insert(row.external_id.as_str(), row);
    }
    for msg in db_messages {
        if let Some(row) = meta_by_msg.get(msg.external_id.as_str()) {
            if msg.model_provider.is_none() {
                msg.model_provider = row.model_provider.clone();
            }
            if msg.model_id.is_none() {
                msg.model_id = row.model_id.clone();
            }
            for tool in &mut msg.tools {
                if let Some(stored_tool) = row.tools.iter().find(|t| t.call_id == tool.call_id) {
                    if tool.provider_metadata_json.is_none() {
                        tool.provider_metadata_json = stored_tool.provider_metadata_json.clone();
                    }
                    if tool.started_at_ms == 0 && stored_tool.started_at_ms > 0 {
                        tool.started_at_ms = stored_tool.started_at_ms;
                    }
                    if tool.completed_at_ms.is_none() {
                        tool.completed_at_ms = stored_tool.completed_at_ms;
                    }
                    tool.context_cleared_at_ms = stored_tool
                        .context_cleared_at_ms
                        .or(tool.context_cleared_at_ms);
                }
            }
        }
    }
}

/// 解析跨轮空闲时钟起点：取可见历史中最近一条非流式 assistant，仅当其为 `complete` 终态且
/// DB 快照中有可信 `completed_at_ms` 时返回该完成时刻；绝不回退到 `created_at_ms`。
pub(super) fn resolve_previous_turn_finished_at_ms(
    visible_messages: &[crate::app::state::ChatMessageView],
    stored: Option<&[crate::db::chat::ChatMessage]>,
) -> Option<i64> {
    let last_terminal = visible_messages
        .iter()
        .rev()
        .find(|m| m.role == "assistant" && m.status != "streaming")?;
    if last_terminal.status != "complete" {
        return None;
    }
    let stored = stored?;
    stored
        .iter()
        .find(|row| row.external_id == last_terminal.id && row.status == "complete")
        .and_then(|row| row.completed_at_ms)
}

/// 启动一轮：装配上下文、冻结模型与工作区并 spawn agent turn。
pub(super) fn start_stream(
    state: &mut AppState,
    streams: &mut ChatStreams,
    sender: &mpsc::UnboundedSender<AppEvent>,
    persistence: &Persistence,
    key: RequestKey,
    assistant_id: String,
    is_new_session: bool,
) -> bool {
    // 效应可能在 session 切换/新会话生效之后才被泵到：key 必须仍对应当前窗格的
    // 在途请求与 assistant 占位。否则会把新会话的消息装配到旧 session（或反过来）。
    let live = state.pane_anywhere(key.pane).is_some_and(|pane| {
        pane.lx.chat.session_id.as_deref() == Some(key.session.as_str())
            && matches!(
                &pane.lx.chat.request,
                RequestState::Streaming {
                    key: active,
                    assistant_id: active_assistant,
                } if active == &key && active_assistant == &assistant_id
            )
            && pane.lx.chat.messages.iter().any(|message| {
                message.id == assistant_id
                    && message.role == "assistant"
                    && message.status == "streaming"
            })
    });
    if !live {
        return false;
    }
    // 已有同 key 在途流：不重复启动。
    if streams.cancels.contains_key(&key) {
        return false;
    }
    let turn_index = state.pane_anywhere(key.pane).and_then(|pane| {
        pane.lx
            .chat
            .messages
            .iter()
            .find(|message| message.id == assistant_id)
            .map(|message| message.turn_index)
    });
    tracing::info!(
        target: "lx::agent",
        pane = key.pane.raw(),
        session = %key.session,
        generation = key.generation,
        turn = ?turn_index,
        "agent turn started"
    );
    let session_key_hint = state
        .chat_session_key_for_pane(key.pane)
        .or_else(|| state.workspace_cwd_for_pane(key.pane));
    validate_pane_active_cwd(
        state,
        persistence,
        key.pane,
        session_key_hint.as_deref(),
        Some(key.session.as_str()),
    );
    // 冻结模型快照。
    let frozen = {
        let Some(pane) = state.pane_anywhere(key.pane) else {
            return false;
        };
        let Some(selection) = pane.lx.chat.effective_selection(&state.models) else {
            // 无有效模型：直接按失败收尾。
            fail_turn(sender, key, "no model available");
            return true;
        };
        let Some(frozen) = crate::app::state::FrozenModel::resolve(&state.models, &selection)
        else {
            fail_turn(sender, key, "model configuration invalid");
            return true;
        };
        frozen
    };
    let (
        pane_work_mode,
        pane_work_mode_epoch,
        pane_bound_docs,
        pane_pending_review,
        pane_doc_review_started,
    ) = {
        let Some(pane) = state.pane_anywhere(key.pane) else {
            return false;
        };
        (
            pane.lx.work_mode,
            pane.lx.work_mode_epoch,
            pane.lx.plan_bound_docs.clone(),
            pane.lx.pending_build_review.clone(),
            pane.lx.plan_doc_review_started,
        )
    };
    let (
        auth_work_mode,
        auth_work_mode_epoch,
        auth_bound_docs,
        auth_pending_review,
        auth_doc_review_started,
    ) = if let Some(db) = persistence.database() {
        match db.session_work_mode(&key.session) {
            Ok(db_wm) => {
                if is_new_session
                    && pane_work_mode == crate::chat::work_mode::WorkMode::Plan
                    && db_wm.mode != crate::chat::work_mode::WorkMode::Plan
                {
                    match db.set_session_work_mode(
                        &key.session,
                        crate::chat::work_mode::WorkMode::Plan,
                        Some(&pane_bound_docs),
                        false,
                    ) {
                        Ok(snap) => (
                            snap.mode,
                            snap.epoch,
                            pane_bound_docs,
                            db_wm.pending_review,
                            false,
                        ),
                        Err(err) => {
                            tracing::warn!(
                                %err,
                                session = %key.session,
                                "failed to persist initial Plan mode"
                            );
                            fail_turn(sender, key, &format!("failed to persist Plan mode: {err}"));
                            return true;
                        }
                    }
                } else if !is_new_session && pane_work_mode != db_wm.mode {
                    if let Some(pane) = state.pane_mut_anywhere(key.pane)
                        && pane.lx.chat.session_id.as_deref() == Some(key.session.as_str())
                        && matches!(
                            &pane.lx.chat.request,
                            RequestState::Streaming { key: active, .. } if active == &key
                        )
                    {
                        pane.lx.work_mode = db_wm.mode;
                        pane.lx.work_mode_epoch = db_wm.epoch;
                        pane.lx.plan_bound_docs = db_wm.bound_docs;
                        pane.lx.pending_build_review = db_wm.pending_review;
                        pane.lx.plan_doc_review_started = db_wm.plan_doc_review_started;
                    }
                    fail_turn(
                        sender,
                        key,
                        "session work mode changed; review mode and resend",
                    );
                    return true;
                } else {
                    (
                        db_wm.mode,
                        db_wm.epoch,
                        db_wm.bound_docs,
                        db_wm.pending_review,
                        db_wm.plan_doc_review_started,
                    )
                }
            }
            Err(err) => {
                tracing::warn!(
                    %err,
                    session = %key.session,
                    "failed to read session work_mode before start"
                );
                fail_turn(sender, key, &format!("failed to verify work mode: {err}"));
                return true;
            }
        }
    } else {
        (
            pane_work_mode,
            pane_work_mode_epoch,
            pane_bound_docs,
            pane_pending_review,
            pane_doc_review_started,
        )
    };
    if let Some(pane) = state.pane_mut_anywhere(key.pane)
        && pane.lx.chat.session_id.as_deref() == Some(key.session.as_str())
        && matches!(
            &pane.lx.chat.request,
            RequestState::Streaming { key: active, .. } if active == &key
        )
    {
        pane.lx.work_mode = auth_work_mode;
        pane.lx.work_mode_epoch = auth_work_mode_epoch;
        pane.lx.plan_bound_docs = auth_bound_docs.clone();
        pane.lx.pending_build_review = auth_pending_review;
        pane.lx.plan_doc_review_started = auth_doc_review_started;
    }
    let (
        frozen,
        assembled,
        mcp_snapshot,
        skill_omitted,
        workspace_root,
        agents_md_count,
        draft_text_for_hook,
        synthetic_report_for_hook,
        config_root_for_hook,
        prev_turn_finished_at_ms,
        completed_prefix_plan,
        next_frozen_system_tail,
        is_initial_system_tail_freeze,
    ) = {
        let Some(pane) = state.pane_anywhere(key.pane) else {
            return false;
        };
        // 上下文：从窗格内存中的完整轮次装配（DB 历史与内存一致；partial 排除）。
        // 本轮的 compact 摘要与环境快照在这里冻结：本轮所有采样复用同一份。
        let pane_active_cp_id = pane
            .lx
            .compact
            .active()
            .map(|checkpoint| checkpoint.id.clone());
        let pane_revision = i64::try_from(pane.lx.chat.revision).ok();
        let compact = pane
            .lx
            .compact
            .active()
            .map(|checkpoint| context::CompactContext {
                end_sequence: checkpoint.end_sequence,
                summary: checkpoint.summary.clone(),
                model_label: checkpoint.model_label.clone(),
            });
        // 环境快照：工作区根 + 会话冻结 cwd + 受管后台任务摘要 + 会话生效的沙箱配置。
        let workspace_root = state.workspace_cwd_for_pane(key.pane);
        let session_cwd = state
            .session_cwd_for_pane(key.pane)
            .or_else(|| workspace_root.clone());
        let effective_sandbox = state.effective_sandbox_for_pane(key.pane);
        let environment = crate::chat::prompt::environment_snapshot_with_sandbox(
            &crate::platform::EnvironmentFacts::capture(),
            workspace_root.as_deref(),
            session_cwd.as_deref(),
            &background_tasks(pane.lx.chat.session_id.as_deref(), streams),
            &effective_sandbox,
        );
        // skill 目录与 MCP 快照在 turn 起点冻结（配置根取仓库主 checkout，执行 cwd 为 workspace_root）。
        let config_root = state
            .chat_session_key_for_pane(key.pane)
            .or_else(|| workspace_root.clone());
        let (skills, skill_omitted) =
            skills::catalog_prompt(persistence, config_root.as_deref(), false);
        let current_user_sequence = pane
            .lx
            .chat
            .messages
            .iter()
            .find(|m| m.id == assistant_id)
            .and_then(|asst| {
                pane.lx
                    .chat
                    .messages
                    .iter()
                    .find(|m| m.role == "user" && m.turn_index == asst.turn_index)
                    .map(|m| m.sequence)
            });
        let (draft_text, draft_attachments) =
            timeline::latest_user_draft_and_attachments(&pane.lx.chat.messages);
        // 合成汇报轮的草稿是注入的报告文本，不是用户输入：跳过 `@` 引用块提取。
        let synthetic_report = subagent::snapshot::is_synthetic_report_turn(&pane.lx.chat.messages);
        let mut skill_blocks = if synthetic_report {
            Vec::new()
        } else {
            skills::reference_blocks(&draft_text)
        };
        let mcp_snapshot = mcp::snapshot_for_turn_with_disabled(
            persistence,
            config_root.as_deref(),
            pane.lx.disabled_mcp_servers(),
        );
        let mcp_prompt = mcp_snapshot.instructions_prompt();
        let model_identity = crate::chat::agent::ModelIdentity {
            display_name: state
                .models
                .model_display_name(&frozen.provider, &frozen.model),
            provider_id: frozen.provider.clone(),
            model_id: frozen.model.clone(),
            variant: frozen.variant.clone(),
            supports_image_input: frozen.supports_image_input,
        }
        .render_prompt_section();
        let workspace_trusted = [workspace_root.as_deref(), config_root.as_deref()]
            .into_iter()
            .flatten()
            .any(|path| persistence.is_trusted(path));
        let effective_subagents = crate::config::subagents::merge_project_roles_for_paths(
            &state.subagents_config,
            config_root.as_deref(),
            workspace_root.as_deref(),
            workspace_trusted,
        );
        let is_hybrid = pane.lx.entry.is_hybrid();
        let external_catalog = if is_hybrid {
            let cached = pane.lx.mention_external_catalog();
            if streams.hybrid.catalog_override.is_some() || cached.is_empty() {
                hybrid::resolve_catalog(streams)
            } else {
                cached
            }
        } else {
            Vec::new()
        };
        if !synthetic_report {
            let mention_root = crate::app::update::lx_mention_root_for_pane(state, key.pane);
            let reference_root = mention_root
                .as_deref()
                .map(|root| {
                    crate::chat::prepare::effective_reference_root(root, workspace_root.as_deref())
                })
                .or(workspace_root.as_deref());
            if let Some(refs_block) = crate::chat::prepare::render_user_references_block_for_cwd(
                &draft_attachments,
                reference_root,
                session_cwd.as_deref(),
            ) {
                skill_blocks.push(refs_block);
            }
            skill_blocks.extend(crate::chat::prepare::remote_reference_blocks(
                &draft_attachments,
            ));
            skill_blocks.extend(subagent::snapshot::subagent_reference_blocks_for_mode(
                &draft_text,
                &effective_subagents,
                &pane.lx.agents.runs,
                auth_work_mode,
                &state.plan_mode_config,
            ));
            if is_hybrid {
                skill_blocks.extend(hybrid::snapshot::external_reference_blocks(
                    &draft_text,
                    &external_catalog,
                    &pane.lx.external_agents.runs,
                ));
            }
        }
        let loaded_instructions = crate::chat::agent::load_instructions(
            crate::config::user_data_root().ok().as_deref(),
            config_root.as_deref(),
            workspace_root.as_deref(),
            workspace_trusted,
        );
        let agents_md_count = loaded_instructions.active_count();
        let instructions = loaded_instructions.render_prompt_section();
        let model_switches: Vec<crate::db::chat::ModelSwitchRecord> = pane
            .lx
            .model_switch
            .switches
            .iter()
            .map(crate::app::state::ModelSwitchNoticeView::to_record)
            .collect();
        let permission_switches: Vec<crate::db::chat::PermissionSwitchRecord> = pane
            .lx
            .permission_switch
            .switches
            .iter()
            .map(crate::app::state::PermissionSwitchNoticeView::to_record)
            .collect();
        let cwd_switches: Vec<crate::db::chat::CwdSwitchRecord> = pane
            .lx
            .cwd_switch
            .switches
            .iter()
            .map(crate::app::state::CwdSwitchNoticeView::to_record)
            .collect();
        let (work_mode, plan_bound_docs) = (auth_work_mode, auth_bound_docs.clone());
        let superseded_review_title = pane.lx.superseded_build_review_title.clone();
        // 先构建运行摘要（存活进程 + 当前计划 + 工作模式 + 委派模式 + 在册子 agent），
        // 再交由 `context::assemble` 与环境快照合并成增量 `<turn_context>`。
        let mut summary = streams
            .runtimes
            .get(&key.session)
            .and_then(|rt| runtime_context_summary(rt.manager.as_ref(), &pane.lx.chat.plan))
            .or_else(|| plan_summary_fallback(&pane.lx.chat.plan));
        if work_mode == crate::chat::work_mode::WorkMode::Plan {
            append_summary(
                &mut summary,
                &crate::chat::work_mode::render_plan_mode_context_with_tools(
                    &plan_bound_docs,
                    &state.plan_mode_config,
                    &mcp_snapshot,
                ),
            );
            if let Some(title) = superseded_review_title.as_deref() {
                append_summary(
                    &mut summary,
                    &crate::chat::work_mode::render_plan_review_superseded_context(title),
                );
            }
        } else if let Some(guidance) = crate::chat::agent::delegation_mode_guidance(
            effective_subagents.delegation_mode,
            frozen.variant.as_deref(),
        ) {
            append_summary(&mut summary, guidance);
        }
        let subagent_lines = subagent::known_subagent_lines(
            streams,
            persistence.database(),
            config_root.as_deref(),
            &key.session,
        );
        if !subagent_lines.is_empty() {
            append_summary(&mut summary, &subagent_lines.join("\n"));
        }
        let review_blocks: Vec<&str> = pane
            .lx
            .chat
            .standalone_context_injections
            .iter()
            .filter_map(|item| {
                let start = item.content.find("<reviews>")?;
                let end = item.content[start..].find("</reviews>")? + "</reviews>".len();
                Some(item.content[start..start + end].trim())
            })
            .collect();
        if !review_blocks.is_empty() {
            append_summary(&mut summary, &review_blocks.join("\n"));
        }
        if is_hybrid
            && let Some(ext_summary) = hybrid::snapshot::known_external_lines(
                streams,
                persistence.database(),
                config_root.as_deref(),
                &key.session,
            )
        {
            append_summary(&mut summary, &ext_summary);
        }
        let mut db_messages = timeline::chat_part_views_to_db(&pane.lx.chat.messages);
        let hook_db_ws = config_root.as_deref().or(workspace_root.as_deref());
        // 用 DB 真相回填每条历史消息的 `model_provider`/`model_id`、工具 `provider_metadata_json`
        // 与 `context_cleared_at_ms`（同时复用该快照提取上一轮 `completed_at_ms` 作为空闲时钟起点）。
        let stored_messages = hook_db_ws
            .and_then(|ws| persistence.database().map(|db| (ws, db)))
            .and_then(|(ws, db)| match db.load_chat_session(ws, &key.session) {
                Ok(loaded) => loaded,
                Err(error) => {
                    tracing::warn!(
                        target: "lx::agent",
                        session = %key.session,
                        reason = "replay_state_unknown",
                        %error,
                        "failed to load stored chat session for replay metadata backfill"
                    );
                    None
                }
            });
        if let Some(stored) = stored_messages.as_deref() {
            backfill_db_history_metadata(&mut db_messages, stored);
        }
        let prev_turn_finished_at_ms = resolve_previous_turn_finished_at_ms(
            &pane.lx.chat.messages,
            stored_messages.as_deref(),
        );
        let hook_contexts = hook_db_ws
            .and_then(|ws| persistence.load_hook_contexts(ws, &key.session).ok())
            .unwrap_or_default();
        let model_snapshot = crate::db::chat::ModelSnapshot {
            provider: frozen.provider.clone(),
            model: frozen.model.clone(),
            variant: frozen.variant.clone(),
        };
        let binding_key = (
            frozen.provider.clone(),
            frozen.model.clone(),
            frozen.variant.clone(),
            pane_active_cp_id.clone(),
        );
        let existing_frozen_tail = state
            .frozen_system_tails
            .lock()
            .ok()
            .and_then(|map| map.get(&key.session).cloned());
        let (
            effective_instructions,
            effective_skills,
            effective_mcp_prompt,
            system_tail_updates,
            next_frozen_system_tail,
            is_initial_system_tail_freeze,
        ) = resolve_frozen_system_tail(
            existing_frozen_tail.as_ref(),
            binding_key,
            instructions,
            skills,
            mcp_prompt,
        );
        for update_text in &system_tail_updates {
            append_summary(&mut summary, update_text);
        }
        let mut assembled = context::assemble(&AssemblyInput {
            messages: &db_messages,
            draft: &draft_text,
            draft_attachments: &draft_attachments,
            model: &model_snapshot,
            context_limit: frozen.context_limit,
            output_limit: frozen.output_limit,
            variant_params: frozen.variant_params.clone(),
            compact: compact.as_ref(),
            model_identity: Some(&model_identity),
            environment: Some(&environment),
            instructions: effective_instructions.as_deref(),
            skills: effective_skills.as_deref(),
            mcp: effective_mcp_prompt.as_deref(),
            model_switches: &model_switches,
            permission_switches: &permission_switches,
            cwd_switches: &cwd_switches,
            hook_contexts: &hook_contexts,
            skill_blocks: &skill_blocks,
            runtime_summary: summary.as_deref(),
            supports_image_input: frozen.supports_image_input,
            current_user_sequence,
        });
        let mut tool_decls = if is_hybrid {
            assembled.request.purpose = crate::chat::events::RequestPurpose::HybridChat;
            crate::chat::tools::turn_tools_with_hybrid_for_model(
                crate::chat::agent::ToolSurface::HybridMain,
                &mcp_snapshot,
                Some(&effective_subagents),
                &external_catalog,
                Some((&frozen.provider, &frozen.model)),
            )
        } else {
            crate::chat::tools::turn_tools_with_subagents_for_model(
                crate::chat::agent::ToolSurface::Main,
                &mcp_snapshot,
                Some(&effective_subagents),
                Some((&frozen.provider, &frozen.model)),
            )
        };
        if !state.models.settings.update_plan_enabled {
            tool_decls.retain(|d| d.name != "update_todo");
        }
        // 保持会话级 `tools` 数组恒定（含 `request_build`），避免 Plan↔Build 切换与 `bound_docs` 变更
        // 触发 `tools_changed=true` 击穿 Prompt Cache；全部 Plan 模式约束由尾部 `<turn_context>` 与
        // `admission::check_tool_admission` 运行时硬拦截保证。
        assembled.request.tools = std::sync::Arc::new(tool_decls);
        let policy = state.models.settings.prompt_cache_policy(
            &frozen.provider,
            &frozen.model,
            &frozen.transport,
            &frozen.base_url,
        );
        assembled.request = assembled.request.with_prompt_cache_policy(
            &key.session,
            policy.explicit_breakpoints,
            policy.send_openai_cache_key,
            policy.force_openai_cache_key,
        );
        let completed_prefix_plan = if !is_hybrid
            && let (Some(ws), Some(db), Some(stored), Some(expected_revision)) = (
                hook_db_ws,
                persistence.database(),
                stored_messages.as_deref(),
                pane_revision,
            )
            && db.session_revision(&key.session).ok() == Some(expected_revision)
        {
            let db_active_cp = db.active_checkpoint(ws, &key.session).ok().flatten();
            context::plan_completed_prefix(&context::CompletedPrefixPlanInput {
                assembly: &assembled,
                stored_messages: stored,
                session_id: &key.session,
                active_assistant_id: &assistant_id,
                pane_active_checkpoint_id: pane_active_cp_id.as_deref(),
                db_active_checkpoint: db_active_cp.as_ref(),
                expected_revision,
            })
        } else {
            None
        };
        (
            frozen,
            assembled,
            mcp_snapshot,
            skill_omitted,
            workspace_root,
            agents_md_count,
            draft_text,
            synthetic_report,
            config_root,
            prev_turn_finished_at_ms,
            completed_prefix_plan,
            next_frozen_system_tail,
            is_initial_system_tail_freeze,
        )
    };
    let frozen_binding_key = next_frozen_system_tail.binding_key.clone();
    if let Ok(mut tails) = state.frozen_system_tails.lock() {
        if tails.len() >= 64 && !tails.contains_key(&key.session) {
            tails.clear();
        }
        tails.insert(key.session.clone(), next_frozen_system_tail);
    }
    let frozen_tails_handle = std::sync::Arc::clone(&state.frozen_system_tails);
    state
        .agents_md_inventory
        .insert(workspace_root, agents_md_count);
    if skill_omitted > 0 {
        update::show_lx_toast(
            state,
            key.pane,
            Toast::new(
                ToastKind::Warning,
                text::skills::catalog_omitted(skill_omitted),
                Some(key.pane),
                Instant::now(),
            ),
        );
    }
    // 省略提示（一次性显示）。
    if assembled.omitted_turns > 0
        && let Some(pane) = state.pane_mut_anywhere(key.pane)
    {
        pane.lx.chat.omitted_turns_notice = Some(assembled.omitted_turns);
    }
    // 当前用户消息单独超限：整轮失败并报错，绝不截断用户输入。
    if assembled.draft_exceeds {
        fail_turn(sender, key, DRAFT_EXCEEDS_CONTEXT_CODE);
        return true;
    }
    let turn_context = assembled.turn_context;
    let synthetic_user_indices = assembled.synthetic_user_indices;
    let has_compact_prompt = assembled.has_compact_prompt;
    let mut request = assembled.request;
    if let Err(code) = timeline::hydrate_item_images(
        state,
        persistence,
        &key,
        frozen.supports_image_input,
        &assembled.item_image_attachments,
        &mut request,
    ) {
        fail_turn(sender, key, code);
        return true;
    }
    // 冻结本轮执行 cwd：优先采用会话切换后的工作目录，回退工作区启动目录（后续切换窗格不影响）。
    let Some(cwd) = state
        .session_cwd_for_pane(key.pane)
        .or_else(|| state.workspace_cwd_for_pane(key.pane))
    else {
        fail_turn(sender, key, "workspace path unavailable");
        return true;
    };
    let is_native_main = request.purpose == crate::chat::events::RequestPurpose::Chat;
    let mut prepared = prepare_turn(request, cwd);
    let idle_ttl_ms =
        crate::chat::agent_loop::micro_compact::idle_cache_ttl_ms(&frozen.transport, false);
    prepared.context = prepared
        .context
        .with_synthetic_user_indices(synthetic_user_indices)
        .with_initial_compact_summary(has_compact_prompt)
        .with_completed_prefix_plan(completed_prefix_plan)
        .with_context_limit(frozen.context_limit)
        .with_output_reserve(frozen.output_limit)
        .with_native_main_summary_budget(is_native_main && frozen.context_limit.is_some())
        .with_native_main_dynamic_thresholds(is_native_main && frozen.context_limit.is_some())
        .with_native_main_cache_defer(is_native_main && frozen.context_limit.is_some())
        .with_idle_cache_ttl_ms(idle_ttl_ms);
    prepared.context = prepared
        .context
        .with_work_mode(auth_work_mode, auth_work_mode_epoch, auth_bound_docs)
        .with_plan_mode_config(std::sync::Arc::new(state.plan_mode_config.clone()))
        .with_previous_turn_finished_at_ms(prev_turn_finished_at_ms);
    // 跨进程 session guard：续轮在 `BeginChatTurn` 之前已由事件循环取得并暂存，
    // 这里取走；新会话没有并发者，才在拿到 session id 后补取。
    let guard = match streams.pending_guards.remove(&(key.pane, key.generation)) {
        Some(guard) => guard,
        None => match crate::platform::try_lock_session(&key.session) {
            Ok(Some(guard)) => guard,
            Ok(None) => {
                fail_turn(sender, key, "chat session is busy in another instance");
                return true;
            }
            Err(error) => {
                tracing::warn!(%error, "session guard unavailable");
                fail_turn(sender, key, "chat session guard unavailable");
                return true;
            }
        },
    };
    streams.guards.insert(key.clone(), guard);
    // 本轮已进入初始上下文的命令标记为已见（初始运行中的命令仍可在完成后吸收）。
    user_shell::mark_initial_seen(state, streams, &key);
    // 新一轮开始时清空上一轮遗留的轮中注入队列。
    streams.pending_mid_turn_injections.remove(&key.session);
    // 取消通道；sender 由 ChatStreams 持有。
    let (cancel_sender, cancel) = watch::channel(false);
    streams.cancels.insert(key.clone(), cancel_sender);
    // DB 归属键与执行 cwd 分离：linked worktree 下工具行与快照仍存在会话所属工作区。
    let session_key = state
        .chat_session_key_for_pane(key.pane)
        .unwrap_or_else(|| prepared.cwd.clone());
    streams
        .db_workspaces
        .insert(key.clone(), session_key.clone());
    // spawn 时冻结的模型：父会话登记一份，子 agent 从这里取。
    streams.frozen.insert(key.session.clone(), frozen.clone());
    // 每轮绑定稳定 user message id：文件 mutation 的归属来自这里，不按 turn_index 猜。
    let Some(user_message_id) = state.pane_anywhere(key.pane).and_then(|pane| {
        pane.lx
            .chat
            .messages
            .iter()
            .rev()
            // 本地命令卡片同样是 `role == "user"`，不能作为本轮聊天消息的锚点。
            .find(|message| message.role == "user" && !message.is_user_shell())
            .map(|message| message.id.clone())
    }) else {
        fail_turn(sender, key, "user message unavailable");
        return true;
    };
    // 冻结本轮增量上下文：同步写入 DB 与内存视图，后续第 N+1 轮按同一份字节回放。
    if let Some(pane) = state.pane_mut_anywhere(key.pane) {
        pane.lx.superseded_build_review_title = None;
        if let Some(user_msg) = pane
            .lx
            .chat
            .messages
            .iter_mut()
            .rev()
            .find(|message| message.id == user_message_id)
        {
            user_msg.turn_context = turn_context.clone();
        }
    }
    if let Some(database) = persistence.database()
        && let Err(error) = database.set_user_message_turn_context(
            &session_key,
            &user_message_id,
            turn_context.as_deref(),
        )
    {
        tracing::warn!(%error, "failed to persist turn context");
    }
    let mutation_user = std::sync::Arc::new(std::sync::RwLock::new(user_message_id));
    streams
        .mutation_users
        .insert(key.clone(), mutation_user.clone());
    // 新会话的首条消息（或 `/permission` 在会话落库前选择）：把 pending 覆盖写入会话列。
    if let Some(mode) = state
        .pane_anywhere(key.pane)
        .and_then(|pane| pane.lx.sandbox_mode)
        && let Some(database) = persistence.database()
        && let Err(error) =
            database.set_session_sandbox_mode(&session_key, &key.session, Some(mode.as_str()))
    {
        tracing::warn!(%error, "failed to persist pending sandbox mode");
    }
    // 运行实例：同一聊天会话跨轮复用同一进程管理器；本轮执行上下文独立。
    let turn_slot = key.session.clone();
    let Some(runtime) = streams.runtime_for(session_key.clone(), &turn_slot) else {
        // 没有进程事件通道（测试或非进程环境）：仍可执行文件工具，进程工具按失败返回。
        fail_turn(sender, key, "process runtime unavailable");
        return true;
    };
    let turn = runtime.turn(&key.generation.to_string());
    let recorder = file_snapshots::HostRecorderFactory::new(
        sender.clone(),
        session_key.clone(),
        key.session.clone(),
        mutation_user,
    );
    // 读后版本保护：登记表按会话隔离，跨轮保留；同时种子注入历史 `@file` 附件与已完成的
    // read/edit/write/search 路径，避免 `/resume` 或 `@` 引用后仍被 `write` 误拦。
    let reads = crate::chat::tools::read_registry(&key.session);
    let workspace_root = state
        .workspace_cwd_for_pane(key.pane)
        .unwrap_or_else(|| prepared.cwd.clone());
    if let Some(pane) = state.pane_anywhere(key.pane) {
        seed_known_paths_from_history(
            &reads,
            &workspace_root,
            &prepared.cwd,
            &pane.lx.cwd_switch.switches,
            &pane.lx.chat.messages,
        );
    }
    // turn 起点：规则文件变化时重载（不阻塞启动；坏文件只告警）。
    crate::chat::exec_policy::reload_if_changed();
    let executor = AgentTools::new(runtime.manager.clone(), turn)
        .with_recorder(std::sync::Arc::new(recorder))
        .with_reads(reads)
        .with_sandbox(
            crate::chat::sandbox::SandboxPlan::for_turn(
                &state.effective_sandbox_for_pane(key.pane),
                &prepared.cwd,
            )
            .with_exact_rules(
                state
                    .pane_anywhere(key.pane)
                    .map(|pane| pane.lx.sandbox_exact_rules.clone())
                    .unwrap_or_default(),
                state
                    .pane_anywhere(key.pane)
                    .map(|pane| pane.lx.sandbox_prefix_rules.clone())
                    .unwrap_or_default(),
            ),
        )
        .with_image_support(frozen.supports_image_input)
        .with_web_search_keys(
            state.models.settings.web_search.exa_api_key.clone(),
            state.models.settings.web_search.tavily_api_key.clone(),
        )
        .with_mcp(
            crate::mcp::global_manager().clone(),
            mcp_snapshot.clone(),
            key.session.clone(),
        );
    let hook_repo_root = config_root_for_hook
        .as_deref()
        .map(crate::config::hooks::resolve_repo_root);
    let hook_common = hooks::build_common_context(
        state,
        key.pane,
        &key.session,
        Some(key.generation.to_string()),
        &prepared.cwd,
        hook_repo_root.as_deref(),
        &frozen,
    );
    let hook_default_model = Some(hooks::frozen_to_hook_model_target(&frozen));
    let mcp_wait_spec = {
        let disabled = state
            .pane_anywhere(key.pane)
            .map(|pane| pane.lx.disabled_mcp_servers())
            .cloned()
            .unwrap_or_default();
        mcp::pending_wait_spec_for_snapshot(
            persistence,
            &mcp_snapshot,
            config_root_for_hook.as_deref(),
            &disabled,
        )
    };
    let initial_mcp_snapshot = std::sync::Arc::clone(&mcp_snapshot);
    let hook_mcp = Some(hooks::make_mcp_executor(mcp_snapshot, &key.session));
    let session_start_source = streams.hooks.take_session_start_source(&key.session);
    streams.hooks.register_turn(
        key.clone(),
        hooks::TurnHookBinding {
            pane: key.pane,
            workspace: session_key.clone(),
            repo_root: hook_repo_root.clone(),
            common: hook_common.clone(),
            default_model: hook_default_model.clone(),
            mcp_executor: hook_mcp.clone(),
            cancel: cancel.clone(),
        },
    );
    let hook_engine = streams.hooks.engine_for_repo(hook_repo_root.as_deref());
    let hook_workspace = session_key;
    let provider = frozen.provider.clone();
    let transport = frozen.transport.clone();
    let base_url = frozen.base_url.clone();
    let api_key = frozen.api_key.clone();
    let idle_timeout = Duration::from_millis(frozen.idle_timeout_ms);
    let net_sender = sender.clone();
    let stream_key = key.clone();
    let stream_log = crate::chat::client::StreamLog {
        kind: "chat",
        pane: Some(key.pane.raw()),
        session_id: Some(key.session.clone()),
        turn_index,
        generation: Some(key.generation),
        on_usage_committed: Some(super::usage_committed_notifier(sender)),
        ..crate::chat::client::StreamLog::default()
    };
    let mut executor = executor;
    tokio::spawn(async move {
        if let Some(wait_spec) = mcp_wait_spec {
            let refreshed = mcp::snapshot_for_manager_with_wait(
                crate::mcp::global_manager(),
                &wait_spec.root,
                wait_spec.servers,
                &wait_spec.disabled,
                mcp::COLD_START_WAIT_BUDGET,
            )
            .await;
            let merged = initial_mcp_snapshot.merge_monotonic(&refreshed);
            if !merged.tools().is_empty() || !merged.servers().is_empty() {
                if is_initial_system_tail_freeze {
                    prepared.context.replace_mcp_snapshot(&merged);
                    let merged_mcp_prompt = merged.instructions_prompt();
                    if let Ok(mut tails) = frozen_tails_handle.lock()
                        && let Some(entry) = tails.get_mut(&stream_key.session)
                        && entry.binding_key == frozen_binding_key
                    {
                        entry.mcp = merged_mcp_prompt.clone();
                        entry.last_announced_mcp = merged_mcp_prompt;
                    }
                }
                executor.set_mcp_snapshot(merged);
            }
        }
        if !hook_engine.is_empty() {
            let dispatch_ctx = hook_engine.dispatch_context(
                &hook_common,
                hook_default_model.clone(),
                hook_mcp.clone(),
            );
            if let Some(source) = session_start_source {
                let mut on_started = |summary: &crate::chat::hooks::HookRunSummary| {
                    let _ = net_sender.send(AppEvent::HookStarted {
                        pane: stream_key.pane,
                        session_id: stream_key.session.clone(),
                        summary: summary.clone(),
                    });
                };
                let mut on_completed = |summary: &crate::chat::hooks::HookRunSummary| {
                    let _ = net_sender.send(AppEvent::HookCompleted {
                        pane: stream_key.pane,
                        workspace: hook_workspace.clone(),
                        session_id: stream_key.session.clone(),
                        summary: summary.clone(),
                        contexts: Vec::new(),
                        persist: summary.should_show_card() || summary.merged_context().is_some(),
                    });
                };
                let out = crate::chat::hooks::events::session::run_session_start(
                    &dispatch_ctx,
                    hook_engine.handlers(),
                    &hook_common,
                    &source,
                    crate::chat::hooks::HookRunCallbacks {
                        on_started: Some(&mut on_started),
                        on_completed: Some(&mut on_completed),
                    },
                    cancel.clone(),
                )
                .await;
                if out.should_stop {
                    report_turn(
                        net_sender,
                        stream_key,
                        crate::chat::agent_loop::TurnSummary::interrupted(Usage::default())
                            .with_partial_reason("hook_stopped"),
                        turn_index,
                    );
                    return;
                }
                for ctx_item in out.additional_contexts {
                    prepared.context.insert_hook_context_before_last_user(
                        crate::chat::context::wrap_hook_context("SessionStart", &ctx_item.text),
                    );
                }
            }
            if !synthetic_report_for_hook {
                let mut on_started = |summary: &crate::chat::hooks::HookRunSummary| {
                    let _ = net_sender.send(AppEvent::HookStarted {
                        pane: stream_key.pane,
                        session_id: stream_key.session.clone(),
                        summary: summary.clone(),
                    });
                };
                let mut on_completed = |summary: &crate::chat::hooks::HookRunSummary| {
                    let _ = net_sender.send(AppEvent::HookCompleted {
                        pane: stream_key.pane,
                        workspace: hook_workspace.clone(),
                        session_id: stream_key.session.clone(),
                        summary: summary.clone(),
                        contexts: Vec::new(),
                        persist: summary.should_show_card() || summary.merged_context().is_some(),
                    });
                };
                let out = crate::chat::hooks::events::user_prompt::run_user_prompt_submit(
                    &dispatch_ctx,
                    hook_engine.handlers(),
                    &hook_common,
                    &draft_text_for_hook,
                    crate::chat::hooks::HookRunCallbacks {
                        on_started: Some(&mut on_started),
                        on_completed: Some(&mut on_completed),
                    },
                    cancel.clone(),
                )
                .await;
                if out.should_block {
                    report_turn(
                        net_sender,
                        stream_key,
                        crate::chat::agent_loop::TurnSummary::interrupted(Usage::default())
                            .with_partial_reason("hook_stopped"),
                        turn_index,
                    );
                    return;
                }
                for ctx_item in out.additional_contexts {
                    prepared.context.insert_hook_context_before_last_user(
                        crate::chat::context::wrap_hook_context("UserPromptSubmit", &ctx_item.text),
                    );
                }
            }
        }
        // 每次采样一次模型流；增量即时回投（打字机效果），整轮终态在 loop 结束时上报。
        // 每次采样前刷新 OAuth 凭证，防止长回合中途 access token 过期触发 401。
        let live_sender = net_sender.clone();
        let live_key = stream_key.clone();
        let stream_one =
            move |request: ChatRequest,
                  cancel: watch::Receiver<bool>,
                  confirm_tx: Option<crate::chat::client::ConfirmedToolSender>| {
                let sender = live_sender.clone();
                let key = live_key.clone();
                let provider = provider.clone();
                let transport = transport.clone();
                let base_url = base_url.clone();
                let api_key = api_key.clone();
                let stream_log = stream_log.clone();
                async move {
                    let emit =
                        request.purpose != crate::chat::events::RequestPurpose::CompactSummary;
                    let api_key = connect::chat_api_key(&provider, api_key).await;
                    crate::chat::client::run_stream_with_log_and_confirm(
                        &transport,
                        &base_url,
                        Some(api_key.as_str()),
                        idle_timeout,
                        request,
                        &stream_log,
                        cancel,
                        confirm_tx,
                        move |deltas| {
                            if !emit {
                                return;
                            }
                            let _ = sender.send(AppEvent::ChatNet(ChatNetEvent::Delta {
                                key: key.clone(),
                                deltas: deltas.to_vec(),
                            }));
                        },
                    )
                    .await
                }
            };
        let summary = host::drive_agent_turn_streaming(
            stream_key.clone(),
            prepared.context,
            net_sender.clone(),
            executor,
            stream_one,
            cancel,
        )
        .await;
        report_turn(net_sender, stream_key, summary, turn_index);
    });
    true
}

/// 追加一段运行上下文摘要（非空块之间空行分隔）。
fn append_summary(summary: &mut Option<String>, block: &str) {
    let text = summary.get_or_insert_with(String::new);
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(block);
}

fn plan_summary_fallback(plan: &Option<crate::app::state::PlanSnapshotView>) -> Option<String> {
    let plan = plan.as_ref().filter(|plan| !plan.is_empty())?;
    let mut lines = vec!["[local runtime] current todo:".to_string()];
    for (step, status) in plan.steps.iter().take(16) {
        let marker = text::agent::plan_marker(*status);
        lines.push(format!("- {marker} {step}"));
    }
    Some(lines.join("\n"))
}

/// 校验窗格当前切换目录仍存在；若 `active_cwd` 已失效，则自动回退到启动目录、清理 DB 覆盖并弹窗格告警
/// （不干扰仍有效的 `mention_cwd`）；同时独立清理已失效的 `mention_cwd`。
///
/// 返回 `true` 仅表示 `active_cwd` 已失效并被回退到启动目录。
pub(super) fn validate_pane_active_cwd(
    state: &mut AppState,
    persistence: &Persistence,
    pane: PaneId,
    workspace: Option<&std::path::Path>,
    session_id: Option<&str>,
) -> bool {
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
        None => vec![pane],
    };
    // 独立检查并清理已失效的 `mention_cwd`（与 `active_cwd` 解耦）。
    for &target_pane in &panes {
        let stale_mention = state
            .pane_anywhere(target_pane)
            .and_then(|target| target.lx.cwd_switch.mention_cwd.as_deref())
            .is_some_and(|dir| !dir.is_dir());
        if stale_mention {
            if let Some(target) = state.pane_mut_anywhere(target_pane) {
                target.lx.cwd_switch.mention_cwd = None;
            }
            update::sync_lx_mention_root(state, target_pane);
            update::refresh_lx_status(state, target_pane);
            update::mark_pane_layout_dirty(state, target_pane);
        }
    }
    let Some(missing) = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.cwd_switch.active_cwd.clone())
        .filter(|dir| !dir.is_dir())
    else {
        return false;
    };
    let startup = state
        .workspace_cwd_for_pane(pane)
        .or_else(|| workspace.map(std::path::Path::to_path_buf));
    if let (Some(ws), Some(sid)) = (workspace, session_id)
        && let Err(error) = persistence.set_session_cwd(ws, sid, None)
    {
        tracing::warn!(
            target: "lx::agent",
            pane = pane.raw(),
            session = %sid,
            code = error.code(),
            "failed to clear missing session cwd"
        );
    }
    if let Some(startup_dir) = startup.as_deref() {
        update::apply_session_cwd_switched(
            state,
            pane,
            session_id,
            startup_dir,
            None,
            false,
            false,
        );
    }
    for target_pane in panes {
        let mut changed = false;
        if let Some(target) = state.pane_mut_anywhere(target_pane) {
            if target.lx.cwd_switch.active_cwd.take().is_some() {
                changed = true;
            }
            let before = target.lx.cwd_switch.approved_external_dirs.len();
            target
                .lx
                .cwd_switch
                .approved_external_dirs
                .retain(|dir| dir.is_dir());
            changed |= target.lx.cwd_switch.approved_external_dirs.len() != before;
        }
        changed |= update::sync_lx_mention_root(state, target_pane);
        if changed {
            update::refresh_lx_status(state, target_pane);
            update::mark_pane_layout_dirty(state, target_pane);
        }
    }
    let startup_display = startup
        .as_deref()
        .map(crate::chat::tools::cwd::abbreviate_home)
        .unwrap_or_default();
    update::show_lx_toast(
        state,
        pane,
        Toast::new(
            ToastKind::Warning,
            text::cwd_missing_reverted_toast(
                &crate::chat::tools::cwd::abbreviate_home(&missing),
                &startup_display,
            ),
            Some(pane),
            Instant::now(),
        ),
    );
    true
}

/// 冻结会话首轮静态系统提示尾段（`instructions` / `skills` / `mcp`）；
/// 后续轮次在相同 `(provider, model, variant, active_checkpoint_id)` 下沿用冻结基线，
/// 将任何增量变化（如异步 MCP 晚连或切目录新规则）作为尾部摘要追尾，避免 `tail_changed` 击穿缓存。
pub(super) fn resolve_frozen_system_tail(
    existing: Option<&crate::app::state::lx::chat::FrozenSystemTail>,
    binding_key: (String, String, Option<String>, Option<String>),
    live_instructions: Option<String>,
    live_skills: Option<String>,
    live_mcp: Option<String>,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Vec<String>,
    crate::app::state::lx::chat::FrozenSystemTail,
    bool,
) {
    if let Some(prev) = existing
        && prev.binding_key == binding_key
    {
        let mut next = prev.clone();
        let mut tail_updates = Vec::new();
        if live_instructions != next.last_announced_instructions {
            match live_instructions {
                Some(ref updated) => {
                    tail_updates.push(format!("Updated project instructions:\n{updated}"));
                }
                None => tail_updates.push("Project instructions cleared.".to_string()),
            }
            next.last_announced_instructions = live_instructions;
        }
        if live_skills != next.last_announced_skills {
            match live_skills {
                Some(ref updated) => {
                    tail_updates.push(format!("Updated skills catalog:\n{updated}"));
                }
                None => tail_updates.push("Skills catalog cleared.".to_string()),
            }
            next.last_announced_skills = live_skills;
        }
        if live_mcp != next.last_announced_mcp {
            match live_mcp {
                Some(ref updated) => {
                    tail_updates.push(format!("Updated MCP instructions:\n{updated}"));
                }
                None => tail_updates.push("MCP instructions cleared.".to_string()),
            }
            next.last_announced_mcp = live_mcp;
        }
        return (
            next.instructions.clone(),
            next.skills.clone(),
            next.mcp.clone(),
            tail_updates,
            next,
            false,
        );
    }
    let frozen = crate::app::state::lx::chat::FrozenSystemTail {
        binding_key,
        instructions: live_instructions.clone(),
        skills: live_skills.clone(),
        mcp: live_mcp.clone(),
        last_announced_instructions: live_instructions.clone(),
        last_announced_skills: live_skills.clone(),
        last_announced_mcp: live_mcp.clone(),
    };
    (
        live_instructions,
        live_skills,
        live_mcp,
        Vec::new(),
        frozen,
        true,
    )
}

/// 将历史消息中的 `@file` 附件、已完成文件工具路径与 `search` 命中文件种子注入 `ReadRegistry`。
///
/// 按时间线还原每条历史消息发生时的真实 `cwd`（结合 `workspace_root`、`cwd_switches` 与消息内
/// 已完成的 `change_directory` 工具），避免 `change_directory` 之后把早期相对路径拼错导致 `write` 误拦。
fn seed_known_paths_from_history(
    reads: &crate::chat::tools::ReadRegistry,
    workspace_root: &std::path::Path,
    current_cwd: &std::path::Path,
    cwd_switches: &[crate::app::state::CwdSwitchNoticeView],
    messages: &[crate::app::state::ChatMessageView],
) {
    use crate::app::state::{AssistantStepView, ToolDetailView, ToolStatus};

    for msg in messages {
        // 取早于当前消息的最近一次显式目录切换作为本消息起点 cwd；
        // 若全会话无 `cwd_switches`（含草稿期 `/cd`），沿用 `current_cwd`，否则回退工作区根目录。
        let mut msg_cwd = cwd_switches
            .iter()
            .rfind(|sw| sw.sequence < msg.sequence && !sw.to_cwd.trim().is_empty())
            .map(|sw| std::path::PathBuf::from(&sw.to_cwd))
            .unwrap_or_else(|| {
                if cwd_switches.is_empty() {
                    current_cwd.to_path_buf()
                } else {
                    workspace_root.to_path_buf()
                }
            });
        for att in &msg.attachments {
            if let Some(src) = att.source_path.as_deref() {
                reads.seed_known_path(&msg_cwd, src);
            }
        }
        let mut auto_cd_prev_cwd: std::collections::HashMap<String, std::path::PathBuf> =
            std::collections::HashMap::new();
        for idx in msg.display_step_indices() {
            let Some(step) = msg.steps.get(idx) else {
                continue;
            };
            let AssistantStepView::Tool { call, .. } = step else {
                continue;
            };
            if call.status != ToolStatus::Completed {
                continue;
            }
            if call.name == "change_directory" {
                let prev_cwd = msg_cwd.clone();
                if let Some(result_json) = call.result_json.as_deref()
                    && let Ok(val) = serde_json::from_str::<serde_json::Value>(result_json)
                    && let Some(to) = val.get("to").and_then(serde_json::Value::as_str)
                    && !to.trim().is_empty()
                {
                    msg_cwd = std::path::PathBuf::from(to);
                } else if let Ok(val) =
                    serde_json::from_str::<serde_json::Value>(&call.arguments_json)
                    && let Some(dir) = val.get("directory").and_then(serde_json::Value::as_str)
                    && !dir.trim().is_empty()
                {
                    let next = std::path::Path::new(dir);
                    msg_cwd = if next.is_absolute() {
                        next.to_path_buf()
                    } else {
                        crate::platform::sandbox::roots::normalize_path(&msg_cwd.join(next))
                    };
                }
                if let Some(parent_cid) =
                    crate::chat::tools::cwd::auto_switch_parent_call_id(&call.call_id)
                {
                    auto_cd_prev_cwd.insert(parent_cid.to_string(), prev_cwd);
                }
                continue;
            }
            let prev_cwd = auto_cd_prev_cwd.get(&call.call_id);
            let seed = |p: &str| {
                reads.seed_known_path(&msg_cwd, p);
                if let Some(prev) = prev_cwd
                    && prev != &msg_cwd
                {
                    reads.seed_known_path(prev, p);
                }
            };
            if matches!(
                call.name.as_str(),
                "read" | "edit" | "apply_patch" | "write"
            ) {
                if let Some(summary) = call.summary.as_deref()
                    && let Some(p) = summary.path.as_deref()
                {
                    seed(p);
                }
                if let Some(ToolDetailView::File(file_view)) = call.detail.as_deref() {
                    for file in &file_view.files {
                        seed(&file.path);
                    }
                }
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&call.arguments_json)
                    && let Some(p) = val.get("path").and_then(serde_json::Value::as_str)
                {
                    seed(p);
                }
            } else if matches!(call.name.as_str(), "search" | "glob")
                && let Some(ToolDetailView::Search(search_view)) = call.detail.as_deref()
            {
                for m in &search_view.matches {
                    seed(&m.path);
                }
            }
        }
    }
}
