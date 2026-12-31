//! prompt 粘贴入口：终端粘贴的路径文本提案与候选校验。
//!
//! 图片与文件都只以路径表达：终端送来整段路径（或 `file://` 列表）时先写占位文本再
//! 打开引用/路径面板；其余文本按普通文本插入。应用自身不读取系统剪贴板。

use std::path::PathBuf;

use crate::app::actions::EditorCommand;
use crate::app::prompt::{PasteAnchor, PasteCandidate, PasteCandidateKind};
use crate::app::state::{AppState, PaneView};
use crate::app::update;
use crate::tiling::PaneId;
use crate::ui;

/// 终端 `Paste(text)`：整段是存在的路径集合时打开提案，否则按普通文本插入。
///
/// 新粘贴先取消旧提案（Choosing → Reading）；终端自身粘贴只承载位图时送来空内容，
/// 没有正文可插入，直接忽略。
pub(super) fn handle_terminal_paste(state: &mut AppState, text: String) {
    state.prompt.text_paste_cancel();
    state.prompt.paste_cancel();
    if update::prompt_recent_open(state) {
        return;
    }
    // 树视图与页列表视图没有正文提案入口：文本按搜索框语义处理。
    if update::prompt_tree_mode(state) || update::prompt_pages_mode(state) {
        update::apply_editor(state, EditorCommand::InsertText(text));
        return;
    }
    if text.is_empty() {
        return;
    }
    let path_like = crate::platform::parse_path_like_text(&text);
    // 1. 光标紧跟孤立 `@` 后粘贴路径：直接剥离引号并与 `@` 合并为整段 FileMention，不弹本地参照面板。
    if let Some(paths) = path_like.as_deref() {
        let anchor = paste_anchor(state);
        if state.prompt.paste_path_after_at(anchor, paths) {
            update::clear_selection(state);
            return;
        }
    }
    // 2. 本机存在的绝对路径：走 PastePanel 提案（Insert reference / Insert path 均登记高亮区间）。
    if let Some(paths) = crate::platform::parse_path_text(&text)
        && let Some(candidates) = candidates_from_paths(&paths)
    {
        let anchor = paste_anchor(state);
        let request = state.prompt.begin_paste_read(anchor);
        if state.prompt.paste_stage(request, candidates) {
            update::clear_selection(state);
            return;
        }
    }
    // 3. 跨系统/远程/本机不存在的路径形态：直接插入并登记 PastedPath 高亮（不弹本地参照面板）。
    if let Some(paths) = path_like.as_deref() {
        let anchor = paste_anchor(state);
        let handled = if let Some(raw) = unquoted_single_unix_path(&text) {
            state.prompt.paste_verbatim_path(anchor, raw)
        } else {
            state.prompt.paste_path_like(anchor, paths)
        };
        if handled {
            update::clear_selection(state);
            return;
        }
    }
    if let Some(candidate) =
        crate::app::paste::text_paste_candidate(&text, state.paste_config.line_threshold)
    {
        let anchor = paste_anchor(state);
        let custom_names = state.paste_config.custom_names();
        if state.prompt.begin_text_paste_with_custom(
            candidate.content,
            candidate.full_text,
            anchor,
            &custom_names,
        ) {
            return;
        }
    }
    // 普通文本：多行粘贴按目标行首缩进（前导空格/列表标记宽）对齐后续行，
    // 并压制补全面板避免紧跟的 Enter 把尾部当触发词替换成候选原文。
    let insert_at = paste_anchor(state).range().0;
    let indent =
        crate::app::prompt::wrap::paste_continuation_indent(state.prompt.text(), insert_at);
    let aligned = crate::app::prompt::wrap::indent_pasted_lines(&text, indent);
    update::apply_pasted_text(state, aligned);
}

