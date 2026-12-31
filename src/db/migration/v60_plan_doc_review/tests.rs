//! v60 迁移与 `plan_doc_review_started` 单元测试（覆盖 M1–M8）。

use std::path::Path;

use crate::chat::work_mode::{BuildReviewRequest, ReviewBody, ReviewedFile, WorkMode};
use crate::db::chat::ModelSnapshot;
use crate::db::{Database, DbError, SCHEMA_VERSION};

fn temp_db_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lx-v60-{tag}-{}-{}",
        std::process::id(),
        crate::db::new_external_id("t")
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn check_integrity(db: &Database) {
    let integrity: String = db
        .connection()
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity_check");
    assert_eq!(integrity, "ok");
    let mut fk_stmt = db
        .connection()
        .prepare("PRAGMA foreign_key_check")
        .expect("fk prepare");
    let fk_rows: Vec<String> = fk_stmt
        .query_map([], |row| row.get::<_, String>(0))
        .expect("fk query")
        .collect::<std::result::Result<Vec<_>, _>>()
        .expect("fk collect");
    assert!(fk_rows.is_empty(), "foreign key violations: {fk_rows:?}");
}

fn table_counts(db: &Database) -> [i64; 5] {
    let tables = [
        "agent_session",
        "agent_message",
        "agent_message_part",
        "agent_build_review",
        "agent_work_mode_switch",
    ];
    tables.map(|t| {
        db.connection()
            .query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
            .expect("count")
    })
}

fn model() -> ModelSnapshot {
    ModelSnapshot {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    }
}

fn sample_doc_body(path: &str, hash: &str) -> ReviewBody {
    ReviewBody::Documents {
        files: vec![ReviewedFile {
            path: path.into(),
            sha256: hash.into(),
            bytes: 42,
        }],
    }
}

/// 降级临时测试库到 v59（移除 `plan_doc_review_started` 并设置 `user_version = 59`）。
fn downgrade_to_v59(db: &Database) {
    db.connection()
        .execute_batch(
            "ALTER TABLE agent_session DROP COLUMN plan_doc_review_started;
             PRAGMA user_version = 59;",
        )
        .expect("downgrade to v59");
}

