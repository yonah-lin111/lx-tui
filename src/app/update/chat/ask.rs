//! `ask` 面板的按键、鼠标与提交：纯状态迁移，只登记 `Effect`，不碰 IO。
//!
//! 交互对齐 `opencode` 的 form 面板（`packages/tui/src/routes/session/form.tsx`）：
//!
//! - **tab**：多题（或单题多选）时 `⇆`（`Tab`/`→`/`Shift+Tab`/`←`）在题目与
//!   `Submit` 汇总间循环；单题单选没有 tab，选中即提交。
//! - **列表态**：`↑`/`↓` 循环移动高亮；`1..9` 直接选中并确认；在 `Other` 行直接
//!   键入会就地开始编辑并写入首字符（`opencode` 的 custom 拦截器）。
//! - **单选**：在选项上按 `Enter` 立即选中并完成本题（单题提交、多题进下一题）。
//! - **多选**：选项只勾选，切到顶部 `Submit` 汇总 tab 按 `Enter`/`Space` 才提交；
//!   `Space` 切换勾选。
//! - **提交**：未答完时给窗格内 toast，并跳到第一个未作答的题目。
//!
//! 两条硬约束：
//!
//! 1. **草稿不变量**：这里任何路径都不读、不写 `Lx.input` / `Lx.cursor` / 撤销栈；
//!    手写文本只进 `AskEditor`。
//! 2. **单一提交入口**：只有 [`submit_all`] 会组装 `AskAnswers` 并清面板；迟到的
//!    重复点击因此天然幂等（`lx.ask` 已经是 `None`）。

use std::collections::BTreeMap;

use crate::app::actions::LxInput;
use crate::app::effects::Effect;
use crate::app::state::lx::{AskHit, AskWheelZone};
use crate::app::state::{AppState, AskState};
use crate::app::toast::{Toast, ToastKind};
use crate::tiling::PaneId;
use crate::ui::text::agent::ASK_TOAST_ANSWER_REQUIRED;

use super::super::WHEEL_LINES;
use super::escape_stop;

/// 手写答案超过字节上限、写入被拒时的 toast 文案。
pub const ASK_HINT_TOO_LONG: &str = "answer is too long";

/// 单选题的收尾动作（完成后需要跳出 `ask` 的可变借用）。
enum Follow {
    Submit,
    Next,
    None,
}

