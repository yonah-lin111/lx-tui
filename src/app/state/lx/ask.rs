//! 挂起的 `ask` 面板状态：题目、高亮、勾选、手写缓冲与滚动偏移。
//!
//! 边界：本模块只做**纯状态迁移**，不登记效应、不触发 IO、不读 `AppState`。作答提交
//! （推 `Effect::AnswerAsk`）与按键路由在 `app::update::chat::ask` 里完成。
//!
//! 草稿不变量：本结构持有完全独立的编辑缓冲 [`AskEditor`]，作答期间 `Lx.input`
//! 一个字节都不动。

use crate::chat::tools::ask::{AskQuestion, MAX_ASK_CUSTOM_BYTES};

mod queue;

use super::{Lx, LxRow, RequestKey};

/// Submit Tab 上的可聚焦槽位。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConfirmFocus {
    /// 第 `index` 道题下方的单题备注输入框（`0..questions.len()`）。
    QuestionNote(usize),
    /// 最底部的整轮 QA 总备注输入框。
    OverallNote,
    /// 最底部的最终 `Submit` 提交按钮（进入 Submit Tab 时的默认焦点）。
    #[default]
    SubmitButton,
}

/// 鼠标在 ask 面板上的命中（几何由渲染层 `layout()` 提供，事件层不重算）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskHit {
    /// Submit Tab：第 `index` 题下方的备注输入框。
    ReviewNote(usize),
    /// Submit Tab：最底部总备注输入框。
    OverallNote,
    /// Submit Tab：最底部 `Submit` 提交按钮。
    SubmitButton,
    /// 当前题的某个选项行（`0..options.len()`）。
    Option(usize),
    /// 固定最后一行的「其他」。
    Other,
    /// 题目标签（切到该题，状态保留）。
    Tab(usize),
    /// 顶栏左侧上一条异步提问切换按钮（`‹`）。
    PrevAsyncAsk,
    /// 顶栏右侧下一条异步提问切换按钮（`›`）。
    NextAsyncAsk,
}

/// 滚轮所在分区：选项列表与独立预览区各自滚动。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskWheelZone {
    Options,
    Preview,
}

/// 异步提问挂入队列的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskAsyncPushError {
    /// 已达同窗格待答上限 [`AskState::MAX_PENDING_ASYNC_ASKS`]。
    TooMany,
}

/// 当前挂起的一次提问。
#[derive(Debug)]
pub struct AskState {
    /// 归属键（作答 Effect 与归属校验用）。
    pub key: RequestKey,
    pub call_id: String,
    /// 提问来源头（外部实例为 `provider · title`，主 Agent 为 `None`）。
    pub source: Option<String>,
    pub questions: Vec<AskQuestion>,
    /// 每题是否必填（与 `questions` 等长；原生 `ask_user` 全 `true`，外部 Schema 按 `required` 映射）。
    pub required: Vec<bool>,
    pub current: usize,
    /// 提问挂起开始的毫秒时间戳：结束时把用户作答耗时从本轮耗时里剔除。
    pub started_at_ms: i64,
    /// 每题高亮行：`0..options.len()`，最后一行是「其他」。
    pub highlight: Vec<usize>,
    /// 每题已勾选项（按下标保存，顺序即勾选顺序）。
    pub selected: Vec<Vec<usize>>,
    /// 每题手写答案（独立编辑缓冲，绝不复用 `Lx.input`）。
    pub custom: Vec<AskEditor>,
    /// 每题手写文本是否计入答案（提交编辑态即计入；清空即不计入）。
    pub custom_on: Vec<bool>,
    /// 当前题是否处于编辑态。
    pub editing: bool,
    /// 是否为异步提问（由 `ask_async` 工具创建；不阻塞主轮、不占同步 `ChatStreams.asks`）。
    pub async_mode: bool,
    /// 异步题归属的稳定标识（工具调用 `call_id`）；同步题为 None。
    pub question_ref: Option<String>,
    /// 是否停在 `Submit` 汇总 tab（只有多题 / 单题多选才有）。
    ///
    /// 单题单选没有汇总 tab：选中即提交，`confirm` 恒为 `false`。
    pub confirm: bool,
    /// Submit Tab 每题下方的独立备注编辑器（与 `questions` 等长）。
    pub question_notes: Vec<AskEditor>,
    /// Submit Tab 最底部的整轮总备注编辑器（装箱避免 Lx 递归尺寸）。
    pub overall_note: Box<AskEditor>,
    /// Submit Tab 当前焦点槽位；进入 Submit Tab 时重置为 `SubmitButton`。
    pub confirm_focus: ConfirmFocus,
    /// 统一列表的滚动起点、总行数与可视行数（由事件循环按几何同步）。
    ///
    /// 选项与角色画预览现在是同一份可滚列表，`PageUp`/`PageDown` 在 `app/` 层
    /// 拿不到窗格几何，只能消费这里落下的上一帧窗口。
    pub list_scroll: usize,
    pub list_total: usize,
    pub list_visible: usize,
    /// 未扣减右侧滚动条列的行内编辑框基准宽度（列）；列表溢出时自动减 1 列与渲染对齐。
    base_editor_width: Option<u16>,
    /// 选项列表的显式滚动起点（行）；`None` 表示窗口跟随高亮。
    ///
    /// 语义与 `@` 提及面板、`/` 命令面板的 `PanelWindow.viewport` 一致：
    /// **滚轮只动它，不动高亮**。键盘移动/点击选中会把它清空，窗口重新跟随高亮。
    /// 之前把滚动从高亮推导，导致「滚轮 = 移高亮」，滚到哪就选到哪。
    pub viewport: Option<usize>,
    /// 独立预览区的垂直滚动起点、总行数与可视行数（由事件循环同步，供键盘翻页消费）。
    pub preview_scroll: usize,
    pub preview_total: usize,
    pub preview_visible: usize,
}

