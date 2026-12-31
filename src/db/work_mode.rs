//! 会话工作模式（Build / Plan）与独立实施审批的 SQLite 持久化。
//!
//! 契约：
//! - 未知 `work_mode` 字符串一律报错，绝不静默按 `Build` 放行；
//! - 模式变更单调递增 `work_mode_epoch` 并令旧 `pending` 审批变为 `stale`；
//! - 批准操作在单个写事务内验证 `(session_id, epoch, request_id, content_version)` 与
//!   `operation_id` 唯一性，确保双窗格竞争或重复投递至多成功一次。

use rusqlite::{OptionalExtension, params};

use crate::chat::work_mode::{BuildReviewRequest, ModeSnapshot, ReviewBody, WorkMode};

use super::{Database, DbError, Result, new_external_id, now_ms};

/// 会话级工作模式完整持久化快照。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionWorkModeState {
    pub mode: WorkMode,
    pub epoch: u64,
    pub bound_docs: Vec<String>,
    pub pending_review: Option<BuildReviewRequest>,
    /// 本段 Plan 是否已正式提交过文档审批（首次文档提审置 true，失效保留，退出 Plan 清零）。
    pub plan_doc_review_started: bool,
}

/// 原子批准实施提案的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApproveReviewOutcome {
    /// 首次批准成功：已将工作模式切换为 `Build` 并推进 `epoch`。
    Approved { snapshot: ModeSnapshot },
    /// 同一 `operation_id` 已被消费（幂等不重发新轮）。
    AlreadyConsumed,
    /// 提案不存在、已被消费/拒绝/过期，或 `epoch` / `content_version` 不匹配。
    Stale,
}

/// 持久化待审提案的结果：新建待审单或复用同版本文档待审单。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateBuildReviewOutcome {
    /// 新建待审单（同会话旧 pending 已作废）。
    Created(BuildReviewRequest),
    /// 同一会话同 epoch 已存在完全相同内容版本的文档待审单：原样复用不重弹。
    Reused(BuildReviewRequest),
}

/// DB 权威的 Plan 审批面板资格裁决（严格对应 design §4.3 真值表）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanBuildEligibility {
    NotInPlan {
        snapshot: SessionWorkModeState,
    },
    FormalReview {
        snapshot: SessionWorkModeState,
        request: BuildReviewRequest,
    },
    NeedsReview {
        snapshot: SessionWorkModeState,
    },
    PlanContext {
        snapshot: SessionWorkModeState,
    },
    EmptyPlan {
        snapshot: SessionWorkModeState,
    },
}

/// 受条件保护的 Plan -> Build 切换事务结果（上下文执行 / 仅切模式共用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchToBuildOutcome {
    /// 本次事务成功提交并切入 Build。
    Switched(ModeSnapshot),
    /// 前置条件不再成立（已不在 Plan、epoch 漂移、出现新 pending、或处于需重审态）：零写入。
    Stale,
}

