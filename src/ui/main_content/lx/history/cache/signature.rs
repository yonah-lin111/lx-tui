//! 列表/步骤/块的内容指纹：只读状态、O(步骤数)，覆盖一切影响行数或正文的字段。
//!
//! **不**包含：hover、loading 帧、跟随底部、视口位置、置顶抑制记忆、滚动位置。
//!
//! 思考块（Reasoning）默认折叠：折叠态下正文与流式时间戳**不**进入指纹（零重建）；
//! 点击展开后（含流式生成中）正文长度与首尾字节进入指纹并走增量 Markdown 前缀缓存。

use crate::app::state::{AssistantStepView, CardSection, ChatMessageView};

use super::super::source::HistorySource;
use super::tool_signature::tool_signature;
use crate::ui::main_content::lx::history::paint::GroupSlot;

/// FNV-1a 64 位哈希（不引第三方依赖）。
pub(super) struct Fnv(u64);

impl Fnv {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    pub(super) fn new() -> Self {
        Self(Self::OFFSET_BASIS)
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(Self::PRIME);
        }
    }

    pub(super) fn write_u8(&mut self, value: u8) {
        self.write(&[value]);
    }

    pub(super) fn write_u16(&mut self, value: u16) {
        self.write(&value.to_le_bytes());
    }

    pub(super) fn write_u64(&mut self, value: u64) {
        self.write(&value.to_le_bytes());
    }

    pub(super) fn write_usize(&mut self, value: usize) {
        self.write(&(value as u64).to_le_bytes());
    }

    pub(super) fn write_i64(&mut self, value: i64) {
        self.write(&value.to_le_bytes());
    }

    pub(super) fn write_str(&mut self, value: &str) {
        self.write_usize(value.len());
        self.write(value.as_bytes());
    }

    /// 只写首尾各 64 字节：流式追加、环形缓冲裁剪都必然改变其一，且不扫全文。
    pub(super) fn write_edges(&mut self, value: &str) {
        let bytes = value.as_bytes();
        let head = &bytes[..bytes.len().min(64)];
        let tail = &bytes[bytes.len().saturating_sub(64)..];
        self.write(head);
        self.write(tail);
    }

    pub(super) fn finish(self) -> u64 {
        self.0
    }
}

/// 列表指纹：只读状态、O(步骤数)，覆盖一切影响行数或正文的字段。
pub(crate) fn list_signature_source(source: HistorySource<'_>, width: u16) -> u64 {
    list_signature(source, width, false)
}

/// 「除流式末条消息外」的列表指纹：供屏幕外流式合并判定使用。
pub(crate) fn non_stream_signature_source(source: HistorySource<'_>, width: u16) -> u64 {
    list_signature(source, width, true)
}

