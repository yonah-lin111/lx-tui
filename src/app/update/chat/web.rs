//! AI Web 入口：纯内存会话提交、状态行同步与 `/new` 网页会话重置。
//!
//! 网页端对话由事件层驱动 `ego-browser` 完成；本模块只更新展示状态并入队效应，
//! 不读写 SQLite，也不注入 `lx` 系统提示词或本地工具。

use crate::app::effects::Effect;
use crate::app::state::{
    AppState, AssistantStepView, ChatMessageView, ChatPartView, InputHintLevel, Lx, RequestKey,
    RequestState, SlashPanel,
};
use crate::chat::events::PartKind;
use crate::tiling::PaneId;
use crate::ui::text;

pub use crate::app::state::{
    AI_WEB_DEEPSEEK_SESSION_PREFIX, AI_WEB_GEMINI_SESSION_PREFIX, AI_WEB_GROK_SESSION_PREFIX,
    AI_WEB_SESSION_PREFIX, ai_web_remote_session, is_ai_web_session,
};

/// 提取云端真实会话 ID（若已关联 DeepSeek、Gemini 或 Grok 云端会话）。
pub fn ai_web_remote_session_id(session_id: &str) -> Option<&str> {
    ai_web_remote_session(session_id).map(|(_, id)| id)
}

/// 状态行展示站点/模型名、思考等级（variant）与流状态，隐藏 API 供应商与上下文占用。
pub fn apply_ai_web_status(lx: &mut Lx) {
    lx.sync_ai_web_status();
}

/// AI Web 助手消息气泡顶部的模型显示标签。
fn ai_web_assistant_label(
    site: crate::app::state::AiWebSite,
    config: crate::app::state::AiWebConfig,
) -> String {
    let model = match site {
        crate::app::state::AiWebSite::Deepseek => text::AI_WEB_SITE_DEEPSEEK,
        crate::app::state::AiWebSite::Gemini => config.gemini_model.id(),
        crate::app::state::AiWebSite::Grok => config.grok_model.id(),
    };
    text::ai_web_model_label(site, model)
}

