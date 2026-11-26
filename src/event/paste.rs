//! prompt 粘贴入口：终端粘贴的路径文本提案与候选校验。
//!
//! 图片与文件都只以路径表达：终端送来整段路径（或 `file://` 列表）时先写占位文本再
//! 打开引用/路径面板；其余文本按普通文本插入。应用自身不读取系统剪贴板。

use std::path::PathBuf;

use crate::app::actions::EditorCommand;
use crate::app::prompt::{PasteAnchor, PasteCandidate, PasteCandidateKind};
use crate::app::state::{AppState, PaneView};
use crate::app::update;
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
    if let Some(candidate) = crate::app::paste::text_paste_candidate(&text) {
        let anchor = paste_anchor(state);
        if state
            .prompt
            .begin_text_paste(candidate.content, candidate.full_text, anchor)
        {
            return;
        }
    }
    // 普通文本：粘贴后压制补全面板，避免紧跟的 Enter 把尾部当触发词替换成候选原文。
    update::apply_pasted_text(state, text);
}

/// lx 输入框粘贴：整段是存在的路径集合时打开参照面板，长文本打开折叠粘贴面板，否则按普通文本插入。
///
/// 返回是否产生状态变化；空文本或非 lx 视图返回 false。
pub(super) fn handle_lx_paste(state: &mut AppState, text: String) -> bool {
    let Some(pane) = state.active_pane_mut() else {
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
    // 撤销确认是模态面板：背后的草稿不能被粘贴/剪切悄悄改掉。
    if matches!(
        pane.lx.active_editor().slash,
        Some(crate::app::state::SlashPanel::Rewind(_))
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
    // Shell 模式：路径与长文本都是命令字面量，不弹参照/折叠面板。
    if pane.lx.active_editor().shell_mode() {
        pane.lx.with_active_editor(|lx| {
            lx.end_history_browse();
            lx.insert_str(&text);
        });
        return true;
    }
    if let Some(paths) = crate::platform::parse_path_text(&text)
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
    if let Some(candidate) = crate::app::paste::text_paste_candidate(&text)
        && pane.lx.with_active_editor(|lx| {
            let opened = lx.begin_text_paste(candidate.content, candidate.full_text);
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
        lx.insert_str(&text);
    });
    true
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

/// 当前编辑器的粘贴锚点：选区优先，回退光标。
pub(super) fn paste_anchor(state: &AppState) -> PasteAnchor {
    let cursor = state.prompt.cursor();
    let selection = state
        .selection
        .filter(|selection| selection.pane() == state.prompt.id())
        .and_then(|selection| selection.range())
        .and_then(|(start, end)| {
            let row = |row: i32| u16::try_from(row).ok();
            Some(((row(start.0)?, start.1), (row(end.0)?, end.1)))
        })
        .and_then(|(start, end)| state.prompt.selection_bounds(start, end));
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

        assert!(handle_lx_paste(&mut state, "hello".to_string()));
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
}
