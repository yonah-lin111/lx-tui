//! `/cd` 二级目录选择面板的构建、编辑同步与确认切换逻辑。

use std::path::Path;

use crate::app::effects::Effect;
use crate::app::state::lx::slash::{CdDiscoveryOutcome, SlashCommand};
use crate::app::state::{AppState, CdPanel, InputHintLevel, PaneView, SlashPanel};
use crate::tiling::PaneId;
use crate::ui::text;

use super::session::show_lx_hint;
use super::slash::{is_cd_session_busy, try_submit_cd_command};

/// 解析触发 `/cd` 二级面板的输入：必须为单行且命令词（`/cd`、`/dir`、`/cwd`）后紧跟至少一个空白字符。
///
/// 与 `parse_cd_command` 的差异：裸 `/cd`（未输入空格）返回 `None`，使输入 `/cd` 期间继续留在
/// `SlashPanel::Commands` 候选面板，且从 `/cd ` 退格删掉空格时能无缝退回 `Commands`。
fn parse_cd_panel_query(input: &str) -> Option<&str> {
    let trimmed = input.trim_start_matches([' ', '\t']);
    if trimmed.contains('\n') || trimmed.contains('\r') {
        return None;
    }
    let line = trimmed.strip_prefix('/')?;
    for keyword in
        std::iter::once(SlashCommand::Cd.name()).chain(SlashCommand::Cd.aliases().iter().copied())
    {
        if let Some(rest) = line.strip_prefix(keyword)
            && rest.starts_with(char::is_whitespace)
        {
            return Some(rest.trim());
        }
    }
    None
}

/// 为指定窗格构造最新的 `/cd` 二级面板快照（纯内存，无磁盘 IO）。
pub(super) fn build_cd_panel(state: &AppState, pane: PaneId, query: &str) -> Option<CdPanel> {
    let target = state.pane_anywhere(pane)?;
    if target.view != PaneView::Lx || target.lx.shell_mode() || !target.lx.entry.uses_local_chat() {
        return None;
    }
    let startup_cwd = state.cd_project_cwd_for_pane(pane);
    let current_cwd = state
        .session_cwd_for_pane(pane)
        .or_else(|| startup_cwd.clone());
    let history = target.lx.cwd_switch.visited_history_newest_first();
    let arrivals = target.lx.cwd_switch.last_arrival_sources();
    let discovery = target
        .lx
        .cwd_switch
        .cd_discovery_cache
        .as_ref()
        .filter(|snap| {
            startup_cwd
                .as_deref()
                .is_some_and(|start| crate::chat::tools::cwd::paths_same(&snap.startup_cwd, start))
        });
    let mut panel = CdPanel::build(
        startup_cwd.as_deref(),
        current_cwd.as_deref(),
        &history,
        &arrivals,
        discovery,
    );
    panel.set_query(query);
    Some(panel)
}

/// 发起一次 `/cd` 面板后台工作树探测（打开面板时调用一次，查询词变化时不重复发起）。
fn queue_cd_worktree_discovery(state: &mut AppState, pane: PaneId) {
    let Some(startup_cwd) = state.cd_project_cwd_for_pane(pane) else {
        return;
    };
    let Some((session_id, history_paths, generation)) =
        state.pane_mut_anywhere(pane).map(|target| {
            let generation = target.lx.cwd_switch.bump_cd_panel_generation();
            (
                target.lx.chat.session_id.clone(),
                target.lx.cwd_switch.visited_history_newest_first(),
                generation,
            )
        })
    else {
        return;
    };
    state.effects.push(Effect::DiscoverCdWorktrees {
        pane,
        session_id,
        startup_cwd,
        history_paths,
        generation,
    });
}

/// 选中 `/cd` 命令时打开二级目录面板，并同步把输入框设为 `/cd `。
pub(super) fn open_cd_panel(state: &mut AppState, pane: PaneId) -> bool {
    let Some(panel) = build_cd_panel(state, pane, "") else {
        return false;
    };
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if target.lx.input != "/cd " {
        target.lx.replace_input("/cd ");
    } else {
        target.lx.cursor = "/cd ".len();
        target.lx.clear_text_selection();
    }
    target.lx.slash = Some(SlashPanel::Cd(Box::new(panel)));
    queue_cd_worktree_discovery(state, pane);
    true
}

