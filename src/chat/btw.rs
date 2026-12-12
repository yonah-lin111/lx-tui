//! 旁路问答（`/btw`）的只读上下文装配。
//!
//! 边界（design D5/D8/D9）：
//! - 主历史只到所属 QA 结束，不包含后续主 QA 或其他 BTW；
//! - 被 `@` 的实例只引入自身任务记录与状态，不复制其父主对话；
//! - BTW 自身历史来自独立 child session，不写回原任务会话；
//! - 参考内容是带来源的只读资料，不是待执行的工具调用。

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use crate::chat::agent_loop::ModelContext;
use crate::chat::events::{ChatRequest, ModelItem, RequestPurpose};
use crate::db::Database;
use crate::db::chat::{BtwThreadView, ChatMessage, ModelSnapshot};

pub mod external_reader;
mod reference;
use reference::{CompactSummaryRef, ReferenceInput};

/// 为外部 Agent / 工作区级全局 BTW 组装带预算裁剪的 `<external-agent-context>` XML。
pub fn build_external_btw_reference(
    ctx: &external_reader::ExternalAgentContext,
    btw_messages: &[ChatMessage],
    context_limit: Option<u64>,
    fixed_prompt_chars: usize,
) -> String {
    reference::build_external_reference(ctx, btw_messages, context_limit, fixed_prompt_chars)
}

/// 被显式 `@` 的实例记录（只读资料）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtwAgentReference {
    /// 稳定实例 ID。
    pub agent_id: String,
    pub nickname: String,
    pub role: String,
    pub status: String,
    /// 该实例最近一次完整任务的摘要（不是半截回复）。
    pub summary: String,
}

/// 一次旁路问答的装配输入。
pub struct BtwContextInput<'a> {
    pub database: &'a Database,
    pub workspace: &'a Path,
    pub workspace_root: Option<&'a Path>,
    pub mention_root: Option<&'a Path>,
    pub parent_session_id: &'a str,
    pub qa_anchor_id: &'a str,
    pub child_session_id: &'a str,
    /// 本批次的 user 消息 ID：自身从该消息起不进入历史。
    pub current_user_message_id: &'a str,
    pub question: &'a str,
    pub answerer_label: &'a str,
    pub references: &'a [BtwAgentReference],
    pub model: &'a ModelSnapshot,
    pub variant_params: Option<serde_json::Value>,
    pub cwd: &'a Path,
    pub context_limit: Option<u64>,
    pub mcp: &'a crate::mcp::McpToolSnapshot,
    pub sandbox: &'a crate::config::sandbox::SandboxSettings,
}

