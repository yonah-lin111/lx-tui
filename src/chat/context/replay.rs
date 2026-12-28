//! 历史轮次规划与工具调用回放：把持久化消息投影为可回放轮次与有序模型项。
//!
//! 本模块同时维护全库统一的 assistant 终态回放判据（[`is_replayable_assistant_status`]）
//! 与失败/中断英文状态标记（[`turn_status_marker`]），供主会话、子 agent 与 `/compact` 共用。

use crate::chat::events::ModelItem;
use crate::db::chat::{ChatMessage, ToolCallRecord};

use super::{estimate_tokens, format_user_shell, truncate_result_for_replay};

/// 一个参与回放的组：普通聊天轮次，或一条独立终态本地命令。
pub(super) struct PlannedTurn {
    /// 该组起点消息的 sequence（用于与模型切换时间线对齐）。
    pub(super) user_sequence: i64,
    /// 该组终点消息的 sequence（普通问答为 assistant.sequence，命令组为命令自身 sequence）。
    pub(super) end_sequence: i64,
    /// 该组 user/命令消息的稳定外部 ID。
    pub(super) user_message_id: String,
    /// 普通问答组的 assistant 稳定外部 ID；命令组为 None。
    pub(super) assistant_message_id: Option<String>,
    /// 是否为 `user_shell` 本地命令组。
    pub(super) is_user_shell: bool,
    /// assistant 是否包含尚未闭合（`pending` / `running`）的工具调用。
    pub(super) has_unclosed_tool: bool,
    /// 该组是否包含至少一条可转写的非空文本或工具项（不含纯不可转写附件或空白推理）。
    pub(super) has_transcribable_content: bool,
    /// user 正文（聊天正文，或命令的稳定格式化文本）。
    pub(super) user_text: String,
    /// assistant 可见正文（旧纯文本视图用；reasoning 不计入）；命令组为 None。
    pub(super) assistant_text: Option<String>,
    /// assistant 的有序步骤：正文、成对 call/result 及可选终态标记（不含 reasoning）；命令组为空。
    pub(super) items: Vec<ModelItem>,
    /// 该组估算 token（user 正文 + 上述全部 items）。
    pub(super) tokens: u64,
    /// 该轮包含的图片附件元数据。
    pub(super) user_images: Vec<crate::db::chat::MessageAttachmentMeta>,
    /// 该用户轮冻结的增量运行上下文（v34；作为独立 `UserText` 项回放）。
    pub(super) turn_context: Option<String>,
}

/// 历史轮次规划结果：可回放轮次 + 首个阻断完整轮边界的回放缺口位置。
pub(super) struct PlannedHistory {
    pub(super) turns: Vec<PlannedTurn>,
    /// 首个不可回放、未配对、含未闭合工具或分组异常消息的 sequence（`None` 表示前缀无缺口）。
    pub(super) first_gap_sequence: Option<i64>,
}

/// assistant 消息是否处于可参与历史回放/压缩的终态。
///
/// 排除 `streaming`（进行中未封口）；`complete` / `interrupted` / `failed` / `cancelled`
/// 均纳入回放，避免失败或崩溃重启导致整轮上下文（含 user 决策与已完成工具）丢失。
pub(crate) fn is_replayable_assistant_status(status: &str) -> bool {
    matches!(status, "complete" | "interrupted" | "failed" | "cancelled")
}

/// 根据 assistant 终态生成需要追加在轮次末尾的英文引导标记。
///
/// - `complete` → `None`（正常完成轮次不注入额外标记，保持前缀逐字节稳定）；
/// - `interrupted` / `cancelled` → `Some(format_turn_aborted_marker(...))`（有在途工具被打断时附工具名清单）；
/// - `failed` → `Some(format_turn_failed_marker(error_code))`。
pub(crate) fn turn_status_marker(assistant: &ChatMessage) -> Option<String> {
    match assistant.status.as_str() {
        "interrupted" | "cancelled" => {
            let interrupted = interrupted_tool_names(assistant);
            Some(crate::chat::agent::format_turn_aborted_marker(&interrupted))
        }
        "failed" => Some(crate::chat::agent::format_turn_failed_marker(
            assistant.error_code.as_deref(),
        )),
        _ => None,
    }
}