/// 编辑输入框后同步 `/cd` 二级面板：
/// - 若面板已是 `SlashPanel::Cd`：输入框仍满足 `/cd <...>`（含尾随空格）则更新过滤词；
///   否则关闭面板，返回 `false` 交给 `refresh_slash_panel` 决定是否切回 `Commands`；
/// - 若面板尚未打开或为 `Commands`：输入框满足 `/cd ` / `/dir ` / `/cwd ` 时自动打开 `SlashPanel::Cd`。
pub(super) fn sync_cd_panel_after_edit(state: &mut AppState, pane: PaneId) -> bool {
    let info = state.pane_anywhere(pane).map(|target| {
        (
            matches!(target.lx.slash, Some(SlashPanel::Cd(_))),
            matches!(target.lx.slash, None | Some(SlashPanel::Commands { .. })),
            target.lx.input.clone(),
        )
    });
    let Some((is_cd_open, can_auto_open, input)) = info else {
        return false;
    };
    let parsed_arg = parse_cd_panel_query(&input).map(str::to_string);
    if is_cd_open {
        if let Some(arg) = parsed_arg {
            if let Some(target) = state.pane_mut_anywhere(pane)
                && let Some(SlashPanel::Cd(panel)) = target.lx.slash.as_mut()
            {
                panel.set_query(&arg);
            }
            return true;
        }
        // 用户删掉了 `/cd ` 的空格或清空了输入：关闭 Cd 面板并递增代次作废在途探测。
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.slash = None;
            target.lx.cwd_switch.bump_cd_panel_generation();
        }
        return false;
    }
    if can_auto_open
        && let Some(arg) = parsed_arg
        && let Some(panel) = build_cd_panel(state, pane, &arg)
        && let Some(target) = state.pane_mut_anywhere(pane)
    {
        target.lx.slash = Some(SlashPanel::Cd(Box::new(panel)));
        queue_cd_worktree_discovery(state, pane);
        return true;
    }
    false
}

/// 当会话工作目录或切换历史更新时（如另一窗格切目录、Agent 调用 `change_directory` 或 `/rewind`），
/// 原地重建已打开的 `/cd` 二级面板并保留过滤词与仍存在的高亮项，使 `is_current` 与历史顺序即时同步。
pub(super) fn refresh_open_cd_panel(state: &mut AppState, pane: PaneId) -> bool {
    let Some((query, prev_active_path, prev_had_matches, prev_viewport)) = state
        .pane_anywhere(pane)
        .and_then(|target| match &target.lx.slash {
            Some(SlashPanel::Cd(panel)) => Some((
                panel.query.clone(),
                panel.active_entry().map(|entry| entry.path.clone()),
                panel.has_matches(),
                panel.window.viewport,
            )),
            _ => None,
        })
    else {
        return false;
    };
    let Some(mut next) = build_cd_panel(state, pane, &query) else {
        return false;
    };
    next.restore_selection_after_refresh(
        prev_active_path.as_deref(),
        prev_had_matches,
        prev_viewport,
    );
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let changed = match target.lx.slash.as_ref() {
        Some(SlashPanel::Cd(prev)) => prev.as_ref() != &next,
        _ => true,
    };
    target.lx.slash = Some(SlashPanel::Cd(Box::new(next)));
    changed
}

/// 处理 `/cd` 面板后台工作树探测回执：严格校验面板仍开、窗格、会话、启动根与打开代次。
/// 无效或陈旧回执静默丢弃；有效回执更新缓存并按最新历史/查询原地重建面板，保持已选路径。
pub fn apply_cd_discovery_result(
    state: &mut AppState,
    pane: PaneId,
    session_id: Option<&str>,
    startup_cwd: &Path,
    generation: u64,
    outcome: CdDiscoveryOutcome,
) -> bool {
    let current_startup = state.cd_project_cwd_for_pane(pane);
    let matches_open = state.pane_anywhere(pane).is_some_and(|target| {
        matches!(target.lx.slash, Some(SlashPanel::Cd(_)))
            && target.lx.cwd_switch.cd_panel_generation == generation
            && target.lx.chat.session_id.as_deref() == session_id
            && current_startup
                .as_deref()
                .is_some_and(|cur| crate::chat::tools::cwd::paths_same(cur, startup_cwd))
    });
    if !matches_open {
        return false;
    }
    match outcome {
        CdDiscoveryOutcome::Resolved(snapshot) => {
            if let Some(target) = state.pane_mut_anywhere(pane) {
                target.lx.cwd_switch.cd_discovery_cache = Some(snapshot);
            }
            refresh_open_cd_panel(state, pane)
        }
        CdDiscoveryOutcome::Failed => {
            // 查询失败时不清空同起点既有有效快照，也不弹干扰 Toast；保守保持当前视图。
            false
        }
    }
}

