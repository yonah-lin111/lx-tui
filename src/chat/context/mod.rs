//! 上下文装配：把完整轮次装配成请求历史（纯文本视图 + 结构化视图）并按整轮裁剪。
//!
//! 两条视图必须同时成立：
//!
//! - `ChatRequest.turns`：旧纯文本形态（user 正文 + assistant 正文），只为旧 provider /
//!   旧路径保留，行为与工具化之前逐字节一致；
//! - `ChatRequest.items`：结构化有序步骤（正文与工具 call/result 按 `position` 合并），
//!   供四类 transport 按各自协议编码。
//!
//! 不变量（对应 design §7.3 / §14.2 / §18）：
//!
//! 1. 凡 `user.status == "complete"` 且 `assistant.status` 为终态（`complete` / `interrupted` /
//!    `failed` / `cancelled`，排除 `streaming`）的轮次均参与回放；非 `complete` 轮次保留
//!    已有正文与已终态工具，剥离空 `AssistantText("")` 并在末尾追加英文状态标记
//!    （`<turn_aborted>` / `<turn_failed reason="..."/>`）。
//! 2. 工具只回放 `completed` / `failed` 且有可用结果内容的一对；`pending` / `running` /
//!    `cancelled` / `interrupted` 只在 UI 可见，绝不进入请求。
//! 3. 每个 `ToolResult` 前面必须有同 `call_id` 的 `AssistantToolCall` 且**紧邻**；
//!    参数不是 JSON 对象的调用整对跳过（不 panic）。
//! 4. 预算裁剪以完整轮次为单位：丢弃某轮即丢弃该轮全部 items，绝不产生 orphan result。
//! 5. reasoning 不回放（跨 provider 的思考原文与签名不注入历史）。
//! 6. 失败调用若结果体带已提交变更（`changes` 非空），回放内容 = 错误原因 +
//!    `partially applied: …` 摘要，与同轮 `format_for_model` 的口径一致（P1-3）。
//!
//! 当前轮的多步上下文不经过本模块（由 [`crate::chat::agent_loop::ModelContext`] 累计），
//! 装配只负责「DB/视图历史 + 末尾当前 user 消息」。

use crate::chat::events::{ChatRequest, ChatTurn, ModelItem};
use crate::db::chat::{ChatMessage, ModelSnapshot};

mod limits;
mod replay;
pub(crate) use replay::select_tool_replay_body;
mod switches;
pub mod turn_env;
mod user_shell;
pub use user_shell::format_user_shell;

#[cfg(test)]
mod tests;

pub(crate) use limits::TRUNCATED_MARKER;
pub use limits::{MAX_TOOL_RESULT_REPLAY_BYTES, truncate_result_for_replay};
use replay::{PlannedTurn, planned_tokens};
pub(crate) use replay::{
    ReplayModel, assistant_items_for_model, is_blank_assistant_text,
    is_replayable_assistant_status, strip_ui_diff_json, turn_status_marker,
};
pub use switches::wrap_hook_context;