/// lx 输入框粘贴：整段是存在的路径集合时打开参照面板，长文本打开折叠粘贴面板，否则按普通文本插入。
///
/// 返回是否产生状态变化；空文本或非 lx 视图返回 false。
#[cfg(test)]
pub(super) fn handle_lx_paste(state: &mut AppState, text: String) -> bool {
    let Some(pane_id) = state.active_lx_pane_id() else {
        return false;
    };
    handle_lx_paste_for(state, pane_id, text)
}

/// 指定 `Lx` 窗格（含右侧全局 `Web`）的粘贴处理。
pub(super) fn handle_lx_paste_for(state: &mut AppState, pane_id: PaneId, text: String) -> bool {
    let min_lines = state.paste_config.line_threshold;
    let custom_names = state.paste_config.custom_names();
    let Some(pane) = state.pane_mut_anywhere(pane_id) else {
        return false;
    };
    if pane.view != PaneView::Lx {
        return false;
    }
    // 任务面板非编辑态（Processes / External / Agents 列表 / BTW 列表）：绝不改写隐藏主草稿。
    if pane.lx.task.is_some() && !pane.lx.btw_editing() && !pane.lx.agents_editing() {
        return false;
    }
    // 执行中吞掉输入：粘贴不能把 executing 清掉，否则重复确认会二次执行。
    if pane.lx.rewind.is_executing() || pane.lx.detail_rewind.is_executing() {
        return false;
    }
    // 撤销/停止/报告/排队确认均是非过滤模态面板：粘贴不得穿透改写背后草稿或顶掉面板。
    if matches!(
        pane.lx.active_editor().slash,
        Some(
            crate::app::state::SlashPanel::Rewind(_)
                | crate::app::state::SlashPanel::Stop(_)
                | crate::app::state::SlashPanel::Report(_)
                | crate::app::state::SlashPanel::WebReport(_)
                | crate::app::state::SlashPanel::OpenClawQueue(_)
        )
    ) {
        return false;
    }
    // `@External` 二级模型选择面板打开时：第一级写入过滤输入框，第二级（思考等级）忽略粘贴。
    if pane.lx.active_editor().mention().external_models_open() {
        return pane
            .lx
            .with_active_editor(|lx| lx.mention_model_insert_str(&text));
    }
    let canceled_text = pane.lx.with_active_editor(|lx| lx.text_paste_cancel());
    let canceled_path = pane.lx.with_active_editor(|lx| lx.paste_cancel());
    if text.is_empty() {
        if canceled_text || canceled_path {
            pane.lx.with_active_editor(|lx| lx.end_history_browse());
            return true;
        }
        return false;
    }
    // 粘贴也是编辑：让双 Esc 的待命/选中失效（设计 4.2 / D8）。
    pane.lx.clear_rewind();
    // Shell 与纯文本模式：路径与长文本都按字面量直接插入，不弹参照/折叠面板，也不改写缩进。
    let active = pane.lx.active_editor();
    if active.shell_mode() || active.is_plain() {
        pane.lx.with_active_editor(|lx| {
            lx.end_history_browse();
            lx.insert_str(&text);
            if let Some(crate::app::state::SlashPanel::BuildReview(panel)) = lx.slash.as_mut() {
                panel.reset_to_stay();
            }
        });
        return true;
    }
    // `/cd`、`/move` 与 `BuildReview` 面板打开期间粘贴路径/长文本按字面量插入，不顶掉面板；
    // 并在改稿后把 `BuildReview` 的执行选项重置回 `StayInPlan`（design §4.1.1 / K6）。
    let in_build_review = matches!(
        active.slash,
        Some(crate::app::state::SlashPanel::BuildReview(_))
    );
    let skip_path_paste = in_build_review
        || matches!(
            active.slash,
            Some(crate::app::state::SlashPanel::Cd(_) | crate::app::state::SlashPanel::Move(_))
        );
    let path_like = (!skip_path_paste)
        .then(|| crate::platform::parse_path_like_text(&text))
        .flatten();
    if let Some(paths) = path_like.as_deref()
        && pane.lx.with_active_editor(|lx| {
            let handled = lx.paste_path_after_at(paths);
            if handled {
                lx.end_history_browse();
            }
            handled
        })
    {
        return true;
    }
    if !skip_path_paste
        && let Some(paths) = crate::platform::parse_path_text(&text)
        && let Some(candidates) = candidates_from_paths(&paths)
    {
        return pane.lx.with_active_editor(|lx| {
            let opened = lx.paste_open(candidates);
            if opened || canceled_text || canceled_path {
                lx.end_history_browse();
            }
            opened
        });
    }
    if let Some(paths) = path_like.as_deref()
        && pane.lx.with_active_editor(|lx| {
            let handled = if let Some(raw) = unquoted_single_unix_path(&text) {
                lx.paste_verbatim_path(raw)
            } else {
                lx.paste_path_like(paths)
            };
            if handled {
                lx.end_history_browse();
            }
            handled
        })
    {
        return true;
    }
    if !in_build_review
        && let Some(candidate) = crate::app::paste::text_paste_candidate(&text, min_lines)
        && pane.lx.with_active_editor(|lx| {
            let opened = lx.begin_text_paste_with_custom(
                candidate.content,
                candidate.full_text,
                &custom_names,
            );
            if opened || canceled_text || canceled_path {
                lx.end_history_browse();
            }
            opened
        })
    {
        return true;
    }
    pane.lx.with_active_editor(|lx| {
        lx.end_history_browse();
        let insert_at = lx
            .text_selection_range()
            .map_or(lx.cursor, |(start, _)| start);
        let indent = crate::app::prompt::wrap::paste_continuation_indent(&lx.input, insert_at);
        let aligned = crate::app::prompt::wrap::indent_pasted_lines(&text, indent);
        lx.insert_str(&aligned);
        if let Some(crate::app::state::SlashPanel::BuildReview(panel)) = lx.slash.as_mut() {
            panel.reset_to_stay();
        }
    });
    true
}

