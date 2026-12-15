//! 单个 `lx` 窗格的右侧 `Preview` 视图状态。
//!
//! 硬不变量：
//! - 仅 `PreviewStatus::Pending` 的轮次允许修改 `drafts` 与提交；
//! - `lock_submitted` / `mark_cancelled` 后立即清空 `drafts`，后续任何写入操作均为 No-op。

use crate::app::overlay::TextInput;
use crate::chat::tools::preview::{GrillMeAnswer, PreviewPayload, PreviewSubmission};
use crate::db::preview::{PreviewItemRecord, PreviewStatus};

/// 右侧 Preview 面板内部子 Tab 类型。
///
/// 后续新增 Preview 形态只需：
/// 1. 在此枚举增加变体并加入 `ALL`；
/// 2. 在 `PreviewPayload` 增加对应变体并在 `from_payload` 映射；
/// 3. 在 `src/ui/right_panel/preview/` 新增对应子模块并在 `mod.rs` 分派。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PreviewTab {
    #[default]
    Grill,
}

impl PreviewTab {
    /// 全部可见子 Tab（按顶栏从左到右展示顺序）。
    pub const ALL: [Self; 1] = [Self::Grill];

    /// 从 `PreviewPayload` 映射到所属子 Tab。
    pub const fn from_payload(payload: &PreviewPayload) -> Self {
        match payload {
            PreviewPayload::GrillMe(_) => Self::Grill,
        }
    }

    /// 顶栏显示的英文短标签。
    pub const fn label(self) -> &'static str {
        match self {
            Self::Grill => "Grill",
        }
    }
}

/// Grill Me 当前 `Pending` 轮次的聚焦目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrillFocusTarget {
    /// 聚焦第 `usize` 道题。
    Question(usize),
    /// 聚焦轮次底部的补充说明输入框。
    Notes,
}

/// 单道 `grill_me` 题目的未提交草稿（仅 `Pending` 轮次存活）。
#[derive(Debug, Clone)]
pub struct QuestionDraft {
    pub id: String,
    pub accepted_recommended: bool,
    /// 当前键盘 `↑`/`↓` 高亮的选项下标（0 = 采纳推荐，1..=N = 预设选项，N+1 = 自定义输入）。
    pub selected_option: usize,
    /// 当前已确认选中的选项下标（`Some(0)` = 采纳推荐，`Some(1..=N)` = 预设选项，`None` = 自定义输入）。
    pub chosen_option: Option<usize>,
    pub input: TextInput,
}

impl QuestionDraft {
    pub fn new(id: String) -> Self {
        Self {
            id,
            accepted_recommended: false,
            selected_option: 0,
            chosen_option: None,
            input: TextInput::new(""),
        }
    }

    /// 本题总选项槽位数：`0`（采纳推荐）+ `preset_len` 个预设选项 + 1 个自定义输入槽。
    pub const fn option_slots(preset_len: usize) -> usize {
        preset_len + 2
    }

    /// 自定义输入槽的下标。
    pub const fn custom_slot(preset_len: usize) -> usize {
        preset_len + 1
    }

    /// 是否已有有效回答（采纳推荐、选中预设项或输入非空自定义文本）。
    pub fn is_answered(&self) -> bool {
        self.accepted_recommended
            || self.chosen_option.is_some()
            || !self.input.text().trim().is_empty()
    }

    /// 展示用当前已选答案摘要。
    pub fn answer_preview<'a>(&'a self, options: &'a [String]) -> Option<&'a str> {
        if self.accepted_recommended || self.chosen_option == Some(0) {
            return Some("Yes (Accepted recommended)");
        }
        if let Some(k) = self.chosen_option
            && k >= 1
            && let Some(opt) = options.get(k - 1)
        {
            return Some(opt.as_str());
        }
        let custom = self.input.text().trim();
        (!custom.is_empty()).then_some(custom)
    }