/// ask 面板接管 lx 输入；返回是否产生状态变化。
pub fn apply_input(state: &mut AppState, pane: PaneId, command: LxInput) -> bool {
    if command == LxInput::Escape && crate::app::update::escape_clear_selection(state) {
        return true;
    }
    let Some(ask) = state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.ask.as_mut())
    else {
        return false;
    };
    if ask.editing {
        // 插入类按键先按字节预算判定：超限拒绝写入（绝不截断），并给出窗格内提示。
        let rejected = inserted_bytes(&command)
            .is_some_and(|bytes| ask.editor().is_some_and(|editor| !editor.can_insert(bytes)));
        let changed = apply_edit_input(state, pane, command);
        if rejected {
            hint(state, pane, ASK_HINT_TOO_LONG);
        }
        return changed;
    }
    match command {
        // `Submit` 汇总里 `↑`/`↓` 在备注框与底部 Submit 按钮之间移动焦点。
        LxInput::Down if ask.is_confirm() => ask.move_confirm_focus(1),
        LxInput::Up if ask.is_confirm() => ask.move_confirm_focus(-1),
        LxInput::Up => ask.move_highlight(-1),
        LxInput::Down => ask.move_highlight(1),
        // `⇆`：左右与 Tab / Shift+Tab 都在 tab 间循环（含 `Submit` 汇总）。
        LxInput::Left | LxInput::PrevStep => ask.prev_step(),
        LxInput::Right | LxInput::Tab => ask.next_step(),
        // Space：选项勾选、「其他」进入行内编辑、提交等价 Enter。
        LxInput::Char(' ') => space(state, pane),
        // 在 `Other` 行直接键入：就地开始编辑并写入首字符；`1..9` 是快捷选择。
        LxInput::Char(ch) => type_key(state, pane, ch),
        // Enter：选中/前进/提交，规则见 [`enter`]。
        LxInput::Enter => enter(state, pane),
        // 翻页统一滚动整块列表（选项 + 角色画预览）。
        LxInput::PageUp => ask.scroll_page(-1),
        LxInput::PageDown => ask.scroll_page(1),
        // Shift+←：多条异步题时切到上一条，单条异步题时收起回输入框；同步题忽略。
        LxInput::SelectLeft if ask.async_mode => {
            let has_multiple = state
                .pane_anywhere(pane)
                .is_some_and(|target| target.lx.async_ask_count() > 1);
            if has_multiple {
                rotate_prev_async_ask(state, pane)
            } else {
                collapse_async_ask(state, pane)
            }
        }
        // Shift+→：多条待答异步题时切到下一条（保留当前题草稿放回队尾）；单条或同步题忽略。
        LxInput::SelectRight if ask.async_mode => rotate_next_async_ask(state, pane),
        // Esc：异步题收起回队列（编辑态仍只退出编辑）；外部提问取消该 elicitation；
        // 主 Agent 同步提问沿用双击取消整轮。
        LxInput::Escape => cancel_or_escape(state, pane),
        // Ctrl+D：显式取消当前展开的异步题（不打断主轮）。
        LxInput::StopProcess => dismiss_active_async_ask(state, pane),
        // 其余键吞掉：绝不让它们漏进被隐藏的草稿。
        _ => false,
    }
}

/// `Esc` 动作：异步提问只收起回队列；外部提问仅取消该外部 elicitation 并弹出下一条；
/// 主 Agent 同步提问仍沿用双击取消整轮。
fn cancel_or_escape(state: &mut AppState, pane: PaneId) -> bool {
    let is_async = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.ask.as_ref())
        .is_some_and(|ask| ask.async_mode);
    if is_async {
        return collapse_async_ask(state, pane);
    }
    let is_external = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.ask.as_ref())
        .is_some_and(|ask| ask.source.is_some());
    if is_external {
        cancel_external_ask(state, pane)
    } else {
        escape_stop(state, pane)
    }
}

/// 展开队首异步题（空输入 Enter / 点击通知条）；返回是否产生状态变化。
pub fn expand_async_ask(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if target.lx.ask.is_some() {
        return false;
    }
    let promoted = target.lx.promote_next_async_ask();
    if promoted {
        let width = target
            .lx
            .input_width()
            .saturating_add(crate::tiling::LX_INPUT_PREFIX)
            .saturating_add(crate::tiling::LX_INPUT_SCROLLBAR)
            .saturating_sub(crate::tiling::LX_ASK_EDITOR_INSET)
            .max(1);
        if let Some(ask) = target.lx.ask.as_mut() {
            ask.resize_editor(width, crate::tiling::LX_ASK_EDITOR_ROWS);
        }
    }
    promoted
}

/// 收起当前展开的异步题并放回队首（不丢草稿、不产生答案）。
pub fn collapse_async_ask(state: &mut AppState, pane: PaneId) -> bool {
    state
        .pane_mut_anywhere(pane)
        .is_some_and(|target| target.lx.collapse_active_async_ask())
}

/// 在多条待答异步题间循环切换（把当前题放回队尾，弹出下一条），保留所有草稿。
fn rotate_next_async_ask(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let rotated = target.lx.rotate_next_async_ask();
    if rotated {
        let width = target
            .lx
            .input_width()
            .saturating_add(crate::tiling::LX_INPUT_PREFIX)
            .saturating_add(crate::tiling::LX_INPUT_SCROLLBAR)
            .saturating_sub(crate::tiling::LX_ASK_EDITOR_INSET)
            .max(1);
        if let Some(ask) = target.lx.ask.as_mut() {
            ask.resize_editor(width, crate::tiling::LX_ASK_EDITOR_ROWS);
        }
    }
    rotated
}