/// 单行未加引号且非 `file://` 的 Unix 绝对路径原文（剥离末尾单个换行）：
/// 保留原始反斜杠与无尾随空格形态，兼容 `/api/users` 与不存在的 Unix 路径原样插入。
fn unquoted_single_unix_path(text: &str) -> Option<&str> {
    let trimmed = text
        .strip_suffix('\n')
        .map(|rest| rest.strip_suffix('\r').unwrap_or(rest))
        .unwrap_or(text);
    if trimmed.contains('\n') || trimmed.contains('\r') || !trimmed.starts_with('/') {
        return None;
    }
    Some(trimmed)
}

/// 路径集合 → 已存在候选；任一项不存在返回 None（调用方回退普通文本）。
///
/// 每项先按原文判定，原文不存在时尝试 shell 去转义后的路径（终端转义粘贴）。
fn candidates_from_paths(paths: &[PathBuf]) -> Option<Vec<PasteCandidate>> {
    let mut candidates: Vec<PasteCandidate> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for path in paths {
        let path = crate::platform::resolve_pasted_path(path)?;
        let metadata = std::fs::metadata(&path).ok()?;
        let key = crate::platform::path_key(&path);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let kind = if metadata.is_dir() {
            PasteCandidateKind::Folder
        } else if crate::platform::sniff_image_file(&path) {
            PasteCandidateKind::Image
        } else {
            PasteCandidateKind::File
        };
        candidates.push(PasteCandidate::external(path, kind));
    }
    Some(candidates)
}