/// 列表指纹实现；`skip_streaming_tail` 时忽略流式末条消息的内容细节。
fn list_signature(source: HistorySource<'_>, width: u16, skip_streaming_tail: bool) -> u64 {
    let mut hash = Fnv::new();
    hash.write_u16(width);
    // 面板类型改变用户消息底色；同一 owner 也可能切换（如测试中的只读几何）。
    hash.write_u8(match source.surface {
        crate::ui::main_content::lx::history::HistorySurface::Main => 0,
        crate::ui::main_content::lx::history::HistorySurface::Subagent => 1,
        crate::ui::main_content::lx::history::HistorySurface::Btw => 2,
    });
    // 流中权限切换与无 `message_id` Hook 暂缓挂底取决于 `streaming_seq`，
    // `Streaming -> Finishing` 或流结束时必须使缓存失效。
    let streaming_seq = source
        .chat
        .request
        .is_busy()
        .then(|| source.chat.streaming_message().map(|m| m.sequence))
        .flatten();
    hash.write_u8(u8::from(streaming_seq.is_some()));
    if let Some(seq) = streaming_seq {
        hash.write_i64(seq);
    }
    hash.write_usize(source.messages.len());
    hash.write_usize(source.standalone_context_injections.len());
    for item in source.standalone_context_injections {
        hash.write_str(&item.id);
        hash.write_i64(item.sequence);
        hash.write_str(&item.content);
        hash.write_u8(u8::from(
            source
                .chat
                .detail_is_expanded(&item.id, "context_injection"),
        ));
    }
    hash.write_usize(source.notices.len());
    hash.write_usize(source.checkpoints.len());
    for (index, message) in source.messages.iter().enumerate() {
        hash.write_usize(index);
        hash.write_str(&message.id);
        hash.write_i64(message.sequence);
        hash.write_i64(message.turn_index);
        hash.write_str(&message.role);
        hash.write_str(&message.status);
        hash.write_str(&message.kind);
        hash.write_u8(u8::from(source.chat.is_steered_user_message(&message.id)));
        hash.write_u8(u8::from(source.chat.is_private_user_message(&message.id)));
        if skip_streaming_tail
            && index + 1 == source.messages.len()
            && message.status == "streaming"
        {
            // 末条流式消息：内容每帧都在变，但它整块位于视口下方时无需重排；
            // 仍需覆盖该消息内摘要组的展开位，避免流式期间点击摘要行被节流吞掉。
            hash.write_u8(u8::from(message.shell.is_some()));
            hash.write_usize(message.reports.len());
            hash.write_usize(message.steps.len());
            for (msg, slot, _, expanded) in &source.chat.detail_expanded {
                if msg == &message.id
                    && *expanded
                    && slot.starts_with(crate::app::state::lx::chat::SUMMARY_SLOT_PREFIX)
                {
                    hash.write_u8(1);
                    hash.write_str(slot);
                }
            }
            for (msg_idx, step_idx, expanded) in &source.chat.thinking_toggled {
                if *msg_idx == index && *expanded {
                    hash.write_u8(2);
                    hash.write_usize(*step_idx);
                }
            }
            hash.write_u8(0);
            continue;
        }
        hash.write_str(message.model_label.as_deref().unwrap_or(""));
        hash.write_str(message.error_code.as_deref().unwrap_or(""));
        hash.write_i64(message.input_tokens.unwrap_or(-1));
        hash.write_i64(message.output_tokens.unwrap_or(-1));
        hash.write_i64(message.cache_read_tokens.unwrap_or(-1));
        hash.write_i64(message.duration_ms.unwrap_or(-1));
        if let Some(shell) = &message.shell {
            shell_signature(&mut hash, source, message, shell);
        } else {
            hash.write_u8(0);
        }
        hash.write_usize(message.reports.len());
        for report in &message.reports {
            report_signature(&mut hash, report);
            let slot = format!("report:{}", report.agent_id);
            // 汇报块的展开状态与已追加批次都会改变行数；漏进列表指纹会让快照
            // 停留在旧几何，而绘制按新状态多写行，正文就会溢出/盖住后面的块。
            hash.write_u8(u8::from(source.chat.detail_is_expanded(&message.id, &slot)));
            hash.write_usize(source.chat.report_expand_steps(&message.id, &slot));
        }
        hash.write_usize(message.steps.len());
        for (step_index, step) in message.steps.iter().enumerate() {
            hash.write_usize(step_index);
            step_signature(&mut hash, source, message, index, step_index, step);
        }
        hash.write_usize(message.attachments.len());
        for att in &message.attachments {
            hash.write_str(&att.id);
            hash.write_str(att.kind.as_str());
            hash.write_str(&att.label);
            hash.write_i64(att.position);
            hash.write_str(att.source_path.as_deref().unwrap_or(""));
            match source.chat.image_originals.get(&att.id).map(|o| &o.state) {
                None => hash.write_u8(0),
                Some(crate::app::state::OriginalImageDownloadState::Idle) => hash.write_u8(1),
                Some(crate::app::state::OriginalImageDownloadState::Downloading) => {
                    hash.write_u8(2);
                }
                Some(crate::app::state::OriginalImageDownloadState::Downloaded { path }) => {
                    hash.write_u8(3);
                    hash.write_str(path);
                }
            }
        }
        // recap 卡与生成中占位。
        if let Some(recap) = source
            .recap
            .and_then(|recap| recap.entries.get(&message.id))
        {
            hash.write_str(&recap.id);
            hash.write_str(&recap.summary);
            hash.write_str(&recap.next_action);
            hash.write_str(&recap.model_label);
            hash.write_i64(recap.created_at_ms);
            hash.write_u8(u8::from(
                source.chat.detail_is_expanded(&message.id, "recap"),
            ));
        }
        if let Some(pending) = source
            .recap
            .and_then(|recap| recap.pending.as_ref())
            .filter(|pending| pending.message_id == message.id)
        {
            hash.write_str(&pending.message_id);
        }
        // `/usage` 系统事件卡。
        if let Some(usage_card) = source
            .usage_cards
            .and_then(|cards| cards.entries.get(&message.id))
        {
            hash_usage_card(
                &mut hash,
                usage_card,
                source.chat.detail_is_expanded(&message.id, "usage"),
            );
        }
        // 重要运行时状态提示词注入卡（Preview / Subagent / External）。
        if let Some(turn_ctx) = message.turn_context.as_deref() {
            hash.write_str(turn_ctx);
            hash.write_u8(u8::from(
                source
                    .chat
                    .detail_is_expanded(&message.id, "context_injection"),
            ));
        }
        // Build approved 卡片折叠/展开位（防同一 PaneCache 命中旧列表快照导致折叠切换不重排）。
        if message.is_build_approved() {
            hash.write_u8(1);
            hash.write_u8(u8::from(
                source
                    .chat
                    .detail_is_expanded(&message.id, "build_approved"),
            ));
        } else {
            hash.write_u8(0);
        }
    }
    for notice in source.notices {
        hash.write_str(&notice.id);
        hash.write_i64(notice.sequence);
        hash.write_str(&notice.kind);
        hash.write_usize(notice.restored_file_count);
        hash.write_u8(u8::from(notice.files_already_restored));
    }
    for checkpoint in source.checkpoints {
        hash.write_str(&checkpoint.id);
        hash.write_i64(checkpoint.sequence);
        hash.write_str(&checkpoint.model_label);
        hash.write_i64(checkpoint.created_at_ms);
        hash.write_i64(checkpoint.start_sequence);
        hash.write_i64(checkpoint.end_sequence);
        hash.write_str(&checkpoint.summary);
        hash.write_u8(u8::from(checkpoint.active));
        hash.write_u8(u8::from(checkpoint.auto));
        hash.write_u8(checkpoint.kind as u8);
        hash.write_str(checkpoint.header_meta.as_deref().unwrap_or(""));
        hash.write_str(checkpoint.detail_meta.as_deref().unwrap_or(""));
        if let Some(anchor) = &checkpoint.trim_anchor {
            hash.write_u8(1);
            hash.write_str(&anchor.batch_id);
            hash.write_str(&anchor.assistant_id);
            hash.write_i64(anchor.before_position);
            hash.write_u64(anchor.ordinal);
            hash.write_str(anchor.left_call_id.as_deref().unwrap_or(""));
        } else {
            hash.write_u8(0);
        }
        hash.write_u8(u8::from(
            source
                .compact
                .expanded
                .iter()
                .any(|id| id == &checkpoint.id),
        ));
    }
    if let Some(running_id) = &source.compact.running {
        hash.write_str(running_id);
    }
    for sw in source.switches {
        hash.write_str(&sw.id);
        hash.write_i64(sw.sequence);
        hash.write_u8(u8::from(sw.after_user_sequence.is_some()));
        hash.write_i64(sw.after_user_sequence.unwrap_or(-1));
        hash.write_str(sw.from_provider.as_deref().unwrap_or(""));
        hash.write_str(sw.from_model.as_deref().unwrap_or(""));
        hash.write_str(sw.from_variant.as_deref().unwrap_or(""));
        hash.write_str(sw.from_label.as_deref().unwrap_or(""));
        hash.write_str(&sw.to_provider);
        hash.write_str(&sw.to_model);
        hash.write_str(sw.to_variant.as_deref().unwrap_or(""));
        hash.write_str(&sw.to_label);
        hash.write_i64(sw.created_at_ms);
        hash.write_str(&sw.injected_prompt);
        for src in &sw.updated_sources {
            hash.write_str(src);
        }
        hash.write_u8(u8::from(source.model_switch.is_expanded(&sw.id)));
    }
    for sw in source.perm_switches {
        hash.write_str(&sw.id);
        hash.write_i64(sw.sequence);
        hash.write_str(&sw.from_mode);
        hash.write_str(&sw.to_mode);
        hash.write_i64(sw.created_at_ms);
        hash.write_str(&sw.injected_prompt);
        hash.write_u8(u8::from(source.permission_switch.is_expanded(&sw.id)));
    }
    hash.write_usize(source.cwd_switches.len());
    for sw in source.cwd_switches {
        hash.write_str(&sw.id);
        hash.write_i64(sw.sequence);
        hash.write_str(&sw.from_cwd);
        hash.write_str(&sw.to_cwd);
        hash.write_u8(match sw.source {
            crate::db::chat::CwdSwitchSource::User => 0,
            crate::db::chat::CwdSwitchSource::Tool => 1,
            crate::db::chat::CwdSwitchSource::Move => 2,
        });
        hash.write_i64(sw.created_at_ms);
        hash.write_str(&sw.injected_prompt);
        hash.write_u8(u8::from(source.cwd_switch.is_expanded(&sw.id)));
    }
    if let Some(hooks) = source.hooks {
        for ev in &hooks.events {
            if !ev.visible {
                continue;
            }
            hash.write_str(&ev.id);
            hash.write_i64(ev.sequence);
            hash.write_str(ev.status.as_str());
            hash.write_str(&ev.summary_text);
            hash.write_str(&ev.executed_content);
            hash.write_str(ev.target_summary.as_deref().unwrap_or(""));
            hash.write_str(ev.trigger_detail.as_deref().unwrap_or(""));
            hash.write_str(ev.status_message.as_deref().unwrap_or(""));
            hash.write_str(ev.message_id.as_deref().unwrap_or(""));
            hash.write_str(ev.tool_call_id.as_deref().unwrap_or(""));
            hash.write_u8(u8::from(ev.has_injected_context));
            hash.write_u8(u8::from(ev.visible));
            hash.write_u64(ev.duration_ms);
            hash.write_u8(u8::from(hooks.expanded.contains(&ev.id)));
        }
        for run in &hooks.live_runs {
            if !run.is_history_visible() {
                continue;
            }
            hash.write_str(&run.run_id);
            hash.write_str(run.event_name.pascal_name());
            hash.write_str(run.status_message.as_deref().unwrap_or(""));
        }
    }
    hash.finish()
}

