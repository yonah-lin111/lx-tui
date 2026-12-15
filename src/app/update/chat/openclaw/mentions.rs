//! OpenClaw 提及目录同步（Skills / MCP）与附件路径提取/出站重写。

use std::path::{Path, PathBuf};

use crate::app::markdown::{ReferKind, parse_references};
use crate::app::state::{AppState, LxEntry};
use crate::tiling::PaneId;

use super::{resolved_agent_id, resolved_gateway_id};

pub(super) fn reference_root_for_pane(state: &AppState, pane: PaneId) -> PathBuf {
    state
        .pane_anywhere(pane)
        .and_then(|p| p.cwd.clone())
        .or_else(|| state.workspace_cwd_for_pane(pane))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 从输入草稿提取 `@[refer-*](path)` 与有效的 `@相对路径` 引用，去重后返回绝对路径列表。
pub fn extract_openclaw_attachment_paths(root: &Path, draft: &str) -> Vec<PathBuf> {
    let masked = crate::app::paste::mask_pasted_text(draft);
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut push_unique = |candidate: PathBuf| {
        if !paths.iter().any(|existing| existing == &candidate) {
            paths.push(candidate);
        }
    };

    for reference in parse_references(&masked) {
        if matches!(
            reference.kind,
            ReferKind::Image | ReferKind::File | ReferKind::Folder
        ) {
            let resolved = resolve_attachment_path(root, &reference.path);
            push_unique(resolved);
        }
    }

    for (raw_path, _) in crate::app::markdown::extract_mention_paths(&masked) {
        let trimmed = raw_path.trim_end_matches('/');
        if trimmed.is_empty() {
            continue;
        }
        let resolved = resolve_attachment_path(root, trimmed);
        if resolved.exists() {
            push_unique(resolved);
        }
    }

    paths
}

fn resolve_attachment_path(root: &Path, raw: &str) -> PathBuf {
    let path = Path::new(raw);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

/// 将指定主机与 Agent 的 OpenClaw 运行态目录（Skills / MCP）同步到 `Automation` 窗格的隔离 `@` 槽位；
/// 非 `Automation` 入口时立即关闭隔离模式，保证原生槽位零污染。
pub fn sync_openclaw_mention_for_pane(state: &mut AppState, pane: PaneId) {
    let Some(target) = state.pane_anywhere(pane) else {
        return;
    };
    if target.lx.entry != LxEntry::Automation {
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.set_openclaw_mention_active(false);
        }
        return;
    }

    let gateway_id = resolved_gateway_id(state, &target.lx);
    let agent_id = resolved_agent_id(state, &target.lx);
    let skills: Vec<crate::skills::SkillEntry> = state
        .openclaw
        .skills_for_agent(&gateway_id, &agent_id)
        .iter()
        .map(|skill| crate::skills::SkillEntry {
            name: skill.name.clone(),
            description: skill.description.clone(),
            path: PathBuf::from(
                skill
                    .file_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .unwrap_or(skill.name.as_str()),
            ),
            scope: crate::skills::SkillScope::User,
            source: crate::skills::SkillSource::Lx,
            enabled: skill.eligible && !skill.disabled,
            shadowed_by: None,
        })
        .collect();
    let mcp_servers: Vec<crate::app::prompt::McpMentionEntry> = state
        .openclaw
        .mcp_servers_for_agent(&gateway_id, &agent_id)
        .into_iter()
        .map(|server| crate::app::prompt::McpMentionEntry::new(server.name, server.detail))
        .collect();

    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.set_openclaw_mention_active(true);
        target.lx.set_openclaw_mention_catalog(skills, mcp_servers);
    }
}

/// 将发送给 OpenClaw Gateway 的 `@[refer-skill|mcp](...)` 标记翻译为模型可读文本；
/// `@[refer-file|image|folder](...)` 与其余本地芯片保持原样。
pub(crate) fn rewrite_openclaw_outgoing_mentions(
    raw: &str,
    skills: &[crate::openclaw::OpenClawSkillInfo],
) -> String {
    let refs = parse_references(raw);
    if refs.is_empty() {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut cursor = 0usize;
    for reference in refs {
        let replacement = match reference.kind {
            ReferKind::Skill => Some(format_openclaw_skill_mention(&reference.path, skills)),
            ReferKind::Mcp => Some(format!("MCP server \"{}\"", reference.path)),
            ReferKind::File
            | ReferKind::Image
            | ReferKind::Folder
            | ReferKind::Subagent
            | ReferKind::External
            | ReferKind::Remote => None,
        };
        if let Some(repl) = replacement {
            out.push_str(&raw[cursor..reference.range.start]);
            out.push_str(&repl);
            cursor = reference.range.end;
        }
    }
    out.push_str(&raw[cursor..]);
    out
}

fn format_openclaw_skill_mention(
    target: &str,
    skills: &[crate::openclaw::OpenClawSkillInfo],
) -> String {
    let matched_name = skills
        .iter()
        .find(|skill| skill.file_path.as_deref() == Some(target))
        .map(|skill| skill.name.as_str());
    let derived_name;
    let name = if let Some(found) = matched_name {
        found
    } else {
        let path = Path::new(target);
        let from_dir = path
            .file_name()
            .is_some_and(|file| file.to_string_lossy().eq_ignore_ascii_case("SKILL.md"))
            .then(|| path.parent().and_then(Path::file_name))
            .flatten()
            .and_then(|s| s.to_str());
        let from_stem = path.file_stem().and_then(|s| s.to_str());
        derived_name = from_dir.or(from_stem).unwrap_or(target).to_string();
        derived_name.as_str()
    };
    let has_path_sep = target.contains('/') || target.contains('\\');
    if !has_path_sep && target == name {
        format!("skill \"{name}\"")
    } else {
        format!("skill \"{name}\" ({target})")
    }
}