/// AI Web 发送：直接构造内存态 user + streaming assistant 消息并入队网页流。
///
/// 支持单行 `/model`、`/new`（`/clear`）、`/resume`（`/session`）、`/rewind`（`/undo`）；
/// `/rename`（`/title`）已在上游 `try_submit_rename_command` 处理。
pub fn try_send_ai_web(
    state: &mut AppState,
    pane: PaneId,
    draft: String,
    busy: bool,
    generation: u64,
) -> bool {
    if super::web_report::try_submit(state, pane, &draft) {
        return true;
    }
    if draft.is_empty() || busy {
        return false;
    }
    if state
        .pane_anywhere(pane)
        .is_some_and(|t| t.lx.chat.loading_session)
    {
        super::session::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_CHAT_SESSION_BUSY,
        );
        return true;
    }
    if !draft.contains('\n') && draft.trim_start().starts_with('/') {
        let trimmed = draft.trim();
        let after_slash = trimmed.trim_start_matches('/');
        let first_word = after_slash.split_whitespace().next().unwrap_or("");
        let has_args = after_slash.split_whitespace().nth(1).is_some();
        if !first_word.is_empty() && !first_word.contains('/') {
            if !has_args {
                if first_word.eq_ignore_ascii_case("model") {
                    super::slash::clear_lx_input(state, pane);
                    super::slash::open_model_picker(state, pane);
                    return true;
                }
                if first_word.eq_ignore_ascii_case("new")
                    || first_word.eq_ignore_ascii_case("clear")
                {
                    super::slash::clear_lx_input(state, pane);
                    super::session::new_session(state, pane);
                    return true;
                }
                if first_word.eq_ignore_ascii_case("resume")
                    || first_word.eq_ignore_ascii_case("session")
                {
                    super::slash::clear_lx_input(state, pane);
                    super::slash::open_history(state, pane);
                    return true;
                }
                if first_word.eq_ignore_ascii_case("rewind")
                    || first_word.eq_ignore_ascii_case("undo")
                {
                    super::slash::clear_lx_input(state, pane);
                    rewind_ai_web(state, pane);
                    return true;
                }
                if first_word.eq_ignore_ascii_case("exit")
                    && state
                        .pane_anywhere(pane)
                        .is_some_and(|target| !target.lx.web_only)
                {
                    return super::slash::apply_slash_command(
                        state,
                        pane,
                        crate::app::state::SlashCommand::Exit,
                    );
                }
            }
            if !SlashPanel::commands_matching(&format!("/{first_word}")).is_empty() {
                super::session::show_lx_hint(
                    state,
                    pane,
                    InputHintLevel::Warning,
                    text::LX_WEB_ALLOWED_CMDS,
                );
                return true;
            }
            super::session::show_lx_hint(
                state,
                pane,
                InputHintLevel::Warning,
                text::chat::unknown_command(trimmed),
            );
            return true;
        }
    }
    if state
        .pane_anywhere(pane)
        .is_some_and(|t| t.lx.web_report.is_some())
    {
        super::session::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::detail::LX_WEB_REPORT_RUNNING,
        );
        return true;
    }
    let reference_root = state
        .web_reference_root_for_pane(pane)
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let session_preview = state
        .pane_anywhere(pane)
        .and_then(|t| t.lx.chat.session_id.as_deref())
        .filter(|s| is_ai_web_session(s))
        .map(str::to_string)
        .unwrap_or_else(|| format!("{AI_WEB_SESSION_PREFIX}{}-{generation}", pane.raw()));
    let (cloud_files, mention_ranges) = state
        .pane_anywhere(pane)
        .map(|t| {
            let ranges = if t.lx.input.trim() == draft {
                crate::chat::prepare::tracked_mention_ranges_for_trimmed(
                    &t.lx.input,
                    t.lx.tracked_spans(),
                )
            } else {
                Vec::new()
            };
            (t.lx.ai_web_edit_cloud_files.clone(), ranges)
        })
        .unwrap_or_default();
    let user_id = format!("{session_preview}-u-{generation}");
    let prepared = match crate::chat::prepare::prepare_ai_web_message_with_spans(
        &reference_root,
        &user_id,
        &draft,
        &cloud_files,
        &mention_ranges,
    ) {
        Ok(prepared) => prepared,
        Err(err) => {
            let msg = match err {
                crate::chat::AiWebPrepareError::FolderUnsupported => {
                    text::LX_AI_WEB_FOLDER_UNSUPPORTED
                }
                crate::chat::AiWebPrepareError::FileNotFound => text::LX_AI_WEB_FILE_NOT_FOUND,
                crate::chat::AiWebPrepareError::LocalReferenceUnsupported => {
                    text::LX_AI_WEB_LOCAL_REF_UNSUPPORTED
                }
            };
            super::session::show_lx_hint(state, pane, InputHintLevel::Warning, msg);
            return true;
        }
    };
    if prepared.web_prompt.is_empty() && prepared.files.is_empty() && prepared.keep_files.is_empty()
    {
        return false;
    }
    let draft_spans = state
        .pane_anywhere(pane)
        .and_then(|t| {
            crate::app::state::PromptHistoryEntry::normalized(&t.lx.input, t.lx.tracked_spans())
        })
        .map(|entry| entry.spans)
        .unwrap_or_default();
    crate::app::update::pane::record_main_history(state, &draft, &draft_spans);
    let (site, is_first_turn) = match state.pane_anywhere(pane) {
        Some(target) => {
            let no_remote_session = target
                .lx
                .chat
                .session_id
                .as_deref()
                .and_then(ai_web_remote_session)
                .is_none();
            let no_completed_reply = !target
                .lx
                .chat
                .messages
                .iter()
                .any(|m| m.role == "assistant" && m.status == "complete");
            let first_turn =
                target.lx.chat.messages.is_empty() || (no_remote_session && no_completed_reply);
            (target.lx.ai_web_site, first_turn)
        }
        None => return false,
    };
    let injected_prompt = is_first_turn
        .then(|| state.ai_web_prompts.active_prompt(site).map(str::to_string))
        .flatten();
    let wire_prompt = match injected_prompt.as_deref() {
        Some(sys) => crate::chat::prepare::wrap_ai_web_prompt(sys, &prepared.web_prompt),
        None => prepared.web_prompt,
    };
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if is_first_turn {
        target.lx.ai_web_session_prompt_injected = Some(injected_prompt.is_some());
    }
    let config = target.lx.ai_web_config;
    let (model_id, thinking_id) = config.active_model_and_thinking(site);
    let assistant_model_label = ai_web_assistant_label(site, config);
    let edit_user_index = target.lx.ai_web_edit_user_index.take();
    target.lx.ai_web_edit_cloud_files.clear();
    target.lx.clear();
    target.lx.end_history_browse();
    target.lx.clear_rewind();
    target.lx.chat.loading_session = false;
    target.lx.chat.generation_counter = generation;
    target.lx.chat.stop_armed_at = None;
    target.lx.chat.clear_turn_loading_state();
    target.lx.chat.main_stopped = false;
    let session_id = match target.lx.chat.session_id.as_deref() {
        Some(session) if is_ai_web_session(session) => session.to_string(),
        _ => {
            target.lx.chat.session_id = Some(session_preview.clone());
            session_preview
        }
    };
    let base_seq = target.lx.chat.messages.last().map_or(0, |m| m.sequence);
    let turn_index = target
        .lx
        .chat
        .messages
        .last()
        .map_or(0, |m| m.turn_index.saturating_add(1));
    let assistant_id = format!("{session_id}-a-{generation}");
    let now_ms = crate::db::now_ms();
    target.lx.ai_web_site_focus = false;
    target.lx.chat.messages.push(ChatMessageView {
        sequence: base_seq + 1,
        id: user_id.clone(),
        kind: "chat".into(),
        role: "user".into(),
        status: "complete".into(),
        turn_index,
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: draft,
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            },
        }],
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: prepared.attachments,
        turn_output_tokens: None,
        decode_ms: None,
        turn_context: None,
    });
    target.lx.chat.messages.push(ChatMessageView {
        sequence: base_seq + 2,
        id: assistant_id.clone(),
        kind: "chat".into(),
        role: "assistant".into(),
        status: "streaming".into(),
        turn_index,
        shell: None,
        steps: Vec::new(),
        model_label: Some(assistant_model_label),
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_output_tokens: None,
        decode_ms: None,
        turn_context: None,
    });
    target.lx.chat.set_message_time(&user_id, now_ms);
    target.lx.chat.set_message_time(&assistant_id, now_ms);
    target.lx.chat.follow_bottom = true;
    target.lx.chat.reset_step_usage();
    let key = RequestKey {
        pane,
        session: session_id,
        generation,
    };
    target.lx.chat.request = RequestState::Streaming {
        key: key.clone(),
        assistant_id,
    };
    state.effects.push(Effect::StartAiWebStream {
        key,
        site,
        model: model_id.to_string(),
        thinking: thinking_id.to_string(),
        prompt: wire_prompt,
        files: prepared.files,
        keep_files: prepared.keep_files,
        edit_user_index,
    });
    super::refresh_lx_status(state, pane);
    true
}