/// 思考块正文是否应当排版并展示：只要处于展开态（无论流式生成中还是已完成）均展示，
/// 流式期间走增量 Markdown 前缀缓存；折叠态（默认）不排版、不哈希正文字节。
pub(crate) fn reasoning_body_visible(
    source: HistorySource<'_>,
    message_index: usize,
    step_index: usize,
) -> bool {
    source.chat.reasoning_expanded(message_index, step_index)
}

/// 本地命令卡片：正文与折叠状态影响行数。
pub(super) fn shell_signature(
    hash: &mut Fnv,
    source: HistorySource<'_>,
    message: &ChatMessageView,
    shell: &crate::app::state::UserShellView,
) {
    hash.write_u8(1);
    // 参数区/输出区各自独立折叠，必须进指纹。
    hash.write_u8(u8::from(source.chat.section_is_expanded(
        &message.id,
        crate::app::state::SHELL_SLOT,
        CardSection::Body,
    )));
    hash.write_u8(u8::from(source.chat.section_is_expanded(
        &message.id,
        crate::app::state::SHELL_SLOT,
        CardSection::Output,
    )));
    hash.write_str(&shell.command);
    hash.write_str(shell.state.as_str());
    hash.write_u8(u8::from(shell.backgrounded));
    hash.write_i64(shell.exit_code.map_or(-1, i64::from));
    hash.write_u64(shell.duration_ms.unwrap_or(u64::MAX));
    // 运行中 `!cmd` 卡片隐藏输出区（仅显示 `TASK_OPEN_GUIDE`），跳过高频变化的 output/revision。
    if !shell.is_running() {
        hash.write_usize(shell.output.len());
        hash.write_edges(&shell.output);
        hash.write_u64(shell.dropped_bytes);
        hash.write_u8(u8::from(shell.truncated));
        hash.write_u64(shell.revision);
    }
}

