//! 单块绘制数据的指纹（不含宽度，宽度由 `BlockKey::width` 承担）。
//!
//! 这些指纹决定二级缓存里同一槽位的绘制数据何时重建；任何会改变行数或可见
//! 正文的状态都必须进指纹。

use super::super::source::HistorySource;
use super::signature::{Fnv, hash_usage_card, shell_signature};

/// 本地命令卡片的指纹（不含宽度）。
pub(crate) fn shell_block_signature(
    source: HistorySource<'_>,
    message: &crate::app::state::ChatMessageView,
    shell: &crate::app::state::UserShellView,
) -> u64 {
    let mut hash = Fnv::new();
    shell_signature(&mut hash, source, message, shell);
    hash.finish()
}

/// 汇报块指纹：身份、状态、计数、耗时与正文长度 + 展开状态。
pub(crate) fn report_block_signature(
    report: &crate::app::state::SubagentReportView,
    expanded: bool,
    more_steps: usize,
) -> u64 {
    let mut hash = Fnv::new();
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
    hash.write_u8(u8::from(expanded));
    hash.write_usize(more_steps);
    hash.finish()
}

/// 消息底部通知的指纹（命中消息通知文案）。
pub(crate) fn notice_block_signature(notice: &super::super::notice::Notice) -> u64 {
    let mut hash = Fnv::new();
    hash.write_u8(match notice.title {
        super::super::notice::NoticeTitle::Failed => 0,
        super::super::notice::NoticeTitle::Interrupted => 1,
    });
    hash.write_str(&notice.reason);
    hash.finish()
}

/// 统计行的指纹。
pub(crate) fn stats_block_signature(line: &str) -> u64 {
    let mut hash = Fnv::new();
    hash.write_str(line);
    hash.finish()
}

/// 助手消息末尾附件引用树的指纹。
pub(crate) fn attachments_block_signature(
    source: HistorySource<'_>,
    message: &crate::app::state::ChatMessageView,
) -> u64 {
    let mut hash = Fnv::new();
    hash.write_str(&message.id);
    hash.write_usize(message.attachments.len());
    for att in &message.attachments {
        hash.write_str(&att.id);
        hash.write_str(att.kind.as_str());
        hash.write_str(&att.label);
        hash.write_str(att.source_path.as_deref().unwrap_or(""));
        match source.chat.image_originals.get(&att.id).map(|o| &o.state) {
            None => hash.write_u8(0),
            Some(crate::app::state::OriginalImageDownloadState::Idle) => hash.write_u8(1),
            Some(crate::app::state::OriginalImageDownloadState::Downloading) => hash.write_u8(2),
            Some(crate::app::state::OriginalImageDownloadState::Downloaded { path }) => {
                hash.write_u8(3);
                hash.write_str(path);
            }
        }
    }
    hash.finish()
}

/// 消息尾部 recap 卡的指纹。
pub(crate) fn recap_block_signature(
    recap: &crate::app::state::lx::MessageRecapView,
    expanded: bool,
) -> u64 {
    let mut hash = Fnv::new();
    hash.write_str(&recap.id);
    hash.write_str(&recap.summary);
    hash.write_str(&recap.next_action);
    hash.write_str(&recap.model_label);
    hash.write_i64(recap.created_at_ms);
    hash.write_u8(u8::from(expanded));
    hash.finish()
}

/// 消息尾部 `/usage` 卡的指纹。
pub(crate) fn usage_block_signature(
    card: &crate::app::state::lx::MessageUsageCardView,
    expanded: bool,
) -> u64 {
    let mut hash = Fnv::new();
    hash_usage_card(&mut hash, card, expanded);
    hash.finish()
}

/// 撤销提示条目的指纹。
pub(crate) fn rewind_block_signature(
    notice: &crate::app::state::RewindNoticeView,
    count: usize,
) -> u64 {
    let mut hash = Fnv::new();
    hash.write_usize(count);
    hash.write_str(&notice.id);
    hash.write_str(&notice.kind);
    hash.write_usize(notice.restored_file_count);
    hash.write_u8(u8::from(notice.files_already_restored));
    hash.finish()
}

/// compact 检查点条目的指纹。
pub(crate) fn compact_block_signature(
    notice: &crate::app::state::CompactNoticeView,
    expanded: bool,
) -> u64 {
    let mut hash = Fnv::new();
    hash.write_str(&notice.id);
    hash.write_str(&notice.model_label);
    hash.write_i64(notice.created_at_ms);
    hash.write_i64(notice.start_sequence);
    hash.write_i64(notice.end_sequence);
    hash.write_str(&notice.summary);
    hash.write_u8(u8::from(notice.active));
    hash.write_u8(u8::from(notice.auto));
    hash.write_u8(u8::from(notice.report));
    hash.write_u8(notice.kind as u8);
    hash.write_str(notice.header_meta.as_deref().unwrap_or(""));
    hash.write_str(notice.detail_meta.as_deref().unwrap_or(""));
    if let Some(anchor) = &notice.trim_anchor {
        hash.write_u8(1);
        hash.write_str(&anchor.batch_id);
        hash.write_str(&anchor.assistant_id);
        hash.write_i64(anchor.before_position);
        hash.write_u64(anchor.ordinal);
        hash.write_str(anchor.left_call_id.as_deref().unwrap_or(""));
    } else {
        hash.write_u8(0);
    }
    hash.write_u8(u8::from(expanded));
    hash.finish()
}

/// 正在执行的 compact 压缩请求指纹。
pub(crate) fn running_compact_block_signature(compact: &crate::app::state::LxCompact) -> u64 {
    let mut hash = Fnv::new();
    hash.write_str(compact.running.as_deref().unwrap_or(""));
    hash.write_u8(u8::from(compact.running_report));
    hash.finish()
}