impl AskState {
    /// 「其他」行内输入框最多占用的视觉行数。
    pub const MAX_OTHER_EDIT_ROWS: usize = 3;

    /// 同窗格最多挂起的异步提问数（与单次 `ask` 题目上限一致）。
    pub const MAX_PENDING_ASYNC_ASKS: usize = 4;

    /// 以题目列表构造面板；每题初始高亮第 0 行、无勾选、无手写。
    ///
    /// 单题 0 选项（纯自由文本）直接进入编辑态：用户无需先按 `Enter` 命中 `Other...`。
    pub fn new(key: RequestKey, call_id: String, questions: Vec<AskQuestion>) -> Self {
        let count = questions.len();
        let editing = Self::starts_in_edit(&questions, 0);
        Self {
            key,
            call_id,
            source: None,
            questions,
            required: vec![true; count],
            current: 0,
            started_at_ms: crate::db::now_ms(),
            highlight: vec![0; count],
            selected: vec![Vec::new(); count],
            custom: (0..count).map(|_| AskEditor::new()).collect(),
            custom_on: vec![false; count],
            editing,
            async_mode: false,
            question_ref: None,
            confirm: false,
            question_notes: (0..count).map(|_| AskEditor::new()).collect(),
            overall_note: Box::new(AskEditor::new()),
            confirm_focus: ConfirmFocus::SubmitButton,
            list_scroll: 0,
            list_total: 0,
            list_visible: 0,
            base_editor_width: None,
            viewport: None,
            preview_scroll: 0,
            preview_total: 0,
            preview_visible: 0,
        }
    }

    /// 附带来源头（外部实例 `provider · title`）。
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    /// 构造异步提问面板（`async_mode = true`，记录工具调用 `call_id`）。
    pub fn new_async(key: RequestKey, call_id: String, questions: Vec<AskQuestion>) -> Self {
        let mut ask = Self::new(key, call_id, questions);
        ask.async_mode = true;
        ask.question_ref = Some(ask.call_id.clone());
        ask
    }

    /// 标记为异步提问并记录稳定归属；返回自身便于链式构造。
    pub fn with_async(mut self, call_id: impl Into<String>) -> Self {
        self.async_mode = true;
        self.question_ref = Some(call_id.into());
        self
    }

    /// 按 Schema `required` 设置每题是否必填（长度不足补 `true`，多余截断）。
    pub fn with_required(mut self, mut required: Vec<bool>) -> Self {
        required.resize(self.questions.len(), true);
        self.required = required;
        self
    }

    /// 指定题是否为必填（越界默认 `true`）。
    pub fn is_required(&self, index: usize) -> bool {
        self.required.get(index).copied().unwrap_or(true)
    }

    /// 该题是否为纯自由文本（0 选项）：进入即编辑，回车即提交。
    fn starts_in_edit(questions: &[AskQuestion], index: usize) -> bool {
        questions
            .get(index)
            .is_some_and(|question| question.options.is_empty())
    }

    /// 当前题。
    pub fn question(&self) -> Option<&AskQuestion> {
        self.questions.get(self.current)
    }

    /// 唯一一题且非多选：没有 tab 栏、没有 `Submit` 汇总。
    fn single_question_without_tabs(&self) -> bool {
        self.questions.len() == 1
            && self
                .questions
                .first()
                .is_some_and(|question| !question.multi_select)
    }

    /// 唯一一题且为单选：选中即提交（0 选项的纯自由文本不算单选）。
    pub fn is_single_select_only(&self) -> bool {
        self.single_question_without_tabs()
            && self
                .questions
                .first()
                .is_some_and(|question| !question.options.is_empty())
    }

    /// 唯一一题且为纯自由文本（0 选项）：进入即编辑，回车提交。
    pub fn is_single_free_text(&self) -> bool {
        self.single_question_without_tabs()
            && self
                .questions
                .first()
                .is_some_and(|question| question.options.is_empty())
    }

    /// 是否停在 `Submit` 汇总 tab（单题无 tab，永远不是）。
    pub fn is_confirm(&self) -> bool {
        !self.single_question_without_tabs() && self.confirm
    }

    /// 当前题可被 `↑`/`↓` 高亮的逻辑条目数：选项 + 「其他」。
    ///
    /// `Submit` 汇总 tab 没有任何可高亮项（`↑`/`↓` 在那里是滚动）。
    pub fn row_count(&self) -> usize {
        if self.is_confirm() {
            return 0;
        }
        self.question()
            .map_or(0, |question| question.options.len() + 1)
    }

    /// 「其他」行的逻辑下标。
    pub fn other_row(&self) -> usize {
        self.question().map_or(0, |question| question.options.len())
    }