/// M1 + M2 + M3 + M4：空库、v59 有行升级、v58 链式升级，核对五表行数与所有旧库快照的 `D` 初值。
#[test]
fn m1_m2_m3_m4_v60_upgrade_preserves_rows_and_backfills_all_legacy_cases() {
    let dir = temp_db_dir("m1-m4");
    let db_path = dir.join("v60.db");
    let ws = Path::new("/tmp/lx-v60-ws");

    // 1. 空库初始化至 SCHEMA_VERSION (>= 60)。
    let db = Database::open(&db_path).expect("open fresh");
    let ver: i64 = db
        .connection()
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .expect("version");
    assert_eq!(ver, SCHEMA_VERSION);
    const { assert!(SCHEMA_VERSION >= 60) };
    check_integrity(&db);

    db.trust_workspace(ws, "ws").expect("trust");

    // 构造 8 个覆盖 M2 / M3 / M4 全部边界的会话：
    // (a) Build 会话但历史上曾有文档审批 -> D=0
    let s_build_old_doc = db
        .begin_turn(ws, None, "build old doc", &model())
        .unwrap()
        .session_id;
    let p1 = db
        .set_session_work_mode(&s_build_old_doc, WorkMode::Plan, None, true)
        .unwrap();
    let doc_req = BuildReviewRequest::new(
        s_build_old_doc.clone(),
        "rev-old-build".into(),
        p1.epoch,
        "Old".into(),
        sample_doc_body("docs/a.md", "aaa"),
    );
    db.create_build_review(&doc_req).unwrap();
    db.set_session_work_mode(&s_build_old_doc, WorkMode::Build, None, true)
        .unwrap();

    // (b) Plan 仅绑定文档从未提审 -> D=0
    let s_bound_only = db
        .begin_turn(ws, None, "bound only", &model())
        .unwrap()
        .session_id;
    db.set_session_work_mode(
        &s_bound_only,
        WorkMode::Plan,
        Some(&["docs/plan.md".into()]),
        true,
    )
    .unwrap();

    // (c) Plan 有同 epoch 纯文字 pending -> D=0
    let s_proposal_pending = db
        .begin_turn(ws, None, "proposal pending", &model())
        .unwrap()
        .session_id;
    let p_prop = db
        .set_session_work_mode(&s_proposal_pending, WorkMode::Plan, None, true)
        .unwrap();
    let prop_req = BuildReviewRequest::new(
        s_proposal_pending.clone(),
        "rev-prop".into(),
        p_prop.epoch,
        "Text Plan".into(),
        ReviewBody::Proposal {
            text: "Do step 1".into(),
        },
    );
    db.create_build_review(&prop_req).unwrap();

    // (d) Plan 有同 epoch 绑定文档 pending -> D=1（M3）
    let s_doc_pending_bound = db
        .begin_turn(ws, None, "doc pending bound", &model())
        .unwrap()
        .session_id;
    let p_doc_b = db
        .set_session_work_mode(
            &s_doc_pending_bound,
            WorkMode::Plan,
            Some(&["docs/design.md".into()]),
            true,
        )
        .unwrap();
    let doc_b_req = BuildReviewRequest::new(
        s_doc_pending_bound.clone(),
        "rev-doc-bound".into(),
        p_doc_b.epoch,
        "Bound Doc".into(),
        sample_doc_body("docs/design.md", "bbb"),
    );
    db.create_build_review(&doc_b_req).unwrap();

    // (e) Plan 有同 epoch 仅 `files` 提交的文档 pending（bound_docs 为空）-> D=1（M3）
    let s_doc_pending_files = db
        .begin_turn(ws, None, "doc pending files", &model())
        .unwrap()
        .session_id;
    let p_doc_f = db
        .set_session_work_mode(&s_doc_pending_files, WorkMode::Plan, None, true)
        .unwrap();
    let doc_f_req = BuildReviewRequest::new(
        s_doc_pending_files.clone(),
        "rev-doc-files".into(),
        p_doc_f.epoch,
        "Files Doc".into(),
        sample_doc_body("docs/task.md", "ccc"),
    );
    db.create_build_review(&doc_f_req).unwrap();

    // (f) Plan 同段文档已 stale / rejected -> D=1（M4）
    let s_same_seg_stale = db
        .begin_turn(ws, None, "same seg stale", &model())
        .unwrap()
        .session_id;
    let p_stale = db
        .set_session_work_mode(&s_same_seg_stale, WorkMode::Plan, None, true)
        .unwrap();
    let stale_req = BuildReviewRequest::new(
        s_same_seg_stale.clone(),
        "rev-stale".into(),
        p_stale.epoch,
        "Stale".into(),
        sample_doc_body("docs/stale.md", "ddd"),
    );
    db.create_build_review(&stale_req).unwrap();
    db.invalidate_pending_build_reviews(&s_same_seg_stale)
        .unwrap();

    let s_same_seg_rejected = db
        .begin_turn(ws, None, "same seg rejected", &model())
        .unwrap()
        .session_id;
    let p_rej = db
        .set_session_work_mode(&s_same_seg_rejected, WorkMode::Plan, None, true)
        .unwrap();
    let rej_req = BuildReviewRequest::new(
        s_same_seg_rejected.clone(),
        "rev-rej".into(),
        p_rej.epoch,
        "Rej".into(),
        sample_doc_body("docs/rej.md", "eee"),
    );
    db.create_build_review(&rej_req).unwrap();
    db.reject_build_review(&s_same_seg_rejected, "rev-rej", p_rej.epoch)
        .unwrap();

    // (g) 前一段 Plan 有 stale 文档，后切 Build 再新进 Plan（有明确 to_mode='plan' 边界）-> D=0（M4）
    let s_prev_seg_stale = db
        .begin_turn(ws, None, "prev seg stale", &model())
        .unwrap()
        .session_id;
    let p_prev = db
        .set_session_work_mode(&s_prev_seg_stale, WorkMode::Plan, None, true)
        .unwrap();
    let prev_req = BuildReviewRequest::new(
        s_prev_seg_stale.clone(),
        "rev-prev".into(),
        p_prev.epoch,
        "Prev".into(),
        sample_doc_body("docs/prev.md", "fff"),
    );
    db.create_build_review(&prev_req).unwrap();
    db.set_session_work_mode(&s_prev_seg_stale, WorkMode::Build, None, true)
        .unwrap();
    db.set_session_work_mode(&s_prev_seg_stale, WorkMode::Plan, None, true)
        .unwrap();

    // (h) 模拟旧撤销删除了切换边界、存在无法归段的文档历史 -> 保守置 D=1（M4）
    let s_ambiguous = db
        .begin_turn(ws, None, "ambiguous", &model())
        .unwrap()
        .session_id;
    let p_amb = db
        .set_session_work_mode(&s_ambiguous, WorkMode::Plan, None, true)
        .unwrap();
    let amb_req = BuildReviewRequest::new(
        s_ambiguous.clone(),
        "rev-amb".into(),
        p_amb.epoch,
        "Amb".into(),
        sample_doc_body("docs/amb.md", "ggg"),
    );
    db.create_build_review(&amb_req).unwrap();
    db.invalidate_pending_build_reviews(&s_ambiguous).unwrap();
    db.connection()
        .execute(
            "DELETE FROM agent_work_mode_switch WHERE session_id = ?1",
            rusqlite::params![s_ambiguous],
        )
        .unwrap();

    let counts_before = table_counts(&db);
    downgrade_to_v59(&db);
    drop(db);

    // 重新打开触发 v59 -> v60 升级。
    let upgraded = Database::open(&db_path).expect("upgrade v59 -> v60");
    let ver_after: i64 = upgraded
        .connection()
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .expect("version after");
    assert_eq!(ver_after, SCHEMA_VERSION);
    assert_eq!(
        table_counts(&upgraded),
        counts_before,
        "M1: 升级前后五表行数必须完全一致"
    );
    check_integrity(&upgraded);

    // 逐例断言 M2 / M3 / M4：
    assert!(
        !upgraded
            .session_work_mode(&s_build_old_doc)
            .unwrap()
            .plan_doc_review_started
    );
    assert!(
        !upgraded
            .session_work_mode(&s_bound_only)
            .unwrap()
            .plan_doc_review_started
    );
    let prop_state = upgraded.session_work_mode(&s_proposal_pending).unwrap();
    assert!(!prop_state.plan_doc_review_started);
    assert_eq!(
        prop_state
            .pending_review
            .as_ref()
            .map(|r| r.request_id.as_str()),
        Some("rev-prop")
    );

    let doc_b_state = upgraded.session_work_mode(&s_doc_pending_bound).unwrap();
    assert!(doc_b_state.plan_doc_review_started);
    assert_eq!(
        doc_b_state
            .pending_review
            .as_ref()
            .map(|r| (r.request_id.as_str(), r.content_version.as_str())),
        Some(("rev-doc-bound", doc_b_req.content_version.as_str()))
    );

    let doc_f_state = upgraded.session_work_mode(&s_doc_pending_files).unwrap();
    assert!(doc_f_state.plan_doc_review_started);
    assert_eq!(
        doc_f_state
            .pending_review
            .as_ref()
            .map(|r| r.request_id.as_str()),
        Some("rev-doc-files")
    );

    assert!(
        upgraded
            .session_work_mode(&s_same_seg_stale)
            .unwrap()
            .plan_doc_review_started
    );
    assert!(
        upgraded
            .session_work_mode(&s_same_seg_rejected)
            .unwrap()
            .plan_doc_review_started
    );
    assert!(
        !upgraded
            .session_work_mode(&s_prev_seg_stale)
            .unwrap()
            .plan_doc_review_started,
        "M4: 可证实前段 stale 不得污染新 Plan 段"
    );
    assert!(
        upgraded
            .session_work_mode(&s_ambiguous)
            .unwrap()
            .plan_doc_review_started,
        "M4: 丢失边界的文档历史保守置 1"
    );

    // 验证经 v58 -> v59 -> v60 链式升级同样一致。
    upgraded
        .connection()
        .execute_batch(
            "ALTER TABLE agent_session DROP COLUMN plan_doc_review_started;
             ALTER TABLE agent_message DROP COLUMN context_input_estimate_json;
             PRAGMA user_version = 58;",
        )
        .expect("downgrade to v58");
    drop(upgraded);
    let from_v58 = Database::open(&db_path).expect("upgrade v58 -> v60");
    assert_eq!(table_counts(&from_v58), counts_before);
    check_integrity(&from_v58);
    assert!(
        from_v58
            .session_work_mode(&s_doc_pending_bound)
            .unwrap()
            .plan_doc_review_started
    );
    assert!(
        !from_v58
            .session_work_mode(&s_prev_seg_stale)
            .unwrap()
            .plan_doc_review_started
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// M5 + M8：文档提审事务回滚不置位；替换失败保留 v1 与 `D=1`；完整生命周期 `1/1/1/0/0`。
#[test]
fn m5_m8_doc_review_flag_atomicity_and_full_lifecycle() {
    let dir = temp_db_dir("m5-m8");
    let db_path = dir.join("m5-m8.db");
    let ws = Path::new("/tmp/lx-v60-m5");
    let db = Database::open(&db_path).expect("open");
    db.trust_workspace(ws, "ws").expect("trust");

    let sid = db.begin_turn(ws, None, "m5", &model()).unwrap().session_id;
    let p1 = db
        .set_session_work_mode(&sid, WorkMode::Plan, None, true)
        .unwrap();

    // 1. 首次文档提审 epoch 不匹配（失败）-> 不得置位 D。
    let bad_epoch = BuildReviewRequest::new(
        sid.clone(),
        "rev-bad".into(),
        p1.epoch + 9,
        "Bad".into(),
        sample_doc_body("docs/a.md", "h1"),
    );
    assert!(matches!(
        db.create_build_review(&bad_epoch),
        Err(DbError::RewindTargetChanged)
    ));
    assert!(!db.session_work_mode(&sid).unwrap().plan_doc_review_started);

    // 2. 首次有效文档提审 -> D=1。
    let v1 = BuildReviewRequest::new(
        sid.clone(),
        "rev-v1".into(),
        p1.epoch,
        "V1".into(),
        sample_doc_body("docs/a.md", "h1"),
    );
    db.create_build_review(&v1).unwrap();
    assert!(db.session_work_mode(&sid).unwrap().plan_doc_review_started);

    // 3. v2 替换失败（重复主键冲突注入失败）-> 回滚，仍保留 v1 pending 且 D=1。
    let dup_pk = BuildReviewRequest::new(
        sid.clone(),
        "rev-v1".into(),
        p1.epoch,
        "V2 Dup".into(),
        sample_doc_body("docs/a.md", "h2"),
    );
    assert!(db.create_build_review(&dup_pk).is_err());
    let after_fail = db.session_work_mode(&sid).unwrap();
    assert!(after_fail.plan_doc_review_started);
    assert_eq!(
        after_fail
            .pending_review
            .as_ref()
            .map(|r| (r.request_id.as_str(), r.title.as_str())),
        Some(("rev-v1", "V1"))
    );

    // 4. M8 完整生命周期：失效 -> 重开库 -> 显式只切 Build -> 再次进入 Plan => D 依次为 1 / 1 / 1 / 0 / 0。
    db.invalidate_pending_build_reviews(&sid).unwrap();
    assert!(db.session_work_mode(&sid).unwrap().plan_doc_review_started);
    drop(db);

    let reopened = Database::open(&db_path).expect("reopen");
    assert!(
        reopened
            .session_work_mode(&sid)
            .unwrap()
            .plan_doc_review_started
    );
    reopened
        .set_session_work_mode(&sid, WorkMode::Build, None, true)
        .unwrap();
    assert!(
        !reopened
            .session_work_mode(&sid)
            .unwrap()
            .plan_doc_review_started
    );
    reopened
        .set_session_work_mode(&sid, WorkMode::Plan, None, true)
        .unwrap();
    assert!(
        !reopened
            .session_work_mode(&sid)
            .unwrap()
            .plan_doc_review_started
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// M6 + M7：兼容同名列幂等升级、不兼容同名列/非法值拒绝并回滚、故障后重试成功、高版本拒绝。
#[test]
fn m6_m7_existing_column_validation_rollback_idempotency_and_unsupported_version() {
    let dir = temp_db_dir("m6-m7");
    let db_path = dir.join("m6-m7.db");
    let ws = Path::new("/tmp/lx-v60-m7");

    let db = Database::open(&db_path).expect("open");
    db.trust_workspace(ws, "ws").expect("trust");
    let sid = db.begin_turn(ws, None, "m7", &model()).unwrap().session_id;
    let p1 = db
        .set_session_work_mode(&sid, WorkMode::Plan, None, true)
        .unwrap();
    let req = BuildReviewRequest::new(
        sid.clone(),
        "rev-m7".into(),
        p1.epoch,
        "M7".into(),
        sample_doc_body("docs/m7.md", "hhh"),
    );
    db.create_build_review(&req).unwrap();

    // 1. M7: 兼容同名列已存在（version=59 且已有 plan_doc_review_started=0）-> 幂等升级并回填。
    db.connection()
        .execute_batch(
            "UPDATE agent_session SET plan_doc_review_started = 0;
             PRAGMA user_version = 59;",
        )
        .unwrap();
    drop(db);
    let compat = Database::open(&db_path).expect("compat upgrade");
    assert!(
        compat
            .session_work_mode(&sid)
            .unwrap()
            .plan_doc_review_started
    );
    check_integrity(&compat);

    // 2. M7: 重复打开（version=60）不再重复回填：即使手工将 D 清 0，重启后保持 0。
    compat
        .connection()
        .execute(
            "UPDATE agent_session SET plan_doc_review_started = 0 WHERE external_id = ?1",
            rusqlite::params![sid],
        )
        .unwrap();
    drop(compat);
    let reopened = Database::open(&db_path).expect("reopen v60");
    assert!(
        !reopened
            .session_work_mode(&sid)
            .unwrap()
            .plan_doc_review_started,
        "正常重启绝不能重新跑旧库回填覆盖当前状态"
    );

    // 3. M6: 模拟不兼容同名列（TEXT）触发迁移失败 -> 必须回滚且 user_version 停留在 59。
    reopened
        .connection()
        .execute_batch(
            "ALTER TABLE agent_session DROP COLUMN plan_doc_review_started;
             ALTER TABLE agent_session ADD COLUMN plan_doc_review_started TEXT NOT NULL DEFAULT 'bad';
             PRAGMA user_version = 59;",
        )
        .unwrap();
    drop(reopened);
    let err = match Database::open(&db_path) {
        Ok(_) => panic!("incompatible column must fail"),
        Err(err) => err,
    };
    assert!(matches!(err, DbError::Io(_)));

    // 确认失败后版本未前进；清理坏列后重试迁移成功。
    let raw = rusqlite::Connection::open(&db_path).expect("raw conn");
    let ver_stuck: i64 = raw
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(ver_stuck, 59, "M6: 迁移失败后 user_version 必须保持原值 59");
    raw.execute_batch("ALTER TABLE agent_session DROP COLUMN plan_doc_review_started;")
        .unwrap();
    drop(raw);

    let recovered = Database::open(&db_path).expect("retry migration succeeds");
    check_integrity(&recovered);
    assert!(
        recovered
            .session_work_mode(&sid)
            .unwrap()
            .plan_doc_review_started
    );

    // 4. M7: 高于当前程序支持的版本必须拒绝（UnsupportedSchema）。
    recovered
        .connection()
        .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
        .unwrap();
    drop(recovered);
    assert!(matches!(
        Database::open(&db_path),
        Err(DbError::UnsupportedSchema(v)) if v == SCHEMA_VERSION + 1
    ));

    let _ = std::fs::remove_dir_all(&dir);
}
