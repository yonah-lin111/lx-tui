//! `Lx` 主输入框与 `DetailComposer` 的类飞书列表 `Tab` / `Shift+Tab` 路由。

use crate::app::actions::LxInput;
use crate::app::state::{AppState, Lx};
use crate::tiling::PaneId;

/// 编辑器是否允许执行类飞书列表缩进/反缩进（非纯文本、非 Shell、无拦截弹窗/浮层）。
pub(super) fn can_edit_list(lx: &Lx) -> bool {
    !lx.is_plain()
        && !lx.shell_mode()
        && !lx.mention_visible()
        && !lx.mention_open()
        && !lx.mention().external_models_open()
        && !lx.refer_active()
        && lx.slash.is_none()
        && lx.panel.is_none()
        && lx.paste_panel().is_none()
        && lx.text_paste_panel().is_none()
}

/// 主 `Lx` 输入框 `Tab`（`indent = true`）或 `Shift+Tab`（`indent = false`）列表缩进/反缩进。
///
/// 返回 `true` 表示当前行作为列表项完成了修改，并刷新 `/` 命令候选面板。
pub(super) fn apply_main_list_edit(state: &mut AppState, pane_id: PaneId, indent: bool) -> bool {
    let changed = state.pane_mut_anywhere(pane_id).is_some_and(|pane| {
        if !can_edit_list(&pane.lx) {
            return false;
        }
        if indent {
            pane.lx.indent_list()
        } else {
            pane.lx.outdent_list()
        }
    });
    if changed {
        super::super::chat::refresh_slash_panel(state, pane_id);
    }
    changed
}

/// `DetailComposer`（BTW / Agents 追问）编辑态的 `Tab` / `Shift+Tab` 列表缩进路由。
///
/// 无浮层拦截且当前行是列表项时执行列表缩进/反缩进并同步刷新 `/` 面板；其余情况保持吞键（返回 `true`）。
pub(crate) fn apply_composer_list_tab(
    state: &mut AppState,
    pane_id: PaneId,
    command: LxInput,
) -> bool {
    let indent = match command {
        LxInput::Tab => true,
        LxInput::PrevStep => false,
        _ => return false,
    };
    let changed = state.pane_mut_anywhere(pane_id).is_some_and(|pane| {
        pane.lx.with_active_editor(|editor| {
            if !can_edit_list(editor) {
                return false;
            }
            let edited = if indent {
                editor.indent_list()
            } else {
                editor.outdent_list()
            };
            if edited {
                editor.end_history_browse();
            }
            edited
        })
    });
    if changed {
        super::super::chat::refresh_slash_panel(state, pane_id);
    }
    true
}

#[cfg(test)]
mod tests;
