//! Remote 工作区 `@` 远端目录上下文同步与扫描结果路由（支持右栏 Pin 语义）。

use crate::app::markdown::MentionEntry;
use crate::app::prompt::{RemoteMentionContext, RemoteMentionStatus};
use crate::app::state::AppState;
use crate::tiling::PaneId;

/// 定位 `state.prompt_owner()` 下用于执行远端 `@` 扫描的已连接窗格：
/// 优先取当前激活 Tab 的焦点窗格（若已连且主机匹配工作区），否则回退同工作区任意主机匹配的已连接窗格。
///
/// 严格遵循工作区归属隔离（D8）：本地工作区即便某个窗格临时连了 `Remote terminal`，
/// 也不作为 Prompt `@` 的远端扫描源（恒返回 `None`）；Remote 工作区中临时切连到其他主机的窗格
/// 同样被排除，避免跨主机污染与 OS 错配。
pub fn resolve_remote_mention_pane(state: &AppState) -> Option<PaneId> {
    let workspace = state.prompt_owner();
    let ws_remote = workspace.remote.as_ref()?;
    let matches_host_connected = |pane: &crate::app::state::Pane| {
        pane.remote.as_ref().is_some_and(|r| {
            r.host_id == ws_remote.host_id
                && r.status == crate::app::state::PaneRemoteStatus::Connected
        })
    };
    let active_tab = workspace.tabs.get(workspace.active_tab);
    if let Some(tab) = active_tab {
        let focus = tab.layout.focus();
        if tab.pane(focus).is_some_and(matches_host_connected) {
            return Some(focus);
        }
    }
    workspace.tabs.iter().find_map(|tab| {
        tab.layout
            .pane_ids()
            .into_iter()
            .find(|id| tab.pane(*id).is_some_and(matches_host_connected))
    })
}

/// 计算 `state.prompt_owner()` 的远端 `@` 上下文；本地工作区返回 `None`。
pub(crate) fn resolve_remote_mention_context(state: &AppState) -> Option<RemoteMentionContext> {
    let workspace = state.prompt_owner();
    let ws_remote = workspace.remote.as_ref()?;
    let Some(host) = state.remote_config.host(&ws_remote.host_id) else {
        return Some(RemoteMentionContext {
            host_id: ws_remote.host_id.clone(),
            os: None,
            status: RemoteMentionStatus::HostUnavailable,
            cwd: None,
        });
    };

    if let Some(pane_id) = resolve_remote_mention_pane(state) {
        let cwd = workspace
            .tabs
            .iter()
            .find_map(|tab| tab.pane(pane_id))
            .and_then(|pane| pane.remote.as_ref())
            .and_then(|remote| remote.remote_cwd.clone());
        return Some(RemoteMentionContext {
            host_id: host.id.clone(),
            os: host.os,
            status: RemoteMentionStatus::Connected,
            cwd,
        });
    }

    let any_connecting = workspace.tabs.iter().any(|tab| {
        tab.layout
            .pane_ids()
            .into_iter()
            .filter_map(|id| tab.pane(id))
            .any(|pane| {
                pane.remote.as_ref().is_some_and(|r| {
                    r.host_id == ws_remote.host_id
                        && matches!(
                            r.status,
                            crate::app::state::PaneRemoteStatus::Connecting { .. }
                        )
                })
            })
    });
    let status = if any_connecting {
        RemoteMentionStatus::Connecting
    } else {
        RemoteMentionStatus::Disconnected
    };
    Some(RemoteMentionContext {
        host_id: host.id.clone(),
        os: host.os,
        status,
        cwd: None,
    })
}

/// 将 `prompt_owner()` 的远端上下文同步进 `state.prompt`。
pub(crate) fn sync_remote_mention_context(state: &mut AppState) -> bool {
    let Some(ctx) = resolve_remote_mention_context(state) else {
        return false;
    };
    state.prompt.set_mention_root(None);
    let _ = state.prompt.set_worktree_repo(None);
    state.prompt.set_remote_mention_context(Some(ctx));
    true
}

/// 写入远端 `@` 扫描结果；按编辑器标识路由到显示中或挂起的草稿，工作区已关则丢弃。
pub fn apply_remote_mention_entries(
    state: &mut AppState,
    prompt: PaneId,
    generation: u64,
    mount_prefix: &str,
    resolved_root: Option<String>,
    truncated: bool,
    result: Result<Vec<MentionEntry>, String>,
) {
    if state.prompt.id() == prompt {
        state.prompt.apply_remote_mention_entries(
            generation,
            mount_prefix,
            resolved_root,
            truncated,
            result,
        );
        return;
    }
    for workspace in &mut state.workspaces {
        if let Some(draft) = workspace.prompt.as_mut()
            && draft.editor.id() == prompt
        {
            draft.editor.apply_remote_mention_entries(
                generation,
                mount_prefix,
                resolved_root,
                truncated,
                result,
            );
            return;
        }
    }
}

#[cfg(test)]
mod tests;
