//! 历史时间线合并：真实消息、独立撤销提示与 compact 检查点按 DB sequence 排序。
//!
//! 三者共用同一编号空间（DB 唯一分配），因此按 sequence 升序交叉合并即可。
//! 连续撤销提示合并成一条 `xN`，compact 检查点不合并（每条摘要都要独立展开）。

use crate::app::state::Lx;

use super::source::{HistorySource, is_legacy_report_row};

/// 历史时间线条目：真实消息、独立撤销提示与 compact 检查点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TimelineEntry {
    Message(usize),
    /// 连续撤销提示合并为一条；`last` 是最后一条（描述取它），`count` 用于 `xN`。
    Notices {
        last: usize,
        count: usize,
    },
    /// compact 检查点（独立条目；不合并，每条各自可折叠）。
    Compact(usize),
    /// 连续模型切换合并为一条；`first` 取初始起点模型，`last` 取最终目标模型与提示词，`count` 用于 `xN`。
    ModelSwitch {
        first: usize,
        last: usize,
        count: usize,
    },
    /// 连续权限切换合并为一条；`first` 取初始起点权限，`last` 取最终目标权限与提示词，`count` 用于 `xN`。
    PermissionSwitch {
        first: usize,
        last: usize,
        count: usize,
    },
    /// 连续手动 `/cd` 或 `/move` 工作目录切换合并为一条；仅渲染 `User` 与 `Move`，跳过 `Tool`。
    CwdSwitch {
        first: usize,
        last: usize,
        count: usize,
    },
    /// 正在执行的 compact 压缩请求（动态 loading 条目）。
    RunningCompact,
    /// 用户消息对应的重要状态提示词注入卡片（Preview / Subagent / External，独立时间线条目）。
    ContextInjection(usize),
    /// 空闲/轮末立即落盘的独立时间线上下文注入卡片（按 `sequence` 排序）。
    StandaloneContextInjection(usize),
    /// 已持久化的可见 Hook 事件（连续多条自动合并为一个下标区间）。
    HookGroup {
        first: usize,
        last: usize,
    },
    /// 内存中超出 300ms 的同步 Hook 呼吸态条目。
    LiveHooks,
}

/// 是否有可绘制的历史（消息为空但提示/检查点非空时仍显示历史，不退回欢迎页）。
pub fn has_history(lx: &Lx) -> bool {
    has_history_source(HistorySource::from(lx))
}

/// 数据源版本（子 agent 详情复用）。
pub(super) fn has_history_source(source: HistorySource<'_>) -> bool {
    source.has_history()
}