/// 装配 BTW 的只读上下文。
pub fn assemble_btw_context(input: BtwContextInput<'_>) -> Result<ModelContext, String> {
    let (anchor, main_messages) = input
        .database
        .load_qa_context(input.workspace, input.parent_session_id, input.qa_anchor_id)
        .map_err(|error| error.code().to_string())?
        .ok_or_else(|| "btw qa anchor missing".to_string())?;
    let thread = input
        .database
        .btw_thread_for_qa(input.workspace, input.parent_session_id, input.qa_anchor_id)
        .ok()
        .flatten()
        .and_then(|thread| {
            input
                .database
                .load_btw_thread(input.workspace, &thread.id)
                .ok()
                .flatten()
        });
    let btw_messages = input
        .database
        .load_chat_session(input.workspace, input.child_session_id)
        .map_err(|error| error.code().to_string())?
        .unwrap_or_default();

    // 父会话活跃 compact 检查点：仅当检查点完全落在当前 QA 锚点区间内
    // （`end_sequence <= max_main_seq`）时才能生效，严禁将后续 QA 的摘要泄漏进早期 QA 的 `/btw`。
    let max_main_seq = main_messages
        .last()
        .map(|message| message.sequence)
        .unwrap_or(i64::MIN);
    let main_compact = input
        .database
        .active_checkpoint(input.workspace, input.parent_session_id)
        .ok()
        .flatten()
        .filter(|cp| cp.end_sequence <= max_main_seq);
    let main_start_after = main_compact.as_ref().map_or(i64::MIN, |cp| cp.end_sequence);
    let main_slice: Vec<&ChatMessage> = main_messages
        .iter()
        .filter(|message| message.sequence > main_start_after)
        .collect();

    // BTW 子会话活跃 compact 检查点与本线程历史（仅严格早于当前提问批次）。
    let current_btw_seq = btw_messages
        .iter()
        .find(|message| message.external_id == input.current_user_message_id)
        .map(|message| message.sequence);
    let btw_compact = current_btw_seq.and_then(|cur_seq| {
        input
            .database
            .active_checkpoint(input.workspace, input.child_session_id)
            .ok()
            .flatten()
            .filter(|cp| cp.end_sequence < cur_seq)
    });
    let btw_start_after = btw_compact.as_ref().map_or(i64::MIN, |cp| cp.end_sequence);
    let btw_labels = thread
        .as_ref()
        .map(btw_recipient_labels)
        .unwrap_or_default();
    let btw_slice: Vec<&ChatMessage> = match (thread.is_some(), current_btw_seq) {
        (true, Some(cur_seq)) => btw_messages
            .iter()
            .filter(|message| message.sequence > btw_start_after && message.sequence < cur_seq)
            .collect(),
        _ => Vec::new(),
    };

    let environment = crate::chat::prompt::environment_snapshot_with_sandbox(
        &crate::platform::EnvironmentFacts::capture(),
        Some(input.workspace_root.unwrap_or(input.workspace)),
        Some(input.cwd),
        &[],
        input.sandbox,
    );
    // 系统提示保持纯静态；环境快照挂到首条上下文项，避免每轮改写系统前缀。
    let system_prompt = crate::chat::prompt::btw_system_prompt(None);
    let refs_block = btw_relocated_references_block(
        input.question,
        input.mention_root,
        input.workspace_root,
        input.cwd,
    );
    let fixed_prompt_chars = system_prompt.chars().count()
        + environment.chars().count()
        + input.question.chars().count()
        + refs_block.as_deref().map_or(0, |text| text.chars().count());

    let reference = reference::build_reference(ReferenceInput {
        parent_session_id: input.parent_session_id,
        qa_anchor_id: &anchor.message_id,
        anchor_turn_index: anchor.turn_index,
        answerer_label: input.answerer_label,
        main_messages: &main_slice,
        main_compact: main_compact.as_ref().map(|cp| CompactSummaryRef {
            model_label: &cp.model_label,
            summary_text: &cp.summary_text,
        }),
        references: input.references,
        btw_messages: &btw_slice,
        btw_labels: &btw_labels,
        btw_compact: btw_compact.as_ref().map(|cp| CompactSummaryRef {
            model_label: &cp.model_label,
            summary_text: &cp.summary_text,
        }),
        context_limit: input.context_limit,
        fixed_prompt_chars,
    });

    let mut items = vec![
        ModelItem::UserText(environment),
        ModelItem::UserText(reference),
        ModelItem::UserText(input.question.to_string()),
    ];
    if let Some(refs_block) = refs_block {
        items.push(ModelItem::UserText(refs_block));
    }
    let request = ChatRequest {
        turns: Vec::new(),
        items,
        model: input.model.clone(),
        variant_params: input.variant_params,
        purpose: RequestPurpose::Btw,
        system_prompt: Some(system_prompt),
        tools: Arc::new(crate::chat::tools::turn_tools_for_btw(input.mcp)),
        cache: Default::default(),
    };
    Ok(ModelContext::new(request, input.cwd)
        .with_prompt_cache(input.child_session_id)
        .with_subagent_depth(1, 1)
        .with_context_limit(input.context_limit))
}

/// 当 `/btw` 的 `@` 补全根（`mention_root`）与执行目录（`active_cwd`）不同时，
/// 解析问题文本中的 `@` 文件/目录引用并生成绝对路径 `<user_references>` 块。
/// 无法解析的 `@` 词元（如子 agent 昵称或普通文本）静默跳过，不阻断 BTW。
fn btw_relocated_references_block(
    question: &str,
    mention_root: Option<&Path>,
    workspace_root: Option<&Path>,
    active_cwd: &Path,
) -> Option<String> {
    let mention_root = mention_root?;
    let effective_root =
        crate::chat::prepare::effective_reference_root(mention_root, workspace_root);
    if crate::chat::tools::cwd::paths_same(effective_root, active_cwd) {
        return None;
    }
    let prepared =
        crate::chat::prepare::prepare_user_message(effective_root, question, &[]).ok()?;
    let file_metas: Vec<crate::db::chat::MessageAttachmentMeta> = prepared
        .attachments
        .into_iter()
        .filter(|att| {
            matches!(
                att.kind,
                crate::db::chat::MessageAttachmentKind::File
                    | crate::db::chat::MessageAttachmentKind::Folder
            )
        })
        .enumerate()
        .map(|(idx, att)| crate::db::chat::MessageAttachmentMeta {
            id: format!("btw-ref-{idx}"),
            position: idx as i64,
            kind: att.kind,
            label: att.label,
            marker_start: att.marker_start,
            marker_end: att.marker_end,
            source_path: att.source_path,
            mime: att.mime,
            width: att.width,
            height: att.height,
        })
        .collect();
    crate::chat::prepare::render_user_references_block_for_cwd(
        &file_metas,
        Some(effective_root),
        Some(active_cwd),
    )
}

/// 映射 BTW 线程各回答者的展示标签（`assistant_message_id -> "nickname [kind]"`）。
fn btw_recipient_labels(view: &BtwThreadView) -> HashMap<String, String> {
    let mut labels = HashMap::new();
    for batch in &view.batches {
        for recipient in &batch.recipients {
            if let Some(id) = recipient.assistant_message_id.as_deref() {
                labels.insert(
                    id.to_string(),
                    format!("{} [{}]", recipient.display_nickname, recipient.target_kind),
                );
            }
        }
    }
    labels
}

#[cfg(test)]
mod tests;