    /// 当前题当前答案：勾选项按勾选顺序在前，手写文本（若有）在最后，已去重。
    pub fn current_answers(&self) -> Vec<String> {
        self.answers_at(self.current)
    }

    /// 指定题的当前答案（提交时逐题汇总，不依赖 `current`）。
    pub fn answers_at(&self, index: usize) -> Vec<String> {
        let Some(question) = self.questions.get(index) else {
            return Vec::new();
        };
        let mut answers: Vec<String> = self
            .selected
            .get(index)
            .map(|selected| {
                selected
                    .iter()
                    .filter_map(|option| question.options.get(*option))
                    .map(|option| option.label.clone())
                    .collect()
            })
            .unwrap_or_default();
        if self.custom_on.get(index).copied().unwrap_or(false) {
            let text = self
                .custom
                .get(index)
                .map(AskEditor::text)
                .unwrap_or_default();
            let text = text.trim();
            if !text.is_empty() && !answers.iter().any(|answer| answer == text) {
                answers.push(text.to_string());
            }
        }
        answers
    }

    /// 选/取消选中一行：选项行按单选/多选规则处理，最后一行进入编辑态。
    ///
    /// 单选：设为唯一勾选并清空该题手写答案（先勾后写、先写后勾都只留一个答案）。
    /// 多选：切换该选项，勾选与手写可共存。
    pub fn choose(&mut self, index: usize) -> bool {
        let Some(question) = self.question() else {
            return false;
        };
        let other = question.options.len();
        if index > other {
            return false;
        }
        if index == other {
            return self.begin_edit();
        }
        let multi = question.multi_select;
        let current = self.current;
        if multi {
            let selected = &mut self.selected[current];
            if let Some(position) = selected.iter().position(|item| *item == index) {
                selected.remove(position);
            } else {
                selected.push(index);
            }
        } else {
            self.selected[current] = vec![index];
            self.clear_custom(current);
        }
        self.viewport = None;
        true
    }

    /// 移动高亮：在 `0..row_count` 上**循环**（对齐 `opencode` 的
    /// `(selected + delta + total) % total`），滚动视口交还给高亮。
    ///
    /// 必须清视口：高亮滚出可视区后按到边界方向键时只会绕回另一端，若不清，
    /// 窗口不会回来——键盘看起来"完全没反应"，用户唯一的出路是继续盲目滚轮。
    pub fn move_highlight(&mut self, delta: isize) -> bool {
        let len = self.row_count();
        if len == 0 {
            return false;
        }
        let current = self.highlight[self.current].min(len - 1);
        let next = (current as isize)
            .saturating_add(delta)
            .rem_euclid(len as isize) as usize;
        let moved = next != self.highlight[self.current];
        self.highlight[self.current] = next;
        if moved {
            self.preview_scroll = 0;
        }
        let had_viewport = self.viewport.take().is_some();
        moved || had_viewport
    }

    /// 设置高亮行（鼠标点击 / 快捷键）；越界返回 false。
    pub fn set_highlight(&mut self, index: usize) -> bool {
        if index >= self.row_count() {
            return false;
        }
        // 选中/悬停高亮后窗口跟随高亮，滚轮留下的显式视口作废。
        let scrolled = self.viewport.take().is_some();
        if index == self.highlight[self.current] {
            return scrolled;
        }
        self.highlight[self.current] = index;
        self.preview_scroll = 0;
        true
    }

    /// 进入「其他」编辑态，光标落在文本末尾。
    pub fn begin_edit(&mut self) -> bool {
        if self.row_count() == 0 {
            return false;
        }
        self.highlight[self.current] = self.other_row();
        self.viewport = None;
        self.preview_scroll = 0;
        if let Some(editor) = self.custom.get_mut(self.current) {
            editor.clear_text_selection();
            editor.set_cursor_end();
        }
        self.editing = true;
        true
    }

    /// 提交手写文本并退出编辑：非空即计入答案；空文本视为未作答。
    ///
    /// 0 选项题按必填/可选区分：必填空确认保持编辑态并返回 `false`；可选空确认
    /// 清空手写开关、退出编辑并返回 `true` 以便直接提交或前进。
    /// 单选下提交手写答案会清空该题勾选（保证「单选 = 一个答案」）。
    pub fn commit_edit(&mut self) -> bool {
        if !self.editing {
            return false;
        }
        if self.is_confirm() {
            return self.finish_confirm_edit();
        }
        let current = self.current;
        let zero_options = self
            .question()
            .is_some_and(|question| question.options.is_empty());
        let text = self
            .custom
            .get(current)
            .map(|editor| editor.text().trim().to_string())
            .unwrap_or_default();
        if text.is_empty() && zero_options && self.is_required(current) {
            self.custom_on[current] = false;
            return false;
        }
        self.editing = false;
        if let Some(editor) = self.custom.get_mut(current) {
            editor.clear_text_selection();
        }
        if text.is_empty() {
            self.custom_on[current] = false;
            if zero_options && !self.is_required(current) {
                if self
                    .question()
                    .is_some_and(|question| !question.multi_select)
                {
                    self.selected[current].clear();
                }
                return true;
            }
            return false;
        }
        self.custom_on[current] = true;
        if self
            .question()
            .is_some_and(|question| !question.multi_select)
        {
            self.selected[current].clear();
        }
        true
    }

