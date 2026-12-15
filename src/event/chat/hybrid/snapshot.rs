//! Hybrid 外部 Agent 引用注入与运行态上下文摘要（全英文，仅注入模型上下文）。
//!
//! 职责：
//! - 从用户草稿解析 `@[refer-external](...)` 生成 `<external_agent_reference>` 英文提示块；
//! - 生成 `<external_agents>` 摘要注入 `<turn_context>`，让主 `lx` 知道会话内已有外部实例。

use std::collections::HashSet;
use std::path::Path;

use crate::app::markdown::{ReferKind, parse_references};
use crate::app::state::ExternalAgentRunView;
use crate::chat::hybrid::{ExternalAgentCatalogEntry, ExternalAgentStatus};
use crate::db::Database;

use super::super::ChatStreams;

/// 单轮最多注入的 `<external_agent_reference>` 块数。
const MAX_EXTERNAL_REFERENCE_BLOCKS: usize = 8;
/// 单行化字段最大字符数。
const MAX_REFERENCE_FIELD_CHARS: usize = 600;
/// `latest_report` 最大字符数。
const MAX_REFERENCE_REPORT_CHARS: usize = 2_400;
/// `<external_agents>` 快照最多条目数。
const MAX_SNAPSHOT_EXTERNALS: usize = 8;
/// `<external_agents>` 快照总字节上限。
const MAX_SNAPSHOT_EXTERNAL_BYTES: usize = 1024;

struct ExternalSnapshotRow {
    agent_id: String,
    provider: String,
    status: String,
    cwd: String,
    title: String,
    created_at_ms: i64,
}

/// 解析草稿中的 `@[refer-external](...)` 引用，生成英文 `<external_agent_reference>` 引导块。
pub(crate) fn external_reference_blocks(
    draft_text: &str,
    catalog: &[ExternalAgentCatalogEntry],
    runs: &[ExternalAgentRunView],
) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut seen_raw = HashSet::new();
    let mut seen_agents = HashSet::new();
    let masked = crate::app::paste::mask_pasted_text(draft_text);

    for reference in parse_references(&masked) {
        if blocks.len() >= MAX_EXTERNAL_REFERENCE_BLOCKS {
            break;
        }
        if reference.kind != ReferKind::External {
            continue;
        }
        let raw_target = reference.path.trim();
        if raw_target.is_empty() || !seen_raw.insert(raw_target.to_ascii_lowercase()) {
            continue;
        }

        let (head, tail) = match raw_target.split_once(':') {
            Some((head, tail)) => (head.trim(), Some(tail.trim())),
            None => (raw_target, None),
        };

        // `provider:model` 或裸供应商 ID：按 provider 引导 `spawn`，模型写入引用。
        if let Some(entry) = catalog
            .iter()
            .find(|entry| entry.id.eq_ignore_ascii_case(head))
        {
            blocks.push(provider_reference_block(raw_target, entry, tail));
            continue;
        }

        if let Some(run) = find_mentioned_run(runs, head) {
            if seen_agents.insert(run.agent_id.to_ascii_lowercase()) {
                blocks.push(instance_reference_block(raw_target, run));
            }
            continue;
        }

        if let Some(run) = find_mentioned_run(runs, raw_target)
            && seen_agents.insert(run.agent_id.to_ascii_lowercase())
        {
            blocks.push(instance_reference_block(raw_target, run));
            continue;
        }
        // 兼容旧的 `<unknown_instance>:<provider>`：实例已不存在时仍按 provider 引导。
        if let Some(provider) = tail
            && let Some(entry) = catalog
                .iter()
                .find(|entry| entry.id.eq_ignore_ascii_case(provider))
        {
            blocks.push(provider_reference_block(raw_target, entry, None));
        }
    }

    blocks
}