/// 单个步骤：Part 覆盖正文/思考可见性；Tool 覆盖调用身份、状态、折叠与详情量。
fn step_signature(
    hash: &mut Fnv,
    source: HistorySource<'_>,
    message: &ChatMessageView,
    message_index: usize,
    step_index: usize,
    step: &AssistantStepView,
) {
    match step {
        AssistantStepView::Part { part, .. } => {
            hash.write_u8(0);
            match part.kind {
                crate::chat::events::PartKind::Text => {
                    hash.write_u8(0);
                    hash.write_usize(part.content.len());
                    hash.write_edges(&part.content);
                    hash.write_i64(part.started_at_ms.unwrap_or(-1));
                    hash.write_i64(part.ended_at_ms.unwrap_or(-1));
                    hash.write_i64(part.completed_at_ms.unwrap_or(-1));
                }
                crate::chat::events::PartKind::Reasoning => {
                    hash.write_u8(1);
                    let streaming = source.chat.reasoning_streaming(message_index, step_index);
                    let expanded = source.chat.reasoning_expanded(message_index, step_index);
                    let body_visible = expanded;
                    hash.write_u8(u8::from(streaming));
                    hash.write_u8(u8::from(expanded));
                    hash.write_u8(u8::from(body_visible));
                    if !streaming {
                        // 完成后头部才显示 `Thought · 6.3s`；流式期间只显示
                        // `Thinking`，每个 delta 刷新的 `ended_at_ms` 必须忽略。
                        hash.write_i64(part.started_at_ms.unwrap_or(-1));
                        hash.write_i64(part.ended_at_ms.unwrap_or(-1));
                        hash.write_i64(part.completed_at_ms.unwrap_or(-1));
                    }
                    if body_visible {
                        // 仅展开态（含流式展开）才把正文字节纳入指纹，折叠态保持零重建开销。
                        hash.write_usize(part.content.len());
                        hash.write_edges(&part.content);
                    }
                }
            }
            if message.role == "user" {
                hash.write_u8(u8::from(source.chat.user_message_expanded(&message.id)));
                for (msg, slot, part, is_exp) in &source.chat.detail_expanded {
                    if msg == &message.id
                        && *part == CardSection::Body
                        && *is_exp
                        && slot.starts_with("paste:")
                    {
                        hash.write_str(slot);
                    }
                }
                hash.write_usize(message.attachments.len());
                for att in &message.attachments {
                    hash.write_u8(att.kind as u8);
                    hash.write_str(&att.label);
                    hash.write_i64(att.position);
                }
            }
        }
        AssistantStepView::Tool { call, .. } => {
            hash.write_u8(1);
            tool_signature(hash, source, message, call);
            if super::super::tool::cwd::is_context_update_card(call) {
                hash.write_u8(1);
                let prompt = super::super::tool::cwd::resolve_context_update_prompt(message, call);
                hash.write_str(prompt.as_deref().unwrap_or(""));
                hash.write_u8(u8::from(
                    source.chat.detail_is_expanded(&message.id, &call.call_id),
                ));
            }
            if super::super::tool_summary::is_collapsible_tool(call)
                && !message.has_anomalous_tool_hooks(&call.call_id)
            {
                let anchor_key = crate::app::state::lx::chat::summary_anchor_key(call);
                hash.write_u8(u8::from(
                    source.chat.summary_is_expanded(&message.id, &anchor_key),
                ));
            }
        }
        AssistantStepView::Hook { event, .. } => {
            hash.write_u8(2);
            let expanded = source
                .hooks
                .is_some_and(|hooks| hooks.expanded.contains(&event.id));
            hash.write_u64(super::hook_event_block_signature(event, expanded));
        }
        AssistantStepView::ContextInjection { id, content, .. } => {
            hash.write_u8(3);
            hash.write_str(id);
            let sections = super::super::context_injection::collect_sections_from_text(content);
            let expanded = source.chat.detail_is_expanded(id, "context_injection");
            hash.write_u64(super::super::context_injection::block_signature(
                &sections, expanded,
            ));
        }
    }
}