    /// 退出编辑态，文本保留（`Esc` 语义）。
    pub fn cancel_edit(&mut self) -> bool {
        if self.is_confirm() {
            if let Some(editor) = self.active_editor_mut() {
                editor.clear_text_selection();
            }
        } else if let Some(editor) = self.custom.get_mut(self.current) {
            editor.clear_text_selection();
        }
        std::mem::replace(&mut self.editing, false)
    }

    /// 退出 Submit Tab 备注编辑态，保留已输入文本；返回原本是否在编辑。
    pub fn finish_confirm_edit(&mut self) -> bool {
        if !self.is_confirm() {
            return false;
        }
        if let Some(editor) = self.active_editor_mut() {
            editor.clear_text_selection();
        }
        std::mem::replace(&mut self.editing, false)
    }

    /// Submit Tab 焦点在槽位序列 `[Q0 note, …, QN note, Overall note, Submit]` 中的下标。
    fn confirm_focus_index(&self) -> usize {
        match self.confirm_focus {
            ConfirmFocus::QuestionNote(index) => index.min(self.questions.len().saturating_sub(1)),
            ConfirmFocus::OverallNote => self.questions.len(),
            ConfirmFocus::SubmitButton => self.questions.len().saturating_add(1),
        }
    }

    /// 在 Submit Tab 焦点槽位间移动（边界钳制）；返回是否产生变化。
    pub fn move_confirm_focus(&mut self, delta: isize) -> bool {
        if !self.is_confirm() {
            return false;
        }
        let total = self.questions.len().saturating_add(2);
        let current = self.confirm_focus_index();
        let next = (current as isize)
            .saturating_add(delta)
            .clamp(0, total.saturating_sub(1) as isize) as usize;
        let next_focus = if next < self.questions.len() {
            ConfirmFocus::QuestionNote(next)
        } else if next == self.questions.len() {
            ConfirmFocus::OverallNote
        } else {
            ConfirmFocus::SubmitButton
        };
        let changed = next_focus != self.confirm_focus;
        self.confirm_focus = next_focus;
        let had_viewport = self.viewport.take().is_some();
        changed || had_viewport
    }

    /// 聚焦 Submit Tab 的某个备注输入框并进入编辑态（光标落到末尾）。
    pub fn begin_confirm_edit(&mut self, focus: ConfirmFocus) -> bool {
        if !self.is_confirm() || focus == ConfirmFocus::SubmitButton {
            return false;
        }
        if self.editing {
            self.cancel_edit();
        }
        self.confirm_focus = focus;
        self.viewport = None;
        self.preview_scroll = 0;
        if let Some(editor) = self.active_editor_mut() {
            editor.clear_text_selection();
            editor.set_cursor_end();
        }
        self.editing = true;
        true
    }

    /// tab 总数：单题无 tab（恒 1），其余为「题目数 + Submit 汇总」。
    pub fn tab_len(&self) -> usize {
        if self.single_question_without_tabs() {
            1
        } else {
            self.questions.len().saturating_add(1)
        }
    }

    /// 指定题是否已有答案（勾选或已提交的手写文本）。
    pub fn answered(&self, index: usize) -> bool {
        !self.answers_at(index).is_empty()
    }

    /// 指定题是否已作答（Tab 已答标记与 `Submit` 汇总共用同一口径）。
    pub fn is_question_answered(&self, index: usize) -> bool {
        self.answered(index)
    }

    /// 是否全部必填题目都已作答（提交汇总的放行条件）。
    pub fn all_answered(&self) -> bool {
        (0..self.questions.len()).all(|index| !self.is_required(index) || self.answered(index))
    }

    /// 切到指定 tab；题目越界钳到末题，`questions.len()` 是 `Submit` 汇总。
    ///
    /// 与 `opencode` 的 `selectTab` 一致：切 tab 一律清滚动视口，并恢复该题的高亮
    /// （否则回车会默认选中第 1 项、悄悄覆盖用户之前的选择）。落在 0 选项的纯自由
    /// 文本题上时自动进入编辑态，用户可直接键入。
    pub fn goto_tab(&mut self, index: usize) -> bool {
        if !self.single_question_without_tabs() && index >= self.questions.len() {
            if self.confirm {
                return false;
            }
            self.clear_all_text_selections();
            self.confirm = true;
            self.confirm_focus = ConfirmFocus::SubmitButton;
            self.editing = false;
            self.viewport = None;
            self.preview_scroll = 0;
            return true;
        }
        let index = index.min(self.questions.len().saturating_sub(1));
        if index == self.current && !self.confirm {
            return false;
        }
        self.clear_all_text_selections();
        self.current = index;
        self.confirm = false;
        self.confirm_focus = ConfirmFocus::SubmitButton;
        self.editing = Self::starts_in_edit(&self.questions, index);
        self.viewport = None;
        self.preview_scroll = 0;
        self.restore_highlight();
        true
    }

    /// 回到某题时把高亮落到已选答案上（opencode 的 `pickFocus`）：
    /// 否则回车会默认选中第 1 项，悄悄覆盖用户之前的选择。
    fn restore_highlight(&mut self) {
        let current = self.current;
        let highlight = if self.custom_on.get(current).copied().unwrap_or(false) {
            self.other_row()
        } else {
            self.selected
                .get(current)
                .and_then(|picked| picked.first().copied())
                .unwrap_or(0)
        };
        if let Some(slot) = self.highlight.get_mut(current) {
            *slot = highlight;
        }
    }