/// 装配输入：已加载的消息与当前草稿。
pub struct AssemblyInput<'a> {
    /// 同 session 的全部历史消息（sequence 升序；含 streaming/interrupted/failed）。
    pub messages: &'a [ChatMessage],
    /// 本轮用户文本（尚未落库，请求构造时并入末尾）。
    pub draft: &'a str,
    /// 本轮用户图片附件（当前轮发送）。
    pub draft_attachments: &'a [crate::db::chat::MessageAttachmentMeta],
    /// 本轮模型快照（provider/model/variant）。
    pub model: &'a ModelSnapshot,
    /// 模型上下文上限；None 时不裁剪（按完整历史发送）。
    pub context_limit: Option<u64>,
    /// 模型输出上限（预留预算）。
    pub output_limit: Option<u64>,
    /// 思考等级参数（来自 variants）；None 时不发送推理等级字段。
    pub variant_params: Option<serde_json::Value>,
    /// 当前生效的 compact 检查点（None 表示没有压缩过）。
    ///
    /// 有值时只回放 `end_sequence` 之后的消息，并把摘要作为**独立的前置上下文**
    /// 注入（不是 user/assistant 消息，也不进入复制选区）。
    pub compact: Option<&'a CompactContext>,
    /// 本 turn 冻结的模型身份段（`# Your Model`）；None 时省略。
    pub model_identity: Option<&'a str>,
    /// 本 turn 冻结的环境快照文本；None 时由 transport 现场采集（旧路径/测试）。
    ///
    /// 生产路径由事件层在 turn 创建时冻结一次，本轮所有采样复用同一份。
    pub environment: Option<&'a str>,
    /// 本 turn 冻结的 `AGENTS.md` / `agent.md` 指令段；None 时省略。
    pub instructions: Option<&'a str>,
    /// 本 turn 冻结的 skill 目录段；None 时省略。
    pub skills: Option<&'a str>,
    /// 本 turn 冻结的 MCP server 说明段；None 时省略。
    pub mcp: Option<&'a str>,
    /// 会话内已持久化的模型切换记录（按 `sequence` 注入 `<system-update>`）。
    pub model_switches: &'a [crate::db::chat::ModelSwitchRecord],
    /// 会话内已持久化的沙箱权限切换记录（按 `sequence` 注入 `<system-update>`）。
    pub permission_switches: &'a [crate::db::chat::PermissionSwitchRecord],
    /// 会话内已持久化的工作目录切换记录（按 `sequence` 注入 `<system-update>`）。
    pub cwd_switches: &'a [crate::db::chat::CwdSwitchRecord],
    /// 会话内已持久化的 Hook 上下文注入记录（按 `sequence` 注入 `<hook-context>`）。
    pub hook_contexts: &'a [crate::db::chat::HookContextRecord],
    /// 用户点名的 skill 全文块（只注入当前轮，不落库）。
    pub skill_blocks: &'a [String],
    /// 本轮运行上下文摘要（存活进程 + 当前计划 + 在册子 agent）；None 表示无。
    pub runtime_summary: Option<&'a str>,
    /// 当前模型是否支持图片输入；false 时工具图片降级为文本占位。
    pub supports_image_input: bool,
    /// 当前草稿已落库的用户消息序号（用于精确匹配本轮锚定模型更新；预览/压缩/无草稿调用传 `None`）。
    pub current_user_sequence: Option<i64>,
}

/// 装配用的 compact 摘要（从持久化检查点投影而来）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactContext {
    /// 摘要覆盖到的最后一个原始消息 sequence。
    pub end_sequence: i64,
    /// 摘要正文。
    pub summary: String,
    /// 实际摘要模型显示名（只用于诊断与日志，不注入正文）。
    pub model_label: String,
}

impl CompactContext {
    /// 注入模型上下文的结构化文本。
    ///
    /// 包在 `<compact_summary>` 里并显式声明它不是新指令：模型必须把它当作既有事实，
    /// 不得把摘要当成用户刚刚提出的新要求。
    pub fn as_prompt(&self) -> String {
        format!(
            "<compact_summary model=\"{}\">\nThis is a summary of earlier conversation that was compacted. \
             Treat it as established context and do not answer it as a new request.\n\n{}\n</compact_summary>",
            escape_summary_attr(&self.model_label),
            self.summary
        )
    }
}

/// 摘要属性值转义：不得从摘要结构里伪造字段。
fn escape_summary_attr(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '<' => '\u{2039}',
            '>' => '\u{203A}',
            '"' => '\'',
            '&' => '\u{FF06}',
            ch if ch.is_control() => ' ',
            ch => ch,
        })
        .collect()
}

/// 装配结果中单个图片附件的引用描述。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemImageAttachment {
    pub id: String,
    pub mime: String,
    pub label: String,
}

/// 装配结果。
#[derive(Debug, Clone, PartialEq)]
pub struct Assembly {
    pub request: ChatRequest,
    /// 装配时省略的完整轮次数（UI 显示已省略旧轮提示）。
    pub omitted_turns: usize,
    /// 当前用户消息是否单独超限（报错，不截断用户输入）。
    pub draft_exceeds: bool,
    /// 每个参与回放的组的边界（普通完整聊天组或独立终态命令组）。
    ///
    /// `shrink_once` 按它整组删除，不能再用「每轮固定两条 turn / 遇到第二个 UserText」
    /// 推断边界——命令组只有一条 user、没有 assistant。
    groups: Vec<ContextGroup>,
    /// 本 turn 静态系统提示（不含环境快照与 compact 摘要）。
    pub system_prompt: String,
    /// 本轮增量运行上下文（`<turn_context>`）；未变化时为 `None`。
    pub turn_context: Option<String>,
    /// 选中的每个 UserContent 步骤对应的图片附件列表。
    pub item_image_attachments: Vec<(usize, Vec<ItemImageAttachment>)>,
    /// 首个阻断完整轮正式压缩边界的回放缺口 sequence（`None` 表示前缀无缺口）。
    pub first_gap_sequence: Option<i64>,
    /// `items[0]` 是否为本次装配注入的旧正式 `<compact_summary>`。
    pub has_compact_prompt: bool,
    /// 装配阶段写入 `request.items` 的合成 `UserText` 索引（旧摘要、切换更新、`<turn_context>`、skill 块）。
    pub synthetic_user_indices: std::collections::BTreeSet<usize>,
}