/// AI Web `/rewind`（`/undo`）：一键撤回最新一轮问答并将用户原文回填输入框，
/// 标记下一轮发送在网页端原地编辑该条用户消息以对齐云端分支。
pub fn rewind_ai_web(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    if target.lx.chat.request.is_busy()
        || target.lx.chat.has_running_shell()
        || target.lx.chat.loading_session
    {
        super::session::show_lx_hint(state, pane, InputHintLevel::Warning, text::LX_REWIND_FAILED);
        return true;
    }
    if target.lx.web_report.is_some() {
        super::session::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::detail::LX_WEB_REPORT_RUNNING,
        );
        return true;
    }
    let Some(last_user_idx) = target
        .lx
        .chat
        .messages
        .iter()
        .rposition(|message| message.role == "user" && !message.is_user_shell())
    else {
        super::session::show_lx_hint(state, pane, InputHintLevel::Warning, text::LX_REWIND_FAILED);
        return true;
    };
    // Grok 的编辑态不会带回原附件：带附件的轮次拒绝撤回，避免本地视图与云端分支静默错位。
    if target.lx.ai_web_site == crate::app::state::AiWebSite::Grok
        && !target.lx.chat.messages[last_user_idx]
            .attachments
            .is_empty()
    {
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.clear_rewind();
            target.lx.slash = None;
        }
        super::session::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_AI_WEB_GROK_REWIND_ATTACHMENTS,
        );
        return true;
    }
    // Grok 的 Edit 会清空旧用户消息并追加新轮次，无法原地替换。这里保留旧轮次，
    // 只回填最后一条用户文本；下一次发送走普通追加，保证本地与云端历史一致。
    if target.lx.ai_web_site == crate::app::state::AiWebSite::Grok {
        let user_text = target.lx.chat.messages[last_user_idx].text();
        {
            let Some(target) = state.pane_mut_anywhere(pane) else {
                return false;
            };
            target.lx.ai_web_edit_user_index = None;
            target.lx.ai_web_edit_cloud_files.clear();
            target.lx.clear_rewind();
            target.lx.slash = None;
            target.lx.replace_input(&user_text);
            target.lx.chat.follow_bottom = true;
        }
        crate::app::update::clear_lx_selection_for(state, pane);
        super::session::show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::LX_AI_WEB_GROK_REWIND_RETRY,
        );
        super::refresh_lx_status(state, pane);
        return true;
    }
    let user_text = target.lx.chat.messages[last_user_idx].text();
    let cloud_files: Vec<String> = target.lx.chat.messages[last_user_idx]
        .attachments
        .iter()
        .filter(|att| att.source_path.is_none())
        .map(|att| att.label.clone())
        .collect();
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    target.lx.chat.messages.truncate(last_user_idx);
    // 被截断消息的原图元数据必须一并清理，避免 `/rewind` 后旧附件 ID 残留。
    target.lx.chat.image_originals.retain(|att_id, _| {
        target
            .lx
            .chat
            .messages
            .iter()
            .any(|m| m.attachments.iter().any(|a| &a.id == att_id))
    });
    if target.lx.chat.messages.is_empty() {
        target.lx.chat.session_title = None;
        target.lx.chat.session_title_palette = 0;
        target.lx.ai_web_session_prompt_injected = None;
    }
    let remaining_users = target
        .lx
        .chat
        .messages
        .iter()
        .filter(|message| message.role == "user" && !message.is_user_shell())
        .count();
    target.lx.ai_web_edit_user_index = Some(remaining_users);
    target.lx.ai_web_edit_cloud_files = cloud_files;
    target.lx.clear_rewind();
    target.lx.slash = None;
    target.lx.replace_input(&user_text);
    target.lx.chat.follow_bottom = true;
    crate::app::update::clear_lx_selection_for(state, pane);
    super::refresh_lx_status(state, pane);
    true
}