    /// 生成最终提交答案。
    pub fn to_answer(&self, recommended: &str, options: &[String]) -> GrillMeAnswer {
        if self.accepted_recommended || self.chosen_option == Some(0) {
            GrillMeAnswer {
                id: self.id.clone(),
                accepted_recommended: true,
                answer: recommended.to_string(),
            }
        } else if let Some(k) = self.chosen_option
            && k >= 1
            && let Some(opt) = options.get(k - 1)
        {
            GrillMeAnswer {
                id: self.id.clone(),
                accepted_recommended: false,
                answer: opt.clone(),
            }
        } else {
            GrillMeAnswer {
                id: self.id.clone(),
                accepted_recommended: false,
                answer: self.input.text().trim().to_string(),
            }
        }
    }
}

/// 单轮 Preview 视图状态。
#[derive(Debug, Clone)]
pub struct PreviewRoundState {
    pub call_id: String,
    pub round_index: u32,
    pub title: String,
    pub payload: PreviewPayload,
    pub status: PreviewStatus,
    /// 已锁定历史轮次默认折叠为单行摘要；当前 `Pending` 轮次默认展开。
    pub collapsed: bool,
    pub submitted_answers: Vec<GrillMeAnswer>,
    /// 已提交的轮次级补充说明（供只读回显与 `/rewind` 回填）。
    pub submitted_notes: Option<String>,
    pub submitted_at_ms: Option<i64>,
    pub drafts: Vec<QuestionDraft>,
    /// 当前聚焦目标（单道题或底部补充说明输入框）。
    pub focus: GrillFocusTarget,
    /// 轮次底部可选补充说明的多行草稿（仅 `Pending` 态有效）。
    pub notes_input: TextInput,
    pub submitting: bool,
}

impl PreviewRoundState {
    /// 构造新的待作答轮次（默认展开）。
    pub fn new_pending(call_id: String, round_index: u32, payload: PreviewPayload) -> Self {
        let title = payload.title().to_string();
        let drafts = match &payload {
            PreviewPayload::GrillMe(round) => round
                .questions
                .iter()
                .map(|q| QuestionDraft::new(q.id.clone()))
                .collect(),
        };
        Self {
            call_id,
            round_index,
            title,
            payload,
            status: PreviewStatus::Pending,
            collapsed: false,
            submitted_answers: Vec::new(),
            submitted_notes: None,
            submitted_at_ms: None,
            drafts,
            focus: GrillFocusTarget::Question(0),
            notes_input: TextInput::new(""),
            submitting: false,
        }
    }