/// 生成当前会话已知外部 ACP 实例的精简英文 `<external_agents>` 上下文摘要（额外保留最近 1 条 `cancelled` 终态）。
pub(crate) fn known_external_lines(
    streams: &ChatStreams,
    database: Option<&Database>,
    workspace: Option<&Path>,
    session_id: &str,
) -> Option<String> {
    let mut entries = Vec::new();
    let mut cancelled_candidates: Vec<(bool, ExternalSnapshotRow)> = Vec::new();
    let mut seen_ids = HashSet::new();

    for handle in streams.hybrid.runs.values() {
        if handle.parent_session != session_id {
            continue;
        }
        seen_ids.insert(handle.agent_id.clone());
        let row = ExternalSnapshotRow {
            agent_id: handle.agent_id.clone(),
            provider: handle.provider.clone(),
            status: handle.status.as_str().to_string(),
            cwd: handle.cwd.clone(),
            title: handle.title.clone(),
            created_at_ms: handle.started_at_ms,
        };
        if handle.status == ExternalAgentStatus::Cancelled {
            let user_stopped = streams.hybrid.user_stopped.contains(&handle.agent_id);
            cancelled_candidates.push((user_stopped, row));
        } else {
            entries.push(row);
        }
    }

    if let (Some(db), Some(ws)) = (database, workspace)
        && let Ok(records) = db.list_external_runs(ws, session_id)
    {
        for record in records {
            if seen_ids.contains(&record.agent_id) {
                continue;
            }
            seen_ids.insert(record.agent_id.clone());
            let is_cancelled =
                ExternalAgentStatus::parse(&record.status) == Some(ExternalAgentStatus::Cancelled);
            let user_stopped = streams.hybrid.user_stopped.contains(&record.agent_id);
            let status = if is_cancelled {
                "cancelled".to_string()
            } else if user_stopped {
                "stopped".to_string()
            } else {
                super::wait::normalized_db_fallback_status(streams, &record)
            };
            let row = ExternalSnapshotRow {
                agent_id: record.agent_id,
                provider: record.provider,
                status,
                cwd: record.cwd,
                title: record.title,
                created_at_ms: record.created_at_ms,
            };
            if is_cancelled {
                cancelled_candidates.push((user_stopped, row));
            } else {
                entries.push(row);
            }
        }
    }

    if let Some((_, latest_cancelled)) = cancelled_candidates
        .into_iter()
        .max_by_key(|(user_stopped, row)| (*user_stopped, row.created_at_ms))
    {
        entries.push(latest_cancelled);
    }

    if entries.is_empty() {
        return None;
    }

    entries.sort_by(|left, right| {
        status_priority(&left.status)
            .cmp(&status_priority(&right.status))
            .then(right.created_at_ms.cmp(&left.created_at_ms))
    });

    let header = "<external_agents>";
    let footer = "</external_agents>";
    let mut bytes = header.len() + footer.len() + 2;
    let mut lines = vec![header.to_string()];

    for entry in entries.into_iter().take(MAX_SNAPSHOT_EXTERNALS) {
        let title = first_line(&entry.title);
        let is_cancelled =
            ExternalAgentStatus::parse(&entry.status) == Some(ExternalAgentStatus::Cancelled);
        let stopped_part = if streams.hybrid.user_stopped.contains(&entry.agent_id) {
            " stopped_by_user=true"
        } else {
            ""
        };
        let note_part = if is_cancelled {
            " note=\"closed; do not resume or send input unless the user asks\""
        } else {
            ""
        };
        let line = if title.is_empty() {
            format!(
                "- id={} provider={} status={}{}{} cwd={}",
                entry.agent_id, entry.provider, entry.status, stopped_part, note_part, entry.cwd
            )
        } else {
            format!(
                "- id={} provider={} status={}{}{} cwd={} · {}",
                entry.agent_id,
                entry.provider,
                entry.status,
                stopped_part,
                note_part,
                entry.cwd,
                title
            )
        };
        let extra = line.len() + 1;
        if bytes.saturating_add(extra) > MAX_SNAPSHOT_EXTERNAL_BYTES {
            continue;
        }
        bytes = bytes.saturating_add(extra);
        lines.push(line);
    }

    if lines.len() == 1 {
        return None;
    }
    lines.push(footer.to_string());
    Some(lines.join("\n"))
}

fn find_mentioned_run<'a>(
    runs: &'a [ExternalAgentRunView],
    key: &str,
) -> Option<&'a ExternalAgentRunView> {
    if key.is_empty() {
        return None;
    }
    runs.iter()
        .find(|run| run.is_active() && run.agent_id.eq_ignore_ascii_case(key))
        .or_else(|| {
            runs.iter()
                .rev()
                .find(|run| !run.is_active() && run.agent_id.eq_ignore_ascii_case(key))
        })
        .or_else(|| {
            let mut prefix_matches = runs.iter().filter(|run| run.agent_id.starts_with(key));
            let first = prefix_matches.next()?;
            prefix_matches.next().is_none().then_some(first)
        })
}

fn provider_reference_block(
    raw_target: &str,
    entry: &ExternalAgentCatalogEntry,
    model: Option<&str>,
) -> String {
    let provider_id = sanitize_scalar(&entry.id);
    let display_name = sanitize_scalar(&entry.display_name);
    let description = sanitize_scalar(&entry.description);
    let model = model.map(sanitize_scalar).filter(|value| !value.is_empty());
    let guidance = if entry.installed {
        let model_hint = model
            .as_deref()
            .map(|model| format!(", `model=\"{model}\"`"))
            .unwrap_or_default();
        format!(
            "The user explicitly referenced the `{provider_id}` external coding agent. \
             Delegate the requested task by calling `hybrid_agent` with `action=\"spawn\"`, \
             `agent=\"{provider_id}\"`, a concise `title`, and `task`{model_hint}, then call \
             `hybrid_agent(action=\"wait\")` to collect its result."
        )
    } else {
        format!(
            "The user referenced the `{provider_id}` external coding agent (`{display_name}`), \
             which is currently not installed in PATH. Inform the user clearly that `{display_name}` \
             (`{provider_id}`) is unavailable in PATH instead of claiming it ran."
        )
    };
    format!(
        "<external_agent_reference>\n\
         kind: provider\n\
         reference: @[refer-external]({})\n\
         provider: {provider_id}\n\
         display_name: {display_name}\n\
         installed: {}\n\
         model: {}\n\
         description: {description}\n\
         guidance: {guidance}\n\
         </external_agent_reference>",
        sanitize_scalar(raw_target),
        entry.installed,
        model.as_deref().unwrap_or("default"),
    )
}