/// 网页端实时生成图片落盘后回填到当前助手消息的附件列表。
pub fn on_ai_web_image_generated(
    state: &mut AppState,
    key: &RequestKey,
    img: crate::chat::web::AiWebGeneratedImage,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(key.pane) else {
        return false;
    };
    if target.lx.chat.session_id.as_deref() != Some(key.session.as_str()) {
        return false;
    }
    let site = target.lx.ai_web_site;
    let session_id = target.lx.chat.session_id.clone().unwrap_or_default();
    let Some(assistant) = target
        .lx
        .chat
        .messages
        .iter_mut()
        .rev()
        .find(|message| message.role == "assistant")
    else {
        return false;
    };
    let pos = i64::try_from(assistant.attachments.len()).unwrap_or(0);
    let att_id = format!("{}-img-{}", assistant.id, assistant.attachments.len());
    let original_url = img.original_url.unwrap_or_default();
    let preview_url = img.preview_url.unwrap_or_default();
    let file_stem = img
        .file_stem
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{}-orig", img.label));
    assistant
        .attachments
        .push(crate::db::chat::MessageAttachmentMeta {
            id: att_id.clone(),
            position: pos,
            kind: crate::db::chat::MessageAttachmentKind::Image,
            label: img.label,
            marker_start: None,
            marker_end: None,
            source_path: img.path.filter(|p| !p.is_empty()),
            mime: None,
            width: None,
            height: None,
        });
    if !original_url.is_empty() || !preview_url.is_empty() {
        target.lx.chat.image_originals.insert(
            att_id,
            crate::app::state::GeneratedImageOriginal {
                site,
                session_id,
                original_url,
                fallback_url: preview_url,
                file_stem,
                state: crate::app::state::OriginalImageDownloadState::Idle,
            },
        );
    }
    target.lx.chat.follow_bottom = true;
    true
}