/// 在多条待答异步题间反向切换（把当前题放回队首，弹出上一条），保留所有草稿。
fn rotate_prev_async_ask(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let rotated = target.lx.rotate_prev_async_ask();
    if rotated {
        let width = target
            .lx
            .input_width()
            .saturating_add(crate::tiling::LX_INPUT_PREFIX)
            .saturating_add(crate::tiling::LX_INPUT_SCROLLBAR)
            .saturating_sub(crate::tiling::LX_ASK_EDITOR_INSET)
            .max(1);
        if let Some(ask) = target.lx.ask.as_mut() {
            ask.resize_editor(width, crate::tiling::LX_ASK_EDITOR_ROWS);
        }
    }
    rotated
}

/// 显式取消当前展开的异步题（不发答案、不打断主轮），优先提升排队的同步提问，否则提升下一条异步题。
fn dismiss_active_async_ask(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(ask) = target.lx.ask.take_if(|ask| ask.async_mode) else {
        return false;
    };
    let session_id = target.lx.chat.session_id.clone();
    let total = target.lx.async_ask_count();
    if total == 0 || target.lx.async_ask_cursor >= total {
        target.lx.async_ask_cursor = 0;
    }
    let _ = target.lx.promote_next_ask();
    state.effects.push(Effect::DismissAsyncAsk {
        pane,
        session_id,
        call_id: ask.call_id.clone(),
    });
    let _ = expand_async_ask(state, pane);
    true
}

/// 弹出当前外部提问并推入 `Effect::CancelExternalAsk`。
fn cancel_external_ask(state: &mut AppState, pane: PaneId) -> bool {
    let Some(ask) = state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.pop_active_ask())
    else {
        return false;
    };
    state.effects.push(Effect::CancelExternalAsk {
        key: ask.key,
        call_id: ask.call_id,
    });
    true
}

/// 列表态字符键：`Other` 行的即输即编 + `1..9` 数字快捷选择。
fn type_key(state: &mut AppState, pane: PaneId, ch: char) -> bool {
    let Some(ask) = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.ask.as_ref())
    else {
        return false;
    };
    if ch.is_control() {
        return false;
    }
    if ask.is_confirm() {
        let focus = ask.confirm_focus;
        if focus == crate::app::state::ConfirmFocus::SubmitButton {
            return false;
        }
        let Some(ask) = state
            .pane_mut_anywhere(pane)
            .and_then(|target| target.lx.ask.as_mut())
        else {
            return false;
        };
        let begun = ask.begin_confirm_edit(focus);
        let inserted = ask.editor_mut().is_some_and(|editor| {
            if !editor.can_insert(ch.len_utf8()) {
                return false;
            }
            editor.insert_char(ch);
            true
        });
        if !inserted {
            hint(state, pane, ASK_HINT_TOO_LONG);
        }
        return begun || inserted;
    }
    let on_other = ask.highlight.get(ask.current).copied().unwrap_or(0) == ask.other_row();
    if on_other {
        // 「其他」行直接键入即开始编辑（含 1..9 数字）：首字符不能丢，也不能误触选项快捷键。
        let Some(ask) = state
            .pane_mut_anywhere(pane)
            .and_then(|target| target.lx.ask.as_mut())
        else {
            return false;
        };
        let begun = ask.begin_edit();
        let inserted = ask.editor_mut().is_some_and(|editor| {
            if !editor.can_insert(ch.len_utf8()) {
                return false;
            }
            editor.insert_char(ch);
            true
        });
        if !inserted {
            hint(state, pane, ASK_HINT_TOO_LONG);
        }
        return begun || inserted;
    }
    if !('1'..='9').contains(&ch) {
        return false;
    }
    let index = (ch as usize).saturating_sub('1' as usize);
    if index > ask.other_row() {
        return false;
    }
    if let Some(ask) = state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.ask.as_mut())
    {
        ask.set_highlight(index);
    }
    enter(state, pane)
}

