//! 单个 `lx` 窗格的右侧 `Preview` 视图状态。
//!
//! 硬不变量：
//! - 仅 `PreviewStatus::Pending` 的轮次允许修改 `drafts` 与提交；
//! - `lock_submitted` / `mark_cancelled` 后立即清空 `drafts`，后续任何写入操作均为 No-op。

use crate::app::overlay::TextInput;
use crate::chat::tools::preview::{GrillMeAnswer, PreviewPayload, PreviewSubmission};
use crate::db::preview::{PreviewItemRecord, PreviewStatus};

/// 单道 `grill_me` 题目的未提交草稿（仅 `Pending` 轮次存活）。
#[derive(Debug, Clone)]
pub struct QuestionDraft {
    pub id: String,
    pub accepted_recommended: bool,
    pub input: TextInput,
}

impl QuestionDraft {
    pub fn new(id: String) -> Self {
        Self {
            id,
            accepted_recommended: false,
            input: TextInput::new(""),
        }
    }

    /// 是否已有有效回答（采纳推荐或输入非空自定义文本）。
    pub fn is_answered(&self) -> bool {
        self.accepted_recommended || !self.input.text().trim().is_empty()
    }

    /// 生成最终提交答案。
    pub fn to_answer(&self, recommended: &str) -> GrillMeAnswer {
        if self.accepted_recommended {
            GrillMeAnswer {
                id: self.id.clone(),
                accepted_recommended: true,
                answer: recommended.to_string(),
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
    pub submitted_at_ms: Option<i64>,
    pub drafts: Vec<QuestionDraft>,
    pub focused_question: usize,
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
            submitted_at_ms: None,
            drafts,
            focused_question: 0,
            submitting: false,
        }
    }

    /// 从数据库持久化记录还原视图态（历史已锁定项默认折叠）。
    pub fn from_record(record: &PreviewItemRecord) -> Option<Self> {
        let payload: PreviewPayload = serde_json::from_str(&record.payload_json).ok()?;
        let submitted_answers: Vec<GrillMeAnswer> = record
            .answers_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<PreviewSubmission>(raw).ok())
            .map(|sub| sub.answers)
            .or_else(|| {
                record
                    .answers_json
                    .as_deref()
                    .and_then(|raw| serde_json::from_str::<Vec<GrillMeAnswer>>(raw).ok())
            })
            .unwrap_or_default();
        let drafts = if record.status == PreviewStatus::Pending {
            match &payload {
                PreviewPayload::GrillMe(round) => round
                    .questions
                    .iter()
                    .map(|q| QuestionDraft::new(q.id.clone()))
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
            submitted_at_ms: record.submitted_at_ms,
            drafts,
            focused_question: 0,
            submitting: false,
        })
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
    pub fn lock_submitted(&mut self, answers: Vec<GrillMeAnswer>, submitted_at_ms: i64) {
        self.status = PreviewStatus::Submitted;
        self.submitted_answers = answers;
        self.submitted_at_ms = Some(submitted_at_ms);
        self.drafts.clear();
        self.submitting = false;
        self.collapsed = true;
    }

    /// 标记为已取消只读态，清空一切草稿输入。
    pub fn mark_cancelled(&mut self) {
        self.status = PreviewStatus::Cancelled;
        self.drafts.clear();
        self.submitting = false;
        self.collapsed = true;
    }
}

/// 绑定到单个 `lx` 会话的 Preview 状态容器。
#[derive(Debug, Default, Clone)]
pub struct LxPreviewState {
    pub session_id: Option<String>,
    pub rounds: Vec<PreviewRoundState>,
    pub scroll: usize,
    pub loaded: bool,
}

impl LxPreviewState {
    pub fn clear(&mut self) {
        self.session_id = None;
        self.rounds.clear();
        self.scroll = 0;
        self.loaded = false;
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

    /// 追加新的挂起轮次（按 `call_id` 幂等去重；自动折叠历史已锁定轮次）。
    pub fn push_pending(&mut self, call_id: String, round_index: u32, payload: PreviewPayload) {
        if self.rounds.iter().any(|r| r.call_id == call_id) {
            return;
        }
        for round in &mut self.rounds {
            if round.is_locked() {
                round.collapsed = true;
            }
        }
        self.rounds.push(PreviewRoundState::new_pending(
            call_id,
            round_index,
            payload,
        ));
        self.loaded = true;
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
    }
}