/// 触发下载 AI Web 生成图片的原图（或已下载时直接在资源管理器中定位原图）。
pub fn trigger_ai_web_original_image_download(
    state: &mut AppState,
    pane: PaneId,
    attachment_id: &str,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(orig) = target.lx.chat.image_originals.get_mut(attachment_id) else {
        return false;
    };
    match &orig.state {
        crate::app::state::OriginalImageDownloadState::Downloading => false,
        crate::app::state::OriginalImageDownloadState::Downloaded { path } => {
            let path = std::path::PathBuf::from(path);
            state.effects.push(Effect::RevealInFileManager { path });
            true
        }
        crate::app::state::OriginalImageDownloadState::Idle => {
            orig.state = crate::app::state::OriginalImageDownloadState::Downloading;
            let effect = Effect::DownloadAiWebOriginalImage {
                pane,
                session_id: orig.session_id.clone(),
                attachment_id: attachment_id.to_string(),
                site: orig.site,
                original_url: orig.original_url.clone(),
                fallback_url: orig.fallback_url.clone(),
                file_stem: orig.file_stem.clone(),
            };
            state.effects.push(effect);
            true
        }
    }
}

/// 原图下载完成：切换按钮为 `[✓ Downloaded]` 并在窗格内显示保存路径提示。
pub fn on_ai_web_original_image_downloaded(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    attachment_id: &str,
    path: String,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(orig) = target.lx.chat.image_originals.get_mut(attachment_id) else {
        return false;
    };
    // 下载效应冻结的是点击时刻的会话 ID：首轮生图可能在 `SessionBound` 前触发下载，
    // 回执到达时窗格已升级为云端真实 ID。只要窗格仍处于同一会话（当前 ID 或原图项
    // 记录的 ID 任一匹配）就接受回执，避免按钮永久卡在 `[downloading...]`。
    if target.lx.chat.session_id.as_deref() != Some(session_id)
        && target.lx.chat.session_id.as_deref() != Some(orig.session_id.as_str())
    {
        return false;
    }
    orig.state = crate::app::state::OriginalImageDownloadState::Downloaded { path: path.clone() };
    crate::app::update::show_lx_toast(
        state,
        pane,
        crate::app::toast::Toast::new(
            crate::app::toast::ToastKind::Default,
            format!("Saved original image to {path}"),
            Some(pane),
            std::time::Instant::now(),
        ),
    );
    true
}

/// 原图下载失败：恢复按钮为 `[Download original]` 并在窗格内提示错误。
pub fn on_ai_web_original_image_download_failed(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    attachment_id: &str,
    message: String,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(orig) = target.lx.chat.image_originals.get_mut(attachment_id) else {
        return false;
    };
    // 失败回执同样可能携带绑定前的临时会话 ID：附件存在即恢复按钮，
    // 避免 `SessionBound` 竞态下永久停留在 `[downloading...]`。
    orig.state = crate::app::state::OriginalImageDownloadState::Idle;
    let same_session = target.lx.chat.session_id.as_deref() == Some(session_id)
        || target.lx.chat.session_id.as_deref() == Some(orig.session_id.as_str());
    if !same_session {
        return false;
    }
    crate::app::update::show_lx_toast(
        state,
        pane,
        crate::app::toast::Toast::new(
            crate::app::toast::ToastKind::Danger,
            message,
            Some(pane),
            std::time::Instant::now(),
        ),
    );
    true
}

/// 网页端首轮生成后绑定云端真实会话 ID 与自动标题。
pub fn on_ai_web_session_bound(
    state: &mut AppState,
    pane: PaneId,
    from_session_id: &str,
    session_id: String,
    title: Option<String>,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let current = target.lx.chat.session_id.as_deref();
    if current != Some(from_session_id) && current != Some(session_id.as_str()) {
        return false;
    }
    let mut changed = target.lx.chat.session_id.as_deref() != Some(session_id.as_str());
    target.lx.chat.session_id = Some(session_id.clone());
    if let Some(report) = target.lx.web_report.as_mut()
        && report.source_session_id.as_deref() == Some(from_session_id)
    {
        report.source_session_id = Some(session_id.clone());
        changed = true;
    }
    for orig in target.lx.chat.image_originals.values_mut() {
        if orig.session_id == from_session_id {
            orig.session_id.clone_from(&session_id);
        }
    }
    if !target.lx.chat.messages.is_empty()
        && target.lx.chat.session_title.is_none()
        && let Some(title) = title
    {
        changed |= target.lx.chat.set_session_title(Some(title));
    }
    crate::app::update::mark_pane_layout_dirty(state, pane);
    changed
}

