//! 工作区顶部标签、BSP 窗格树与侧栏 Agent 记录的快照抽取与枚举转换逻辑。

use crate::app::prompt::PromptPageId;
use crate::app::state::lx::{AiWebSite, LxEntry};
use crate::app::state::{AgentTitleOverride, PaneKind, Workspace};
pub use crate::db::workspace_layout::{
    PersistedAgent, PersistedAgentSlot, PersistedPane, PersistedTab, PersistedTileLayout,
    PersistedTileNode, PersistedWorkspaceLayout,
};
use crate::detect::{ALL_AGENT_KINDS, AgentKind, identify_agent, launch_names};
use crate::tiling::{TileLayoutSnapshot, TileNodeSnapshot};

fn to_persisted_node(node: &TileNodeSnapshot) -> PersistedTileNode {
    match node {
        TileNodeSnapshot::Pane(ordinal) => PersistedTileNode::Pane(*ordinal),
        TileNodeSnapshot::Split {
            horizontal,
            ratio,
            first,
            second,
        } => PersistedTileNode::Split {
            horizontal: *horizontal,
            ratio: *ratio,
            first: Box::new(to_persisted_node(first)),
            second: Box::new(to_persisted_node(second)),
        },
    }
}

fn to_snapshot_node(node: &PersistedTileNode) -> TileNodeSnapshot {
    match node {
        PersistedTileNode::Pane(ordinal) => TileNodeSnapshot::Pane(*ordinal),
        PersistedTileNode::Split {
            horizontal,
            ratio,
            first,
            second,
        } => TileNodeSnapshot::Split {
            horizontal: *horizontal,
            ratio: *ratio,
            first: Box::new(to_snapshot_node(first)),
            second: Box::new(to_snapshot_node(second)),
        },
    }
}

/// 平铺拓扑快照转为 DB 侧持久化记录。
pub fn to_persisted_tile_layout(snapshot: &TileLayoutSnapshot) -> PersistedTileLayout {
    PersistedTileLayout {
        root: to_persisted_node(&snapshot.root),
        focus: snapshot.focus,
        collapsed: snapshot.collapsed,
    }
}

/// DB 侧持久化记录还原为 `tiling` 模块拓扑快照。
pub fn to_tile_layout_snapshot(layout: &PersistedTileLayout) -> TileLayoutSnapshot {
    TileLayoutSnapshot {
        root: to_snapshot_node(&layout.root),
        focus: layout.focus,
        collapsed: layout.collapsed,
    }
}

pub fn pane_kind_to_str(kind: PaneKind) -> &'static str {
    match kind {
        PaneKind::Terminal => "terminal",
        PaneKind::Placeholder => "placeholder",
    }
}

pub fn pane_kind_from_str(raw: &str) -> PaneKind {
    match raw {
        "placeholder" => PaneKind::Placeholder,
        _ => PaneKind::Terminal,
    }
}

pub fn lx_entry_to_str(entry: LxEntry) -> &'static str {
    match entry {
        LxEntry::Native => "native",
        LxEntry::Hybrid => "hybrid",
        LxEntry::Automation => "automation",
        LxEntry::AiWeb => "ai_web",
    }
}

pub fn lx_entry_from_str(raw: &str) -> LxEntry {
    match raw {
        "hybrid" => LxEntry::Hybrid,
        "automation" => LxEntry::Automation,
        "ai_web" => LxEntry::AiWeb,
        _ => LxEntry::Native,
    }
}

pub fn ai_web_site_to_str(site: AiWebSite) -> &'static str {
    match site {
        AiWebSite::Deepseek => "deepseek",
        AiWebSite::Gemini => "gemini",
        AiWebSite::Grok => "grok",
    }
}

pub fn ai_web_site_from_str(raw: &str) -> AiWebSite {
    match raw {
        "gemini" => AiWebSite::Gemini,
        "grok" => AiWebSite::Grok,
        _ => AiWebSite::Deepseek,
    }
}

pub fn agent_kind_to_str(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Lx => "lx",
        AgentKind::OpenCode => "opencode",
        AgentKind::Codex => "codex",
        AgentKind::Claude => "claude",
        AgentKind::Antigravity => "antigravity",
    }
}

pub fn agent_kind_from_str(raw: &str) -> Option<AgentKind> {
    ALL_AGENT_KINDS
        .into_iter()
        .find(|kind| agent_kind_to_str(*kind) == raw)
}

fn title_parts(
    override_opt: Option<&AgentTitleOverride>,
) -> (Option<String>, Option<i64>, Option<i64>) {
    let Some(ov) = override_opt else {
        return (None, None, None);
    };
    let text = (!ov.text.trim().is_empty()).then(|| ov.text.clone());
    let (item_id, page_id) = match ov.prompt {
        Some(ref prompt_ref) => match prompt_ref.page_id {
            PromptPageId::Saved(saved_id) => (Some(prompt_ref.item_id), Some(saved_id)),
            // 临时提示词页仅存内存，重启后无法按 ID 找回，只保留快照文本。
            PromptPageId::Temp(_) => (None, None),
        },
        None => (None, None),
    };
    (text, item_id, page_id)
}

