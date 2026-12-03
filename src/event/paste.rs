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
        });
        return true;
    }
    // `/cd` 二级面板打开期间粘贴路径只插入字面量文本，不弹出 `@[refer-folder]` 参照面板。
    let skip_path_paste = matches!(active.slash, Some(crate::app::state::SlashPanel::Cd(_)));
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
    if let Some(candidate) = crate::app::paste::text_paste_candidate(&text, min_lines)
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
mod tests {
    use super::*;
    use crate::app::state::{TaskPage, TaskTab};

    #[test]
    fn lx_paste_targets_the_btw_composer_not_the_hidden_main_input() {
        let mut state = AppState::demo();
        let pane = state.active_tab().layout.focus();
        {
            let target = state.pane_mut_anywhere(pane).expect("pane");
            target.view = PaneView::Lx;
            target.lx.task = Some(TaskPage {
                tab: TaskTab::Btw,
                ..Default::default()
            });
            target.lx.btw.ensure_thread("qa-1");
            target.lx.btw.editing = true;
        }

        // 1 行文本低于默认 4 行阈值：直接落入 BTW composer，不弹面板。
        assert!(handle_lx_paste(&mut state, "hello".to_string()));
        {
            let target = state.pane_anywhere(pane).expect("pane");
            let composer = target.lx.btw.active_composer().expect("composer");
            assert!(composer.text_paste_panel().is_none());
            assert_eq!(composer.input, "hello");
        }

        // 达到默认 5 行阈值：粘贴提案必须打开在 BTW composer 上，而非主输入框。
        assert!(handle_lx_paste(
            &mut state,
            "l1\nl2\nl3\nl4\nl5".to_string()
        ));
        let target = state.pane_anywhere(pane).expect("pane");
        assert!(
            target
                .lx
                .btw
                .active_composer()
                .expect("composer")
                .text_paste_panel()
                .is_some(),
            "粘贴提案必须打开在 BTW composer 上"
        );
        assert!(
            target.lx.text_paste_panel().is_none(),
            "主输入框不能收到 BTW 的粘贴提案"
        );
    }

    #[test]
    fn paste_threshold_and_custom_items_apply_to_both_prompt_and_lx() {
        let mut state = AppState::demo_lx();
        state.paste_config = crate::config::paste::PasteConfig {
            line_threshold: 2,
            custom_items: vec![crate::config::paste::CustomPasteItem {
                name: "sql".into(),
                color: crate::config::paste::PasteItemColor::Purple,
            }],
        };

        // Prompt: 1 行直接插入，2 行弹出含自定义项 `Paste sql` 的面板。
        state.set_focus(crate::app::state::FocusedContainer::Prompt);
        handle_terminal_paste(&mut state, "single".into());
        assert!(state.prompt.text_paste_panel().is_none());
        assert_eq!(state.prompt.text(), "single");

        handle_terminal_paste(&mut state, "SELECT 1\nFROM t".into());
        let panel = state
            .prompt
            .text_paste_panel()
            .expect("panel opens at 2 lines");
        assert_eq!(panel.actions.len(), 5);
        assert_eq!(panel.actions[4].label(), "Paste sql");
        let custom_action = panel.actions[4].clone();
        assert!(state.prompt.text_paste_confirm(custom_action));
        assert!(state.prompt.text().contains("<pasted-sql lines=\"2\">"));

        // Lx: 1 行直接插入，2 行弹出含自定义项 `Paste sql` 的面板。
        state.set_focus(crate::app::state::FocusedContainer::Panes);
        let pane = state.active_tab().layout.focus();
        assert!(handle_lx_paste(&mut state, "one".into()));
        assert_eq!(state.pane_anywhere(pane).expect("pane").lx.input, "one");

        assert!(handle_lx_paste(&mut state, "SELECT 1\nFROM t".into()));
        let target = state.pane_mut_anywhere(pane).expect("pane");
        let lx_panel = target
            .lx
            .text_paste_panel()
            .expect("lx panel opens at 2 lines");
        assert_eq!(lx_panel.actions.len(), 5);
        assert_eq!(lx_panel.actions[4].label(), "Paste sql");
        let custom_action = lx_panel.actions[4].clone();
        assert!(target.lx.text_paste_confirm(custom_action));
        assert!(target.lx.input.contains("<pasted-sql lines=\"2\">"));
    }

