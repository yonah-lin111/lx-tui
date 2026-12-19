//! `WorkMode` 持久化、单事务审批（防过期/防重放/防双窗格竞争）与分叉点模式重建单测。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use crate::chat::work_mode::{BuildReviewRequest, ReviewBody, ReviewedFile, WorkMode};
use crate::db::chat::{ChatPart, ModelSnapshot, TurnOutcome, Usage};

fn temp_db(label: &str) -> (Database, PathBuf) {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "lx-work-mode-db-{label}-{}-{id}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("mkdir");
    let db = Database::open(&root.join("lx.db")).expect("open db");
    let ws = root.join("ws");
    db.trust_workspace(&ws, "ws").expect("trust");
    (db, ws)
}

fn model() -> ModelSnapshot {
    ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    }
}

fn create_session(db: &Database, ws: &std::path::Path) -> String {
    let t = db.begin_turn(ws, None, "hello", &model()).expect("begin");
    db.finish(
        ws,
        &t.assistant_message_id,
        &[ChatPart {
            position: 0,
            kind: "text".into(),
            content: "hi".into(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        }],
        &TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Usage::default(),
    )
    .expect("finish");
    t.session_id
}

#[test]
fn work_mode_defaults_to_build_and_approval_enforces_epoch_version_and_idempotency() {
    let (db, ws) = temp_db("approval");
    let sid = create_session(&db, &ws);

    let initial = db.session_work_mode(&sid).expect("initial");
    assert_eq!(initial.mode, WorkMode::Build);
    assert_eq!(initial.epoch, 0);
    assert!(initial.bound_docs.is_empty());

    // 进入 Plan 并绑定两份文档。
    let bound = vec![
        "docs/feature/demo/design.md".to_string(),
        "docs/feature/demo/task.md".to_string(),
    ];
    let snap = db
        .set_session_work_mode(&sid, WorkMode::Plan, Some(&bound), true)
        .expect("enter plan");
    assert_eq!(snap.mode, WorkMode::Plan);
    assert_eq!(snap.epoch, 1);

    // 提交 v1 提案。
    let body_v1 = ReviewBody::Documents {
        files: vec![
            ReviewedFile {
                path: "docs/feature/demo/design.md".into(),
                sha256: "aaa".into(),
                bytes: 100,
            },
            ReviewedFile {
                path: "docs/feature/demo/task.md".into(),
                sha256: "bbb".into(),
                bytes: 80,
            },
        ],
    };
    let req_v1 = BuildReviewRequest::new(
        sid.clone(),
        "rev-1".into(),
        snap.epoch,
        "Demo Plan".into(),
        body_v1,
    );
    db.create_build_review(&req_v1).expect("create v1");

    // 修订文档后提交 v2（旧 v1 自动变 stale）。
    let body_v2 = ReviewBody::Documents {
        files: vec![
            ReviewedFile {
                path: "docs/feature/demo/design.md".into(),
                sha256: "aaa".into(),
                bytes: 100,
            },
            ReviewedFile {
                path: "docs/feature/demo/task.md".into(),
                sha256: "ccc".into(),
                bytes: 120,
            },
        ],
    };
    let req_v2 = BuildReviewRequest::new(
        sid.clone(),
        "rev-2".into(),
        snap.epoch,
        "Demo Plan v2".into(),
        body_v2,
    );
    db.create_build_review(&req_v2).expect("create v2");

    // 尝试批准已过期的 v1 -> 必须返回 Stale，保持 Plan。
    assert_eq!(
        db.approve_build_review(
            &sid,
            "rev-1",
            snap.epoch,
            &req_v1.content_version,
            "op-stale"
        )
        .expect("approve v1"),
        ApproveReviewOutcome::Stale
    );
    assert_eq!(
        db.session_work_mode(&sid).expect("still plan").mode,
        WorkMode::Plan
    );

    // 尝试用错误内容指纹批准 v2 -> Stale。
    assert_eq!(
        db.approve_build_review(&sid, "rev-2", snap.epoch, "wrong-hash", "op-bad-hash")
            .expect("approve wrong hash"),
        ApproveReviewOutcome::Stale
    );

    // 正确批准 v2 -> 成功切 Build 并推进 epoch。
    let approved = db
        .approve_build_review(&sid, "rev-2", snap.epoch, &req_v2.content_version, "op-win")
        .expect("approve v2");
    assert_eq!(
        approved,
        ApproveReviewOutcome::Approved {
            snapshot: ModeSnapshot {
                mode: WorkMode::Build,
                epoch: 2,
            }
        }
    );

    // 相同 operation_id 重复投递 -> AlreadyConsumed（不重发新轮）。
    assert_eq!(
        db.approve_build_review(&sid, "rev-2", snap.epoch, &req_v2.content_version, "op-win")
            .expect("replay"),
        ApproveReviewOutcome::AlreadyConsumed
    );

    // 另一窗格用不同 operation_id 竞争批准同一 rev-2 -> Stale。
    assert_eq!(
        db.approve_build_review(
            &sid,
            "rev-2",
            snap.epoch,
            &req_v2.content_version,
            "op-pane-2"
        )
        .expect("race"),
        ApproveReviewOutcome::Stale
    );

    let after = db.session_work_mode(&sid).expect("after");
    assert_eq!(after.mode, WorkMode::Build);
    assert_eq!(after.epoch, 2);
    assert!(after.bound_docs.is_empty());
    assert!(after.pending_review.is_none());
}

#[test]
fn effective_work_mode_before_tracks_mode_switches_across_turns() {
    let (db, ws) = temp_db("history");
    let sid = create_session(&db, &ws);
    // sequence 0 (user), 1 (assistant) 均在 Build；随后切到 Plan（sequence 2）。
    db.set_session_work_mode(&sid, WorkMode::Plan, None, true)
        .expect("to plan");
    // 在 Plan 下再发一轮：必须分配 sequence 3, 4，绝不能与 sequence 2 的 mode_switch 碰撞！
    let t2 = db
        .begin_turn(&ws, Some(&sid), "plan turn", &model())
        .expect("t2");
    let msgs = db
        .load_chat_session(&ws, &sid)
        .expect("load")
        .expect("msgs");
    let t2_user = msgs
        .iter()
        .find(|m| m.external_id == t2.user_message_id)
        .expect("t2 user");
    assert_eq!(
        t2_user.sequence, 3,
        "新用户消息序号不得与 agent_work_mode_switch(2) 碰撞"
    );
    db.finish(
        &ws,
        &t2.assistant_message_id,
        &[],
        &TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Usage::default(),
    )
    .expect("finish t2");
    // 在边界 2 之前是 Build；在 t2 用户消息（边界 3）之前已经是 Plan！
    assert_eq!(
        db.effective_work_mode_before(&sid, Some(1))
            .expect("before 1"),
        WorkMode::Build
    );
    assert_eq!(
        db.effective_work_mode_before(&sid, Some(t2_user.sequence))
            .expect("before t2 user"),
        WorkMode::Plan
    );
    assert_eq!(
        db.effective_work_mode_before(&sid, Some(4))
            .expect("before 4"),
        WorkMode::Plan
    );
    assert_eq!(
        db.effective_work_mode_before(&sid, None).expect("full"),
        WorkMode::Plan
    );
}

#[test]
fn rewind_restores_session_work_mode_and_bumps_epoch() {
    let (db, ws) = temp_db("rewind-work-mode");
    let sid = create_session(&db, &ws);
    // 轮次 1 后切入 Plan（seq 2）。
    db.set_session_work_mode(&sid, WorkMode::Plan, Some(&["docs/plan.md".into()]), true)
        .expect("to plan");
    // 轮次 2（在 Plan 下，seq 3, 4），随后批准切回 Build（seq 5）。
    let t2 = db
        .begin_turn(&ws, Some(&sid), "plan turn", &model())
        .expect("t2");
    db.finish(
        &ws,
        &t2.assistant_message_id,
        &[],
        &TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Usage::default(),
    )
    .expect("finish t2");
    let body = ReviewBody::Proposal {
        text: "Build plan".into(),
    };
    let req = BuildReviewRequest::new(sid.clone(), "rev-rewind".into(), 1, "Plan".into(), body);
    db.create_build_review(&req).expect("create review");
    assert!(matches!(
        db.approve_build_review(&sid, &req.request_id, 1, &req.content_version, "op-approve")
            .expect("approve"),
        ApproveReviewOutcome::Approved { .. }
    ));
    assert_eq!(
        db.session_work_mode(&sid).expect("wm").mode,
        WorkMode::Build
    );

    // 撤销轮次 2（包含其后的 Build 切换）：session.work_mode 必须回滚到 Plan 且 epoch 递增。
    let rev = db.session_revision(&sid).expect("rev");
    db.begin_operation(
        &ws,
        "op-rewind-wm",
        &sid,
        &t2.user_message_id,
        rev,
        "delete_only",
        "plan turn",
    )
    .expect("begin rewind op");
    db.commit_rewind(
        &ws,
        &crate::db::chat::rewind::RewindCommit {
            operation_id: "op-rewind-wm".into(),
            session_id: sid.clone(),
            target_user_message_id: t2.user_message_id,
            expected_revision: rev,
            delete_conversation: true,
            revert_files: false,
            kind: "delete_only".into(),
            restored_file_count: 0,
            files_already_restored: false,
        },
    )
    .expect("rewind");
    let after = db.session_work_mode(&sid).expect("after rewind");
    assert_eq!(after.mode, WorkMode::Plan, "撤销 Build 轮次后必须回到 Plan");
    assert!(after.epoch >= 3, "epoch 必须单调递增以废止旧审批");
    assert!(after.bound_docs.is_empty());
    assert!(after.pending_review.is_none());
}