impl Assembly {
    /// 只读访问本次装配产生的历史组边界（按时间正序）。
    pub fn groups(&self) -> &[ContextGroup] {
        &self.groups
    }
}

/// 一个可回放组在两条视图中的区间（`end` 不含）与真实 DB 身份元数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextGroup {
    pub turn_start: usize,
    pub turn_end: usize,
    pub item_start: usize,
    pub item_end: usize,
    pub user_sequence: i64,
    pub end_sequence: i64,
    pub user_message_id: String,
    pub assistant_message_id: Option<String>,
    pub is_user_shell: bool,
    pub has_unclosed_tool: bool,
    pub has_transcribable_content: bool,
    /// 该组内包含的轮前 `<system-update>` / `<hook-context>` 最大 sequence（若有）。
    pub max_pre_update_sequence: Option<i64>,
}

/// 一次性完整历史轮正式压缩候选计划（仅由 Native 主会话在装配完成后冻结，不进入模型提示词）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletedPrefixPlan {
    pub session_id: String,
    pub assistant_id: String,
    pub end_assistant_id: String,
    pub base_checkpoint_id: Option<String>,
    pub expected_revision: i64,
    pub start_sequence: i64,
    pub end_sequence: i64,
    /// `items` 排他切点：`items[..item_cut]` 为已完结历史前缀（含旧正式摘要首项）。
    pub item_cut: usize,
    /// `turns` 排他切点：`turns[..turn_cut]` 为已完结历史轮次。
    pub turn_cut: usize,
    /// 旧正式摘要是否作为 `items[0]` 注入。
    pub had_prior_compact_item: bool,
}

/// 生成 [`CompletedPrefixPlan`] 所需的冻结输入。
pub struct CompletedPrefixPlanInput<'a> {
    pub assembly: &'a Assembly,
    pub stored_messages: &'a [ChatMessage],
    pub session_id: &'a str,
    pub active_assistant_id: &'a str,
    pub pane_active_checkpoint_id: Option<&'a str>,
    pub db_active_checkpoint: Option<&'a crate::db::chat::CompactCheckpoint>,
    pub expected_revision: i64,
}