    /// 前进一个 tab：题目 → 下一题 → `Submit` 汇总 → 回到第 1 题（循环）。
    ///
    /// 单题（单选 / 纯自由文本）没有 tab 可切，返回 false。
    pub fn next_step(&mut self) -> bool {
        if self.single_question_without_tabs() {
            return false;
        }
        if self.is_confirm() {
            return self.goto_tab(0);
        }
        if self.current + 1 < self.questions.len() {
            self.goto_tab(self.current + 1)
        } else {
            self.goto_tab(self.questions.len())
        }
    }

    /// 后退一个 tab：`Submit` 汇总 → 末题 → 上一题 → `Submit` 汇总（循环）。
    pub fn prev_step(&mut self) -> bool {
        if self.single_question_without_tabs() {
            return false;
        }
        if self.is_confirm() {
            return self.goto_tab(self.questions.len().saturating_sub(1));
        }
        if self.current > 0 {
            self.goto_tab(self.current - 1)
        } else {
            self.goto_tab(self.questions.len())
        }
    }

    /// 当前高亮选项的预览文本（高亮在 `Other` 时没有预览）。
    pub fn preview(&self) -> Option<&str> {
        let highlight = *self.highlight.get(self.current)?;
        self.question()?.options.get(highlight)?.preview.as_deref()
    }

    /// 同步统一列表的 `(滚动起点, 总行数, 可视行数)`（事件循环按几何写入）。
    ///
    /// 列表溢出出现右侧滚动条时，行宽收窄 1 列：这里同步调整 `AskEditor` 的软折行宽度，
    /// 保证 `editor.visual_rows()` 与 `draw_other` 的正文列宽严格同源。
    pub fn sync_list_window(&mut self, scroll: usize, total: usize, visible: usize) -> bool {
        let mut changed =
            self.list_scroll != scroll || self.list_total != total || self.list_visible != visible;
        self.list_scroll = scroll;
        self.list_total = total;
        self.list_visible = visible;
        if let Some(base) = self.base_editor_width {
            let effective = if visible > 0 && total > visible {
                base.saturating_sub(1).max(1)
            } else {
                base
            };
            changed |= self.sync_editor_width(effective);
        }
        changed
    }

    /// 直接将手写缓冲宽度同步为渲染层给出的精确正文列宽（已含滚动条列扣减）。
    pub fn sync_editor_width(&mut self, width: u16) -> bool {
        let width = width.max(1);
        let rows = Self::MAX_OTHER_EDIT_ROWS as u16;
        let mut changed = false;
        for editor in self
            .custom
            .iter_mut()
            .chain(self.question_notes.iter_mut())
            .chain(std::iter::once(self.overall_note.as_mut()))
        {
            if editor.width() != width {
                editor.resize(width, rows);
                changed = true;
            }
        }
        changed
    }

    /// 按行滚动统一列表（`Submit` 汇总 tab 的 `↑`/`↓`）；返回视口是否变化。
    pub fn scroll_window(&mut self, delta: isize) -> bool {
        let base = self.viewport.unwrap_or(self.list_scroll);
        self.scroll_viewport(delta, base, self.list_total, self.list_visible)
    }

    /// 按一屏滚动（`PageUp`/`PageDown`）：若选项装得下而预览区溢出，自动滚动预览区；否则滚动选项列表。
    pub fn scroll_page(&mut self, direction: isize) -> bool {
        let list_overflows = self.list_visible > 0 && self.list_total > self.list_visible;
        let preview_overflows =
            self.preview_visible > 0 && self.preview_total > self.preview_visible;
        if !list_overflows && preview_overflows {
            let step = isize::try_from(self.preview_visible.max(1)).unwrap_or(isize::MAX);
            return self.scroll_preview(
                direction.saturating_mul(step),
                self.preview_scroll,
                self.preview_total,
                self.preview_visible,
            );
        }
        let step = isize::try_from(self.list_visible.max(1)).unwrap_or(isize::MAX);
        self.scroll_window(direction.saturating_mul(step))
    }

    /// 同步独立预览区的 `(滚动起点, 总行数, 可视行数)`（事件循环按几何写入）。
    pub fn sync_preview_window(&mut self, window: Option<(usize, usize, usize)>) -> bool {
        let (scroll, total, visible) = window.unwrap_or((0, 0, 0));
        let changed = self.preview_scroll != scroll
            || self.preview_total != total
            || self.preview_visible != visible;
        self.preview_scroll = scroll;
        self.preview_total = total;
        self.preview_visible = visible;
        changed
    }

    /// 滚轮滚动选项列表：只动显式视口，**不动高亮**（与 `@`/`/` 面板同语义）。
    ///
    /// `base` 是当前窗口起点（由渲染层给出，事件层不重算）；`total` 是列表总行数。
    /// 返回视口是否变化。列表装得下时返回 false，滚轮被吞掉但不产生虚假位移。
    pub fn scroll_viewport(
        &mut self,
        delta: isize,
        base: usize,
        total: usize,
        visible: usize,
    ) -> bool {
        if total == 0 || visible == 0 || total <= visible {
            return false;
        }
        let max = total.saturating_sub(visible);
        let next = (base.min(max) as isize)
            .saturating_add(delta)
            .clamp(0, max as isize) as usize;
        let changed = next != base;
        self.viewport = Some(next);
        changed
    }