    /// 从数据库持久化记录还原视图态（历史已锁定项默认折叠）。
    pub fn from_record(record: &PreviewItemRecord) -> Option<Self> {
        let payload: PreviewPayload = serde_json::from_str(&record.payload_json).ok()?;
        let parsed_submission = record
            .answers_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<PreviewSubmission>(raw).ok());
        let (submitted_answers, submitted_notes) = match parsed_submission {
            Some(sub) => (
                sub.answers,
                sub.notes
                    .map(|n| n.trim().to_string())
                    .filter(|n| !n.is_empty()),
            ),
            None => (
                record
                    .answers_json
                    .as_deref()
                    .and_then(|raw| serde_json::from_str::<Vec<GrillMeAnswer>>(raw).ok())
                    .unwrap_or_default(),
                None,
            ),
        };
        let mut notes_input = TextInput::new("");
        let drafts = if record.status == PreviewStatus::Pending {
            if let Some(prev_notes) = submitted_notes.as_deref() {
                for ch in prev_notes.chars() {
                    notes_input.insert_char(ch);
                }
            }
            match &payload {
                PreviewPayload::GrillMe(round) => round
                    .questions
                    .iter()
                    .map(|q| {
                        let mut draft = QuestionDraft::new(q.id.clone());
                        // 若由 `/rewind` 解锁回 `pending`，将上次提交的答案预填为可编辑草稿。
                        if let Some(prev) = submitted_answers.iter().find(|a| a.id == q.id) {
                            if prev.accepted_recommended {
                                draft.accepted_recommended = true;
                                draft.chosen_option = Some(0);
                                draft.selected_option = 0;
                            } else if let Some(opt_idx) =
                                q.options.iter().position(|opt| opt == &prev.answer)
                            {
                                let slot = opt_idx + 1;
                                draft.chosen_option = Some(slot);
                                draft.selected_option = slot;
                            } else if !prev.answer.trim().is_empty() {
                                let custom_slot = QuestionDraft::custom_slot(q.options.len());
                                draft.selected_option = custom_slot;
                                for ch in prev.answer.chars() {
                                    draft.input.insert_char(ch);
                                }
                            }
                        }
                        draft
                    })
                    .collect(),
            }
        } else {
            Vec::new()
        };
        Some(Self {
            call_id: record.call_id.clone(),
            round_index: record.round_index,
            title: record.title.clone(),
            payload,
            status: record.status,
            collapsed: record.status.is_locked(),
            submitted_answers,
            submitted_notes,
            submitted_at_ms: record.submitted_at_ms,
            drafts,
            focus: GrillFocusTarget::Question(0),
            notes_input,
            submitting: false,
        })
    }

    pub const fn focused_question(&self) -> Option<usize> {
        match self.focus {
            GrillFocusTarget::Question(idx) => Some(idx),
            GrillFocusTarget::Notes => None,
        }
    }

    pub const fn is_notes_focused(&self) -> bool {
        matches!(self.focus, GrillFocusTarget::Notes)
    }

    pub const fn is_pending(&self) -> bool {
        matches!(self.status, PreviewStatus::Pending) && !self.submitting
    }

    pub const fn is_locked(&self) -> bool {
        self.status.is_locked()
    }

    pub fn question_count(&self) -> usize {
        match &self.payload {
            PreviewPayload::GrillMe(round) => round.questions.len(),
        }
    }

    pub fn answered_count(&self) -> usize {
        if self.status == PreviewStatus::Submitted {
            return self.submitted_answers.len();
        }
        self.drafts.iter().filter(|d| d.is_answered()).count()
    }

    pub fn first_unanswered(&self) -> Option<usize> {
        self.drafts.iter().position(|d| !d.is_answered())
    }

    /// 永久锁定为已提交只读态，清空一切草稿输入。
    pub fn lock_submitted(
        &mut self,
        answers: Vec<GrillMeAnswer>,
        notes: Option<String>,
        submitted_at_ms: i64,
    ) {
        self.status = PreviewStatus::Submitted;
        self.submitted_answers = answers;
        self.submitted_notes = notes
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty());
        self.submitted_at_ms = Some(submitted_at_ms);
        self.drafts.clear();
        self.notes_input.clear();
        self.submitting = false;
        self.collapsed = true;
    }

    /// 标记为已取消只读态，清空一切草稿输入。
    pub fn mark_cancelled(&mut self) {
        self.status = PreviewStatus::Cancelled;
        self.drafts.clear();
        self.notes_input.clear();
        self.submitting = false;
        self.collapsed = true;
    }
}

/// 绑定到单个 `lx` 会话的 Preview 状态容器。
#[derive(Debug, Default, Clone)]
pub struct LxPreviewState {
    pub session_id: Option<String>,
    /// 当前激活的 Preview 子 Tab（per-pane）。
    pub active_tab: PreviewTab,
    pub rounds: Vec<PreviewRoundState>,
    pub scroll: usize,
    pub loaded: bool,
    /// 点击消息流 `preview` / `Preview report` 跳转后尚未加载完成时的待展开轮次号。
    pub pending_open_round: Option<u32>,
    /// 同上，按 `call_id` 兜底定位。
    pub pending_open_call_id: Option<String>,
}

impl LxPreviewState {
    pub fn clear(&mut self) {
        self.session_id = None;
        self.active_tab = PreviewTab::default();
        self.rounds.clear();
        self.scroll = 0;
        self.loaded = false;
        self.pending_open_round = None;
        self.pending_open_call_id = None;
    }

    /// 获取指定子 Tab 的垂直滚动偏移。
    pub const fn scroll_for(&self, tab: PreviewTab) -> usize {
        match tab {
            PreviewTab::Grill => self.scroll,
        }
    }

    /// 获取指定子 Tab 的可变垂直滚动偏移。
    pub fn scroll_mut_for(&mut self, tab: PreviewTab) -> &mut usize {
        match tab {
            PreviewTab::Grill => &mut self.scroll,
        }
    }