/// `/resume` 选中云端会话后重建窗格消息视图。
pub fn on_ai_web_session_loaded(
    state: &mut AppState,
    pane: PaneId,
    session_id: String,
    title: Option<String>,
    messages: Vec<crate::chat::web::AiWebHistoryMessage>,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    // 用户可能在云端历史返回前切换入口/站点，此时 `loading_session` 已被清空；
    // 迟到的结果不得覆盖当前窗格或把站点改回去。
    if !target.lx.chat.loading_session {
        return false;
    }
    if let Some((site, _)) = ai_web_remote_session(&session_id) {
        target.lx.entry = crate::app::state::LxEntry::AiWeb;
        target.lx.ai_web_site = site;
    }
    let site_label = ai_web_assistant_label(target.lx.ai_web_site, target.lx.ai_web_config);
    target.lx.chat.reset_session_view();
    target.lx.pending_actions.clear();
    target.lx.clear_agents();
    target.lx.compact.reset();
    target.lx.model_switch.reset();
    target.lx.cwd_switch.reset();
    target.lx.session_workspace_override = None;
    target.lx.recap.reset();
    target.lx.usage_cards.reset();
    target.lx.clear_rewind();
    target.lx.web_report = None;
    target.lx.ai_web_site_focus = false;
    target.lx.ai_web_edit_user_index = None;
    target.lx.ai_web_edit_cloud_files.clear();
    target.lx.ai_web_session_prompt_injected = None;
    target.lx.chat.session_id = Some(session_id.clone());
    target.lx.chat.set_session_title(title);

    let mut views = Vec::with_capacity(messages.len());
    let mut turn_index: i64 = 0;
    let mut first_user_injected: Option<bool> = None;
    for (idx, item) in messages.into_iter().enumerate() {
        let sequence = i64::try_from(idx + 1).unwrap_or(1);
        let msg_id = format!("{session_id}-m-{}", idx + 1);
        if item.role == "user" {
            if idx > 0 {
                turn_index = turn_index.saturating_add(1);
            }
            let (stripped_text, was_injected) =
                crate::chat::prepare::strip_ai_web_injected_prompt(&item.text);
            if first_user_injected.is_none() {
                first_user_injected = Some(was_injected);
            }
            let mut raw_content = if stripped_text.trim().is_empty() {
                String::new()
            } else {
                stripped_text.trim_end().to_string()
            };
            let mut attachments = Vec::with_capacity(item.files.len());
            for (att_idx, name) in item.files.into_iter().enumerate() {
                let is_img = crate::chat::is_image_filename(&name);
                let kind = if is_img {
                    crate::db::chat::MessageAttachmentKind::Image
                } else {
                    crate::db::chat::MessageAttachmentKind::File
                };
                let tag = if is_img { "refer-image" } else { "refer-file" };
                if !raw_content.is_empty() && !raw_content.ends_with(' ') {
                    raw_content.push(' ');
                }
                let sanitized_name = name.replace(['\n', '\r', '\0'], " ");
                let encoded_name = crate::app::markdown::encode_path(&sanitized_name);
                let marker_start = raw_content.len();
                raw_content.push_str(&format!("@[{tag}]({encoded_name})"));
                let marker_end = raw_content.len();
                attachments.push(crate::db::chat::MessageAttachmentMeta {
                    id: format!("{msg_id}-att-{att_idx}"),
                    position: i64::try_from(att_idx).unwrap_or(0),
                    kind,
                    label: name,
                    marker_start: Some(marker_start),
                    marker_end: Some(marker_end),
                    source_path: None,
                    mime: None,
                    width: None,
                    height: None,
                });
            }
            views.push(ChatMessageView {
                sequence,
                id: msg_id.clone(),
                kind: "chat".into(),
                role: "user".into(),
                status: "complete".into(),
                turn_index,
                shell: None,
                steps: vec![AssistantStepView::Part {
                    position: 0,
                    part: ChatPartView {
                        kind: PartKind::Text,
                        content: raw_content,
                        provider_metadata_json: None,
                        started_at_ms: None,
                        ended_at_ms: None,
                        completed_at_ms: None,
                    },
                }],
                model_label: None,
                error_code: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                duration_ms: None,
                reports: Vec::new(),
                attachments,
                turn_output_tokens: None,
                decode_ms: None,
                turn_context: None,
            });
        } else {
            let mut steps = Vec::new();
            let completed_ms = item.created_at_ms.max(1);
            if !item.thinking.is_empty() {
                steps.push(AssistantStepView::Part {
                    position: 0,
                    part: ChatPartView {
                        kind: PartKind::Reasoning,
                        content: item.thinking,
                        provider_metadata_json: None,
                        started_at_ms: item.thinking_ms.map(|_| 0),
                        ended_at_ms: item.thinking_ms,
                        completed_at_ms: Some(completed_ms),
                    },
                });
            }
            let site = target.lx.ai_web_site;
            let mut attachments = Vec::with_capacity(item.images.len());
            for (att_idx, img) in item.images.into_iter().enumerate() {
                let att_id = format!("{msg_id}-img-{att_idx}");
                let original_url = img.original_url.unwrap_or_default();
                let preview_url = img.preview_url.unwrap_or_default();
                let file_stem = img
                    .file_stem
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("{}-orig", img.label));
                if !original_url.is_empty() || !preview_url.is_empty() {
                    target.lx.chat.image_originals.insert(
                        att_id.clone(),
                        crate::app::state::GeneratedImageOriginal {
                            site,
                            session_id: session_id.clone(),
                            original_url,
                            fallback_url: preview_url,
                            file_stem,
                            state: crate::app::state::OriginalImageDownloadState::Idle,
                        },
                    );
                }
                attachments.push(crate::db::chat::MessageAttachmentMeta {
                    id: att_id,
                    position: i64::try_from(att_idx).unwrap_or(0),
                    kind: crate::db::chat::MessageAttachmentKind::Image,
                    label: img.label,
                    marker_start: None,
                    marker_end: None,
                    source_path: img.path.filter(|p| !p.is_empty()),
                    mime: None,
                    width: None,
                    height: None,
                });
            }
            let text_content = if item.text.trim().is_empty() && !attachments.is_empty() {
                text::ai_web_generated_images_label(attachments.len())
            } else {
                item.text
            };
            if !text_content.is_empty() || steps.is_empty() {
                let position = i64::try_from(steps.len()).unwrap_or(0);
                steps.push(AssistantStepView::Part {
                    position,
                    part: ChatPartView {
                        kind: PartKind::Text,
                        content: text_content,
                        provider_metadata_json: None,
                        started_at_ms: None,
                        ended_at_ms: None,
                        completed_at_ms: Some(completed_ms),
                    },
                });
            }
            views.push(ChatMessageView {
                sequence,
                id: msg_id.clone(),
                kind: "chat".into(),
                role: "assistant".into(),
                status: "complete".into(),
                turn_index,
                shell: None,
                steps,
                model_label: Some(site_label.clone()),
                error_code: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                duration_ms: None,
                reports: Vec::new(),
                attachments,
                turn_output_tokens: None,
                decode_ms: None,
                turn_context: None,
            });
        }
        if item.created_at_ms > 0 {
            target.lx.chat.set_message_time(&msg_id, item.created_at_ms);
        }
    }
    target.lx.chat.messages = views;
    target.lx.ai_web_session_prompt_injected = first_user_injected;
    target.lx.chat.follow_bottom = true;
    crate::app::update::clear_lx_selection_for(state, pane);
    super::refresh_lx_status(state, pane);
    crate::app::update::mark_pane_layout_dirty(state, pane);
    true
}