/// 根据最终装配结果与 DB 真相消息生成一次性完整历史轮正式压缩计划。
///
/// 任一前提无法证明（省略旧轮、存在缺口、伪序号、基准不一致、工具未闭合、无完整问答终点、
/// 纯不可转写附件或区间内遗漏 DB 消息）时返回 `None`，保守退回轮内临时路径。
pub fn plan_completed_prefix(input: &CompletedPrefixPlanInput<'_>) -> Option<CompletedPrefixPlan> {
    let assembly = input.assembly;
    if assembly.omitted_turns > 0 || assembly.groups.is_empty() {
        return None;
    }
    let db_cp = input
        .db_active_checkpoint
        .filter(|cp| cp.is_active() && !cp.kind.is_report());
    let db_cp_id = db_cp.map(|cp| cp.id.as_str());
    if input.pane_active_checkpoint_id != db_cp_id {
        return None;
    }
    let base_end_sequence = db_cp.map_or(i64::MIN, |cp| cp.end_sequence);

    let stored_by_id: std::collections::HashMap<&str, &ChatMessage> = input
        .stored_messages
        .iter()
        .map(|msg| (msg.external_id.as_str(), msg))
        .collect();
    let active_assistant = stored_by_id.get(input.active_assistant_id)?;
    if active_assistant.role != "assistant" || active_assistant.status != "streaming" {
        return None;
    }

    let mut last_valid_qa_idx: Option<usize> = None;
    for (idx, group) in assembly.groups.iter().enumerate() {
        if group.has_unclosed_tool {
            break;
        }
        if assembly
            .first_gap_sequence
            .is_some_and(|gap| group.user_sequence >= gap || group.end_sequence >= gap)
        {
            break;
        }
        if group
            .max_pre_update_sequence
            .is_some_and(|seq| seq > group.end_sequence)
        {
            break;
        }
        if group.user_sequence <= base_end_sequence || group.end_sequence < group.user_sequence {
            break;
        }
        let Some(stored_user) = stored_by_id.get(group.user_message_id.as_str()) else {
            break;
        };
        // 按稳定 ID 核对真实 DB sequence，拒绝 `view_map` 退回的视图伪序号。
        if stored_user.sequence != group.user_sequence || stored_user.sequence <= base_end_sequence
        {
            break;
        }
        if group.is_user_shell {
            let valid_shell = stored_user.kind == "user_shell"
                && stored_user.status != "streaming"
                && stored_user
                    .user_shell
                    .as_ref()
                    .is_some_and(|record| record.is_terminal());
            if !valid_shell {
                break;
            }
            // `user_shell` 不能独自充当问答终点；继续向后看是否有更晚的完整问答。
            continue;
        }
        if stored_user.status != "complete" {
            break;
        }
        let Some(end_aid) = group.assistant_message_id.as_deref() else {
            break;
        };
        if end_aid == input.active_assistant_id {
            break;
        }
        let Some(stored_asst) = stored_by_id.get(end_aid) else {
            break;
        };
        if stored_asst.sequence != group.end_sequence
            || stored_asst.role != "assistant"
            || !replay::is_replayable_assistant_status(&stored_asst.status)
            || stored_asst.sequence >= active_assistant.sequence
            || stored_asst
                .tools
                .iter()
                .any(|tool| matches!(tool.status.as_str(), "pending" | "running"))
        {
            break;
        }
        last_valid_qa_idx = Some(idx);
    }

    let end_idx = last_valid_qa_idx?;
    let covered_groups = &assembly.groups[..=end_idx];
    // 禁止把仅有不可转写附件/空白的历史声称为已转写。
    if !covered_groups
        .iter()
        .any(|group| group.has_transcribable_content)
    {
        return None;
    }
    let end_group = &assembly.groups[end_idx];
    let end_assistant_id = end_group.assistant_message_id.clone()?;
    let start_sequence = assembly.groups[0].user_sequence;
    let end_sequence = end_group.end_sequence;
    if end_group.item_end == 0
        || end_group.item_end > assembly.request.items.len()
        || end_group.turn_end > assembly.request.turns.len()
    {
        return None;
    }

    // 核对 `(base_end_sequence, end_sequence]` 内全部 DB 消息均已纳入覆盖，不允许静默跳过任何记录。
    let mut covered_ids = std::collections::HashSet::with_capacity(covered_groups.len() * 2);
    for group in covered_groups {
        covered_ids.insert(group.user_message_id.as_str());
        if let Some(aid) = group.assistant_message_id.as_deref() {
            covered_ids.insert(aid);
        }
    }
    for msg in input.stored_messages {
        if msg.sequence > base_end_sequence
            && msg.sequence <= end_sequence
            && !covered_ids.contains(msg.external_id.as_str())
        {
            return None;
        }
    }

    Some(CompletedPrefixPlan {
        session_id: input.session_id.to_string(),
        assistant_id: input.active_assistant_id.to_string(),
        end_assistant_id,
        base_checkpoint_id: db_cp_id.map(str::to_string),
        expected_revision: input.expected_revision,
        start_sequence,
        end_sequence,
        item_cut: end_group.item_end,
        turn_cut: end_group.turn_end,
        had_prior_compact_item: assembly.has_compact_prompt,
    })
}

/// 一轮内本地命令结果的注入上限（字节）。
///
/// 历史装配无法预知“本轮运行中的命令何时结束”，因此装配时按同量级预留 token，
/// 否则历史刚好占满预算时再注入一条大输出会直接超过模型上下文。
pub const MAX_USER_SHELL_INJECTION_BYTES: usize = 16 * 1024;

/// 为本轮注入预留的 token（与 [`CHARS_PER_TOKEN`] 同一估算口径）。
pub(crate) const USER_SHELL_INJECTION_RESERVE_TOKENS: u64 =
    (MAX_USER_SHELL_INJECTION_BYTES / CHARS_PER_TOKEN) as u64;

/// 保守估算系数：每 token 约 4 字节（只用于装配，不作为 UI 的已用 token）。
const CHARS_PER_TOKEN: usize = 4;
/// 请求封装开销预留（消息结构、role 标记等）。
const ENVELOPE_RESERVE_TOKENS: u64 = 256;