/// `Space`：普通选项勾选，「其他」进入编辑（多选已写文本则切换计入），`Submit` 汇总页等价 Enter。
fn space(state: &mut AppState, pane: PaneId) -> bool {
    let Some(ask) = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.ask.as_ref())
    else {
        return false;
    };
    if ask.is_confirm() {
        return enter(state, pane);
    }
    let highlight = ask.highlight.get(ask.current).copied().unwrap_or(0);
    let on_other = highlight == ask.other_row();
    let multi = ask.question().is_some_and(|question| question.multi_select);
    let custom = ask.editor().map(|editor| editor.text()).unwrap_or_default();
    let Some(ask) = state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.ask.as_mut())
    else {
        return false;
    };
    if on_other {
        // 多选里「其他」已写文本：Space 只是把这段文本计入/移出答案。
        if multi && !custom.trim().is_empty() {
            let current = ask.current;
            let next = !ask.custom_on.get(current).copied().unwrap_or(false);
            ask.custom_on[current] = next;
            ask.viewport = None;
            return true;
        }
        return ask.begin_edit();
    }
    ask.choose(highlight)
}

/// `Enter` 的统一入口：`Submit` 汇总 tab > 其他 > 普通选项。
fn enter(state: &mut AppState, pane: PaneId) -> bool {
    let Some(ask) = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.ask.as_ref())
    else {
        return false;
    };
    // 在 `Submit` 汇总 tab 按 Enter：聚焦底部按钮才提交，聚焦备注框则进入编辑态。
    if ask.is_confirm() {
        return match ask.confirm_focus {
            crate::app::state::ConfirmFocus::SubmitButton => submit_or_warn(state, pane),
            focus => state
                .pane_mut_anywhere(pane)
                .and_then(|target| target.lx.ask.as_mut())
                .is_some_and(|ask| ask.begin_confirm_edit(focus)),
        };
    }
    let highlight = ask.highlight.get(ask.current).copied().unwrap_or(0);
    // 焦点在「其他」：原地进入行内编辑（再次回车才确认文本）。
    if highlight == ask.other_row() {
        return state
            .pane_mut_anywhere(pane)
            .and_then(|target| target.lx.ask.as_mut())
            .is_some_and(AskState::begin_edit);
    }
    let multi = ask.question().is_some_and(|question| question.multi_select);
    let single_only = ask.is_single_select_only();
    let (chosen, follow) = {
        let Some(ask) = state
            .pane_mut_anywhere(pane)
            .and_then(|target| target.lx.ask.as_mut())
        else {
            return false;
        };
        let chosen = ask.choose(highlight);
        let follow = if !chosen || multi {
            Follow::None
        } else if single_only {
            Follow::Submit
        } else {
            Follow::Next
        };
        (chosen, follow)
    };
    match follow {
        Follow::Submit => submit_all(state, pane) || chosen,
        Follow::Next => {
            state
                .pane_mut_anywhere(pane)
                .and_then(|target| target.lx.ask.as_mut())
                .is_some_and(AskState::next_step)
                || chosen
        }
        Follow::None => chosen,
    }
}

/// 提交门：全部作答才提交；否则窗格内提示并跳到第一个未答题。
fn submit_or_warn(state: &mut AppState, pane: PaneId) -> bool {
    let Some(ask) = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.ask.as_ref())
    else {
        return false;
    };
    if ask.all_answered() {
        return submit_all(state, pane);
    }
    let first_unanswered =
        (0..ask.questions.len()).find(|index| ask.is_required(*index) && !ask.answered(*index));
    hint(state, pane, ASK_TOAST_ANSWER_REQUIRED);
    if let Some(index) = first_unanswered
        && let Some(ask) = state
            .pane_mut_anywhere(pane)
            .and_then(|target| target.lx.ask.as_mut())
    {
        ask.goto_tab(index);
    }
    true
}