/// 单个步骤块的指纹（宽度由 [`super::BlockKey::width`] 承担，这里不含宽度）。
pub(crate) fn part_block_signature(
    source: HistorySource<'_>,
    message: &ChatMessageView,
    message_index: usize,
    step_index: usize,
    step: &AssistantStepView,
) -> u64 {
    let mut hash = Fnv::new();
    step_signature(&mut hash, source, message, message_index, step_index, step);
    hash.finish()
}

/// 合并组头的指纹：组内每个调用的身份/状态/错误/摘要都参与，追加或改状态必须失效。
pub(crate) fn tool_group_header_signature(
    source: HistorySource<'_>,
    message: &ChatMessageView,
    first_step: usize,
    count: usize,
) -> u64 {
    let mut hash = Fnv::new();
    hash.write_usize(count);
    for step in message.steps.iter().skip(first_step).take(count) {
        if let AssistantStepView::Tool { call, .. } = step {
            tool_signature(&mut hash, source, message, call);
        }
    }
    hash.finish()
}

/// 工具折叠摘要组头的指纹：只覆盖影响 1..=3 行摘要文本、状态色与展开态的字段，
/// 不包含 `loading_frame` 与悬停态（避免动画和鼠标移动触发块缓存失效）。
pub(crate) fn tool_summary_header_signature(
    source: HistorySource<'_>,
    message_index: usize,
    message: &ChatMessageView,
    first_step: usize,
    count: usize,
    expanded: bool,
) -> u64 {
    let mut hash = Fnv::new();
    hash.write_usize(first_step);
    hash.write_usize(count);
    hash.write_u8(u8::from(expanded));
    let end = first_step.saturating_add(count).min(message.steps.len());
    for idx in first_step..end {
        match &message.steps[idx] {
            AssistantStepView::Part { part, .. }
                if part.kind == crate::chat::events::PartKind::Reasoning =>
            {
                hash.write_u8(0);
                let streaming = source.chat.reasoning_streaming(message_index, idx);
                hash.write_u8(u8::from(streaming));
            }
            AssistantStepView::Tool { call, .. } => {
                hash.write_u8(1);
                hash.write_str(&call.call_id);
                hash.write_str(&call.name);
                let status = super::super::tool::effective_status(call);
                let shell_running = super::super::tool_summary::is_shell_process_running(call);
                let is_skill = matches!(
                    call.detail.as_deref(),
                    Some(crate::app::state::ToolDetailView::Skill(_))
                );
                hash.write_str(status.as_str());
                hash.write_u8(u8::from(shell_running));
                hash.write_u8(u8::from(is_skill));
                if crate::mcp::is_mcp_or_resource_tool(&call.name) {
                    hash.write_str(&super::super::tool_summary::mcp_server_name(call));
                }
                if crate::app::state::lx::chat::is_write_tool_name(&call.name) {
                    match call.summary.as_deref() {
                        Some(s) => {
                            hash.write_u8(1);
                            hash.write_u8(u8::from(s.counts_known));
                            hash.write_usize(s.added.unwrap_or(0));
                            hash.write_usize(s.removed.unwrap_or(0));
                        }
                        None => hash.write_u8(0),
                    }
                }
                let attached = message.visible_tool_hooks(&call.call_id);
                hash.write_usize(attached.len());
                for event in attached {
                    hash.write_str(&event.id);
                    hash.write_str(event.status.as_str());
                }
            }
            AssistantStepView::Hook { event, .. } => {
                hash.write_u8(2);
                hash.write_str(&event.id);
                hash.write_u8(u8::from(event.visible));
                hash.write_u8(u8::from(message.is_attached_tool_hook(event)));
                hash.write_str(event.status.as_str());
                hash.write_str(event.tool_call_id.as_deref().unwrap_or(""));
            }
            AssistantStepView::ContextInjection { id, content, .. } => {
                hash.write_u8(3);
                hash.write_str(id);
                hash.write_str(content);
                hash.write_u8(u8::from(
                    source.chat.detail_is_expanded(id, "context_injection"),
                ));
            }
            _ => {}
        }
    }
    hash.finish()
}