/// 将锚定到指定用户消息的模型更新紧跟真实用户内容之后写入 `items`，同步登记 `synthetic_user_indices`。
fn push_after_user_model_update(
    items: &mut Vec<ModelItem>,
    synthetic_user_indices: &mut std::collections::BTreeSet<usize>,
    record: Option<&crate::db::chat::ModelSwitchRecord>,
) {
    let Some(sw) = record.filter(|s| !s.injected_prompt.trim().is_empty()) else {
        return;
    };
    synthetic_user_indices.insert(items.len());
    items.push(ModelItem::UserText(crate::chat::agent::wrap_system_update(
        &sw.injected_prompt,
    )));
}

/// 装配上下文。
///
/// - 按 `turn_index` 分组；纳入 user 为 `complete` 且 assistant 为非 `streaming` 终态的轮次。
/// - 估算超过 `context - output_reserve - envelope_reserve` 时停止纳入更老轮。
/// - 单条当前消息超限时 `draft_exceeds` 为真（调用方报错，不截断）。
pub fn assemble(input: &AssemblyInput<'_>) -> Assembly {
    // compact 生效时只回放检查点之后的消息：更早的原文已由摘要表达。
    let start_after = input
        .compact
        .map(|compact| compact.end_sequence)
        .unwrap_or(i64::MIN);
    let retained: Vec<ChatMessage> = input
        .messages
        .iter()
        .filter(|message| message.sequence > start_after)
        .cloned()
        .collect();
    let planned_history =
        replay::plan_turns_with_gaps(&retained, Some(ReplayModel::from_snapshot(input.model)));
    let mut planned = planned_history.turns;
    let first_gap_sequence = planned_history.first_gap_sequence;
    strip_old_tool_images(&mut planned);
    if !input.supports_image_input {
        strip_all_tool_images(&mut planned);
    }
    let anchored_switches = switches::anchored_model_switch_map(input.model_switches);
    let current_anchored_switch = input
        .current_user_sequence
        .and_then(|seq| anchored_switches.get(&seq).copied());
    let current_anchored_tokens = switches::anchored_update_tokens(current_anchored_switch);
    for turn in &mut planned {
        if !turn.is_user_shell {
            let extra = switches::anchored_update_tokens(
                anchored_switches.get(&turn.user_sequence).copied(),
            );
            turn.tokens = turn.tokens.saturating_add(extra);
        }
    }
    let draft_image_tokens = {
        let mut unique_sources = std::collections::HashSet::new();
        let mut count = 0u64;
        for att in input.draft_attachments {
            if att.kind == crate::db::chat::MessageAttachmentKind::Image {
                let key = att.source_path.as_deref().unwrap_or(&att.label);
                if unique_sources.insert(key) {
                    count += 1;
                }
            }
        }
        count * 1600
    };
    let draft_tokens = (estimate_tokens(input.draft) as u64).saturating_add(draft_image_tokens);
    let skill_block_tokens: u64 = input
        .skill_blocks
        .iter()
        .map(|block| estimate_tokens(block) as u64)
        .sum();
    let compact_prompt = input.compact.map(CompactContext::as_prompt);
    let compact_tokens = compact_prompt
        .as_deref()
        .map_or(0, |text| estimate_tokens(text) as u64);
    let turn_context_reserve_tokens =
        turn_env::estimate_turn_context_reserve(input.environment, input.runtime_summary);
    let current_turn_tokens = draft_tokens
        .saturating_add(skill_block_tokens)
        .saturating_add(current_anchored_tokens)
        .saturating_add(turn_context_reserve_tokens);
    // 系统前缀保持静态：环境/运行时走当前轮 `<turn_context>`，compact 摘要进 `items` 首项。
    let system_prompt =
        crate::chat::prompt::compose_system_prompt(crate::chat::prompt::PromptParts {
            model_identity: input.model_identity,
            environment: None,
            instructions: input.instructions,
            skills: input.skills,
            mcp: input.mcp,
            compact: None,
        });
    let extra_system_reserve: u64 = [
        input.model_identity,
        input.instructions,
        input.skills,
        input.mcp,
    ]
    .into_iter()
    .flatten()
    .map(|section| estimate_tokens(section) as u64)
    .sum::<u64>()
    .saturating_add(compact_tokens);
    let output_reserve = input.output_limit.unwrap_or(0).min(8192);
    let budget = input.context_limit.map(|context| {
        context
            .saturating_sub(output_reserve)
            .saturating_sub(ENVELOPE_RESERVE_TOKENS)
            .saturating_sub(extra_system_reserve)
            .saturating_sub(USER_SHELL_INJECTION_RESERVE_TOKENS)
    });
    // 从近到远纳入，直到预算耗尽；整轮为最小单位（丢一轮即丢该轮全部 items）。
    let mut kept: Vec<&PlannedTurn> = Vec::new();
    let mut used = current_turn_tokens;
    for turn in planned.iter().rev() {
        if let Some(budget) = budget
            && used.saturating_add(turn.tokens) > budget
        {
            break;
        }
        used = used.saturating_add(turn.tokens);
        kept.push(turn);
    }
    kept.reverse();
    let select_updates = |kept_slice: &[&PlannedTurn]| {
        let omitted_turns = planned.len() - kept_slice.len();
        // 预算窄到全部历史轮均被裁剪（`omitted_turns > 0 && kept.is_empty()`）时，
        // 只保留最后一条模型切换、最后一条权限切换与最后一条目录切换，绝不能回退成倾倒整段历史切换。
        let min_switch_sequence = if omitted_turns > 0 && kept_slice.is_empty() {
            i64::MAX
        } else if omitted_turns > 0 {
            kept_slice
                .first()
                .map_or(start_after, |first| first.user_sequence)
        } else {
            start_after
        };
        let min_hook_sequence = if omitted_turns > 0 && kept_slice.is_empty() {
            planned
                .last()
                .map_or(start_after, |last| last.user_sequence)
        } else {
            min_switch_sequence
        };
        let updates = switches::collect_retained_updates(
            input.model_switches,
            input.permission_switches,
            input.cwd_switches,
            input.hook_contexts,
            omitted_turns,
            start_after,
            min_switch_sequence,
            min_hook_sequence,
        );
        (omitted_turns, updates)
    };
    let mut kept_start = 0usize;
    let (mut omitted_turns, mut retained_updates) = select_updates(&kept[kept_start..]);
    // 纳入保留的 `<system-update>` 切换开销：若总开销超出预算，继续从最老轮次起整轮裁掉。
    if let Some(budget) = budget {
        while kept_start < kept.len() {
            let update_tokens = switches::retained_update_tokens(&retained_updates);
            if used.saturating_add(update_tokens) <= budget {
                break;
            }
            used = used.saturating_sub(kept[kept_start].tokens);
            kept_start += 1;
            let (next_omitted, next_updates) = select_updates(&kept[kept_start..]);
            omitted_turns = next_omitted;
            retained_updates = next_updates;
        }
    }
    let kept = &kept[kept_start..];
    let (prev_env, prev_runtime) = turn_env::latest_turn_context_baseline(
        kept.iter().filter_map(|turn| turn.turn_context.as_deref()),
    );
    let turn_context = turn_env::build_turn_context_delta(
        prev_env.as_deref(),
        input.environment,
        prev_runtime.as_deref(),
        input.runtime_summary,
    );
    // 两条视图同步装配：turns 保持旧纯文本形态，items 承载结构化步骤。
    let mut turns: Vec<ChatTurn> = Vec::with_capacity(kept.len() * 2 + 1);
    let mut items: Vec<ModelItem> = Vec::new();
    let mut synthetic_user_indices = std::collections::BTreeSet::new();
    let has_compact_prompt = compact_prompt.is_some();
    if let Some(compact_text) = compact_prompt {
        synthetic_user_indices.insert(items.len());
        items.push(ModelItem::UserText(compact_text));
    }
    let mut groups = Vec::with_capacity(kept.len());
    let mut item_image_attachments: Vec<(usize, Vec<ItemImageAttachment>)> = Vec::new();
    let mut switch_cursor = 0usize;

    for turn in kept {
        let turn_start = turns.len();
        let item_start = items.len();
        let mut max_pre_update_sequence: Option<i64> = None;
        while switch_cursor < retained_updates.len()
            && retained_updates[switch_cursor].sequence < turn.user_sequence
        {
            let sw = retained_updates[switch_cursor];
            if !sw.injected_prompt.trim().is_empty() {
                synthetic_user_indices.insert(items.len());
                items.push(ModelItem::UserText(sw.render()));
                max_pre_update_sequence =
                    Some(max_pre_update_sequence.map_or(sw.sequence, |prev| prev.max(sw.sequence)));
            }
            switch_cursor += 1;
        }
        // 环境/运行时增量紧跟该轮用户消息之前，历史回放与当轮构造共用同一份字节。
        if let Some(context) = turn
            .turn_context
            .as_deref()
            .filter(|text| !text.trim().is_empty())
        {
            synthetic_user_indices.insert(items.len());
            items.push(ModelItem::UserText(context.to_string()));
        }
        turns.push(ChatTurn {
            role: "user".into(),
            text: turn.user_text.clone(),
            reasoning_metadata: None,
        });
        // 聊天组才有 assistant 正文；命令组是独立 user 事实，不伪造配对。
        if let Some(assistant_text) = &turn.assistant_text {
            // 跨 provider 的 reasoning 元数据不回传：只回传该轮已完成正文。
            turns.push(ChatTurn {
                role: "assistant".into(),
                text: assistant_text.clone(),
                reasoning_metadata: None,
            });
        }
        if turn.user_images.is_empty() {
            items.push(ModelItem::UserText(turn.user_text.clone()));
        } else {
            let item_idx = items.len();
            let att_ids = turn
                .user_images
                .iter()
                .map(|a| ItemImageAttachment {
                    id: a.id.clone(),
                    mime: a.mime.clone().unwrap_or_else(|| "image/png".into()),
                    label: a.label.clone(),
                })
                .collect();
            item_image_attachments.push((item_idx, att_ids));
            items.push(ModelItem::UserContent {
                text: turn.user_text.clone(),
                images: Vec::new(),
            });
        }
        if !turn.is_user_shell {
            push_after_user_model_update(
                &mut items,
                &mut synthetic_user_indices,
                anchored_switches.get(&turn.user_sequence).copied(),
            );
        }
        items.extend(turn.items.iter().cloned());
        groups.push(ContextGroup {
            turn_start,
            turn_end: turns.len(),
            item_start,
            item_end: items.len(),
            user_sequence: turn.user_sequence,
            end_sequence: turn.end_sequence,
            user_message_id: turn.user_message_id.clone(),
            assistant_message_id: turn.assistant_message_id.clone(),
            is_user_shell: turn.is_user_shell,
            has_unclosed_tool: turn.has_unclosed_tool,
            has_transcribable_content: turn.has_transcribable_content,
            max_pre_update_sequence,
        });
    }
    // 冲刷最新一轮完成之后、当前草稿之前发生的模型/权限/目录切换 `<system-update>` 与 `<hook-context>`（必须在 draft 之前，保持当前轮图片索引不变量）。
    while switch_cursor < retained_updates.len() {
        let sw = retained_updates[switch_cursor];
        if !sw.injected_prompt.trim().is_empty() {
            synthetic_user_indices.insert(items.len());
            items.push(ModelItem::UserText(sw.render()));
        }
        switch_cursor += 1;
    }
    // 当前用户消息（含本轮点名注入的 skill_blocks）必须保留，不因预算截断用户输入。
    let actual_turn_context_tokens = turn_context
        .as_deref()
        .map_or(0, |text| estimate_tokens(text) as u64);
    let draft_exceeds = budget.is_some_and(|budget| {
        draft_tokens
            .saturating_add(skill_block_tokens)
            .saturating_add(current_anchored_tokens)
            .saturating_add(actual_turn_context_tokens)
            > budget
    });
    if let Some(context) = turn_context.as_deref() {
        synthetic_user_indices.insert(items.len());
        items.push(ModelItem::UserText(context.to_string()));
    }
    turns.push(ChatTurn {
        role: "user".into(),
        text: input.draft.to_string(),
        reasoning_metadata: None,
    });
    let draft_images: Vec<&crate::db::chat::MessageAttachmentMeta> = input
        .draft_attachments
        .iter()
        .filter(|att| att.kind == crate::db::chat::MessageAttachmentKind::Image)
        .collect();
    if draft_images.is_empty() {
        items.push(ModelItem::UserText(input.draft.to_string()));
    } else {
        let item_idx = items.len();
        let att_ids = draft_images
            .iter()
            .map(|a| ItemImageAttachment {
                id: a.id.clone(),
                mime: a.mime.clone().unwrap_or_else(|| "image/png".into()),
                label: a.label.clone(),
            })
            .collect();
        item_image_attachments.push((item_idx, att_ids));
        items.push(ModelItem::UserContent {
            text: input.draft.to_string(),
            images: Vec::new(),
        });
    }
    push_after_user_model_update(
        &mut items,
        &mut synthetic_user_indices,
        current_anchored_switch,
    );
    for block in input.skill_blocks {
        synthetic_user_indices.insert(items.len());
        items.push(ModelItem::UserText(block.clone()));
    }
    Assembly {
        request: ChatRequest {
            turns,
            items,
            model: input.model.clone(),
            variant_params: input.variant_params.clone(),
            purpose: crate::chat::events::RequestPurpose::Chat,
            // 冻结的系统提示随请求走：四类 transport 都编码它，不再各自现场采集环境。
            system_prompt: Some(system_prompt.clone()),
            // 主会话本轮冻结的内置工具；MCP 工具由事件层装配后替换。
            tools: std::sync::Arc::new(crate::chat::tools::builtin_tools(
                crate::chat::agent::ToolSurface::Main,
            )),
            cache: Default::default(),
        },
        omitted_turns,
        draft_exceeds,
        groups,
        system_prompt,
        turn_context,
        item_image_attachments,
        first_gap_sequence,
        has_compact_prompt,
        synthetic_user_indices,
    }
}