/// 收集未完成（`pending` / `running` / `cancelled` / `interrupted`）工具名，按消息内 `position` 升序排列。
fn interrupted_tool_names(assistant: &ChatMessage) -> Vec<&str> {
    let mut pairs: Vec<(i64, &str)> = assistant
        .tools
        .iter()
        .filter(|tool| {
            matches!(
                tool.status.as_str(),
                "pending" | "running" | "cancelled" | "interrupted"
            )
        })
        .map(|tool| (tool.position, tool.name.as_str()))
        .collect();
    pairs.sort_by_key(|(pos, _)| *pos);
    pairs.into_iter().map(|(_, name)| name).collect()
}

/// 目标模型标识（用于 `sameModel` 签名与思考回放隔离判定）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReplayModel<'a> {
    pub provider: &'a str,
    pub model: &'a str,
}

impl<'a> ReplayModel<'a> {
    pub(crate) fn new(provider: &'a str, model: &'a str) -> Self {
        Self { provider, model }
    }

    pub(crate) fn from_snapshot(model: &'a crate::db::chat::ModelSnapshot) -> Self {
        Self {
            provider: model.provider.as_str(),
            model: model.model.as_str(),
        }
    }
}

fn is_same_model(message: &ChatMessage, target: Option<ReplayModel<'_>>) -> bool {
    let Some(target) = target else {
        return false;
    };
    message.model_provider.as_deref() == Some(target.provider)
        && message.model_id.as_deref() == Some(target.model)
}

/// 按 `turn_index` 把消息分组，收集可回放的聊天轮次与终态本地命令，并记录首个阻断完整轮边界的缺口。
///
/// 分组按消息顺序（`sequence` 升序）扫描；同轮多条消息取第一条 user 与第一条 assistant，
/// 与旧「相邻完整对」行为等价（旧会话每轮恒为相邻两条），但若同组出现多余消息、缺配对、
/// 未封口或未闭合工具，会记录 `first_gap_sequence` 防止正式跨轮压缩越过缺口。
pub(super) fn plan_turns_with_gaps(
    messages: &[ChatMessage],
    target: Option<ReplayModel<'_>>,
) -> PlannedHistory {
    let mut planned = Vec::new();
    let mut first_gap_sequence: Option<i64> = None;
    let record_gap = |slot: &mut Option<i64>, seq: i64| {
        *slot = Some(slot.map_or(seq, |prev| prev.min(seq)));
    };
    let mut index = 0;
    while index < messages.len() {
        // 独立命令组：终态且 JSON 完好才回放；运行中/损坏记录都不进模型，并阻断后续边界扩张。
        if messages[index].kind == "user_shell" {
            if let Some(group) = plan_user_shell(&messages[index]) {
                planned.push(group);
            } else {
                record_gap(&mut first_gap_sequence, messages[index].sequence);
            }
            index += 1;
            continue;
        }
        let turn_index = messages[index].turn_index;
        let mut group_min_seq = messages[index].sequence;
        let mut user: Option<&ChatMessage> = None;
        let mut assistant: Option<&ChatMessage> = None;
        let mut extra_in_group = false;
        while index < messages.len()
            && messages[index].turn_index == turn_index
            && messages[index].kind != "user_shell"
        {
            let message = &messages[index];
            group_min_seq = group_min_seq.min(message.sequence);
            match message.role.as_str() {
                "user" if user.is_none() => user = Some(message),
                "assistant" if assistant.is_none() => assistant = Some(message),
                _ => extra_in_group = true,
            }
            index += 1;
        }
        if extra_in_group {
            record_gap(&mut first_gap_sequence, group_min_seq);
        }
        let (Some(user), Some(assistant)) = (user, assistant) else {
            record_gap(&mut first_gap_sequence, group_min_seq);
            continue;
        };
        // user 必须已落盘完成，assistant 必须处于非 streaming 终态（含 failed / interrupted）。
        if user.status != "complete" || !is_replayable_assistant_status(&assistant.status) {
            record_gap(&mut first_gap_sequence, group_min_seq);
            continue;
        }
        let turn = plan_turn(user, assistant, target);
        if turn.has_unclosed_tool {
            record_gap(&mut first_gap_sequence, group_min_seq);
        }
        planned.push(turn);
    }
    PlannedHistory {
        turns: planned,
        first_gap_sequence,
    }
}