impl Workspace {
    /// 从当前工作区抽取可持久化的标签、窗格拓扑与存活 Agent 快照。
    pub fn to_persisted_layout(&self) -> PersistedWorkspaceLayout {
        let mut tabs = Vec::with_capacity(self.tabs.len());
        let mut agents = Vec::new();
        for (tab_position, tab) in self.tabs.iter().enumerate() {
            let layout = to_persisted_tile_layout(&tab.layout.snapshot());
            let pane_ids = tab.layout.pane_ids();
            let mut panes = Vec::with_capacity(pane_ids.len());
            for (pane_ordinal, pane_id) in pane_ids.into_iter().enumerate() {
                let Some(pane) = tab.pane(pane_id) else {
                    continue;
                };
                panes.push(PersistedPane {
                    pane_ordinal,
                    view: "terminal".to_string(),
                    kind: pane_kind_to_str(pane.kind).to_string(),
                    lx_entry: lx_entry_to_str(pane.lx.entry).to_string(),
                    ai_web_site: ai_web_site_to_str(pane.lx.ai_web_site).to_string(),
                });

                // 终端 CLI Agent：包括已探测到的前景 Agent（含 lx）、尚在 150ms 延迟队列内的启动命令，
                // 以及已退出但因带标题/Prompt 绑定/会话绑定而保留的条目。
                let terminal_kind = pane
                    .agent
                    .as_ref()
                    .map(|snap| snap.kind)
                    .or_else(|| {
                        pane.pending_launch.as_ref().and_then(|launch| {
                            identify_agent(&launch.command)
                                .or_else(|| {
                                    shlex::split(&launch.command)
                                        .and_then(|tokens| tokens.into_iter().next())
                                        .and_then(|token| identify_agent(&token))
                                })
                                .or_else(|| {
                                    launch
                                        .command
                                        .split_whitespace()
                                        .next()
                                        .and_then(identify_agent)
                                })
                        })
                    })
                    .or_else(|| {
                        pane.terminal_agent_exited
                            .then(|| {
                                pane.terminal_agent_title
                                    .as_ref()
                                    .map(|(kind, _)| *kind)
                                    .or_else(|| {
                                        pane.terminal_agent_session.as_ref().map(|(kind, _)| *kind)
                                    })
                                    .or_else(|| {
                                        pane.terminal_agent_worktree.as_ref().map(|(kind, _)| *kind)
                                    })
                            })
                            .flatten()
                    });
                if let Some(kind) = terminal_kind {
                    let exited_retained = pane.agent.is_none()
                        && pane.pending_launch.is_none()
                        && pane.terminal_agent_exited;
                    let terminal_command = if exited_retained {
                        None
                    } else {
                        let raw_command = pane
                            .terminal_agent_command
                            .clone()
                            .filter(|cmd| !cmd.trim().is_empty())
                            .or_else(|| pane.pending_launch.as_ref().map(|l| l.command.clone()))
                            .unwrap_or_else(|| launch_names(kind)[0].to_string());
                        let stripped = crate::agent_session::strip_resume_args(kind, &raw_command);
                        Some(if stripped.is_empty() {
                            launch_names(kind)[0].to_string()
                        } else {
                            stripped
                        })
                    };
                    let title_override = pane
                        .terminal_agent_title
                        .as_ref()
                        .filter(|(k, _)| *k == kind)
                        .map(|(_, ov)| ov);
                    let (title, prompt_item_id, prompt_page_id) = title_parts(title_override);
                    let session_binding = pane.bound_session(kind);
                    let terminal_session_id =
                        session_binding.map(|binding| binding.session_id.clone());
                    let terminal_session_title =
                        session_binding.and_then(|binding| binding.title.clone());
                    let worktree_binding = pane.bound_worktree(kind);
                    let worktree_path =
                        worktree_binding.map(|b| b.path.to_string_lossy().into_owned());
                    let worktree_branch = worktree_binding.and_then(|b| b.branch.clone());
                    let worktree_manual = worktree_binding.is_some_and(|b| b.manual);
                    agents.push(PersistedAgent {
                        tab_position,
                        pane_ordinal,
                        slot: PersistedAgentSlot::Terminal,
                        lx_entry: None,
                        ai_web_site: None,
                        lx_session_id: None,
                        lx_session_title: None,
                        model_provider: None,
                        model_id: None,
                        model_variant: None,
                        terminal_agent_kind: Some(agent_kind_to_str(kind).to_string()),
                        terminal_command,
                        terminal_agent_exited: exited_retained,
                        terminal_session_id,
                        terminal_session_title,
                        worktree_path,
                        worktree_branch,
                        worktree_manual,
                        title,
                        prompt_item_id,
                        prompt_page_id,
                    });
                }
            }
            tabs.push(PersistedTab {
                position: tab_position,
                name: tab.name.clone(),
                layout,
                panes,
            });
        }
        PersistedWorkspaceLayout {
            active_tab: self.active_tab.min(self.tabs.len().saturating_sub(1)),
            tabs,
            agents,
        }
    }
}

#[cfg(test)]
mod tests;