/// 空答案提示：窗格内 toast（不抢全局槽、不写草稿）。
fn hint(state: &mut AppState, pane: PaneId, message: &'static str) {
    crate::app::update::show_lx_toast(
        state,
        pane,
        Toast::new(ToastKind::Warning, message, None, std::time::Instant::now()),
    );
}

/// 本次按键会写入的字节数（只有插入类命令会增长手写缓冲）。
fn inserted_bytes(command: &LxInput) -> Option<usize> {
    match command {
        LxInput::Char(ch) => Some(ch.len_utf8()),
        LxInput::Newline | LxInput::EnterFolder => Some(1),
        _ => None,
    }
}

/// 编辑态按键：编辑子集转发给独立缓冲，`Enter` 提交文本，`Esc` 只退出编辑。
///
/// `Tab`/`Shift+Tab` 与 `↑` 在首个视觉行都会先离开编辑框，再按 `opencode` 的
/// 行为切 tab / 上移高亮；文本非空即提交（空文本视为放弃）。
fn apply_edit_input(state: &mut AppState, pane: PaneId, command: LxInput) -> bool {
    let scrolled = state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.ask.as_mut())
        .is_some_and(|ask| ask.viewport.take().is_some());
    let confirm = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.ask.as_ref())
        .is_some_and(AskState::is_confirm);
    let changed = match command {
        LxInput::Enter => commit_edit(state, pane),
        // Shift+Enter / Ctrl+Enter：换行。
        LxInput::Newline | LxInput::EnterFolder => editor_edit(state, pane, command),
        // Tab / Shift+Tab：提交（或丢弃空文本）并切 tab。
        LxInput::Tab => leave_edit(state, pane) | step(state, pane, true),
        LxInput::PrevStep => leave_edit(state, pane) | step(state, pane, false),
        // ↑ 在输入框首个视觉行：Submit 备注框移到上一槽位；其余离开编辑框并上移高亮。
        LxInput::Up => {
            let (at_top, zero_options) = state
                .pane_anywhere(pane)
                .and_then(|target| target.lx.ask.as_ref())
                .map_or((false, false), |ask| {
                    (
                        ask.editor()
                            .is_some_and(|editor| editor.cursor_visual().0 == 0),
                        ask.question()
                            .is_some_and(|question| question.options.is_empty()),
                    )
                });
            if !at_top {
                return editor_edit(state, pane, command) || scrolled;
            }
            if confirm {
                let left = leave_edit(state, pane);
                let moved = state
                    .pane_mut_anywhere(pane)
                    .and_then(|target| target.lx.ask.as_mut())
                    .is_some_and(|ask| ask.move_confirm_focus(-1));
                left | moved
            } else {
                if zero_options {
                    return scrolled;
                }
                let left = leave_edit(state, pane);
                let moved = state
                    .pane_mut_anywhere(pane)
                    .and_then(|target| target.lx.ask.as_mut())
                    .is_some_and(|ask| ask.move_highlight(-1));
                left | moved
            }
        }
        // ↓ 在编辑框内：Submit 备注框在末视觉行离开编辑并移到下一槽位；其余下移一个视觉行。
        LxInput::Down => {
            if confirm {
                let at_bottom = state
                    .pane_anywhere(pane)
                    .and_then(|target| target.lx.ask.as_ref())
                    .and_then(AskState::editor)
                    .is_some_and(|editor| {
                        let (row, _) = editor.cursor_visual();
                        row.saturating_add(1) >= editor.visual_rows().len().max(1)
                    });
                if at_bottom {
                    let left = leave_edit(state, pane);
                    let moved = state
                        .pane_mut_anywhere(pane)
                        .and_then(|target| target.lx.ask.as_mut())
                        .is_some_and(|ask| ask.move_confirm_focus(1));
                    left | moved
                } else {
                    editor_edit(state, pane, command) || scrolled
                }
            } else {
                state
                    .pane_mut_anywhere(pane)
                    .and_then(|target| target.lx.ask.as_mut())
                    .and_then(AskState::editor_mut)
                    .is_some_and(|editor| {
                        editor.move_down();
                        true
                    })
            }
        }
        // Esc：异步题/普通题只退出编辑（异步题不取消也不打断主轮）；单题自由文本
        // 走取消/停止路由（外部取消 elicitation，原生沿用双击停止）。
        LxInput::Escape => {
            let async_mode = state
                .pane_anywhere(pane)
                .and_then(|target| target.lx.ask.as_ref())
                .is_some_and(|ask| ask.async_mode);
            let single_free_text = state
                .pane_anywhere(pane)
                .and_then(|target| target.lx.ask.as_ref())
                .is_some_and(AskState::is_single_free_text);
            if single_free_text && !async_mode {
                cancel_or_escape(state, pane)
            } else {
                state
                    .pane_mut_anywhere(pane)
                    .and_then(|target| target.lx.ask.as_mut())
                    .is_some_and(AskState::cancel_edit)
            }
        }
        command => editor_edit(state, pane, command),
    };
    changed || scrolled
}

