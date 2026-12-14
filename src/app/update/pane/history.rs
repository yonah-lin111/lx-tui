//! lx 输入框与详情编辑器的历史 prompt 路由及清空保留策略。

use crate::app::actions::LxInput;
use crate::app::markdown::TrackedSpans;
use crate::app::state::{AppState, DRAFT_RETENTION_MIN_CHARS, Lx, PromptHistoryEntry};
use crate::tiling::PaneId;

/// 历史 prompt 与当前按键的路由结果。
pub(crate) enum LxHistoryRoute {
    /// 由历史接管：应用这次切换。
    Move(crate::app::state::lx::HistoryMove),
    /// 浏览态 `Esc`：退出浏览并吞掉该键。
    EndBrowse,
    /// 与历史无关；按原语义继续（编辑由 `HistoryBrowse` 编辑锁保护，不再清浏览态）。
    None,
}

/// 通用只读历史路由：供主 `Lx` 与后台详情 `DetailComposer` 共用。
///
/// 面板（粘贴参照 / `@` 提及 / `/` 命令 / md 块）任一打开时历史一律不接管；
/// `Up` 仅文首触发、`Down` 仅文末且浏览态触发；`Esc` 仅在浏览态且允许时先退浏览态。
pub(crate) fn history_route_for(
    lx: &Lx,
    entries: &[PromptHistoryEntry],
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

/// 对齐 `opencode-v2` `clearPrompt`：清空前判断是否需要把草稿保留进历史。
///
/// 满足以下任一条件即保留：
/// - `trim()` 后字符数 `>= 20`（[`DRAFT_RETENTION_MIN_CHARS`]）；
/// - 含非空 `TrackedSpans`（`@mention` / `@[refer-*]` / 粘贴路径）；
/// - 含折叠粘贴芯片（`<pasted-{text|code|log}>`）。
pub(crate) fn should_retain_on_clear(lx: &Lx) -> bool {
    lx.input.trim().chars().count() >= DRAFT_RETENTION_MIN_CHARS
        || !lx.tracked_spans().is_empty()
        || !crate::app::paste::folded_tokens(&lx.input).is_empty()
}

/// 记录主 `Lx` 提示词历史并派发落库 Effect。
pub(crate) fn record_main_history(state: &mut AppState, text: &str, spans: &TrackedSpans) {
    if let Some(entry) = state.prompt_history.record_entry(text, spans) {
        state
            .effects
            .push(crate::app::effects::Effect::RecordPromptHistory { text: entry.text });
    }
}

/// 该命令是否会改写输入框文本。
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

/// 主 `Lx` 输入框 `Ctrl+C` 清空前：按保留规则写入全局历史并重置浏览游标。
pub(super) fn retain_main_draft_on_clear(state: &mut AppState, pane: PaneId) {
    let retained = state.pane_anywhere(pane).and_then(|target| {
        if !state.is_lx_pane(pane) || !should_retain_on_clear(&target.lx) {
            return None;
        }
        Some(target.lx.serialized_history_entry())
    });
    if let Some(entry) = retained {
        record_main_history(state, &entry.text, &entry.spans);
    }
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.end_history_browse();
    }
}

/// 后台子 agent 详情追问框 `Ctrl+C` 清空前：按保留规则写入内存历史并重置浏览游标（不写 DB）。
pub(super) fn retain_agent_draft_on_clear(state: &mut AppState, pane: PaneId) {
    let retained = state.pane_anywhere(pane).and_then(|target| {
        let id = target.lx.agent_edit_id()?;
        let editor = target.lx.agents.composer(id)?.editor();
        should_retain_on_clear(editor).then(|| editor.serialized_history_entry())
    });
    if let Some(entry) = retained {
        let _ = state
            .agent_detail_history
            .record_entry(&entry.text, &entry.spans);
    }
    if let Some(editor) = state.pane_mut_anywhere(pane).and_then(|target| {
        let id = target.lx.agent_edit_id()?.to_string();
        target
            .lx
            .agents
            .composer_mut(&id)
            .map(|composer| composer.editor_mut())
    }) {
        editor.end_history_browse();
    }
}

/// BTW 详情追问框 `Ctrl+C` 清空前：按保留规则写入内存历史并重置浏览游标（不写 DB）。
pub(crate) fn retain_btw_draft_on_clear(state: &mut AppState, pane: PaneId) {
    let retained = state.pane_anywhere(pane).and_then(|target| {
        let editor = target.lx.btw.active_composer()?;
        should_retain_on_clear(editor).then(|| editor.serialized_history_entry())
    });
    if let Some(entry) = retained {
        let _ = state
            .btw_detail_history
            .record_entry(&entry.text, &entry.spans);
    }
    if let Some(editor) = state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.btw.active_composer_mut())
    {
        editor.end_history_browse();
    }
}