/// 去掉最老**完整轮次**后的收缩请求（溢出重试用；最多一次）。
///
/// 同时收缩 `turns` 与 `items` 两个视图：轮次边界在两者中一致（每轮 1 条 user turn、
/// 1 条 assistant turn；items 以 `UserText` 起始），因此被删轮次的 call/result 一并消失，
/// 不会留下 orphan result。只剩当前用户消息时返回 None（调用方报错）。
pub fn shrink_once(assembly: &Assembly) -> Option<ChatRequest> {
    let request = &assembly.request;
    // 按装配时记录的组边界整组删除：聊天组是 user+assistant，命令组只有一条 user。
    // 末尾的当前用户草稿不在任何组内，永远不会被删。
    let group = assembly.groups.first()?;
    let mut turns = request.turns.clone();
    let mut items = request.items.clone();
    if group.turn_end > turns.len() || group.item_end > items.len() {
        tracing::warn!(target: "lx::agent", "refusing to shrink: group span out of range");
        return None;
    }
    items.drain(group.item_start..group.item_end);
    turns.drain(group.turn_start..group.turn_end);
    Some(ChatRequest {
        turns,
        items,
        model: request.model.clone(),
        variant_params: request.variant_params.clone(),
        purpose: request.purpose,
        // 收缩只丢旧轮次：冻结的系统提示、工具与缓存策略必须原样保留。
        system_prompt: request.system_prompt.clone(),
        tools: request.tools.clone(),
        cache: request.cache.clone(),
    })
}