/// 把编辑类命令转发给手写缓冲。
fn editor_edit(state: &mut AppState, pane: PaneId, command: LxInput) -> bool {
    if super::super::pane::is_select_command(command) {
        let clear_others = command == LxInput::SelectAll
            || state
                .pane_anywhere(pane)
                .and_then(|target| target.lx.ask.as_ref())
                .and_then(AskState::editor)
                .is_some_and(|editor| !editor.has_text_selection());
        if clear_others {
            crate::app::update::clear_selection(state);
        }
    }
    state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.ask.as_mut())
        .is_some_and(|ask| {
            ask.editor_mut()
                .is_some_and(|editor| super::super::pane::apply_editor_edit(editor, command))
        })
}

/// 离开编辑框：非空即提交，空文本视为未作答；返回原本是否在编辑。
fn leave_edit(state: &mut AppState, pane: PaneId) -> bool {
    state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.ask.as_mut())
        .is_some_and(|ask| {
            let editing = ask.editing;
            if ask.is_confirm() {
                ask.cancel_edit();
            } else if ask
                .editor()
                .is_some_and(|editor| !editor.text().trim().is_empty())
            {
                ask.commit_edit();
            } else {
                ask.cancel_edit();
            }
            editing
        })
}

/// 切到下一个/上一个 tab（`Tab` 与 `Shift+Tab` 共用）。
fn step(state: &mut AppState, pane: PaneId, forward: bool) -> bool {
    state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.ask.as_mut())
        .is_some_and(|ask| {
            if forward {
                ask.next_step()
            } else {
                ask.prev_step()
            }
        })
}

/// `Enter` 提交手写文本：多选留在本题，单选按 tab 规则前进或提交，
/// 单题纯自由文本（0 选项）直接提交；0 选项必填题空回车保留编辑态并提示。
fn commit_edit(state: &mut AppState, pane: PaneId) -> bool {
    let Some(ask) = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.ask.as_ref())
    else {
        return false;
    };
    let multi = ask.question().is_some_and(|question| question.multi_select);
    let single_only = ask.is_single_select_only();
    let single_free_text = ask.is_single_free_text();
    let zero_option_required = ask
        .question()
        .is_some_and(|question| question.options.is_empty())
        && ask.is_required(ask.current);
    let committed = {
        let Some(ask) = state
            .pane_mut_anywhere(pane)
            .and_then(|target| target.lx.ask.as_mut())
        else {
            return false;
        };
        ask.commit_edit()
    };
    if !committed {
        if zero_option_required {
            hint(state, pane, ASK_TOAST_ANSWER_REQUIRED);
            return true;
        }
        return false;
    }
    if multi {
        return true;
    }
    if single_only || single_free_text {
        return submit_all(state, pane) || committed;
    }
    step(state, pane, true) || committed
}