/// 按 `turn_index` 把消息分组，收集可回放的聊天轮次与终态本地命令。
#[allow(dead_code)]
pub(super) fn plan_turns(
    messages: &[ChatMessage],
    target: Option<ReplayModel<'_>>,
) -> Vec<PlannedTurn> {
    plan_turns_with_gaps(messages, target).turns
}

/// 判断是否为纯空白的 assistant 正文项（含 `AssistantText` 与 `AssistantSignedText`）。
pub(crate) fn is_blank_assistant_text(item: &ModelItem) -> bool {
    matches!(
        item,
        ModelItem::AssistantText(text) | ModelItem::AssistantSignedText { text, .. }
            if text.trim().is_empty()
    )
}

/// 展开单轮：user 正文 + assistant 有序步骤 + token 估算。
fn plan_turn(
    user: &ChatMessage,
    assistant: &ChatMessage,
    target: Option<ReplayModel<'_>>,
) -> PlannedTurn {
    let mut user_text = message_text_of(user);
    // skill 只在当轮注入全文；历史回放给一行来源摘要，不重新读文件。同一目标只回放一次。
    let mut replayed_skills = std::collections::HashSet::new();
    for attachment in user
        .attachments
        .iter()
        .filter(|att| att.kind == crate::db::chat::MessageAttachmentKind::Skill)
    {
        if let Some(path) = attachment.source_path.as_deref()
            && replayed_skills.insert(path)
        {
            user_text.push('\n');
            user_text.push_str(&crate::skills::render_replay_line(
                &attachment.label,
                std::path::Path::new(path),
            ));
        }
    }
    let mut assistant_text = message_text_of(assistant);
    let mut items = assistant_items_for_model(assistant, target);
    if let Some(marker) = turn_status_marker(assistant) {
        // 中断/失败且零产出或仅含空白时，剥离空/纯空白 AssistantText，
        // 避免向模型发送空或空白 assistant 气泡（Anthropic 会返回 400）；随后追加英文状态标记（UserText）。
        items.retain(|item| !is_blank_assistant_text(item));
        items.push(ModelItem::UserText(marker.clone()));
        // 同步维护旧纯文本视图 `turns`，保持 user/assistant 严格交替且语义一致。
        if !assistant_text.is_empty() {
            assistant_text.push('\n');
        }
        assistant_text.push_str(&marker);
    }
    let user_images: Vec<crate::db::chat::MessageAttachmentMeta> = user
        .attachments
        .iter()
        .filter(|att| att.kind == crate::db::chat::MessageAttachmentKind::Image)
        .cloned()
        .collect();
    let has_unclosed_tool = assistant
        .tools
        .iter()
        .any(|tool| matches!(tool.status.as_str(), "pending" | "running"));
    let has_transcribable_content =
        !user_text.trim().is_empty() || items_have_transcribable_content(&items);
    let turn = PlannedTurn {
        user_sequence: user.sequence,
        end_sequence: assistant.sequence,
        user_message_id: user.external_id.clone(),
        assistant_message_id: Some(assistant.external_id.clone()),
        is_user_shell: false,
        has_unclosed_tool,
        has_transcribable_content,
        user_text,
        assistant_text: Some(assistant_text),
        items,
        tokens: 0,
        user_images,
        turn_context: user.turn_context.clone(),
    };
    let tokens = planned_tokens(&turn);
    PlannedTurn { tokens, ..turn }
}

