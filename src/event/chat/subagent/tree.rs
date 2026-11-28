//! 子 agent 树快照查询、路径寻址、整树并发计数与排队状态聚合。

use std::path::Path;

use super::*;
use crate::db::Database;
use crate::db::chat::{SubagentQueueState, SubagentRecord};

/// 根会话树快照：根会话、调用者深度/路径与整树子 agent 记录。
pub(super) struct SubagentTree {
    /// 根会话 external id。
    pub root_session: String,
    /// 调用者（发起控制工具的会话）所处深度；根为 0。
    pub caller_depth: usize,
    /// 调用者的规范路径；根为 `/root`。
    pub caller_path: String,
    /// 整棵树的子 agent 记录（按创建时间升序）。
    pub records: Vec<SubagentRecord>,
}

/// 读取根会话树快照；旧库或空树时回退到当前会话的直接子 agent 列表。
pub(super) fn load_subagent_tree(
    database: &Database,
    workspace: &Path,
    session: &str,
) -> SubagentTree {
    let (root_session, caller_depth, caller_path) = database
        .resolve_session_tree_root(workspace, session)
        .unwrap_or_else(|_| {
            (
                session.to_string(),
                0,
                crate::chat::agent::ROOT_AGENT_PATH.to_string(),
            )
        });
    let records = database
        .list_subagent_tree(workspace, &root_session)
        .or_else(|_| database.list_subagents(workspace, session))
        .unwrap_or_default();
    SubagentTree {
        root_session,
        caller_depth,
        caller_path,
        records,
    }
}

/// 三合一寻址（`agent_id` / `nickname` / 绝对或相对 `agent_path`）在整棵树内解析目标。
pub(super) fn resolve_tree_target<'a>(
    tree: &'a SubagentTree,
    target: &str,
) -> Option<&'a SubagentRecord> {
    tree.records.iter().find(|record| {
        crate::chat::agent::matches_agent_target(
            &record.agent_id,
            record.nickname.as_deref(),
            Some(&record.agent_path),
            &tree.caller_path,
            target,
        )
    })
}

/// 目标自身与其所有后代路径（按树的记录集合展开）。
pub(super) fn subtree_paths(records: &[SubagentRecord], target_path: &str) -> Vec<String> {
    let prefix = format!(
        "{}/",
        target_path.trim_end_matches('/').to_ascii_lowercase()
    );
    let mut paths = vec![target_path.to_string()];
    for record in records {
        let candidate = record.agent_path.to_ascii_lowercase();
        if candidate != target_path.to_ascii_lowercase() && candidate.starts_with(&prefix) {
            paths.push(record.agent_path.clone());
        }
    }
    paths
}

/// 整棵根会话树中正在运行的子 agent 数量。
pub(super) fn running_in_tree(streams: &ChatStreams, root_session: &str) -> usize {
    streams
        .subagents
        .values()
        .filter(|handle| handle.root_session == root_session && handle.status == STATUS_RUNNING)
        .count()
}

/// 整树排队状态：按每个子 agent 的真实父会话分别读取后合并（孙 agent 的队列也可见）。
pub(super) fn tree_queue_states(
    database: &Database,
    workspace: &Path,
    tree: &SubagentTree,
) -> std::collections::HashMap<String, SubagentQueueState> {
    let mut parents: Vec<&str> = vec![tree.root_session.as_str()];
    for record in &tree.records {
        let parent = record.parent_session_id.as_str();
        if !parents.contains(&parent) {
            parents.push(parent);
        }
    }
    let mut states = std::collections::HashMap::new();
    for parent in parents {
        for (agent_id, state) in database
            .subagent_queue_states(workspace, parent)
            .unwrap_or_default()
        {
            states.insert(agent_id, state);
        }
    }
    states
}