    #[test]
    fn multiline_paste_aligns_continuation_lines_to_list_and_space_indent() {
        let mut state = AppState::demo_lx();

        // 1. Prompt：在 `- text\n  - ` 后粘贴 `11111111\n  22222`（低于 5 行直接粘贴），
        // 后续行自动补齐列表首行缩进（4 空格），保留原有 2 空格相对缩进 → 共 6 空格。
        state.set_focus(crate::app::state::FocusedContainer::Prompt);
        state.prompt.set_text("- text\n  - ");
        handle_terminal_paste(&mut state, "11111111\n  22222".into());
        assert!(state.prompt.text_paste_panel().is_none());
        assert_eq!(state.prompt.text(), "- text\n  - 11111111\n      22222");

        // 2. Prompt：达到 5 行弹出粘贴面板，选择 `Paste raw` 同样对齐列表缩进。
        state.prompt.set_text("- text\n  - ");
        handle_terminal_paste(&mut state, "l1\n  l2\nl3\n\nl5".into());
        assert!(state.prompt.text_paste_panel().is_some());
        assert!(
            state
                .prompt
                .text_paste_confirm(crate::app::paste::TextPasteAction::Raw)
        );
        assert_eq!(
            state.prompt.text(),
            "- text\n  - l1\n      l2\n    l3\n\n    l5"
        );

        // 3. Lx：在 `- text\n  - ` 后直接粘贴 `11111111\n  22222`，效果完全一致。
        state.set_focus(crate::app::state::FocusedContainer::Panes);
        let pane = state.active_tab().layout.focus();
        state
            .pane_mut_anywhere(pane)
            .expect("pane")
            .lx
            .insert_str("- text\n  - ");
        assert!(handle_lx_paste(&mut state, "11111111\n  22222".into()));
        assert_eq!(
            state.pane_anywhere(pane).expect("pane").lx.input,
            "- text\n  - 11111111\n      22222"
        );
    }

    #[test]
    fn paste_anchor_respects_single_cell_word_selection() {
        let mut state = AppState::demo_lx();
        state.prompt.resize(40, 10);
        state.prompt.set_text("a x b");
        state.selection = Some(crate::app::selection::Selection::programmatic_range(
            state.prompt.id(),
            (0, 2),
            (0, 2),
        ));
        assert_eq!(paste_anchor(&state).selection, Some((2, 3)));

        // Character 粒度下单点不构成选区，应回退为光标。
        state.selection = Some(crate::app::selection::Selection::begin(
            state.prompt.id(),
            0,
            2,
        ));
        assert_eq!(paste_anchor(&state).selection, None);
    }

    #[test]
    fn handle_lx_paste_bypasses_panels_and_indentation_in_plain_mode() {
        let mut state = AppState::demo_lx();
        let pane = state.active_tab().layout.focus();
        {
            let target = state.pane_mut_anywhere(pane).expect("pane");
            target.lx = crate::app::state::Lx::plain();
            target.lx.insert_str("  - ");
        }
        assert!(handle_lx_paste(
            &mut state,
            "l1\nl2\nl3\nl4\nl5".to_string()
        ));
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert!(lx.text_paste_panel().is_none());
        assert!(lx.paste_panel().is_none());
        assert_eq!(lx.input, "  - l1\nl2\nl3\nl4\nl5");

        let dir = env!("CARGO_MANIFEST_DIR").to_string();
        assert!(handle_lx_paste(&mut state, dir.clone()));
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert!(lx.paste_panel().is_none());
        assert!(lx.input.ends_with(&dir));
    }

    #[test]
    fn lx_paste_routes_to_external_model_filter_and_ignores_variants() {
        use crate::app::actions::LxInput;
        use crate::app::state::LxEntry;
        use crate::app::update::apply_lx_input;
        use crate::chat::hybrid::{AcpModelOption, ExternalAgentCatalogEntry};

        let mut state = AppState::demo();
        let pane = state.active_tab().layout.focus();
        {
            let target = state.pane_mut_anywhere(pane).expect("pane");
            target.view = PaneView::Lx;
            target.lx.entry = LxEntry::Hybrid;
            let mut variants = std::collections::BTreeMap::new();
            variants.insert("co/ds".into(), vec!["default".into(), "high".into()]);
            target
                .lx
                .set_mention_external_catalog(vec![ExternalAgentCatalogEntry {
                    id: "opencode".into(),
                    display_name: "OpenCode".into(),
                    description: "OpenCode".into(),
                    installed: true,
                    command: Some("opencode".into()),
                    binary_path: None,
                    default_model: None,
                    has_configured_default: false,
                    available_models: vec![AcpModelOption {
                        value: "co/ds".into(),
                        name: "co/ds".into(),
                        description: None,
                    }],
                    model_variants: variants,
                }]);
        }
        apply_lx_input(&mut state, LxInput::Char('@'));
        apply_lx_input(&mut state, LxInput::Left);
        apply_lx_input(&mut state, LxInput::Enter);

        // 第一级粘贴写入过滤框，剥离换行且不改写主草稿。
        assert!(handle_lx_paste(&mut state, "co/ds\r\n".to_string()));
        {
            let lx = &state.pane_anywhere(pane).expect("pane").lx;
            assert_eq!(lx.input, "@");
            assert_eq!(
                lx.mention().external_model_picker().unwrap().filter.text(),
                "co/ds"
            );
        }

        // 进入第二级 Variants 后，粘贴被忽略且不污染过滤框或主草稿。
        apply_lx_input(&mut state, LxInput::Enter);
        assert!(
            state
                .pane_anywhere(pane)
                .unwrap()
                .lx
                .mention()
                .external_model_picker()
                .unwrap()
                .in_variants()
        );
        assert!(!handle_lx_paste(&mut state, "ignored-paste".to_string()));
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert_eq!(lx.input, "@");
        assert_eq!(
            lx.mention().external_model_picker().unwrap().filter.text(),
            "co/ds"
        );
    }