fn instance_reference_block(raw_target: &str, run: &ExternalAgentRunView) -> String {
    let agent_id = sanitize_scalar(&run.agent_id);
    let provider = sanitize_scalar(&run.provider);
    let kind = if run.is_active() {
        "active_instance"
    } else {
        "inactive_instance"
    };
    let mut block = format!(
        "<external_agent_reference>\n\
         kind: {kind}\n\
         reference: @[refer-external]({})\n\
         agent_id: {agent_id}\n\
         provider: {provider}\n\
         status: {}\n\
         cwd: {}\n\
         title: {}",
        sanitize_scalar(raw_target),
        run.status.as_str(),
        sanitize_scalar(&run.cwd),
        sanitize_scalar(&run.title),
    );
    if let Some(report) = run.last_report.as_deref().and_then(sanitize_report) {
        block.push_str(&format!("\nlatest_report: {report}"));
    }
    let guidance = match run.status {
        ExternalAgentStatus::Running => format!(
            "The user explicitly referenced this running external agent instance (`{agent_id}`). \
             Prefer checking or waiting for completion via `hybrid_agent(action=\"wait\", \
             targets=[\"{agent_id}\"])` rather than spawning a duplicate instance."
        ),
        ExternalAgentStatus::Idle => format!(
            "The user explicitly referenced this active idle external agent instance (`{agent_id}`). \
             Prefer sending follow-up instructions via `hybrid_agent(action=\"send\", \
             target=\"{agent_id}\", message=...)` followed by `hybrid_agent(action=\"wait\", \
             targets=[\"{agent_id}\"])` rather than spawning a duplicate instance."
        ),
        _ => format!(
            "The user explicitly referenced this inactive external agent instance (`{agent_id}`). \
             If follow-up work is needed, reattach it first via `hybrid_agent(action=\"resume\", \
             target=\"{agent_id}\")` before `action=\"send\"` (or answer from `latest_report` / \
             `hybrid_agent(action=\"list\")`)."
        ),
    };
    block.push_str(&format!(
        "\nguidance: {guidance}\n</external_agent_reference>"
    ));
    block
}

fn status_priority(status: &str) -> u8 {
    if status.trim() == "stopped" {
        return 2;
    }
    match ExternalAgentStatus::parse(status) {
        Some(ExternalAgentStatus::Running) => 0,
        Some(ExternalAgentStatus::Idle) => 1,
        Some(ExternalAgentStatus::Interrupted) => 2,
        Some(ExternalAgentStatus::Failed) => 3,
        Some(ExternalAgentStatus::Completed) => 4,
        Some(ExternalAgentStatus::Cancelled) => u8::MAX,
        None => 5,
    }
}

fn first_line(text: &str) -> String {
    text.lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(120)
        .collect()
}

fn escape_close_tags(text: &str) -> String {
    const NEEDLE: &str = "</external_agent_reference";
    let lowered = text.to_ascii_lowercase();
    let mut escaped = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(offset) = lowered[cursor..].find(NEEDLE) {
        let start = cursor + offset;
        escaped.push_str(&text[cursor..start]);
        escaped.push_str("<\\/external_agent_reference");
        cursor = start + NEEDLE.len();
    }
    escaped.push_str(&text[cursor..]);
    escaped
}

fn sanitize_single_line(text: &str, limit: usize) -> Option<String> {
    let single = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.is_empty() {
        return None;
    }
    let cleaned: String = single.chars().filter(|ch| !ch.is_control()).collect();
    let escaped = escape_close_tags(&cleaned);
    if escaped.chars().count() <= limit {
        return Some(escaped);
    }
    let mut clipped: String = escaped.chars().take(limit).collect();
    clipped.push_str(" ...[truncated]");
    Some(clipped)
}

fn sanitize_scalar(text: &str) -> String {
    sanitize_single_line(text, MAX_REFERENCE_FIELD_CHARS).unwrap_or_default()
}

fn sanitize_report(text: &str) -> Option<String> {
    sanitize_single_line(text, MAX_REFERENCE_REPORT_CHARS)
}