    /// 选项列表的显式视口起点；`None` 表示窗口跟随高亮。
    pub fn viewport(&self) -> Option<usize> {
        self.viewport
    }

    /// 独立预览区当前滚动起点（行）。
    pub fn preview_scroll(&self) -> usize {
        self.preview_scroll
    }

    /// 滚轮滚动独立预览区：不动高亮与选项列表视口，装得下时返回 false。
    pub fn scroll_preview(
        &mut self,
        delta: isize,
        base: usize,
        total: usize,
        visible: usize,
    ) -> bool {
        if total == 0 || visible == 0 || total <= visible {
            return false;
        }
        let max = total.saturating_sub(visible);
        let next = (base.min(max) as isize)
            .saturating_add(delta)
            .clamp(0, max as isize) as usize;
        let changed = next != base;
        self.preview_scroll = next;
        changed
    }

    /// 当前活动编辑器：题目页为当前题手写缓冲，Submit Tab 为聚焦的备注/总备注输入框。
    pub fn active_editor(&self) -> Option<&AskEditor> {
        if self.is_confirm() {
            match self.confirm_focus {
                ConfirmFocus::QuestionNote(index) => self.question_notes.get(index),
                ConfirmFocus::OverallNote => Some(self.overall_note.as_ref()),
                ConfirmFocus::SubmitButton => None,
            }
        } else {
            self.custom.get(self.current)
        }
    }

    /// 当前活动编辑器（可变）。
    pub fn active_editor_mut(&mut self) -> Option<&mut AskEditor> {
        if self.is_confirm() {
            match self.confirm_focus {
                ConfirmFocus::QuestionNote(index) => self.question_notes.get_mut(index),
                ConfirmFocus::OverallNote => Some(self.overall_note.as_mut()),
                ConfirmFocus::SubmitButton => None,
            }
        } else {
            self.custom.get_mut(self.current)
        }
    }

    /// 该题手写缓冲（供编辑态按键/粘贴使用）。
    pub fn editor_mut(&mut self) -> Option<&mut AskEditor> {
        self.active_editor_mut()
    }

    /// 当前题手写缓冲（只读；渲染编辑框用）。
    pub fn editor(&self) -> Option<&AskEditor> {
        self.active_editor()
    }

    /// 清除全部题目手写缓冲与 Submit 备注的文本选区。
    pub fn clear_all_text_selections(&mut self) {
        for editor in &mut self.custom {
            editor.clear_text_selection();
        }
        for editor in &mut self.question_notes {
            editor.clear_text_selection();
        }
        self.overall_note.clear_text_selection();
    }

    /// 同步全部手写缓冲的软换行宽度与可视高度。
    ///
    /// 渲染宽度与折行宽度必须同源：创建面板时按输入框宽度初始化，窗格 resize 时
    /// 由 `resize_panes` 用面板内行内输入框的基准宽度同步，绘制前再由 `sync_list_window`
    /// 按是否溢出出现滚动条扣减 1 列。
    ///
    /// 可视高度恒夹在 `1..=MAX_OTHER_EDIT_ROWS`：`Other` 原地最多展开 3 行。
    pub fn resize_editor(&mut self, width: u16, height: u16) {
        let base = width.max(1);
        self.base_editor_width = Some(base);
        let effective = if self.list_visible > 0 && self.list_total > self.list_visible {
            base.saturating_sub(1).max(1)
        } else {
            base
        };
        let rows = height.clamp(1, Self::MAX_OTHER_EDIT_ROWS as u16);
        for editor in self
            .custom
            .iter_mut()
            .chain(self.question_notes.iter_mut())
            .chain(std::iter::once(self.overall_note.as_mut()))
        {
            editor.resize(effective, rows);
        }
    }

    /// 把用户作答等待时长补偿进本轮起点：`ask` 期间不计入 Agent 耗时与 tok/s。
    pub fn compensate_turn_clock(&self, chat: &mut super::LxChat) {
        let paused_ms = crate::db::now_ms()
            .saturating_sub(self.started_at_ms)
            .max(0);
        chat.compensate_turn_clock(paused_ms);
    }

    /// 清空某题手写答案（文本 + 计入标记）。
    fn clear_custom(&mut self, index: usize) {
        if let Some(editor) = self.custom.get_mut(index) {
            editor.clear();
        }
        self.custom_on[index] = false;
    }
}

/// 独立编辑缓冲：包一层空 `Lx`，只暴露文本编辑 API。
///
/// 复用理由：软换行、宽字符、撤销/重做、词移动、粘贴等逻辑全部已在 [`Lx`] 里，
/// 另写一份必然漂移。这里构造一个空 `Lx`（chat/rewind/task 等字段恒为空），
/// 只把编辑命令转发进去。**不实现 `DerefMut`**：防止误写 `chat`/`rewind` 等字段。
#[derive(Debug)]
pub struct AskEditor(Lx);

impl Default for AskEditor {
    fn default() -> Self {
        Self::new()
    }
}