/// 判断某批模型项中是否包含至少一条可转写的非空内容（排除空白正文与纯推理项）。
fn items_have_transcribable_content(items: &[ModelItem]) -> bool {
    items.iter().any(|item| match item {
        ModelItem::UserText(text)
        | ModelItem::AssistantText(text)
        | ModelItem::AssistantSignedText { text, .. } => !text.trim().is_empty(),
        ModelItem::UserContent { text, .. } => !text.trim().is_empty(),
        ModelItem::AssistantToolCall { .. } => true,
        ModelItem::ToolResult { content, .. } => !content.trim().is_empty(),
        ModelItem::AssistantReasoning { .. } => false,
    })
}

/// 一轮的 token 估算（user 图片与工具图片各 +1600）。
pub(super) fn planned_tokens(turn: &PlannedTurn) -> u64 {
    let context_tokens = turn
        .turn_context
        .as_deref()
        .filter(|text| !text.trim().is_empty())
        .map(|text| estimate_tokens(text) as u64)
        .unwrap_or(0);
    let unique_img_count = {
        let mut seen = std::collections::HashSet::new();
        turn.user_images
            .iter()
            .filter(|att| seen.insert(att.source_path.as_deref().unwrap_or(&att.label)))
            .count() as u64
    };
    turn.items.iter().fold(
        (estimate_tokens(&turn.user_text) as u64)
            .saturating_add(unique_img_count * 1600)
            .saturating_add(context_tokens),
        |total, item| total.saturating_add(item_tokens(item)),
    )
}

/// 从落库结果 JSON 取回工具图片字节；返回 `(可加载图片, 文件缺失张数)`。
///
/// 缺失文件不中断回放，由调用方在工具结果末尾追加 `[image no longer available]`，
/// 让模型知道结果里本来有图、只是字节已不可用。
fn replay_tool_images(result_json: Option<&str>) -> (Vec<crate::chat::events::ModelImage>, usize) {
    let Some(value) =
        result_json.and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
    else {
        return (Vec::new(), 0);
    };
    let mut entries: Vec<&serde_json::Value> = Vec::new();
    if let Some(images) = value.get("images").and_then(serde_json::Value::as_array) {
        entries.extend(images);
    }
    if let Some(image) = value.get("image").filter(|image| image.is_object()) {
        entries.push(image);
    }
    let mut images = Vec::new();
    let mut missing = 0usize;
    for image in entries {
        let Some(path) = image.get("path").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let mime = image
            .get("mime")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("image/png");
        match std::fs::read(path) {
            Ok(bytes) => images.push(crate::chat::events::ModelImage {
                mime: mime.to_string(),
                bytes: std::sync::Arc::new(bytes),
            }),
            Err(_) => missing = missing.saturating_add(1),
        }
    }
    (images, missing)
}

/// 一条本地命令组：只有终态记录可回放；格式化文本是唯一事实来源。
fn plan_user_shell(message: &ChatMessage) -> Option<PlannedTurn> {
    let record = message.user_shell.as_ref()?;
    // 运行中或未保存终态不注入模型（顺序屏障由调用方按 sequence 保证）。
    if matches!(message.status.as_str(), "streaming") || !record.is_terminal() {
        return None;
    }
    let text = format_user_shell(record);
    let has_transcribable_content = !text.trim().is_empty();
    Some(PlannedTurn {
        user_sequence: message.sequence,
        end_sequence: message.sequence,
        user_message_id: message.external_id.clone(),
        assistant_message_id: None,
        is_user_shell: true,
        has_unclosed_tool: false,
        has_transcribable_content,
        tokens: estimate_tokens(&text) as u64,
        user_text: text,
        assistant_text: None,
        items: Vec::new(),
        user_images: Vec::new(),
        turn_context: None,
    })
}