impl Database {
    /// 读取会话当前的工作模式、版本、绑定计划文档与有效待审提案。
    ///
    /// 若数据库中出现未知 `work_mode` 枚举值，返回错误（禁止默认按 `Build` 放行）。
    pub fn session_work_mode(&self, session_id: &str) -> Result<SessionWorkModeState> {
        let row: Option<(String, i64, Option<String>, i64)> = self
            .conn
            .query_row(
                "SELECT work_mode, work_mode_epoch, plan_bound_docs_json, plan_doc_review_started \
                 FROM agent_session WHERE external_id = ?1",
                params![session_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((raw_mode, raw_epoch, raw_docs, raw_doc_review_started)) = row else {
            return Err(DbError::SessionMissing);
        };
        let mode = WorkMode::parse(&raw_mode).ok_or_else(|| {
            DbError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("unknown session work_mode: {raw_mode}"),
            ))
        })?;
        let plan_doc_review_started = match raw_doc_review_started {
            0 => false,
            1 => true,
            other => {
                return Err(DbError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("invalid plan_doc_review_started flag: {other}"),
                )));
            }
        };
        let epoch = u64::try_from(raw_epoch.max(0)).unwrap_or(0);
        let bound_docs: Vec<String> = match raw_docs.as_deref() {
            None => Vec::new(),
            Some(json) => serde_json::from_str::<Vec<String>>(json).map_err(|err| {
                DbError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("invalid plan_bound_docs_json: {err}"),
                ))
            })?,
        };
        let pending_review = if mode == WorkMode::Plan {
            self.load_pending_build_review(session_id, epoch)?
        } else {
            None
        };
        Ok(SessionWorkModeState {
            mode,
            epoch,
            bound_docs,
            pending_review,
            plan_doc_review_started,
        })
    }

    /// 仅读取当前待审（且与当前 `epoch` 匹配）的实施提案。
    ///
    /// 若同一会话同 epoch 存在多条互斥 `pending` 记录或正文损坏，返回错误而非猜测。
    pub fn load_pending_build_review(
        &self,
        session_id: &str,
        expected_epoch: u64,
    ) -> Result<Option<BuildReviewRequest>> {
        let mut stmt = self.conn.prepare(
            "SELECT request_id, epoch, body_kind, title, body_json, content_version \
             FROM agent_build_review \
             WHERE session_id = ?1 AND status = 'pending' AND epoch = ?2 \
             ORDER BY created_at_ms DESC LIMIT 2",
        )?;
        let rows: Vec<(String, i64, String, String, String, String)> = stmt
            .query_map(params![session_id, expected_epoch as i64], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if rows.len() > 1 {
            return Err(DbError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "multiple pending build reviews ({}) for session {session_id} at epoch {expected_epoch}",
                    rows.len()
                ),
            )));
        }
        let Some((request_id, epoch, body_kind, title, body_json, content_version)) =
            rows.into_iter().next()
        else {
            return Ok(None);
        };
        let body: ReviewBody = serde_json::from_str(&body_json).map_err(|e| {
            DbError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("corrupt agent_build_review body_json: {e}"),
            ))
        })?;
        if body.kind_str() != body_kind {
            return Err(DbError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "mismatched agent_build_review body_kind ({body_kind} vs {})",
                    body.kind_str()
                ),
            )));
        }
        Ok(Some(BuildReviewRequest {
            session_id: session_id.to_string(),
            request_id,
            epoch: u64::try_from(epoch.max(0)).unwrap_or(0),
            title,
            body,
            content_version,
        }))
    }

    /// 原子切换会话工作模式（递增 `work_mode_epoch`，使旧待审提案失效，可选记录切换历史）。
    pub fn set_session_work_mode(
        &self,
        session_id: &str,
        to_mode: WorkMode,
        bound_docs: Option<&[String]>,
        record_switch: bool,
    ) -> Result<ModeSnapshot> {
        let tx = self.write_transaction()?;
        let row: Option<(String, i64, Option<String>, i64)> = tx
            .query_row(
                "SELECT work_mode, work_mode_epoch, plan_bound_docs_json, plan_doc_review_started \
                 FROM agent_session WHERE external_id = ?1",
                params![session_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((raw_from, raw_epoch, existing_docs, existing_doc_review_started)) = row else {
            return Err(DbError::SessionMissing);
        };
        let from_mode = WorkMode::parse(&raw_from).ok_or_else(|| {
            DbError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("unknown session work_mode: {raw_from}"),
            ))
        })?;
        let current_epoch = u64::try_from(raw_epoch.max(0)).unwrap_or(0);
        let next_docs_json = match to_mode {
            WorkMode::Build => None,
            WorkMode::Plan => match bound_docs {
                Some(docs) if !docs.is_empty() => {
                    Some(serde_json::to_string(docs).unwrap_or_else(|_| "[]".into()))
                }
                Some(_) => None,
                None => existing_docs,
            },
        };
        // 离开 Plan 或从 Build 真正进入新 Plan 段时清零；同一 Plan 段内重复调用保持原值。
        let next_doc_review_started: i64 = match (from_mode, to_mode) {
            (WorkMode::Plan, WorkMode::Plan) => existing_doc_review_started,
            _ => 0,
        };
        let next_epoch = current_epoch.saturating_add(1);
        let now = now_ms();
        tx.execute(
            "UPDATE agent_session \
             SET work_mode = ?1, work_mode_epoch = ?2, plan_bound_docs_json = ?3, \
                 plan_doc_review_started = ?4 \
             WHERE external_id = ?5",
            params![
                to_mode.as_str(),
                next_epoch as i64,
                next_docs_json,
                next_doc_review_started,
                session_id
            ],
        )?;
        tx.execute(
            "UPDATE agent_build_review SET status = 'stale', resolved_at_ms = ?1 \
             WHERE session_id = ?2 AND status = 'pending'",
            params![now, session_id],
        )?;
        if record_switch && from_mode != to_mode {
            let next_seq = next_timeline_sequence(&tx, session_id)?;
            tx.execute(
                "INSERT INTO agent_work_mode_switch \
                 (id, session_id, sequence, from_mode, to_mode, epoch, created_at_ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    new_external_id("wms"),
                    session_id,
                    next_seq,
                    from_mode.as_str(),
                    to_mode.as_str(),
                    next_epoch as i64,
                    now,
                ],
            )?;
        }
        tx.commit()?;
        Ok(ModeSnapshot {
            mode: to_mode,
            epoch: next_epoch,
        })
    }

    /// 更新 Plan 模式下的绑定文档列表并令旧待审提案失效（递增 `work_mode_epoch`）。
    pub fn set_plan_bound_docs(&self, session_id: &str, docs: &[String]) -> Result<ModeSnapshot> {
        let tx = self.write_transaction()?;
        let row: Option<(String, i64)> = tx
            .query_row(
                "SELECT work_mode, work_mode_epoch FROM agent_session WHERE external_id = ?1",
                params![session_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((raw_mode, raw_epoch)) = row else {
            return Err(DbError::SessionMissing);
        };
        let mode = WorkMode::parse(&raw_mode).ok_or_else(|| {
            DbError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("unknown session work_mode: {raw_mode}"),
            ))
        })?;
        if mode != WorkMode::Plan {
            return Err(DbError::InvalidToolTransition);
        }
        let next_epoch = u64::try_from(raw_epoch.max(0))
            .unwrap_or(0)
            .saturating_add(1);
        let docs_json = if docs.is_empty() {
            None
        } else {
            Some(serde_json::to_string(docs).unwrap_or_else(|_| "[]".into()))
        };
        let now = now_ms();
        let updated = tx.execute(
            "UPDATE agent_session SET work_mode_epoch = ?1, plan_bound_docs_json = ?2 \
             WHERE external_id = ?3 AND work_mode = 'plan'",
            params![next_epoch as i64, docs_json, session_id],
        )?;
        if updated == 0 {
            return Err(DbError::InvalidToolTransition);
        }
        tx.execute(
            "UPDATE agent_build_review SET status = 'stale', resolved_at_ms = ?1 \
             WHERE session_id = ?2 AND status = 'pending'",
            params![now, session_id],
        )?;
        tx.commit()?;
        Ok(ModeSnapshot {
            mode,
            epoch: next_epoch,
        })
    }

    /// 持久化一条新的待审实施提案（同时作废该会话此前未决的旧提案）。
    pub fn create_build_review(&self, req: &BuildReviewRequest) -> Result<()> {
        self.create_or_reuse_build_review(req).map(|_| ())
    }

    /// 持久化待审实施提案；若同会话同 epoch 已存在完全相同完整内容版本的文档待审单，
    /// 直接复用原单（不插第二条、不重弹面板）；文档型成功插入同事务置位 `plan_doc_review_started`。
    pub fn create_or_reuse_build_review(
        &self,
        req: &BuildReviewRequest,
    ) -> Result<CreateBuildReviewOutcome> {
        let tx = self.write_transaction()?;
        let row: Option<(String, i64, i64)> = tx
            .query_row(
                "SELECT work_mode, work_mode_epoch, plan_doc_review_started \
                 FROM agent_session WHERE external_id = ?1",
                params![req.session_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((raw_mode, raw_epoch, doc_review_started)) = row else {
            return Err(DbError::SessionMissing);
        };
        if WorkMode::parse(&raw_mode) != Some(WorkMode::Plan) {
            return Err(DbError::InvalidToolTransition);
        }
        let current_epoch = u64::try_from(raw_epoch.max(0)).unwrap_or(0);
        if current_epoch != req.epoch {
            return Err(DbError::RewindTargetChanged);
        }
        let is_documents = matches!(req.body, ReviewBody::Documents { .. });
        if !is_documents && doc_review_started != 0 {
            return Err(DbError::InvalidToolTransition);
        }
        if is_documents {
            let existing: Option<(String, String, String, String)> = tx
                .query_row(
                    "SELECT request_id, title, body_json, content_version \
                     FROM agent_build_review \
                     WHERE session_id = ?1 AND status = 'pending' AND epoch = ?2 \
                       AND body_kind = 'documents' AND content_version = ?3 \
                     ORDER BY created_at_ms DESC LIMIT 1",
                    params![req.session_id, req.epoch as i64, req.content_version],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            if let Some((request_id, title, body_json, content_version)) = existing {
                let body: ReviewBody = serde_json::from_str(&body_json).map_err(|e| {
                    DbError::Io(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("corrupt agent_build_review body_json: {e}"),
                    ))
                })?;
                if doc_review_started == 0 {
                    tx.execute(
                        "UPDATE agent_session SET plan_doc_review_started = 1 WHERE external_id = ?1",
                        params![req.session_id],
                    )?;
                    tx.commit()?;
                }
                return Ok(CreateBuildReviewOutcome::Reused(BuildReviewRequest {
                    session_id: req.session_id.clone(),
                    request_id,
                    epoch: req.epoch,
                    title,
                    body,
                    content_version,
                }));
            }
        }
        let now = now_ms();
        tx.execute(
            "UPDATE agent_build_review SET status = 'stale', resolved_at_ms = ?1 \
             WHERE session_id = ?2 AND status = 'pending'",
            params![now, req.session_id],
        )?;
        let body_json = serde_json::to_string(&req.body).unwrap_or_else(|_| "{}".into());
        tx.execute(
            "INSERT INTO agent_build_review \
             (request_id, session_id, epoch, body_kind, title, body_json, content_version, status, created_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending', ?8)",
            params![
                req.request_id,
                req.session_id,
                req.epoch as i64,
                req.body.kind_str(),
                req.title,
                body_json,
                req.content_version,
                now,
            ],
        )?;
        if is_documents && doc_review_started == 0 {
            tx.execute(
                "UPDATE agent_session SET plan_doc_review_started = 1 WHERE external_id = ?1",
                params![req.session_id],
            )?;
        }
        tx.commit()?;
        Ok(CreateBuildReviewOutcome::Created(req.clone()))
    }

    /// 按 `(session_id, request_id, epoch, content_version, pending)` 条件将指定待审单标为 `stale`，
    /// 避免异步校验迟到时把别人刚提交的 v2 提案一并作废。
    pub fn invalidate_build_review_if_matches(
        &self,
        session_id: &str,
        request_id: &str,
        expected_epoch: u64,
        expected_content_version: &str,
    ) -> Result<bool> {
        let tx = self.write_transaction()?;
        let updated = tx.execute(
            "UPDATE agent_build_review SET status = 'stale', resolved_at_ms = ?1 \
             WHERE session_id = ?2 AND request_id = ?3 AND epoch = ?4 \
               AND content_version = ?5 AND status = 'pending'",
            params![
                now_ms(),
                session_id,
                request_id,
                expected_epoch as i64,
                expected_content_version,
            ],
        )?;
        tx.commit()?;
        Ok(updated > 0)
    }

    /// 按 design §4.3 真值表计算当前会话的权威 Build 审批面板资格（含矛盾态检测）。
    pub fn plan_build_eligibility(
        &self,
        session_id: &str,
        has_messages: bool,
    ) -> Result<PlanBuildEligibility> {
        let state = self.session_work_mode(session_id)?;
        if state.mode != WorkMode::Plan {
            return Ok(PlanBuildEligibility::NotInPlan { snapshot: state });
        }
        if let Some(req) = state.pending_review.clone() {
            let is_docs = matches!(req.body, ReviewBody::Documents { .. });
            if is_docs != state.plan_doc_review_started {
                return Err(DbError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!(
                        "contradictory plan_doc_review_started ({}) for pending review kind {}",
                        state.plan_doc_review_started,
                        req.body.kind_str()
                    ),
                )));
            }
            return Ok(PlanBuildEligibility::FormalReview {
                snapshot: state,
                request: req,
            });
        }
        if state.plan_doc_review_started {
            return Ok(PlanBuildEligibility::NeedsReview { snapshot: state });
        }
        if has_messages || !state.bound_docs.is_empty() {
            Ok(PlanBuildEligibility::PlanContext { snapshot: state })
        } else {
            Ok(PlanBuildEligibility::EmptyPlan { snapshot: state })
        }
    }

    /// 受条件保护的“按当前讨论上下文执行”切 Build 事务（即时与压缩后路径共用）：
    /// 同一写事务内验证仍为 Plan、epoch 一致、`plan_doc_review_started == 0`、无 pending、绑定未变。
    pub fn switch_plan_context_to_build(
        &self,
        session_id: &str,
        expected_epoch: u64,
        expected_bound_docs: &[String],
    ) -> Result<SwitchToBuildOutcome> {
        let tx = self.write_transaction()?;
        let row: Option<(String, i64, Option<String>, i64)> = tx
            .query_row(
                "SELECT work_mode, work_mode_epoch, plan_bound_docs_json, plan_doc_review_started \
                 FROM agent_session WHERE external_id = ?1",
                params![session_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((raw_mode, raw_epoch, raw_docs, doc_review_started)) = row else {
            return Err(DbError::SessionMissing);
        };
        let current_epoch = u64::try_from(raw_epoch.max(0)).unwrap_or(0);
        if WorkMode::parse(&raw_mode) != Some(WorkMode::Plan)
            || current_epoch != expected_epoch
            || doc_review_started != 0
        {
            return Ok(SwitchToBuildOutcome::Stale);
        }
        let current_docs: Vec<String> = match raw_docs.as_deref() {
            None => Vec::new(),
            Some(json) => serde_json::from_str::<Vec<String>>(json).map_err(|err| {
                DbError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("invalid plan_bound_docs_json: {err}"),
                ))
            })?,
        };
        if current_docs != expected_bound_docs {
            return Ok(SwitchToBuildOutcome::Stale);
        }
        let has_pending: i64 = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_build_review WHERE session_id = ?1 AND status = 'pending')",
            params![session_id],
            |r| r.get(0),
        )?;
        if has_pending != 0 {
            return Ok(SwitchToBuildOutcome::Stale);
        }
        let next_epoch = current_epoch.saturating_add(1);
        let now = now_ms();
        tx.execute(
            "UPDATE agent_session \
             SET work_mode = 'build', work_mode_epoch = ?1, plan_bound_docs_json = NULL, \
                 plan_doc_review_started = 0 \
             WHERE external_id = ?2",
            params![next_epoch as i64, session_id],
        )?;
        let next_seq = next_timeline_sequence(&tx, session_id)?;
        tx.execute(
            "INSERT INTO agent_work_mode_switch \
             (id, session_id, sequence, from_mode, to_mode, epoch, created_at_ms) \
             VALUES (?1, ?2, ?3, 'plan', 'build', ?4, ?5)",
            params![
                new_external_id("wms"),
                session_id,
                next_seq,
                next_epoch as i64,
                now,
            ],
        )?;
        tx.commit()?;
        Ok(SwitchToBuildOutcome::Switched(ModeSnapshot {
            mode: WorkMode::Build,
            epoch: next_epoch,
        }))
    }

    /// 受条件保护的“仅切回 Build（不派发实施轮）”事务：
    /// 校验仍为 Plan、epoch 一致且当前 pending 身份与面板打开时一致（不隐式丢弃期间新到提案）；
    /// 允许 `plan_doc_review_started == 1` 退出，并将原 pending 标为 `stale` 而非 `approved`。
    pub fn switch_to_build_only(
        &self,
        session_id: &str,
        expected_epoch: u64,
        expected_pending_request_id: Option<&str>,
    ) -> Result<SwitchToBuildOutcome> {
        let tx = self.write_transaction()?;
        let row: Option<(String, i64)> = tx
            .query_row(
                "SELECT work_mode, work_mode_epoch FROM agent_session WHERE external_id = ?1",
                params![session_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((raw_mode, raw_epoch)) = row else {
            return Err(DbError::SessionMissing);
        };
        let current_epoch = u64::try_from(raw_epoch.max(0)).unwrap_or(0);
        if WorkMode::parse(&raw_mode) != Some(WorkMode::Plan) || current_epoch != expected_epoch {
            return Ok(SwitchToBuildOutcome::Stale);
        }
        let current_pending_id: Option<String> = tx
            .query_row(
                "SELECT request_id FROM agent_build_review \
                 WHERE session_id = ?1 AND status = 'pending' AND epoch = ?2 \
                 ORDER BY created_at_ms DESC LIMIT 1",
                params![session_id, expected_epoch as i64],
                |r| r.get(0),
            )
            .optional()?;
        if current_pending_id.as_deref() != expected_pending_request_id {
            return Ok(SwitchToBuildOutcome::Stale);
        }
        let next_epoch = current_epoch.saturating_add(1);
        let now = now_ms();
        tx.execute(
            "UPDATE agent_build_review SET status = 'stale', resolved_at_ms = ?1 \
             WHERE session_id = ?2 AND status = 'pending'",
            params![now, session_id],
        )?;
        tx.execute(
            "UPDATE agent_session \
             SET work_mode = 'build', work_mode_epoch = ?1, plan_bound_docs_json = NULL, \
                 plan_doc_review_started = 0 \
             WHERE external_id = ?2",
            params![next_epoch as i64, session_id],
        )?;
        let next_seq = next_timeline_sequence(&tx, session_id)?;
        tx.execute(
            "INSERT INTO agent_work_mode_switch \
             (id, session_id, sequence, from_mode, to_mode, epoch, created_at_ms) \
             VALUES (?1, ?2, ?3, 'plan', 'build', ?4, ?5)",
            params![
                new_external_id("wms"),
                session_id,
                next_seq,
                next_epoch as i64,
                now,
            ],
        )?;
        tx.commit()?;
        Ok(SwitchToBuildOutcome::Switched(ModeSnapshot {
            mode: WorkMode::Build,
            epoch: next_epoch,
        }))
    }

    /// 将指定会话全部未决实施提案标为 `stale`（切 cwd、rewind、修订文档或追加约束时调用）。
    pub fn invalidate_pending_build_reviews(&self, session_id: &str) -> Result<usize> {
        let tx = self.write_transaction()?;
        let updated = tx.execute(
            "UPDATE agent_build_review SET status = 'stale', resolved_at_ms = ?1 \
             WHERE session_id = ?2 AND status = 'pending'",
            params![now_ms(), session_id],
        )?;
        tx.commit()?;
        Ok(updated)
    }

    /// 唯一允许将 `Plan` 提升为 `Build` 的事务性审批提交：
    /// 校验 `operation_id` 幂等、当前会话仍处于 `Plan` 且 `epoch` 未变、
    /// `request_id` 为 `pending` 且 `content_version` 一致，然后同事务切 `Build` 并推进 `epoch`。
    pub fn approve_build_review(
        &self,
        session_id: &str,
        request_id: &str,
        expected_epoch: u64,
        expected_content_version: &str,
        operation_id: &str,
    ) -> Result<ApproveReviewOutcome> {
        let tx = self.write_transaction()?;
        let already_op: Option<String> = tx
            .query_row(
                "SELECT request_id FROM agent_build_review WHERE operation_id = ?1",
                params![operation_id],
                |r| r.get(0),
            )
            .optional()?;
        if already_op.is_some() {
            return Ok(ApproveReviewOutcome::AlreadyConsumed);
        }
        let session_row: Option<(String, i64)> = tx
            .query_row(
                "SELECT work_mode, work_mode_epoch FROM agent_session WHERE external_id = ?1",
                params![session_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((raw_mode, raw_epoch)) = session_row else {
            return Err(DbError::SessionMissing);
        };
        let current_epoch = u64::try_from(raw_epoch.max(0)).unwrap_or(0);
        if WorkMode::parse(&raw_mode) != Some(WorkMode::Plan) || current_epoch != expected_epoch {
            return Ok(ApproveReviewOutcome::Stale);
        }
        let review_row: Option<(String, i64, String)> = tx
            .query_row(
                "SELECT status, epoch, content_version FROM agent_build_review \
                 WHERE request_id = ?1 AND session_id = ?2",
                params![request_id, session_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((status, rev_epoch, content_version)) = review_row else {
            return Ok(ApproveReviewOutcome::Stale);
        };
        if status != "pending"
            || u64::try_from(rev_epoch.max(0)).unwrap_or(0) != expected_epoch
            || content_version != expected_content_version
        {
            return Ok(ApproveReviewOutcome::Stale);
        }
        let now = now_ms();
        let next_epoch = current_epoch.saturating_add(1);
        tx.execute(
            "UPDATE agent_build_review \
             SET status = 'approved', operation_id = ?1, resolved_at_ms = ?2 \
             WHERE request_id = ?3 AND status = 'pending'",
            params![operation_id, now, request_id],
        )?;
        tx.execute(
            "UPDATE agent_session \
             SET work_mode = 'build', work_mode_epoch = ?1, plan_bound_docs_json = NULL, \
                 plan_doc_review_started = 0 \
             WHERE external_id = ?2",
            params![next_epoch as i64, session_id],
        )?;
        let next_seq = next_timeline_sequence(&tx, session_id)?;
        tx.execute(
            "INSERT INTO agent_work_mode_switch \
             (id, session_id, sequence, from_mode, to_mode, epoch, created_at_ms) \
             VALUES (?1, ?2, ?3, 'plan', 'build', ?4, ?5)",
            params![
                new_external_id("wms"),
                session_id,
                next_seq,
                next_epoch as i64,
                now,
            ],
        )?;
        tx.commit()?;
        Ok(ApproveReviewOutcome::Approved {
            snapshot: ModeSnapshot {
                mode: WorkMode::Build,
                epoch: next_epoch,
            },
        })
    }

    /// 拒绝/退回当前待审实施提案（保持 `Plan` 模式不变，旧提案不可再批准）。
    pub fn reject_build_review(
        &self,
        session_id: &str,
        request_id: &str,
        expected_epoch: u64,
    ) -> Result<bool> {
        let tx = self.write_transaction()?;
        let updated = tx.execute(
            "UPDATE agent_build_review SET status = 'rejected', resolved_at_ms = ?1 \
             WHERE request_id = ?2 AND session_id = ?3 AND epoch = ?4 AND status = 'pending'",
            params![now_ms(), request_id, session_id, expected_epoch as i64],
        )?;
        tx.commit()?;
        Ok(updated > 0)
    }

    /// 推导在给定消息 `boundary_sequence` 之前（严格 `< boundary_sequence`）生效的工作模式，
    /// 供 Fork 恢复边界时刻的工作模式（全量分叉传 `None` 取当前持久化模式）。
    pub fn effective_work_mode_before(
        &self,
        session_id: &str,
        boundary_sequence: Option<i64>,
    ) -> Result<WorkMode> {
        let Some(boundary) = boundary_sequence else {
            return Ok(self.session_work_mode(session_id)?.mode);
        };
        let last_before: Option<String> = self
            .conn
            .query_row(
                "SELECT to_mode FROM agent_work_mode_switch \
                 WHERE session_id = ?1 AND sequence < ?2 \
                 ORDER BY sequence DESC, id DESC LIMIT 1",
                params![session_id, boundary],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(raw) = last_before {
            return WorkMode::parse(&raw).ok_or_else(|| {
                DbError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("unknown work_mode_switch to_mode: {raw}"),
                ))
            });
        }
        // 分叉点之前无显式切换记录：若之后存在首条切换记录，其 `from_mode` 即初始模式；否则取会话当前模式。
        let first_after: Option<String> = self
            .conn
            .query_row(
                "SELECT from_mode FROM agent_work_mode_switch \
                 WHERE session_id = ?1 AND sequence >= ?2 \
                 ORDER BY sequence ASC, id ASC LIMIT 1",
                params![session_id, boundary],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(raw) = first_after {
            return WorkMode::parse(&raw).ok_or_else(|| {
                DbError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("unknown work_mode_switch from_mode: {raw}"),
                ))
            });
        }
        Ok(self.session_work_mode(session_id)?.mode)
    }
}

/// 在事务内取当前会话下一个时间线 `sequence`（与主时间线共用统一编号空间）。
fn next_timeline_sequence(tx: &rusqlite::Transaction<'_>, session_id: &str) -> Result<i64> {
    crate::db::chat::next_session_sequence(tx, session_id)
}

#[cfg(test)]
mod tests;