pub(super) fn handle_docs_paste(state: &mut AppState, text: String) {
    state.docs.text_paste_cancel();
    state.docs.paste_cancel();
    if update::docs_tree_mode(state) {
        update::apply_docs_editor(state, EditorCommand::InsertText(text));
        return;
    }
    if state.docs_panel.editing.is_none() || text.is_empty() {
        return;
    }
    let path_like = crate::platform::parse_path_like_text(&text);
    if let Some(paths) = path_like.as_deref() {
        let anchor = docs_paste_anchor(state);
        if state.docs.paste_path_after_at(anchor, paths) {
            update::clear_selection(state);
            return;
        }
    }
    if let Some(paths) = crate::platform::parse_path_text(&text)
        && let Some(candidates) = candidates_from_paths(&paths)
    {
        let anchor = docs_paste_anchor(state);
        let request = state.docs.begin_paste_read(anchor);
        if state.docs.paste_stage(request, candidates) {
            update::clear_selection(state);
            return;
        }
    }
    if let Some(paths) = path_like.as_deref() {
        let anchor = docs_paste_anchor(state);
        let handled = if let Some(raw) = unquoted_single_unix_path(&text) {
            state.docs.paste_verbatim_path(anchor, raw)
        } else {
            state.docs.paste_path_like(anchor, paths)
        };
        if handled {
            update::clear_selection(state);
            return;
        }
    }
    if let Some(candidate) =
        crate::app::paste::text_paste_candidate(&text, state.paste_config.line_threshold)
    {
        let anchor = docs_paste_anchor(state);
        let custom_names = state.paste_config.custom_names();
        if state.docs.begin_text_paste_with_custom(
            candidate.content,
            candidate.full_text,
            anchor,
            &custom_names,
        ) {
            return;
        }
    }
    let insert_at = docs_paste_anchor(state).range().0;
    let indent = crate::app::prompt::wrap::paste_continuation_indent(state.docs.text(), insert_at);
    let aligned = crate::app::prompt::wrap::indent_pasted_lines(&text, indent);
    update::apply_docs_pasted_text(state, aligned);
}

fn docs_paste_anchor(state: &AppState) -> PasteAnchor {
    let cursor = state.docs.cursor();
    let selection = state
        .selection
        .filter(|selection| selection.pane() == state.docs.id())
        .and_then(|selection| {
            let (start, end) = selection.range()?;
            let row = |row: i32| u16::try_from(row).ok();
            let bounds = ((row(start.0)?, start.1), (row(end.0)?, end.1));
            let allow_single_cell =
                selection.unit() != crate::app::selection::SelectionUnit::Character;
            state
                .docs
                .selection_bounds_with(bounds.0, bounds.1, allow_single_cell)
        });
    PasteAnchor { selection, cursor }
}

/// 当前编辑器的粘贴锚点：选区优先，回退光标。
pub(super) fn paste_anchor(state: &AppState) -> PasteAnchor {
    let cursor = state.prompt.cursor();
    let selection = state
        .selection
        .filter(|selection| selection.pane() == state.prompt.id())
        .and_then(|selection| {
            let (start, end) = selection.range()?;
            let row = |row: i32| u16::try_from(row).ok();
            let bounds = ((row(start.0)?, start.1), (row(end.0)?, end.1));
            let allow_single_cell =
                selection.unit() != crate::app::selection::SelectionUnit::Character;
            state
                .prompt
                .selection_bounds_with(bounds.0, bounds.1, allow_single_cell)
        });
    PasteAnchor { selection, cursor }
}

/// 粘贴二级面板命中。
pub(super) fn paste_item_at(
    state: &AppState,
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> Option<usize> {
    let area = ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
    ui::right_panel::prompt::paste_item_at(&state.prompt, area, column, row)
}

/// 字母快捷面板命中。
pub(super) fn refer_item_at(
    state: &AppState,
    view: &ui::layout::ViewLayout,
    column: u16,
    row: u16,
) -> Option<usize> {
    let area = ui::right_panel::prompt::frame::prompt_main_rect(view.right_panel, state);
    ui::right_panel::prompt::refer_item_at(&state.prompt, area, column, row)
}

/// prompt 文本区（仅供事件层测试定位未展开抽屉时的基础编辑区）。
#[cfg(test)]
pub(super) fn prompt_text_area(view: &ui::layout::ViewLayout) -> ratatui::layout::Rect {
    crate::ui::right_panel::prompt::geometry::prompt_content_rect(view.right_panel)
}

#[cfg(test)]
mod tests;