/// assistant 的有序模型项：把 `parts` 与 `tools` 按 `position` 合并成唯一时间线（跨模型保守口径）。
#[allow(dead_code)]
pub(crate) fn assistant_items(message: &ChatMessage) -> Vec<ModelItem> {
    assistant_items_for_model(message, None)
}

/// assistant 的有序模型项（带目标模型 `sameModel` 隔离与中断尾部保护）：
///
/// - `same_model == true`：
///   - `reasoning` part → `AssistantReasoning`（中断/失败消息尾部无后续输出时丢弃孤立思考；保留带签名的空思考块）；
///   - `text` part → 有元数据且非中断尾部时保留为 `AssistantSignedText`，其余连续纯文本合并为 `AssistantText`；
///   - 可回放工具 → `AssistantToolCall`（携带 `provider_metadata_json`）+ `ToolResult`；
/// - `same_model == false`：
///   - 跳过所有 `reasoning` part（避免跨模型把 DeepSeek 等历史冗长思考塞进新模型上下文）；
///   - 剥离 `text` 与 `tool` 的 `provider_metadata_json`（由协议层兜底如 `skip_thought_signature_validator`）。
///
/// 不变量：结果必须紧邻其调用，且任何文本都不得插进这一对之间（禁止 orphan result）。
pub(crate) fn assistant_items_for_model(
    message: &ChatMessage,
    target: Option<ReplayModel<'_>>,
) -> Vec<ModelItem> {
    /// 合并后的时间线步骤（借用消息内的 part / tool）。
    enum Step<'a> {
        Part(&'a crate::db::chat::ChatPart),
        Tool(&'a ToolCallRecord),
    }
    let same_model = is_same_model(message, target);
    let is_cut = message.status != "complete";
    // position 在两条表内共用同一编号空间（DB 事务保证唯一），稳定排序即为真实顺序。
    let mut steps: Vec<(i64, Step<'_>)> = message
        .parts
        .iter()
        .map(|part| (part.position, Step::Part(part)))
        .chain(
            message
                .tools
                .iter()
                .map(|tool| (tool.position, Step::Tool(tool))),
        )
        .collect();
    steps.sort_by_key(|(position, _)| *position);

    // 预计算每个位置之后是否存在可回放工具或非空正文（供 `is_cut` 尾部孤立思考判定）。
    let mut has_following_output = vec![false; steps.len()];
    let mut seen_output = false;
    for (idx, (_, step)) in steps.iter().enumerate().rev() {
        has_following_output[idx] = seen_output;
        match step {
            Step::Part(part) if part.kind == "text" && !part.content.trim().is_empty() => {
                seen_output = true;
            }
            Step::Tool(tool) if replay_pair(tool, false).is_some() => {
                seen_output = true;
            }
            _ => {}
        }
    }

    let mut items: Vec<ModelItem> = Vec::new();
    let mut text = String::new();
    // 并发工具批次缓存：轮内 ModelContext 发射 `[Call1..CallN, Res1..ResN]`，
    // 跨轮回放必须保持相同批次顺序，否则首个并发点即引发 Prompt Cache 前缀失效。
    let mut pending_calls: Vec<ModelItem> = Vec::new();
    let mut pending_results: Vec<ModelItem> = Vec::new();
    let mut batch_max_completed_ms: Option<i64> = None;
    let flush_tool_batch = |items: &mut Vec<ModelItem>,
                            calls: &mut Vec<ModelItem>,
                            results: &mut Vec<ModelItem>,
                            max_completed: &mut Option<i64>| {
        if !calls.is_empty() {
            items.append(calls);
            items.append(results);
        }
        *max_completed = None;
    };
    for (idx, (_, step)) in steps.into_iter().enumerate() {
        match step {
            Step::Part(part) if part.kind == "reasoning" => {
                if !same_model {
                    continue;
                }
                if is_cut && !has_following_output[idx] {
                    continue;
                }
                let meta = part
                    .provider_metadata_json
                    .as_deref()
                    .filter(|raw| !raw.is_empty())
                    .map(ToOwned::to_owned);
                if part.content.is_empty() && meta.is_none() {
                    continue;
                }
                flush_tool_batch(
                    &mut items,
                    &mut pending_calls,
                    &mut pending_results,
                    &mut batch_max_completed_ms,
                );
                if !text.is_empty() {
                    items.push(ModelItem::AssistantText(std::mem::take(&mut text)));
                }
                items.push(ModelItem::AssistantReasoning {
                    text: part.content.clone(),
                    provider_metadata_json: meta,
                });
            }
            Step::Part(part) if part.kind == "text" => {
                let meta = if same_model && (!is_cut || has_following_output[idx]) {
                    part.provider_metadata_json
                        .as_deref()
                        .filter(|raw| !raw.is_empty())
                } else {
                    None
                };
                if part.content.is_empty() && meta.is_none() {
                    continue;
                }
                flush_tool_batch(
                    &mut items,
                    &mut pending_calls,
                    &mut pending_results,
                    &mut batch_max_completed_ms,
                );
                if let Some(meta) = meta {
                    if !text.is_empty() {
                        items.push(ModelItem::AssistantText(std::mem::take(&mut text)));
                    }
                    items.push(ModelItem::AssistantSignedText {
                        text: part.content.clone(),
                        provider_metadata_json: meta.to_string(),
                    });
                } else {
                    text.push_str(&part.content);
                }
            }
            Step::Part(_) => {}
            Step::Tool(tool) => {
                // 无文本/思考分隔的相邻两步纯工具调用必然跨越一次模型 RTT（>= 250ms）；
                // 同一步内超过 4 个并发读或串行 `[read, edit]`/`[edit, exec]` 之间的切换仅数毫秒，保持同一批次。
                const INTER_STEP_TOOL_GAP_MS: i64 = 250;
                // 不可回放的调用跳过；文本缓冲先冲刷，并发批次保持 `[Call1..CallN, Res1..ResN]`。
                let Some((call, result)) = replay_pair(tool, same_model) else {
                    continue;
                };
                if !text.is_empty() {
                    flush_tool_batch(
                        &mut items,
                        &mut pending_calls,
                        &mut pending_results,
                        &mut batch_max_completed_ms,
                    );
                    items.push(ModelItem::AssistantText(std::mem::take(&mut text)));
                } else if !pending_calls.is_empty()
                    && batch_max_completed_ms.is_some_and(|prev_end| {
                        prev_end > 0
                            && tool.started_at_ms.saturating_sub(prev_end) >= INTER_STEP_TOOL_GAP_MS
                    })
                {
                    flush_tool_batch(
                        &mut items,
                        &mut pending_calls,
                        &mut pending_results,
                        &mut batch_max_completed_ms,
                    );
                }
                if let Some(done_ms) = tool.completed_at_ms.filter(|&ms| ms > 0) {
                    batch_max_completed_ms =
                        Some(batch_max_completed_ms.map_or(done_ms, |prev| prev.max(done_ms)));
                }
                pending_calls.push(call);
                pending_results.push(result);
            }
        }
    }
    flush_tool_batch(
        &mut items,
        &mut pending_calls,
        &mut pending_results,
        &mut batch_max_completed_ms,
    );
    if !text.is_empty() {
        items.push(ModelItem::AssistantText(text));
    } else if items.is_empty() {
        // 与旧纯文本装配逐字节等价：无正文的 assistant 轮次仍产生一条空正文项。
        items.push(ModelItem::AssistantText(String::new()));
    }
    items
}

/// 失败调用的回放内容：错误原因 + 已提交变更摘要（`changes` 非空时）。
fn failure_content(error: &str, result_json: Option<&str>) -> String {
    let Some(changes) = result_json
        .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
        .and_then(|value| value.get("changes").and_then(|c| c.as_array()).cloned())
        .filter(|changes| !changes.is_empty())
    else {
        return error.to_string();
    };
    let mut content = String::from(error);
    content.push_str(&format!(
        "\npartially applied: {} file(s) already changed on disk (not a rollback)\n",
        changes.len()
    ));
    for change in &changes {
        content.push_str(&describe_change_json(change));
        content.push('\n');
    }
    content
}

/// 回放前剥离只服务 UI 的文件差异正文（`edit` / `write` 的 `diff` 字段）。
pub(crate) fn strip_ui_diff_json(result: &str) -> String {
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(result) else {
        return result.to_string();
    };
    let file_tool = matches!(
        value.get("tool").and_then(serde_json::Value::as_str),
        Some("edit" | "apply_patch" | "write" | "error")
    );
    if !file_tool {
        return result.to_string();
    }
    let mut stripped = false;
    if let Some(object) = value.as_object_mut() {
        stripped |= object.remove("diff").is_some();
        if let Some(changes) = object.get_mut("changes").and_then(|c| c.as_array_mut()) {
            for change in changes {
                if let Some(change) = change.as_object_mut() {
                    stripped |= change.remove("diff").is_some();
                }
            }
        }
    }
    if !stripped {
        return result.to_string();
    }
    serde_json::to_string(&value).unwrap_or_else(|_| result.to_string())
}

/// 单条 `changes[]` 的单行描述（与工具层 `describe_change` 同形）：
/// `updated path (+1 -1)` / `moved a -> b (+0 -0)`。
fn describe_change_json(change: &serde_json::Value) -> String {
    let text = |key: &str| change.get(key).and_then(|value| value.as_str());
    let count = |key: &str| {
        change
            .get(key)
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
    };
    let kind = text("kind").unwrap_or("changed");
    let path = text("path").unwrap_or("");
    let counts = format!("(+{} -{})", count("added"), count("removed"));
    match (kind, text("to")) {
        ("moved", Some(to)) => format!("moved {path} -> {to} {counts}"),
        _ => format!("{kind} {path} {counts}"),
    }
}

/// 为历史回放与手动压缩统一选择工具结果正文：
/// 优先 `model_output`；其次对失败调用使用 `failure_content`；最后剥离 UI diff 后回退 `result_json`。
pub(crate) fn select_tool_replay_body(tool: &ToolCallRecord) -> Option<String> {
    let is_error = tool.status == "failed";
    let recorded = tool.model_output.as_deref().filter(|text| !text.is_empty());
    match (
        recorded,
        is_error,
        tool.error_text.as_deref(),
        tool.result_json.as_deref(),
    ) {
        (Some(text), _, _, _) => Some(text.to_string()),
        (_, true, Some(error), result_json) if !error.is_empty() => {
            Some(failure_content(error, result_json))
        }
        (_, _, _, Some(result)) if !result.is_empty() => Some(strip_ui_diff_json(result)),
        _ => None,
    }
}

/// 单次工具调用 → 成对的 (call, result)；不可回放时返回 None 并记 debug 日志。
///
/// 只有 `completed` / `failed` 且参数为 JSON 对象、且有可判定结果内容的调用才回放；
/// 其余状态（pending/running/cancelled/interrupted）与非法参数一律跳过，绝不伪造结果。
fn replay_pair(tool: &ToolCallRecord, include_metadata: bool) -> Option<(ModelItem, ModelItem)> {
    // 写前自动目录切换（`auto-cd:<cid>`）仅作时间线内联工具展示，模型上下文由 `agent_cwd_switch`
    // 的 `<system-update>` 与父调用 `model_output` 尾注承担，不向供应商伪造未生成的 call/result 对。
    if crate::chat::tools::cwd::auto_switch_parent_call_id(&tool.call_id).is_some() {
        return None;
    }
    let is_error = match tool.status.as_str() {
        "completed" => false,
        "failed" => true,
        _ => return None,
    };
    let input = match serde_json::from_str::<serde_json::Value>(&tool.arguments_json) {
        Ok(value) if value.is_object() => value,
        _ => {
            tracing::debug!(
                target: "lx::agent",
                call_id = %tool.call_id,
                name = %tool.name,
                "skip tool replay: arguments are not a JSON object"
            );
            return None;
        }
    };
    // v34 起只回放当轮真实发出去的模型文本；旧行（NULL）才走原 JSON 投影。
    let recorded = tool.model_output.as_deref().filter(|text| !text.is_empty());
    let Some(content) = select_tool_replay_body(tool) else {
        tracing::debug!(
            target: "lx::agent",
            call_id = %tool.call_id,
            name = %tool.name,
            is_error,
            "skip tool replay: call has no result body"
        );
        return None;
    };
    let call_id = tool.call_id.clone();
    // 第 2 层治理：若该旧工具调用已被 Micro-Compact 非破坏性折叠，跨轮回放必须生成与轮内内存
    // 清理完全一致的紧凑占位符并跳过图片，以维持跨轮 Prompt Cache 前缀字节级连续。
    if tool.context_cleared_at_ms.is_some() {
        let truncated_orig = truncate_result_for_replay(&content);
        let spilled_path =
            crate::chat::agent_loop::micro_compact::extract_spilled_path(&truncated_orig);
        let placeholder = crate::chat::agent_loop::micro_compact::format_cleared_tool_placeholder(
            &tool.name,
            truncated_orig.len(),
            spilled_path,
        );
        return Some((
            ModelItem::AssistantToolCall {
                call_id: call_id.clone(),
                name: tool.name.clone(),
                input,
                provider_metadata_json: if include_metadata {
                    tool.provider_metadata_json
                        .as_deref()
                        .filter(|raw| !raw.is_empty())
                        .map(ToOwned::to_owned)
                } else {
                    None
                },
            },
            ModelItem::ToolResult {
                call_id,
                content: placeholder,
                is_error,
                images: Vec::new(),
            },
        ));
    }
    let skip_images = recorded.is_some_and(|text| text.contains("[image omitted:"));
    let (images, missing) = if skip_images {
        (Vec::new(), 0)
    } else {
        replay_tool_images(tool.result_json.as_deref())
    };
    let mut content = truncate_result_for_replay(&content);
    for _ in 0..missing {
        content.push_str("\n[image no longer available]");
    }
    Some((
        ModelItem::AssistantToolCall {
            call_id: call_id.clone(),
            name: tool.name.clone(),
            input,
            provider_metadata_json: if include_metadata {
                tool.provider_metadata_json
                    .as_deref()
                    .filter(|raw| !raw.is_empty())
                    .map(ToOwned::to_owned)
            } else {
                None
            },
        },
        ModelItem::ToolResult {
            call_id,
            content,
            is_error,
            images,
        },
    ))
}

/// 单条模型项的 token 估算（含工具参数与结果内容）。
fn item_tokens(item: &ModelItem) -> u64 {
    match item {
        ModelItem::UserText(text)
        | ModelItem::AssistantText(text)
        | ModelItem::AssistantSignedText { text, .. }
        | ModelItem::AssistantReasoning { text, .. } => estimate_tokens(text) as u64,
        ModelItem::UserContent { text, images } => {
            (estimate_tokens(text) as u64) + (images.len() as u64) * 1600
        }
        ModelItem::AssistantToolCall {
            call_id,
            name,
            input,
            ..
        } => {
            // `input` 已解析为 JSON 值；按序列化长度估算（与 wire 编码同量级）。
            let arguments = input.to_string();
            (estimate_tokens(call_id) + estimate_tokens(name) + estimate_tokens(&arguments)) as u64
        }
        ModelItem::ToolResult {
            call_id,
            content,
            images,
            ..
        } => {
            (estimate_tokens(call_id) + estimate_tokens(content)) as u64
                + (images.len() as u64) * 1600
        }
    }
}

/// 一条消息的可见正文（text parts；reasoning 不回放或回传）。
fn message_text_of(message: &ChatMessage) -> String {
    message
        .parts
        .iter()
        .filter(|part| part.kind == "text")
        .map(|part| part.content.as_str())
        .collect::<Vec<_>>()
        .join("")
}