/// 按 sequence 合并消息、撤销提示与 compact 检查点。
///
/// 同序号不可能出现（DB 唯一分配），保险起见消息在前、其次提示、最后检查点。
pub(super) fn timeline(source: HistorySource<'_>) -> Vec<TimelineEntry> {
    let hook_events = source.hooks.map_or(&[][..], |h| &h.events);
    // 流式进行中：在当前流式消息之后产生的权限切换由 `steer_strip` 独立配置区提示，
    // 暂不在流式正文底部挂卡片；流结束回到 Idle 后自然落回消息列表末尾。
    let streaming_seq = source
        .chat
        .request
        .is_busy()
        .then(|| source.chat.streaming_message().map(|m| m.sequence))
        .flatten();
    let mut out = Vec::with_capacity(
        source.messages.len()
            + source.notices.len()
            + source.standalone_context_injections.len()
            + source.checkpoints.len()
            + source.switches.len()
            + source.perm_switches.len()
            + source.cwd_switches.len()
            + hook_events.len(),
    );
    let mut message = 0usize;
    let mut notice = 0usize;
    let mut standalone_inj = 0usize;
    let mut checkpoint = 0usize;
    let mut switch_idx = 0usize;
    let mut perm_idx = 0usize;
    let mut cwd_idx = 0usize;
    let mut hook_idx = 0usize;
    let mut announced_events = std::collections::HashSet::new();
    // 提前分离锚定模型更新（`after_user_sequence.is_some()`）：仅紧随宿主 user 消息渲染一次，
    // 不参与常规 `min(sequence)` 外层游标与旧卡合并（design §5.4 / §5.4.1）。
    let mut anchored_model_switches: std::collections::HashMap<i64, usize> =
        std::collections::HashMap::new();
    for (idx, sw) in source.switches.iter().enumerate() {
        if let Some(anchor) = sw.after_user_sequence
            && let Some(prev) = anchored_model_switches.insert(anchor, idx)
        {
            tracing::warn!(
                anchor_user_sequence = anchor,
                prev_index = prev,
                new_index = idx,
                "duplicate anchored model switch for same user sequence"
            );
        }
    }
    while message < source.messages.len()
        || notice < source.notices.len()
        || standalone_inj < source.standalone_context_injections.len()
        || checkpoint < source.checkpoints.len()
        || switch_idx < source.switches.len()
        || perm_idx < source.perm_switches.len()
        || cwd_idx < source.cwd_switches.len()
        || hook_idx < hook_events.len()
    {
        // 旧版 wait 残留：没有同轮 assistant 的报告 user 消息不进入时间线。
        while message < source.messages.len() && is_legacy_report_row(source.messages, message) {
            message += 1;
        }
        // Tool 来源目录切换由工具调用卡片自己渲染；仅对齐 `@` 根的空提示 User 记录不渲染独立卡。
        while cwd_idx < source.cwd_switches.len() {
            let sw = &source.cwd_switches[cwd_idx];
            let visible = sw.source == crate::db::chat::CwdSwitchSource::Move
                || (sw.source == crate::db::chat::CwdSwitchSource::User
                    && !sw.injected_prompt.trim().is_empty());
            if visible {
                break;
            }
            cwd_idx += 1;
        }
        while hook_idx < hook_events.len()
            && (!hook_events[hook_idx].visible
                || streaming_seq.is_some_and(|seq| {
                    hook_events[hook_idx].message_id.is_none()
                        && hook_events[hook_idx].sequence > seq
                }))
        {
            hook_idx += 1;
        }
        while perm_idx < source.perm_switches.len()
            && streaming_seq.is_some_and(|seq| source.perm_switches[perm_idx].sequence > seq)
        {
            perm_idx += 1;
        }
        while standalone_inj < source.standalone_context_injections.len()
            && streaming_seq.is_some_and(|seq| {
                source.standalone_context_injections[standalone_inj].sequence > seq
            })
        {
            standalone_inj += 1;
        }
        // 带锚点的 `Context trimmed` 卡片由对应助手消息的 `steps()` 内联渲染，
        // 外层时间线直接跳过（缺目标消息的临时快照也挂起不另推独立条目）。
        while checkpoint < source.checkpoints.len()
            && matches!(
                source.checkpoints[checkpoint].kind,
                crate::app::state::CompactNoticeKind::ContextTrimmed
            )
            && source.checkpoints[checkpoint].trim_anchor.is_some()
        {
            checkpoint += 1;
        }
        // 锚定模型更新已由宿主 user 消息正下方接管，外层游标直接跳过。
        while switch_idx < source.switches.len()
            && source.switches[switch_idx].after_user_sequence.is_some()
        {
            switch_idx += 1;
        }
        let next_message = source.messages.get(message).map(|item| item.sequence);
        let next_notice = source.notices.get(notice).map(|item| item.sequence);
        let next_standalone_inj = source
            .standalone_context_injections
            .get(standalone_inj)
            .map(|item| item.sequence);
        let next_checkpoint = source.checkpoints.get(checkpoint).map(|item| item.sequence);
        let next_switch = source.switches.get(switch_idx).map(|item| item.sequence);
        let next_perm = source.perm_switches.get(perm_idx).map(|item| item.sequence);
        let next_cwd = source.cwd_switches.get(cwd_idx).map(|item| item.sequence);
        let next_hook = hook_events.get(hook_idx).map(|item| item.sequence);
        let Some(smallest) = [
            next_message,
            next_notice,
            next_standalone_inj,
            next_checkpoint,
            next_switch,
            next_perm,
            next_cwd,
            next_hook,
        ]
        .into_iter()
        .flatten()
        .min() else {
            break;
        };
        if next_message == Some(smallest) {
            let msg = &source.messages[message];
            let is_user = msg.role == "user"
                && msg.shell.is_none()
                && msg.reports.is_empty()
                && !msg.is_build_approved()
                && !msg.is_async_answer();
            if is_user && super::context_injection::has_unannounced_sections(msg, &announced_events)
            {
                out.push(TimelineEntry::ContextInjection(message));
                if let Some(ctx) = msg.turn_context.as_deref() {
                    super::context_injection::record_announced_event_keys(
                        ctx,
                        &mut announced_events,
                    );
                }
            }
            for step in &msg.steps {
                if let crate::app::state::AssistantStepView::ContextInjection { content, .. } = step
                {
                    super::context_injection::record_announced_event_keys(
                        content,
                        &mut announced_events,
                    );
                }
            }
            out.push(TimelineEntry::Message(message));
            if msg.role == "user"
                && let Some(&sw_idx) = anchored_model_switches.get(&msg.sequence)
            {
                out.push(TimelineEntry::ModelSwitch {
                    first: sw_idx,
                    last: sw_idx,
                    count: 1,
                });
            }
            message += 1;
            continue;
        }
        if next_standalone_inj == Some(smallest) {
            let content = &source.standalone_context_injections[standalone_inj].content;
            if !super::context_injection::collect_unannounced_sections_from_text(
                content,
                &announced_events,
            )
            .is_empty()
            {
                out.push(TimelineEntry::StandaloneContextInjection(standalone_inj));
                super::context_injection::record_announced_event_keys(
                    content,
                    &mut announced_events,
                );
            }
            standalone_inj += 1;
            continue;
        }
        if next_notice == Some(smallest) {
            // 连续提示合并：吸收下一条条目前的所有提示（它们按 sequence 相邻）。
            notice += 1;
            let mut count = 1;
            while notice < source.notices.len() {
                let next = source.notices[notice].sequence;
                let blocked = [
                    next_message,
                    next_standalone_inj,
                    next_checkpoint,
                    next_switch,
                    next_perm,
                    next_cwd,
                    next_hook,
                ]
                .into_iter()
                .flatten()
                .any(|sequence| sequence <= next);
                if blocked {
                    break;
                }
                count += 1;
                notice += 1;
            }
            out.push(TimelineEntry::Notices {
                last: notice - 1,
                count,
            });
            continue;
        }
        if next_checkpoint == Some(smallest) {
            out.push(TimelineEntry::Compact(checkpoint));
            checkpoint += 1;
            continue;
        }
        if next_switch == Some(smallest) {
            // 连续模型切换合并为一条 `xN`
            let first = switch_idx;
            switch_idx += 1;
            let mut count = 1;
            while switch_idx < source.switches.len() {
                if source.switches[switch_idx].after_user_sequence.is_some() {
                    break;
                }
                let next = source.switches[switch_idx].sequence;
                let blocked = [
                    next_message,
                    next_notice,
                    next_standalone_inj,
                    next_checkpoint,
                    next_perm,
                    next_cwd,
                    next_hook,
                ]
                .into_iter()
                .flatten()
                .any(|sequence| sequence <= next);
                if blocked {
                    break;
                }
                count += 1;
                switch_idx += 1;
            }
            out.push(TimelineEntry::ModelSwitch {
                first,
                last: switch_idx - 1,
                count,
            });
            continue;
        }
        if next_perm == Some(smallest) {
            // 连续权限切换合并为一条 `xN`
            let first = perm_idx;
            perm_idx += 1;
            let mut count = 1;
            while perm_idx < source.perm_switches.len() {
                let next = source.perm_switches[perm_idx].sequence;
                if streaming_seq.is_some_and(|seq| next > seq) {
                    break;
                }
                let blocked = [
                    next_message,
                    next_notice,
                    next_standalone_inj,
                    next_checkpoint,
                    next_switch,
                    next_cwd,
                    next_hook,
                ]
                .into_iter()
                .flatten()
                .any(|sequence| sequence <= next);
                if blocked {
                    break;
                }
                count += 1;
                perm_idx += 1;
            }
            out.push(TimelineEntry::PermissionSwitch {
                first,
                last: perm_idx - 1,
                count,
            });
            continue;
        }
        // 手动 `/cd`（`User`）逐条独立展示为 `Context update`，不合并相邻手动切换；
        // `/move` 保持原有独立合并规则。
        if next_cwd == Some(smallest) {
            let first = cwd_idx;
            let first_source = source.cwd_switches[first].source;
            let mut last = cwd_idx;
            cwd_idx += 1;
            let mut count = 1;
            if first_source == crate::db::chat::CwdSwitchSource::Move {
                while cwd_idx < source.cwd_switches.len() {
                    let item = &source.cwd_switches[cwd_idx];
                    if item.source != first_source || last + 1 != cwd_idx {
                        break;
                    }
                    let next = item.sequence;
                    let blocked = [
                        next_message,
                        next_notice,
                        next_standalone_inj,
                        next_checkpoint,
                        next_switch,
                        next_perm,
                        next_hook,
                    ]
                    .into_iter()
                    .flatten()
                    .any(|sequence| sequence <= next);
                    if blocked {
                        break;
                    }
                    last = cwd_idx;
                    cwd_idx += 1;
                    count += 1;
                }
            }
            out.push(TimelineEntry::CwdSwitch { first, last, count });
            continue;
        }
        let first = hook_idx;
        let mut last = hook_idx;
        hook_idx += 1;
        while hook_idx < hook_events.len() {
            while hook_idx < hook_events.len() && !hook_events[hook_idx].visible {
                hook_idx += 1;
            }
            if hook_idx >= hook_events.len() {
                break;
            }
            // 流中暂缓的无 `message_id` Hook 不能落入当前 `first..=last` 合并区间，
            // 否则 `snapshot/switches.rs` 收集区间内 `visible` 事件时会将其漏回渲染。
            if streaming_seq.is_some_and(|seq| {
                hook_events[hook_idx].message_id.is_none() && hook_events[hook_idx].sequence > seq
            }) {
                break;
            }
            let next = hook_events[hook_idx].sequence;
            let blocked = [
                next_message,
                next_notice,
                next_standalone_inj,
                next_checkpoint,
                next_switch,
                next_perm,
                next_cwd,
            ]
            .into_iter()
            .flatten()
            .any(|sequence| sequence <= next);
            if blocked {
                break;
            }
            last = hook_idx;
            hook_idx += 1;
        }
        out.push(TimelineEntry::HookGroup { first, last });
    }
    if source.compact.is_running() {
        out.push(TimelineEntry::RunningCompact);
    }
    if source
        .hooks
        .is_some_and(|hooks| hooks.has_visible_live_runs())
    {
        out.push(TimelineEntry::LiveHooks);
    }
    out
}