/// 合并组内调用体的指纹：步骤内容 + 组内位置（首/末连接符与组大小）。
pub(crate) fn tool_body_block_signature(
    source: HistorySource<'_>,
    message: &ChatMessageView,
    message_index: usize,
    step_index: usize,
    step: &AssistantStepView,
    group: GroupSlot,
) -> u64 {
    let mut hash = Fnv::new();
    step_signature(&mut hash, source, message, message_index, step_index, step);
    hash.write_usize(group.index);
    hash.write_usize(group.count);
    hash.finish()
}

/// 汇报块的列表指纹字段（展开状态另由块指纹承担）。
fn report_signature(hash: &mut Fnv, report: &crate::app::state::SubagentReportView) {
    hash.write_str(&report.agent_id);
    hash.write_str(report.nickname.as_deref().unwrap_or(""));
    hash.write_str(&report.title);
    hash.write_str(report.role.as_str());
    hash.write_str(&report.status);
    hash.write_usize(report.files_changed);
    hash.write_i64(report.duration_ms.unwrap_or(-1));
    hash.write_usize(report.body.len());
    hash.write_edges(&report.body);
    hash.write_u8(u8::from(report.output_truncated));
}

/// `/usage` 卡片完整内容指纹（块级与列表级指纹共用）。
pub(super) fn hash_usage_card(
    hash: &mut Fnv,
    card: &crate::app::state::lx::MessageUsageCardView,
    expanded: bool,
) {
    hash.write_str(&card.id);
    hash.write_i64(card.created_at_ms);
    hash.write_u8(u8::from(expanded));
    let snap = &card.snapshot;
    hash.write_i64(snap.turns);
    hash.write_i64(snap.messages);
    hash.write_i64(snap.total_tool_calls);
    hash.write_i64(snap.failed_tool_calls);
    hash_opt_u64(hash, snap.context_tokens);
    hash_opt_u64(hash, snap.context_limit);
    hash_usage_breakdown(hash, &snap.total);
    hash_usage_breakdown(hash, &snap.main);

    hash.write_i64(snap.subagents.total_agents);
    hash.write_i64(snap.subagents.running);
    hash.write_i64(snap.subagents.completed);
    hash.write_i64(snap.subagents.failed);
    hash.write_i64(snap.subagents.cancelled);
    hash.write_i64(snap.subagents.tool_calls);
    hash.write_i64(snap.subagents.failed_tool_calls);
    hash_usage_breakdown(hash, &snap.subagents.usage);

    hash.write_i64(snap.btw.threads);
    hash.write_i64(snap.btw.batches);
    hash.write_i64(snap.btw.recipients);
    hash.write_i64(snap.btw.failed_recipients);
    hash_usage_breakdown(hash, &snap.btw.usage);

    hash.write_i64(snap.external.total_runs);
    hash.write_i64(snap.external.running);
    hash.write_i64(snap.external.idle);
    hash.write_i64(snap.external.completed);
    hash.write_i64(snap.external.failed);
    hash.write_i64(snap.external.interrupted);
    hash.write_i64(snap.external.cancelled);
    hash.write_i64(snap.external.duration_ms);
    hash.write_usize(snap.external.by_provider.len());
    for ext in &snap.external.by_provider {
        hash.write_str(&ext.provider);
        hash.write_i64(ext.total);
        hash.write_i64(ext.running);
        hash.write_i64(ext.idle);
        hash.write_i64(ext.completed);
        hash.write_i64(ext.failed);
        hash.write_i64(ext.interrupted);
        hash.write_i64(ext.cancelled);
        hash.write_i64(ext.duration_ms);
    }

    hash.write_usize(snap.by_model.len());
    for row in &snap.by_model {
        hash_usage_breakdown(hash, row);
    }
    hash.write_usize(snap.by_scope.len());
    for row in &snap.by_scope {
        hash_usage_breakdown(hash, row);
    }
    hash.write_usize(snap.top_tools.len());
    for tool in &snap.top_tools {
        hash.write_str(&tool.name);
        hash.write_i64(tool.total);
        hash.write_i64(tool.failed);
        hash.write_i64(tool.duration_ms);
    }
}

fn hash_opt_u64(hash: &mut Fnv, value: Option<u64>) {
    match value {
        Some(v) => {
            hash.write_u8(1);
            hash.write_u64(v);
        }
        None => hash.write_u8(0),
    }
}

fn hash_usage_breakdown(hash: &mut Fnv, row: &crate::db::chat::UsageBreakdownRow) {
    hash.write_str(&row.label);
    hash.write_i64(row.requests);
    hash.write_i64(row.input_tokens);
    hash.write_i64(row.fresh_input_tokens);
    hash.write_i64(row.cache_read_tokens);
    hash.write_i64(row.cache_write_tokens);
    hash.write_i64(row.output_tokens);
    match row.total_cost_usd {
        Some(cost) => {
            hash.write_u8(1);
            let normalized = if cost == 0.0 { 0.0f64 } else { cost };
            hash.write_u64(normalized.to_bits());
        }
        None => hash.write_u8(0),
    }
    hash.write_i64(row.priced_requests);
    hash.write_i64(row.duration_ms);
}