/// Web 首页按 `Shift+Tab` 切换当前站点的提示词注入开关。
///
/// - 当前站点未配置提示词时：不切为 On，并在当前窗格内弹 Warning Toast；
/// - 已配置提示词时：翻转该站点 `enabled` 开关并入队 `Effect::SaveAiWebPromptEnabled` 持久化。
pub fn toggle_ai_web_prompt_injection(state: &mut AppState, pane: PaneId) -> bool {
    let Some(site) = state
        .pane_anywhere(pane)
        .filter(|target| target.lx.is_web_home_toggleable())
        .map(|target| target.lx.ai_web_site)
    else {
        return false;
    };
    if !state.ai_web_prompts.has_prompt(site) {
        crate::app::update::show_lx_toast(
            state,
            pane,
            crate::app::toast::Toast::new(
                crate::app::toast::ToastKind::Warning,
                text::lx_ai_web_prompt_not_configured(site),
                Some(pane),
                std::time::Instant::now(),
            ),
        );
        return true;
    }
    let next_enabled = !state.ai_web_prompts.site(site).enabled;
    state.ai_web_prompts.site_mut(site).enabled = next_enabled;
    state.effects.push(Effect::SaveAiWebPromptEnabled {
        site,
        enabled: next_enabled,
    });
    true
}

#[cfg(test)]
mod tests;