/// 粘贴：仅编辑态写入手写缓冲；超过单题上限**整次拒绝**（绝不截断造假）。
///
/// 列表态吞掉（返回 false）：用户不可见的草稿一个字节都不能动。
pub fn apply_ask_paste(state: &mut AppState, pane: PaneId, text: &str) -> bool {
    let Some(ask) = state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.ask.as_mut())
    else {
        return false;
    };
    if !ask.editing {
        return false;
    }
    ask.viewport = None;
    let Some(editor) = ask.editor_mut() else {
        return false;
    };
    // 判定与写入同一口径（净化后长度），超限整次拒绝。
    let inserted = editor.insert_str(text);
    if !inserted {
        // 超限整次拒绝：用户不可见的半截答案比没有答案更糟。
        hint(state, pane, ASK_HINT_TOO_LONG);
    }
    inserted
}

/// 面板内鼠标点击（几何由渲染层 `layout()` 提供，事件层不重算）。
pub fn apply_ask_click(state: &mut AppState, pane: PaneId, hit: AskHit) -> bool {
    match hit {
        AskHit::Tab(index) => {
            let left = leave_edit(state, pane);
            let already_on_confirm = state
                .pane_anywhere(pane)
                .and_then(|target| target.lx.ask.as_ref())
                .is_some_and(|ask| ask.is_confirm() && index >= ask.questions.len());
            if already_on_confirm {
                return left | submit_or_warn(state, pane);
            }
            let switched = state
                .pane_mut_anywhere(pane)
                .and_then(|target| target.lx.ask.as_mut())
                .is_some_and(|ask| ask.goto_tab(index));
            left | switched
        }
        AskHit::ReviewNote(index) => state
            .pane_mut_anywhere(pane)
            .and_then(|target| target.lx.ask.as_mut())
            .is_some_and(|ask| {
                ask.begin_confirm_edit(crate::app::state::ConfirmFocus::QuestionNote(index))
            }),
        AskHit::OverallNote => state
            .pane_mut_anywhere(pane)
            .and_then(|target| target.lx.ask.as_mut())
            .is_some_and(|ask| {
                ask.begin_confirm_edit(crate::app::state::ConfirmFocus::OverallNote)
            }),
        AskHit::SubmitButton => {
            let left = leave_edit(state, pane);
            let focused = state
                .pane_mut_anywhere(pane)
                .and_then(|target| target.lx.ask.as_mut())
                .is_some_and(|ask| {
                    ask.editing = false;
                    ask.confirm_focus = crate::app::state::ConfirmFocus::SubmitButton;
                    ask.viewport = None;
                    true
                });
            left | focused | submit_or_warn(state, pane)
        }
        AskHit::Option(index) => click_option(state, pane, index),
        AskHit::Other => {
            let Some(ask) = state
                .pane_mut_anywhere(pane)
                .and_then(|target| target.lx.ask.as_mut())
            else {
                return false;
            };
            let moved = ask.set_highlight(ask.other_row());
            let editing = ask.begin_edit();
            moved | editing
        }
        AskHit::PrevAsyncAsk => {
            let left = leave_edit(state, pane);
            left | rotate_prev_async_ask(state, pane)
        }
        AskHit::NextAsyncAsk => {
            let left = leave_edit(state, pane);
            left | rotate_next_async_ask(state, pane)
        }
    }
}

/// 鼠标点选项：先确认可能存在的行内编辑，再选中；单选立即前进或提交。
fn click_option(state: &mut AppState, pane: PaneId, index: usize) -> bool {
    let left = leave_edit(state, pane);
    let (changed, follow) = {
        let Some(ask) = state
            .pane_mut_anywhere(pane)
            .and_then(|target| target.lx.ask.as_mut())
        else {
            return left;
        };
        let moved = ask.set_highlight(index);
        let chosen = ask.choose(index);
        let multi = ask.question().is_some_and(|question| question.multi_select);
        let single_only = ask.is_single_select_only();
        let follow = if !chosen || multi {
            Follow::None
        } else if single_only {
            Follow::Submit
        } else {
            Follow::Next
        };
        (moved | chosen, follow)
    };
    match follow {
        Follow::Submit => submit_all(state, pane) || changed,
        Follow::Next => step(state, pane, true) || changed,
        Follow::None => changed,
    }
}