    #[test]
    fn handle_lx_paste_ignores_paste_while_web_report_panel_is_open() {
        let mut state = AppState::standalone_lx();
        let pane = state.standalone_pane_id().expect("standalone lx pane");
        if let Some(target) = state.pane_mut_anywhere(pane) {
            target.lx.entry = crate::app::state::LxEntry::AiWeb;
            target.lx.slash = Some(crate::app::state::SlashPanel::WebReport(Box::new(
                crate::app::state::WebReportPanel::new(String::new()),
            )));
        }
        assert!(!handle_lx_paste(&mut state, "pasted text".into()));
        let lx = &state.pane_anywhere(pane).expect("pane").lx;
        assert!(lx.input.is_empty());
        assert!(matches!(
            lx.slash,
            Some(crate::app::state::SlashPanel::WebReport(_))
        ));
    }

    #[test]
    fn prompt_and_lx_paste_after_at_merges_quoted_windows_path_with_full_span() {
        use crate::app::markdown::TrackedSpanKind;

        let pasted = "\"C:\\Users\\Lenovo\\Desktop\\eol config\"".to_string();

        // 1. Prompt：`@` 后粘贴带引号 Windows 路径，剥离引号并整段登记 FileMention。
        let mut state = AppState::demo();
        state.set_focus(crate::app::state::FocusedContainer::Prompt);
        state.prompt.insert_str("see @");
        handle_terminal_paste(&mut state, pasted.clone());
        assert!(state.prompt.paste_panel().is_none());
        assert_eq!(
            state.prompt.text(),
            "see @C:\\Users\\Lenovo\\Desktop\\eol config "
        );
        let spans = state.prompt.tracked_spans().as_slice();
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].kind, TrackedSpanKind::FileMention);
        assert_eq!(
            &state.prompt.text()[spans[0].range.clone()],
            "@C:\\Users\\Lenovo\\Desktop\\eol config"
        );

        // 2. Lx：相同场景整段合并高亮，且不弹出 PastePanel。
        let mut lx_state = AppState::standalone_lx();
        let pane = lx_state.standalone_pane_id().expect("standalone lx");
        lx_state
            .pane_mut_anywhere(pane)
            .expect("pane")
            .lx
            .insert_str("see @");
        assert!(handle_lx_paste(&mut lx_state, pasted));
        let lx = &lx_state.pane_anywhere(pane).expect("pane").lx;
        assert!(lx.paste_panel().is_none());
        assert_eq!(lx.input, "see @C:\\Users\\Lenovo\\Desktop\\eol config ");
        let lx_spans = lx.tracked_spans().as_slice();
        assert_eq!(lx_spans.len(), 1);
        assert_eq!(lx_spans[0].kind, TrackedSpanKind::FileMention);
        assert_eq!(
            &lx.input[lx_spans[0].range.clone()],
            "@C:\\Users\\Lenovo\\Desktop\\eol config"
        );
    }

    #[test]
    fn direct_cross_os_and_remote_path_paste_registers_pasted_path_span_without_panel() {
        use crate::app::markdown::TrackedSpanKind;

        let mut state = AppState::demo();
        state.set_focus(crate::app::state::FocusedContainer::Prompt);
        handle_terminal_paste(
            &mut state,
            "\"C:\\Users\\Lenovo\\Desktop\\eol config\"".to_string(),
        );
        assert!(state.prompt.paste_panel().is_none());
        assert_eq!(
            state.prompt.text(),
            "C:\\Users\\Lenovo\\Desktop\\eol config "
        );
        let spans = state.prompt.tracked_spans().as_slice();
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].kind, TrackedSpanKind::PastedPath);
        assert_eq!(
            &state.prompt.text()[spans[0].range.clone()],
            "C:\\Users\\Lenovo\\Desktop\\eol config"
        );

        let mut lx_state = AppState::standalone_lx();
        let pane = lx_state.standalone_pane_id().expect("standalone lx");
        assert!(handle_lx_paste(
            &mut lx_state,
            "/opt/my app/config.yaml".to_string()
        ));
        let lx = &lx_state.pane_anywhere(pane).expect("pane").lx;
        assert!(lx.paste_panel().is_none());
        assert_eq!(lx.input, "/opt/my app/config.yaml");
        let lx_spans = lx.tracked_spans().as_slice();
        assert_eq!(lx_spans.len(), 1);
        assert_eq!(lx_spans[0].kind, TrackedSpanKind::PastedPath);
        assert_eq!(
            &lx.input[lx_spans[0].range.clone()],
            "/opt/my app/config.yaml"
        );
    }

    #[test]
    fn slash_command_paste_does_not_trigger_path_highlighting() {
        let mut lx_state = AppState::standalone_lx();
        let pane = lx_state.standalone_pane_id().expect("standalone lx");
        assert!(handle_lx_paste(&mut lx_state, "/model".to_string()));
        let lx = &lx_state.pane_anywhere(pane).expect("pane").lx;
        assert_eq!(lx.input, "/model");
        assert!(lx.tracked_spans().is_empty());
    }
}
