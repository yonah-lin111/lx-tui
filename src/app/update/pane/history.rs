//! lx 输入框与详情编辑器的历史 prompt 路由。

use crate::app::actions::LxInput;
use crate::app::state::{AppState, Lx};
use crate::tiling::PaneId;

/// 历史 prompt 与当前按键的路由结果。
pub(crate) enum LxHistoryRoute {
    /// 由历史接管：应用这次切换。
    Move(crate::app::state::lx::HistoryMove),
    /// 浏览态 `Esc`：退出浏览并吞掉该键。
    EndBrowse,
    /// 编辑类命令：先退出浏览，再按原语义继续。
    ClearBrowse,
    /// 与历史无关；按原语义继续。
    None,
}

/// 通用只读历史路由：供主 `Lx` 与后台详情 `DetailComposer` 共用。
///
/// 面板（粘贴参照 / `@` 提及 / `/` 命令 / md 块）任一打开时历史一律不接管；
/// `Up` 仅文首触发、`Down` 仅文末且浏览态触发；`Esc` 仅在浏览态且允许时先退浏览态。
pub(crate) fn history_route_for(
    lx: &Lx,
    entries: &[crate::app::state::PromptHistoryEntry],
    command: LxInput,
    escape_allowed: bool,
) -> LxHistoryRoute {
    let panel_busy = lx.paste_panel().is_some()
        || lx.text_paste_panel().is_some()
        || lx.refer_active()
        || lx.mention_open()
        || lx.mention_visible()
        || lx.mention().external_models_open()
        || lx.slash.is_some()
        || lx.panel.is_some();
    if panel_busy {
        return LxHistoryRoute::None;
    }
    match command {
        LxInput::Up => match lx.pending_history_move(entries, -1) {
            Some(next) => LxHistoryRoute::Move(next),
            None => LxHistoryRoute::None,
        },
        LxInput::Down => match lx.pending_history_move(entries, 1) {
            Some(next) => LxHistoryRoute::Move(next),
            None => LxHistoryRoute::None,
        },
        LxInput::Escape if escape_allowed && lx.history_browsing() => LxHistoryRoute::EndBrowse,
        // 其余编辑类命令离开浏览态；导航类（Left/Right/Home/End/词移动）只移动光标，
        // 不改变文本，因此保留浏览态（继续 `↑`/`↓` 仍沿同一条历史前后翻）。
        command if edits_text(command) => LxHistoryRoute::ClearBrowse,
        _ => LxHistoryRoute::None,
    }
}

/// 只读判定主 `Lx` 历史路由：面板优先级高于历史，且 `↑`/`↓` 只在光标位于文首/文末时接管。
pub(super) fn lx_history_route(state: &AppState, pane: PaneId, command: LxInput) -> LxHistoryRoute {
    let Some(pane_state) = state.pane_anywhere(pane) else {
        return LxHistoryRoute::None;
    };
    if !state.is_lx_pane(pane) {
        return LxHistoryRoute::None;
    }
    let lx = &pane_state.lx;
    let escape_allowed = lx.chat.pending_steers.is_empty()
        || !matches!(
            lx.chat.request,
            crate::app::state::RequestState::Streaming { .. }
        );
    history_route_for(lx, state.prompt_history.entries(), command, escape_allowed)
}

/// 该命令是否会改写输入框文本；改写即视为"离开浏览态"。
///
/// 纯光标导航（`Left`/`Right`/`Home`/`End`/词移动）、`Tab`（无面板时无动作）与
/// `Enter`（发送）都不改写文本，因此不在此列：浏览游标保留。
pub(crate) fn edits_text(command: LxInput) -> bool {
    matches!(
        command,
        LxInput::Char(_)
            | LxInput::Newline
            | LxInput::EnterFolder
            | LxInput::Backspace
            | LxInput::Delete
            | LxInput::DeleteToLineStart
            | LxInput::DeleteToLineEnd
            | LxInput::DeleteWordBackward
            | LxInput::DeleteWordForward
            | LxInput::Undo
            | LxInput::Redo
            | LxInput::Clear
            | LxInput::Cut
    )
}