/// D5 空列表执行守卫：消息列表为空时禁止执行 `/cd`（仍允许打开面板浏览与搜索）。
///
/// 判据严格为 `pane.lx.chat.messages.is_empty()`（单有系统通知或已分配空 session 仍阻断；
/// 已有本地 Shell 或聊天消息则放行）。阻断时只在当前窗格显示一次英文 Toast，保留面板、高亮与草稿。
pub(super) fn block_empty_cd_execution(state: &mut AppState, pane: PaneId) -> bool {
    let is_empty = state
        .pane_anywhere(pane)
        .is_some_and(|target| target.lx.chat.messages.is_empty());
    if !is_empty {
        return false;
    }
    show_lx_hint(
        state,
        pane,
        InputHintLevel::Warning,
        text::LX_CD_EMPTY_MESSAGES,
    );
    true
}

/// 确认 `/cd` 二级面板高亮项（`from_tab = true` 时在无匹配占位行不做提交）。
pub(super) fn apply_cd_panel_enter(state: &mut AppState, pane: PaneId, from_tab: bool) -> bool {
    let selected = state
        .pane_anywhere(pane)
        .and_then(|target| match &target.lx.slash {
            Some(SlashPanel::Cd(panel)) => {
                Some((panel.has_matches(), panel.active_entry().cloned()))
            }
            _ => None,
        });
    let Some((has_matches, entry)) = selected else {
        return false;
    };
    if !has_matches && from_tab {
        return true;
    }
    if super::session::block_if_session_loading(state, pane, true) {
        return true;
    }
    if block_empty_cd_execution(state, pane) {
        return true;
    }
    if !has_matches {
        // 无匹配历史：视为用户手敲全新路径，关闭面板后直接走标准 `/cd <path>` 提交链路。
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.slash = None;
            target.lx.cwd_switch.bump_cd_panel_generation();
        }
        return try_submit_cd_command(state, pane);
    }
    let Some(entry) = entry else {
        // 后台刷新导致原高亮项消失并清除选中：禁止把原下标静默提交为另一路径。
        return true;
    };
    if is_cd_session_busy(state, pane) {
        show_lx_hint(state, pane, InputHintLevel::Warning, text::LX_CD_BUSY);
        return true;
    }
    let startup_cwd = state.cd_project_cwd_for_pane(pane);
    // 只有当执行目录与 `@` 提及根均已落在该目录时才视为无变更轻提示；
    // 若仅 `mention_cwd` 偏离目标目录（如 Agent 切回启动目录后用户执行 `/cd ` 复位），仍需派发切换同步复位。
    let already_in_entry = entry.is_current
        && state.pane_anywhere(pane).is_some_and(|target| {
            let effective_mention = target
                .lx
                .cwd_switch
                .mention_cwd
                .as_deref()
                .or(startup_cwd.as_deref());
            effective_mention
                .is_none_or(|mention| crate::chat::tools::cwd::paths_same(mention, &entry.path))
        });
    if already_in_entry {
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.slash = None;
            target.lx.cwd_switch.bump_cd_panel_generation();
            target.lx.clear();
        }
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Warning,
            text::cwd_already_in_toast(&entry.display),
        );
        return true;
    }
    let workspace = state.chat_session_key_for_pane(pane);
    let Some(current_cwd) = state
        .session_cwd_for_pane(pane)
        .or_else(|| workspace.clone())
    else {
        show_lx_hint(
            state,
            pane,
            InputHintLevel::Error,
            text::LX_CHAT_NO_WORKSPACE,
        );
        return true;
    };
    let Some((session_id, draft_revision)) = state.pane_mut_anywhere(pane).map(|target| {
        target.lx.slash = None;
        target.lx.cwd_switch.bump_cd_panel_generation();
        (target.lx.chat.session_id.clone(), target.lx.revision())
    }) else {
        return false;
    };
    state.effects.push(Effect::ChangeSessionCwd {
        pane,
        session_id,
        workspace,
        startup_cwd,
        current_cwd,
        raw_path: entry.path.to_string_lossy().into_owned(),
        draft_revision,
    });
    true
}