impl AskEditor {
    pub fn new() -> Self {
        let mut lx = Lx::plain();
        lx.resize(u16::MAX, AskState::MAX_OTHER_EDIT_ROWS as u16);
        Self(lx)
    }

    /// 当前文本：与 [`Self::visual_rows`]/[`Self::cursor_visual`] 同一份原始缓冲。
    ///
    /// 不用 `serialized_input()`：那是给 shell 草稿用的（会补 `!` 前缀），与按
    /// 原始 `input` 计算的视觉行字节偏移不同源，切出来的片段会错位甚至整行丢失。
    pub fn text(&self) -> String {
        self.0.input.clone()
    }

    /// 光标字节偏移（渲染层计算编辑框内光标用；只读，禁止外部改写）。
    pub fn cursor(&self) -> usize {
        self.0.cursor
    }

    /// 视口首视觉行索引（由内部 `Lx` 按 3 行滑动窗口维护）。
    pub fn scroll(&self) -> usize {
        self.0.scroll()
    }

    /// 软换行后的视觉行（渲染编辑框用；宽度由 [`Self::resize`] 同步）。
    pub fn visual_rows(&self) -> Vec<LxRow> {
        self.0.visual_rows()
    }

    /// 光标在视觉行中的位置 `(行, 列)`。
    pub fn cursor_visual(&self) -> (usize, usize) {
        self.0.cursor_visual()
    }

    /// 同步软换行宽度与可视高度（渲染与折行同一份几何）。
    pub fn resize(&mut self, width: u16, height: u16) {
        self.0.resize(width, height);
    }

    /// 当前软换行宽度（列）；渲染编辑框时以它为准，保证折行与画出的框同源。
    pub fn width(&self) -> u16 {
        self.0.input_width()
    }

    /// 光标落到文本末尾（进入编辑态时调用）。
    pub fn set_cursor_end(&mut self) {
        self.0.cursor = self.0.input.len();
        self.0.scroll_cursor_into_view();
    }

    /// 还能否再插入 `bytes` 字节：手写答案的硬上限在**写入处**执行，
    /// 键入、粘贴、换行共用同一条规则（超限拒绝，绝不截断）。
    ///
    /// 传入的必须是**净化后**的字节数：`Lx::insert_str` 内部会把 `\t` 展开成两个
    /// 空格、丢弃控制字符，按原始输入判长会让上限翻倍。
    pub fn can_insert(&self, bytes: usize) -> bool {
        self.can_replace(bytes)
    }

    /// 判定在替换当前可能存在的选区后，是否仍在字节上限内。
    pub fn can_replace(&self, bytes: usize) -> bool {
        let selected_bytes = self
            .text_selection_range()
            .map_or(0, |(s, e)| e.saturating_sub(s));
        self.text()
            .len()
            .saturating_sub(selected_bytes)
            .saturating_add(bytes)
            <= MAX_ASK_CUSTOM_BYTES
    }

    pub fn insert_char(&mut self, ch: char) {
        let ch_len = ch.len_utf8();
        if !self.can_replace(ch_len) {
            return;
        }
        let selection = self.0.text_selection_range();
        self.0.snapshot();
        if let Some((start, end)) = selection {
            self.0.input.replace_range(start..end, "");
            self.0.cursor = start;
        }
        self.0.input.insert(self.0.cursor, ch);
        self.0.cursor += ch_len;
        self.0.touch();
        self.0.scroll_cursor_into_view();
    }

    /// 粘贴：先按与写入完全相同的净化规则算长度，再决定是否写入。
    ///
    /// 判定与写入必须看同一份文本，否则 `\t`（展开为两空格）这类字符会让
    /// 「预检通过、实际超限」。
    pub fn insert_str(&mut self, text: &str) -> bool {
        let sanitized = crate::app::prompt::text::sanitize(text);
        if sanitized.is_empty() {
            return false;
        }
        let sanitized_len = sanitized.len();
        if !self.can_replace(sanitized_len) {
            return false;
        }
        let selection = self.0.text_selection_range();
        self.0.snapshot();
        if let Some((start, end)) = selection {
            self.0.input.replace_range(start..end, "");
            self.0.cursor = start;
        }
        self.0.input.insert_str(self.0.cursor, &sanitized);
        self.0.cursor += sanitized_len;
        self.0.touch();
        self.0.scroll_cursor_into_view();
        true
    }

    pub fn newline(&mut self) {
        if !self.can_replace(1) {
            return;
        }
        let selection = self.0.text_selection_range();
        self.0.snapshot();
        if let Some((start, end)) = selection {
            self.0.input.replace_range(start..end, "");
            self.0.cursor = start;
        }
        self.0.input.insert(self.0.cursor, '\n');
        self.0.cursor += 1;
        self.0.touch();
        self.0.scroll_cursor_into_view();
    }

    pub fn backspace(&mut self) {
        if self.delete_selected() {
            return;
        }
        self.0.backspace();
    }

    pub fn delete(&mut self) {
        if self.delete_selected() {
            return;
        }
        self.0.delete();
    }

    pub fn move_left(&mut self) {
        self.clear_text_selection();
        self.0.move_left();
    }

    pub fn move_right(&mut self) {
        self.clear_text_selection();
        self.0.move_right();
    }

    pub fn move_up(&mut self) {
        self.clear_text_selection();
        self.0.move_up();
    }