/// 面板内的滚轮：选项与角色画预览共用同一个视口，滚轮只滚它、**绝不动高亮**。
///
/// **选项区滚轮绝不动高亮**（与 `@` 提及面板、`/` 命令面板的 `PanelWindow.viewport`
/// 同一语义）：滚轮是"浏览"，移动高亮是"选择"，两者混在一起会让滚到哪就选到哪。
///
/// `window` 是渲染层给出的 `(窗口起点, 总行数, 可视行数)`，事件层不重算几何；
/// 拿不到几何时吞掉滚轮（返回 false），绝不猜一个基准去挪状态。
pub fn apply_ask_wheel(
    state: &mut AppState,
    pane: PaneId,
    zone: AskWheelZone,
    direction: isize,
    window: Option<(usize, usize, usize)>,
) -> bool {
    let Some(ask) = state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.ask.as_mut())
    else {
        return false;
    };
    let Some((base, total, visible)) = window else {
        return false;
    };
    let delta = direction.saturating_mul(WHEEL_LINES);
    match zone {
        AskWheelZone::Options => ask.scroll_viewport(delta, base, total, visible),
        AskWheelZone::Preview => ask.scroll_preview(delta, base, total, visible),
    }
}

/// 唯一提交入口：全部题目都有答案才组装 `AskAnswers`、清面板并推效应。
///
/// 关面板前把用户作答等待时长补偿进本轮起点：`ask` 期间计时冻结，恢复后从
/// 提问前的已耗秒数继续，最终 `duration_ms` / `tok/s` 不含思考时间。
pub fn submit_all(state: &mut AppState, pane: PaneId) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(ask) = target.lx.ask.as_ref() else {
        return false;
    };
    if !ask.all_answered() {
        return false;
    }
    let mut answers: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut notes: BTreeMap<String, String> = BTreeMap::new();
    for (index, question) in ask.questions.iter().enumerate() {
        answers.insert(question.id.clone(), ask.answers_at(index));
        if let Some(note) = ask.question_notes.get(index) {
            let text = note.text();
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                notes.insert(question.id.clone(), trimmed.to_string());
            }
        }
    }
    let overall_note = {
        let text = ask.overall_note.text();
        let trimmed = text.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    };
    let submission = crate::chat::tools::AskSubmission {
        answers,
        notes,
        overall_note,
    };
    let async_mode = ask.async_mode;
    let key = ask.key.clone();
    let call_id = ask.call_id.clone();
    if async_mode {
        let Some(ask) = target.lx.pop_active_ask() else {
            return false;
        };
        let questions = ask.questions;
        // 异步等待不计入主轮耗时，也不触碰外部 OpenClaw / 主轮取消。
        state.effects.push(Effect::AnswerAsyncAsk {
            pane,
            call_id,
            questions,
            submission,
        });
        let _ = expand_async_ask(state, pane);
        return true;
    }
    let openclaw_id = if target.lx.openclaw.pending_question_id.as_deref() == Some(call_id.as_str())
    {
        target.lx.openclaw.pending_question_id.take()
    } else {
        None
    };
    let gateway_id = target.lx.openclaw.selected_gateway.clone();
    let Some(ask) = target.lx.pop_active_ask() else {
        return false;
    };
    // 只有主 Agent 的提问会计入主轮耗时；外部实例的等待不属于本轮。
    if ask.source.is_none() {
        ask.compensate_turn_clock(&mut target.lx.chat);
    }
    if let Some(oc_id) = openclaw_id {
        super::openclaw::resolve_openclaw_question(state, &gateway_id, oc_id, &submission.answers);
    } else {
        state.effects.push(Effect::AnswerAsk {
            key,
            call_id,
            submission,
        });
    }
    true
}
