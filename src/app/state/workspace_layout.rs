//! 工作区顶部标签、BSP 窗格树与侧栏 Agent 记录的快照抽取与枚举转换逻辑。

use crate::app::prompt::PromptPageId;
use crate::app::state::lx::{AiWebSite, LxEntry, ai_web_remote_session, is_ai_web_session};
use crate::app::state::{AgentTitleOverride, PaneKind, PaneView, Workspace};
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

pub fn pane_view_to_str(view: PaneView) -> &'static str {
    match view {
        PaneView::Lx => "lx",
        PaneView::Terminal => "terminal",
    }
}

pub fn pane_view_from_str(raw: &str) -> PaneView {
    match raw {
        "terminal" => PaneView::Terminal,
        _ => PaneView::Lx,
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
        AgentKind::Claude => "claude",
        AgentKind::Codex => "codex",
        AgentKind::Gemini => "gemini",
        AgentKind::Antigravity => "antigravity",
        AgentKind::OpenCode => "opencode",
        AgentKind::Cursor => "cursor",
        AgentKind::Pi => "pi",
        AgentKind::Kimi => "kimi",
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
                    view: pane_view_to_str(pane.view).to_string(),
                    kind: pane_kind_to_str(pane.kind).to_string(),
                    lx_entry: lx_entry_to_str(pane.lx.entry).to_string(),
                    ai_web_site: ai_web_site_to_str(pane.lx.ai_web_site).to_string(),
                });

                // 1. 内置 lx-* Agent：仅在存在有效持久 session_id 时记录（跳过临时未绑定占位 ID）。
                if pane.lx.has_active_session()
                    && let Some(session_id) = pane.lx.chat.session_id.as_deref()
                {
                    let is_unsynced_web_temp = is_ai_web_session(session_id)
                        && ai_web_remote_session(session_id).is_none();
                    if !is_unsynced_web_temp {
                        let (title, prompt_item_id, prompt_page_id) =
                            title_parts(pane.lx.chat.agent_title_override.as_ref());
                        let (model_provider, model_id, model_variant) =
                            match pane.lx.chat.selection.as_ref() {
                                Some(sel) => (
                                    Some(sel.provider.clone()),
                                    Some(sel.model.clone()),
                                    sel.variant.clone(),
                                ),
                                None => (None, None, None),
                            };
                        agents.push(PersistedAgent {
                            tab_position,
                            pane_ordinal,
                            slot: PersistedAgentSlot::Lx,
                            lx_entry: Some(lx_entry_to_str(pane.lx.entry).to_string()),
                            ai_web_site: Some(ai_web_site_to_str(pane.lx.ai_web_site).to_string()),
                            lx_session_id: Some(session_id.to_string()),
                            lx_session_title: pane.lx.chat.session_title.clone(),
                            model_provider,
                            model_id,
                            model_variant,
                            terminal_agent_kind: None,
                            terminal_command: None,
                            terminal_agent_exited: false,
                            title,
                            prompt_item_id,
                            prompt_page_id,
                        });
                    }
                }

                // 2. 终端外部 CLI Agent：包括已探测到的前景 Agent、尚在 150ms 延迟队列内的启动命令，
                // 以及已退出但因带标题/Prompt 绑定而保留的条目。
                let terminal_kind = pane
                    .agent
                    .as_ref()
                    .map(|snap| snap.kind)
                    .or_else(|| {
                        pane.pending_launch.as_ref().and_then(|launch| {
                            identify_agent(&launch.command).or_else(|| {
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
                            .then(|| pane.terminal_agent_title.as_ref().map(|(kind, _)| *kind))
                            .flatten()
                    });
                if let Some(kind) = terminal_kind {
                    let exited_retained = pane.agent.is_none()
                        && pane.pending_launch.is_none()
                        && pane.terminal_agent_exited;
                    let command = pane
                        .terminal_agent_command
                        .clone()
                        .filter(|cmd| !cmd.trim().is_empty())
                        .or_else(|| pane.pending_launch.as_ref().map(|l| l.command.clone()))
                        .unwrap_or_else(|| launch_names(kind)[0].to_string());
                    let title_override = pane
                        .terminal_agent_title
                        .as_ref()
                        .filter(|(k, _)| *k == kind)
                        .map(|(_, ov)| ov);
                    let (title, prompt_item_id, prompt_page_id) = title_parts(title_override);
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
                        terminal_command: Some(command),
                        terminal_agent_exited: exited_retained,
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