    /// 指定子 Tab 是否存在待用户处理项（供非活跃子 Tab 渲染徽标）。
    pub fn has_pending_in(&self, tab: PreviewTab) -> bool {
        match tab {
            PreviewTab::Grill => self.has_pending(),
        }
    }

    /// 切换当前激活子 Tab；若未变化则返回 `false`。
    pub fn select_tab(&mut self, tab: PreviewTab) -> bool {
        if self.active_tab == tab {
            return false;
        }
        self.active_tab = tab;
        true
    }

    /// 展开目标轮次（优先按 `call_id` 精确匹配，其次按 `round_index` 匹配）并折叠其余轮次，使目标轮次立即可见。
    pub fn open_round_target(&mut self, round_index: Option<u32>, call_id: Option<&str>) -> bool {
        let target_idx = call_id
            .filter(|cid| !cid.is_empty())
            .and_then(|cid| self.rounds.iter().position(|r| r.call_id == cid))
            .or_else(|| {
                round_index.and_then(|ri| self.rounds.iter().position(|r| r.round_index == ri))
            });
        let Some(idx) = target_idx else {
            return false;
        };
        let target_tab = PreviewTab::from_payload(&self.rounds[idx].payload);
        for (i, round) in self.rounds.iter_mut().enumerate() {
            round.collapsed = i != idx;
        }
        self.active_tab = target_tab;
        *self.scroll_mut_for(target_tab) = 0;
        self.pending_open_round = None;
        self.pending_open_call_id = None;
        true
    }

    /// 是否存在待用户作答的轮次（驱动顶边框 `Preview ?` 琥珀徽标）。
    pub fn has_pending(&self) -> bool {
        self.rounds
            .iter()
            .any(|r| r.status == PreviewStatus::Pending)
    }

    /// 返回当前唯一的待作答轮次（最新一条 `Pending`）。
    pub fn active_pending(&self) -> Option<&PreviewRoundState> {
        self.rounds
            .iter()
            .rev()
            .find(|r| r.status == PreviewStatus::Pending)
    }

    /// 返回当前待作答轮次的可变引用。
    pub fn active_pending_mut(&mut self) -> Option<&mut PreviewRoundState> {
        self.rounds
            .iter_mut()
            .rev()
            .find(|r| r.status == PreviewStatus::Pending)
    }

    /// 追加新的挂起轮次（按 `call_id` 幂等去重；作废旧未作答轮次、自动折叠历史轮次并切到对应子 Tab）。
    pub fn push_pending(&mut self, call_id: String, round_index: u32, payload: PreviewPayload) {
        if self.rounds.iter().any(|r| r.call_id == call_id) {
            return;
        }
        let target_tab = PreviewTab::from_payload(&payload);
        for round in &mut self.rounds {
            if round.status == PreviewStatus::Pending {
                round.mark_cancelled();
            } else if round.is_locked() {
                round.collapsed = true;
            }
        }
        self.rounds.push(PreviewRoundState::new_pending(
            call_id,
            round_index,
            payload,
        ));
        self.active_tab = target_tab;
        *self.scroll_mut_for(target_tab) = 0;
    }

    /// 用数据库加载记录同步本地状态（保留内存中仍在编辑的 `Pending` 草稿）。
    pub fn replace_from_records(&mut self, session_id: String, records: &[PreviewItemRecord]) {
        let mut live_pending = std::collections::HashMap::new();
        for round in self.rounds.drain(..) {
            if round.status == PreviewStatus::Pending {
                live_pending.insert(round.call_id.clone(), round);
            }
        }
        self.session_id = Some(session_id);
        for rec in records {
            if rec.status == PreviewStatus::Pending
                && let Some(existing) = live_pending.remove(&rec.call_id)
            {
                self.rounds.push(existing);
                continue;
            }
            if let Some(view) = PreviewRoundState::from_record(rec) {
                self.rounds.push(view);
            }
        }
        self.loaded = true;
        if self.pending_open_round.is_some() || self.pending_open_call_id.is_some() {
            let ri = self.pending_open_round;
            let cid = self.pending_open_call_id.clone();
            let _ = self.open_round_target(ri, cid.as_deref());
        }
    }
}