/// 对一组轮次的工具结果执行图片裁剪：
/// - `supports_image_input == false`：清空全部工具图片并追加不支持占位；
/// - 否则仅保留最近 3 个含工具图片的轮次，更早轮次替换为省略占位。
///
/// 主会话与子 agent 历史装配共用同一规则（design §5.4）。
pub(crate) fn trim_tool_images_in_turn_items<'a>(
    turns: impl DoubleEndedIterator<Item = &'a mut Vec<ModelItem>>,
    supports_image_input: bool,
) {
    let mut rounds = 0usize;
    for items in turns.rev() {
        let has_images = items.iter().any(|item| {
            matches!(
                item,
                ModelItem::ToolResult { images, .. } if !images.is_empty()
            )
        });
        if !has_images {
            continue;
        }
        rounds = rounds.saturating_add(1);
        if supports_image_input && rounds <= 3 {
            continue;
        }
        let note = if supports_image_input {
            "\n[image from an earlier tool result omitted; call the tool again if needed]"
        } else {
            "\n[image omitted: this model does not support image input]"
        };
        for item in items {
            if let ModelItem::ToolResult {
                content, images, ..
            } = item
                && !images.is_empty()
            {
                images.clear();
                if !content.contains(note.trim()) {
                    content.push_str(note);
                }
            }
        }
    }
}

/// 只保留最近 3 个含工具图片的轮次；更早轮次的图片换成一行占位。
fn strip_old_tool_images(planned: &mut [PlannedTurn]) {
    trim_tool_images_in_turn_items(planned.iter_mut().map(|turn| &mut turn.items), true);
    for turn in planned {
        turn.tokens = planned_tokens(turn);
    }
}

/// 模型不支持图片：清空全部工具图片并追加一行英文占位。
fn strip_all_tool_images(planned: &mut [PlannedTurn]) {
    trim_tool_images_in_turn_items(planned.iter_mut().map(|turn| &mut turn.items), false);
    for turn in planned {
        turn.tokens = planned_tokens(turn);
    }
}

/// 估算 token 数（保守：4 字符 = 1 token）。
pub(crate) fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(CHARS_PER_TOKEN)
}