    pub fn move_down(&mut self) {
        self.clear_text_selection();
        self.0.move_down();
    }

    /// Shift+←：向左扩展选区。
    pub fn select_left(&mut self) {
        self.0.select_left();
    }

    /// Shift+→：向右扩展选区。
    pub fn select_right(&mut self) {
        self.0.select_right();
    }

    /// Shift+Ctrl/Alt+←：向左扩展一个词。
    pub fn select_word_left(&mut self) {
        self.0.select_word_left();
    }

    /// Shift+Ctrl/Alt+→：向右扩展一个词。
    pub fn select_word_right(&mut self) {
        self.0.select_word_right();
    }

    /// Shift+Home：扩展到视觉行首。
    pub fn select_home(&mut self) {
        self.0.select_home();
    }

    /// Shift+End：扩展到视觉行尾。
    pub fn select_end(&mut self) {
        self.0.select_end();
    }

    /// Shift+↑：向上扩展一个视觉行。
    pub fn select_up(&mut self) {
        self.0.select_up();
    }

    /// Shift+↓：向下扩展一个视觉行。
    pub fn select_down(&mut self) {
        self.0.select_down();
    }

    /// Ctrl/Cmd+Shift+A：全选。
    pub fn select_all(&mut self) {
        self.0.select_all();
    }

    /// Ctrl+Home / Cmd+↑：移到开头。
    pub fn doc_start(&mut self) {
        self.0.doc_start();
    }

    /// Ctrl+End / Cmd+↓：移到末尾。
    pub fn doc_end(&mut self) {
        self.0.doc_end();
    }

    /// Ctrl+Shift+Home / Cmd+Shift+↑：扩展到开头。
    pub fn select_doc_start(&mut self) {
        self.0.select_doc_start();
    }

    /// Ctrl+Shift+End / Cmd+Shift+↓：扩展到末尾。
    pub fn select_doc_end(&mut self) {
        self.0.select_doc_end();
    }

    pub fn home(&mut self) {
        self.clear_text_selection();
        self.0.home();
    }

    pub fn end(&mut self) {
        self.clear_text_selection();
        self.0.end();
    }

    pub fn word_left(&mut self) {
        self.clear_text_selection();
        self.0.word_left();
    }

    pub fn word_right(&mut self) {
        self.clear_text_selection();
        self.0.word_right();
    }

    pub fn delete_to_line_start(&mut self) {
        if self.delete_selected() {
            return;
        }
        self.0.delete_to_line_start();
    }

    pub fn delete_to_line_end(&mut self) {
        if self.delete_selected() {
            return;
        }
        self.0.delete_to_line_end();
    }

    pub fn delete_word_backward(&mut self) {
        if self.delete_selected() {
            return;
        }
        self.0.delete_word_backward();
    }

    pub fn delete_word_forward(&mut self) {
        if self.delete_selected() {
            return;
        }
        self.0.delete_word_forward();
    }

    pub fn undo(&mut self) {
        self.clear_text_selection();
        self.0.undo();
    }

    pub fn redo(&mut self) {
        self.clear_text_selection();
        self.0.redo();
    }

    pub fn clear(&mut self) {
        self.clear_text_selection();
        self.0.clear();
    }

    /// 在指定视觉行/内容列开始输入框文本选择。
    pub fn begin_text_selection(&mut self, row: usize, col: u16) {
        self.0.begin_text_selection(row, col);
    }

    /// 按连续点击次数（1=单字、2=选词、3=全选/选行）在指定视觉行/内容列开始文本选择。
    pub fn begin_text_selection_with_clicks(&mut self, row: usize, col: u16, clicks: u8) {
        self.0.begin_text_selection_with_clicks(row, col, clicks);
    }

    /// 拖拽扩展文本选区。
    pub fn drag_text_selection(&mut self, row: usize, col: impl TryInto<u16>) {
        let col = col.try_into().unwrap_or(u16::MAX);
        self.0.drag_text_selection(row, col);
    }

    /// 清除输入框文本选区。
    pub fn clear_text_selection(&mut self) {
        self.0.clear_text_selection();
    }

    /// 是否存在选区。
    pub fn has_text_selection(&self) -> bool {
        self.0.has_text_selection()
    }

    /// 选区字节范围 `[start, end)`；空选区返回 None。
    pub fn text_selection_range(&self) -> Option<(usize, usize)> {
        self.0.text_selection_range()
    }

    /// 取选中文本；空选区返回 None。
    pub fn selected_text(&self) -> Option<String> {
        self.0.selected_text()
    }

    /// 删除选中的文本区间；返回是否实际删除了选区。
    pub fn delete_selected(&mut self) -> bool {
        let Some((start, end)) = self.0.text_selection_range() else {
            self.0.clear_text_selection();
            return false;
        };
        self.0.snapshot();
        self.0.input.replace_range(start..end, "");
        self.0.cursor = start;
        self.0.clear_text_selection();
        self.0.touch();
        self.0.scroll_cursor_into_view();
        true
    }

    /// 剪切选中文本：返回被剪切文本并将删除记入一步撤销；无选区返回 None。
    pub fn cut_selected(&mut self) -> Option<String> {
        let text = self.selected_text()?;
        self.delete_selected();
        Some(text)
    }
}

#[cfg(test)]
mod tests;