/// 模型切换提示条目的指纹（覆盖整个合并区间，含 `is_variant_only` 的判定）。
pub(crate) fn model_switch_block_signature(
    slice: &[crate::app::state::ModelSwitchNoticeView],
    expanded: bool,
) -> u64 {
    let mut hash = Fnv::new();
    for notice in slice {
        hash.write_str(&notice.id);
        hash.write_u8(u8::from(notice.after_user_sequence.is_some()));
        hash.write_i64(notice.after_user_sequence.unwrap_or(-1));
        hash.write_str(notice.from_provider.as_deref().unwrap_or(""));
        hash.write_str(notice.from_model.as_deref().unwrap_or(""));
        hash.write_str(&notice.to_provider);
        hash.write_str(&notice.to_model);
        hash.write_str(notice.from_variant.as_deref().unwrap_or(""));
        hash.write_str(notice.from_label.as_deref().unwrap_or(""));
        hash.write_str(&notice.to_label);
        hash.write_str(notice.to_variant.as_deref().unwrap_or(""));
        hash.write_u8(u8::from(notice.is_variant_only()));
        for src in &notice.updated_sources {
            hash.write_str(src);
        }
        hash.write_i64(notice.created_at_ms);
        // 折叠态也渲染提示词预览，正文必须一直参与指纹。
        hash.write_str(&notice.injected_prompt);
    }
    hash.write_usize(slice.len());
    hash.write_u8(u8::from(expanded));
    hash.finish()
}

/// 权限切换提示条目的指纹。
pub(crate) fn permission_switch_block_signature(
    slice: &[crate::app::state::PermissionSwitchNoticeView],
    expanded: bool,
) -> u64 {
    let mut hash = Fnv::new();
    for notice in slice {
        hash.write_str(&notice.id);
        hash.write_str(&notice.from_mode);
        hash.write_str(&notice.to_mode);
        hash.write_i64(notice.created_at_ms);
        hash.write_str(&notice.injected_prompt);
    }
    hash.write_usize(slice.len());
    hash.write_u8(u8::from(expanded));
    hash.finish()
}

/// 工作目录切换提示条目的指纹。
pub(crate) fn cwd_switch_block_signature(
    slice: &[crate::app::state::CwdSwitchNoticeView],
    expanded: bool,
) -> u64 {
    let mut hash = Fnv::new();
    for notice in slice {
        hash.write_str(&notice.id);
        hash.write_str(&notice.from_cwd);
        hash.write_str(&notice.to_cwd);
        hash.write_u8(match notice.source {
            crate::db::chat::CwdSwitchSource::User => 0,
            crate::db::chat::CwdSwitchSource::Tool => 1,
            crate::db::chat::CwdSwitchSource::Move => 2,
        });
        hash.write_i64(notice.created_at_ms);
        hash.write_str(&notice.injected_prompt);
    }
    hash.write_usize(slice.len());
    hash.write_u8(u8::from(expanded));
    hash.finish()
}
/// 持久化 Hook 事件卡片指纹。
pub(crate) fn hook_event_block_signature(
    event: &crate::app::state::HookEventView,
    expanded: bool,
) -> u64 {
    let mut hash = Fnv::new();
    hash.write_str(&event.id);
    hash.write_i64(event.sequence);
    hash.write_str(event.event_name.pascal_name());
    hash.write_str(event.handler_type.as_str());
    hash.write_str(&event.source_label);
    hash.write_str(event.status.as_str());
    hash.write_str(&event.summary_text);
    hash.write_str(&event.executed_content);
    hash.write_str(event.target_summary.as_deref().unwrap_or(""));
    hash.write_str(event.trigger_detail.as_deref().unwrap_or(""));
    hash.write_str(event.status_message.as_deref().unwrap_or(""));
    hash.write_u8(u8::from(event.has_injected_context));
    hash.write_u8(u8::from(event.visible));
    hash.write_u64(event.duration_ms);
    hash.write_u8(u8::from(expanded));
    hash.finish()
}

/// 连续 Hook 合并组卡片指纹。
pub(crate) fn hook_group_block_signature(
    events: &[&crate::app::state::HookEventView],
    expanded_ids: &std::collections::BTreeSet<String>,
) -> u64 {
    let mut hash = Fnv::new();
    hash.write_usize(events.len());
    for event in events {
        hash.write_u64(hook_event_block_signature(
            event,
            expanded_ids.contains(&event.id),
        ));
    }
    hash.finish()
}

/// 挂载在工具卡片上的形态 3 Hook 子树指纹（覆盖每条 Hook 状态/正文与工具 Hook 展开态）。
pub(crate) fn tool_hooks_block_signature(
    events: &[&crate::app::state::HookEventView],
    expanded: bool,
) -> u64 {
    let mut hash = Fnv::new();
    hash.write_u8(u8::from(expanded));
    hash.write_usize(events.len());
    for event in events {
        hash.write_u64(hook_event_block_signature(event, expanded));
    }
    hash.finish()
}

/// 内存中运行中 Hook 条目指纹。
pub(crate) fn live_hooks_block_signature(hooks: &crate::app::state::LxHooksState) -> u64 {
    let mut hash = Fnv::new();
    for run in &hooks.live_runs {
        if !run.is_history_visible() {
            continue;
        }
        hash.write_str(&run.run_id);
        hash.write_str(run.event_name.pascal_name());
        hash.write_str(run.status_message.as_deref().unwrap_or(""));
    }
    hash.finish()
}
