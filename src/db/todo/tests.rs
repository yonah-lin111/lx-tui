//! todo 持久层测试：UPSERT 语义、位置顺移、删除重排与撤销恢复。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::*;
use crate::db::DbError;

/// 独立临时目录中的数据库路径；每个测试互不共享。
fn open_test_database() -> Database {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let path: PathBuf = std::env::temp_dir()
        .join(format!("lx-tui-todo-test-{nanos:x}-{sequence:x}"))
        .join("lx.db");
    Database::open(&path).expect("database opens")
}

/// 位置序列（断言密集性）。
fn positions(items: &[TodoRecord]) -> Vec<i64> {
    items.iter().map(|item| item.position).collect()
}

/// 文本序列（断言顺序）。
fn texts(items: &[TodoRecord]) -> Vec<&str> {
    items.iter().map(|item| item.text.as_str()).collect()
}

/// 造一条位于末尾的新 todo。
fn append(db: &Database, text: &str) -> TodoRecord {
    let position = i64::try_from(db.todo_count().expect("count")).expect("fits");
    let record = TodoRecord::new(text, TodoStatus::Todo, position);
    db.save_todo(&record).expect("save");
    record
}

#[test]
fn save_todo_insert_shifts_positions() {
    let db = open_test_database();
    let first = append(&db, "first");
    let second = append(&db, "second");
    assert_eq!(positions(&db.list_todos().expect("list")), vec![0, 1]);

    // 插到中间：原第 1 条顺移，其余不动。
    let middle = TodoRecord::new("middle", TodoStatus::Todo, 1);
    db.save_todo(&middle).expect("insert middle");

    let items = db.list_todos().expect("list");
    assert_eq!(texts(&items), vec!["first", "middle", "second"]);
    assert_eq!(positions(&items), vec![0, 1, 2]);
    assert_eq!(items[1].id, middle.id);
    assert_eq!(items[2].id, second.id);
    assert_eq!(items[0].id, first.id);
}

#[test]
fn save_todo_keeps_unique_positions() {
    let db = open_test_database();
    for index in 0..8 {
        // 全部插在 0：每次都把已有行整体顺移一格。
        let record = TodoRecord::new(format!("item-{index}"), TodoStatus::Todo, 0);
        db.save_todo(&record).expect("insert at head");
    }
    let items = db.list_todos().expect("list");
    assert_eq!(positions(&items), (0..8).collect::<Vec<_>>());
    // 每次都插在头部：最新一条排第一，最早一条被挤到末尾。
    assert_eq!(items[0].text, "item-7");
    assert_eq!(items[7].text, "item-0");
    assert_eq!(db.todo_count().expect("count"), 8);
}

#[test]
fn save_todo_is_idempotent() {
    let db = open_test_database();
    let record = append(&db, "stable");
    db.save_todo(&record).expect("repeat save");
    db.save_todo(&record).expect("repeat save again");
    let items = db.list_todos().expect("list");
    assert_eq!(items.len(), 1, "重复写入不新增行");
    assert_eq!(items[0].position, 0);
}

#[test]
fn save_todo_inserts_missing_row_at_position() {
    let db = open_test_database();
    append(&db, "a");
    append(&db, "b");
    // 一条从未写进库的记录（模拟"首次插入失败、之后又编辑"）：位置 1 落库并顺移。
    let ghost = TodoRecord::new("ghost", TodoStatus::InProgress, 1);
    db.save_todo(&ghost).expect("upsert inserts");

    let items = db.list_todos().expect("list");
    assert_eq!(texts(&items), vec!["a", "ghost", "b"]);
    assert_eq!(items[1].status, TodoStatus::InProgress);
}

#[test]
fn save_todo_updates_existing_without_moving_position() {
    let db = open_test_database();
    append(&db, "a");
    let target = append(&db, "b");
    append(&db, "c");

    let mut edited = target.clone();
    edited.text = "b-edited".into();
    edited.status = TodoStatus::Done;
    // 位置字段故意给错：已存在的行不允许通过 UPSERT 挪位。
    edited.position = 0;
    db.save_todo(&edited).expect("update");

    let items = db.list_todos().expect("list");
    assert_eq!(texts(&items), vec!["a", "b-edited", "c"]);
    assert_eq!(positions(&items), vec![0, 1, 2]);
    assert_eq!(items[1].status, TodoStatus::Done);
}

#[test]
fn save_todo_trims_text() {
    let db = open_test_database();
    let record = TodoRecord::new("   padded  ", TodoStatus::Todo, 0);
    db.save_todo(&record).expect("save");
    assert_eq!(db.list_todos().expect("list")[0].text, "padded");
}

#[test]
fn delete_todo_is_idempotent() {
    let db = open_test_database();
    let record = append(&db, "only");
    assert!(db.delete_todo(&record.id).expect("delete"));
    assert!(!db.delete_todo(&record.id).expect("delete missing is ok"));
    assert_eq!(db.todo_count().expect("count"), 0);
}

#[test]
fn delete_todo_renumbers_remaining() {
    let db = open_test_database();
    let first = append(&db, "a");
    append(&db, "b");
    append(&db, "c");
    db.delete_todo(&first.id).expect("delete head");

    let items = db.list_todos().expect("list");
    assert_eq!(texts(&items), vec!["b", "c"]);
    assert_eq!(positions(&items), vec![0, 1]);
}

#[test]
fn restore_todos_reinserts_at_original_positions() {
    let db = open_test_database();
    append(&db, "a");
    let removed_target = append(&db, "b");
    append(&db, "c");
    db.delete_todo(&removed_target.id).expect("delete middle");
    assert_eq!(db.todo_count().expect("count"), 2);

    db.restore_todos(std::slice::from_ref(&removed_target))
        .expect("restore");
    let items = db.list_todos().expect("list");
    assert_eq!(texts(&items), vec!["a", "b", "c"]);
    assert_eq!(positions(&items), vec![0, 1, 2]);
    assert_eq!(items[1].id, removed_target.id);
}

#[test]
fn restore_todos_inserts_back_into_shrunken_list() {
    let db = open_test_database();
    append(&db, "a");
    let tail = append(&db, "b");
    db.delete_todo(&tail.id).expect("delete tail");
    append(&db, "c");
    // 恢复位置 1 在当前长度 2 之内：插回中间。
    db.restore_todos(std::slice::from_ref(&tail))
        .expect("restore");
    let items = db.list_todos().expect("list");
    assert_eq!(texts(&items), vec!["a", "b", "c"]);
    assert_eq!(positions(&items), vec![0, 1, 2]);
}

#[test]
fn restore_todos_clamps_position_beyond_end() {
    let db = open_test_database();
    append(&db, "a");
    let removed = append(&db, "b");
    append(&db, "c");
    db.delete_todo(&removed.id).expect("delete middle");
    assert_eq!(texts(&db.list_todos().expect("list")), vec!["a", "c"]);

    // 原位置 1 已超出当前长度 2？不，仍在范围内；把位置改成远超长度验证钳制。
    let mut far = removed;
    far.position = 99;
    db.restore_todos(&[far]).expect("restore");
    let items = db.list_todos().expect("list");
    assert_eq!(texts(&items), vec!["a", "c", "b"]);
    assert_eq!(positions(&items), vec![0, 1, 2]);
}

#[test]
fn restore_todos_empty_is_noop() {
    let db = open_test_database();
    append(&db, "a");
    db.restore_todos(&[]).expect("noop");
    assert_eq!(db.todo_count().expect("count"), 1);
}

#[test]
fn empty_text_rejected() {
    let db = open_test_database();
    for text in ["", "   ", "\t\n"] {
        let record = TodoRecord::new(text, TodoStatus::Todo, 0);
        assert!(
            matches!(db.save_todo(&record), Err(DbError::InvalidDraft)),
            "{text:?} 应被拒绝"
        );
    }
    assert_eq!(db.todo_count().expect("count"), 0);
}

#[test]
fn oversized_text_rejected() {
    let db = open_test_database();
    // 按字符计数：500 个汉字合法（1500 字节），501 个越界。
    let ok = "字".repeat(500);
    db.save_todo(&TodoRecord::new(ok, TodoStatus::Todo, 0))
        .expect("500 chars is within limit");
    let too_long = "字".repeat(501);
    assert!(matches!(
        db.save_todo(&TodoRecord::new(too_long, TodoStatus::Todo, 1)),
        Err(DbError::MessageTooLarge)
    ));
}

#[test]
fn status_roundtrips_all_three_values() {
    let db = open_test_database();
    for (index, status) in [TodoStatus::Todo, TodoStatus::InProgress, TodoStatus::Done]
        .into_iter()
        .enumerate()
    {
        let record = TodoRecord::new(format!("s{index}"), status, index as i64);
        db.save_todo(&record).expect("save");
    }
    let items = db.list_todos().expect("list");
    assert_eq!(
        items.iter().map(|item| item.status).collect::<Vec<_>>(),
        vec![TodoStatus::Todo, TodoStatus::InProgress, TodoStatus::Done]
    );
}

#[test]
fn unknown_status_text_falls_back_to_todo() {
    assert_eq!(TodoStatus::from_db("done"), TodoStatus::Done);
    assert_eq!(TodoStatus::from_db("in_progress"), TodoStatus::InProgress);
    assert_eq!(TodoStatus::from_db("todo"), TodoStatus::Todo);
    assert_eq!(TodoStatus::from_db("garbage"), TodoStatus::Todo);
}

#[test]
fn status_cycle_walks_three_states() {
    assert_eq!(TodoStatus::Todo.cycle(), TodoStatus::InProgress);
    assert_eq!(TodoStatus::InProgress.cycle(), TodoStatus::Done);
    assert_eq!(TodoStatus::Done.cycle(), TodoStatus::Todo);
}

#[test]
fn priority_cycle_walks_four_levels() {
    assert_eq!(TodoPriority::P0.cycle(), TodoPriority::P1);
    assert_eq!(TodoPriority::P1.cycle(), TodoPriority::P2);
    assert_eq!(TodoPriority::P2.cycle(), TodoPriority::P3);
    assert_eq!(TodoPriority::P3.cycle(), TodoPriority::P0);
    assert_eq!(TodoPriority::from_db("P0"), TodoPriority::P0);
    assert_eq!(TodoPriority::from_db("P2"), TodoPriority::P2);
    assert_eq!(TodoPriority::from_db("P3"), TodoPriority::P3);
    assert_eq!(TodoPriority::from_db("unknown"), TodoPriority::P1);
}

#[test]
fn date_partitioned_positions_and_rollover_to_today() {
    let db = open_test_database();
    let d1 = TodoRecord::new_on(
        "2026-10-28",
        "fri-open",
        TodoStatus::Todo,
        TodoPriority::P0,
        0,
    );
    let d2 = TodoRecord::new_on(
        "2026-10-28",
        "fri-done",
        TodoStatus::Done,
        TodoPriority::P2,
        1,
    );
    let d3 = TodoRecord::new_on(
        "2026-10-29",
        "sat-doing",
        TodoStatus::InProgress,
        TodoPriority::P1,
        0,
    );
    let t1 = TodoRecord::new_on(
        "2026-10-31",
        "today-1",
        TodoStatus::Todo,
        TodoPriority::P3,
        0,
    );
    for record in [&d1, &d2, &d3, &t1] {
        db.save_todo(record).expect("save");
    }

    let past = db
        .list_past_incomplete_todos("2026-10-31")
        .expect("list past incomplete");
    assert_eq!(texts(&past), vec!["fri-open", "sat-doing"]);

    let moved = db
        .rollover_todos_to_date(
            GLOBAL_WORKSPACE_KEY,
            &[d1.id.clone(), d3.id.clone()],
            "2026-10-31",
        )
        .expect("rollover");
    assert_eq!(moved, 2);

    let fri = db.list_todos_by_date("2026-10-28").expect("fri");
    assert_eq!(texts(&fri), vec!["fri-done"]);
    assert_eq!(positions(&fri), vec![0]);

    let today = db.list_todos_by_date("2026-10-31").expect("today");
    assert_eq!(texts(&today), vec!["today-1", "fri-open", "sat-doing"]);
    assert_eq!(positions(&today), vec![0, 1, 2]);
}

#[test]
fn reorder_and_range_stats_by_date() {
    let db = open_test_database();
    let a = TodoRecord::new_on("2026-10-31", "a", TodoStatus::Todo, TodoPriority::P2, 0);
    let b = TodoRecord::new_on("2026-10-31", "b", TodoStatus::Done, TodoPriority::P0, 1);
    let c = TodoRecord::new_on("2026-10-31", "c", TodoStatus::Todo, TodoPriority::P0, 2);
    for record in [&a, &b, &c] {
        db.save_todo(record).expect("save");
    }
    db.reorder_todos(
        GLOBAL_WORKSPACE_KEY,
        "2026-10-31",
        &[c.id.clone(), a.id.clone(), b.id.clone()],
    )
    .expect("reorder");
    let reordered = db.list_todos_by_date("2026-10-31").expect("list");
    assert_eq!(texts(&reordered), vec!["c", "a", "b"]);
    assert_eq!(positions(&reordered), vec![0, 1, 2]);

    let stats = db
        .query_range_stats("2026-10-25", "2026-10-31")
        .expect("range stats");
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].date, "2026-10-31");
    assert_eq!(stats[0].planned_count, 3);
    assert_eq!(stats[0].completed_count, 1);
}

#[test]
fn week_dates_and_shift_date_compute_monday_to_sunday() {
    // 2026-10-31 是周六。
    assert_eq!(weekday_short("2026-10-31"), "Sat");
    let week = week_dates("2026-10-31");
    assert_eq!(
        week,
        [
            "2026-10-26",
            "2026-10-27",
            "2026-10-28",
            "2026-10-29",
            "2026-10-30",
            "2026-10-31",
            "2026-11-01",
        ]
    );
    assert_eq!(shift_date("2026-10-31", 1), "2026-11-01");
    assert_eq!(shift_date("2026-10-31", -7), "2026-10-24");
}

#[test]
fn rollover_does_not_collide_when_target_date_had_sparse_position() {
    let db = open_test_database();
    // 以 position = 1 插入唯一一条今日记录（检验 save_todo 自动归一 + rollover 独立偏移区间不冲突）。
    let target = TodoRecord::new_on(
        "2026-10-31",
        "today-sparse",
        TodoStatus::Todo,
        TodoPriority::P1,
        1,
    );
    let past = TodoRecord::new_on(
        "2026-10-30",
        "past-open",
        TodoStatus::Todo,
        TodoPriority::P0,
        0,
    );
    db.save_todo(&target).expect("save target");
    db.save_todo(&past).expect("save past");

    let moved = db
        .rollover_todos_to_date(
            GLOBAL_WORKSPACE_KEY,
            std::slice::from_ref(&past.id),
            "2026-10-31",
        )
        .expect("rollover without unique index collision");
    assert_eq!(moved, 1);

    let today = db.list_todos_by_date("2026-10-31").expect("list today");
    assert_eq!(texts(&today), vec!["today-sparse", "past-open"]);
    assert_eq!(positions(&today), vec![0, 1]);
}

#[test]
fn save_and_sync_date_todos_persists_group_id_and_positions() {
    let db = open_test_database();
    let date = "2026-11-10";
    let gid = new_todo_group_id();
    let a = TodoRecord::new_on(date, "write api", TodoStatus::Todo, TodoPriority::P1, 0)
        .with_group_id(Some(gid.clone()));
    let b = TodoRecord::new_on(date, "write test", TodoStatus::Todo, TodoPriority::P1, 1)
        .with_group_id(Some(gid.clone()));
    let c = TodoRecord::new_on(date, "fix style", TodoStatus::Todo, TodoPriority::P2, 2);
    for record in [&a, &b, &c] {
        db.save_todo(record).expect("save");
    }
    db.sync_date_todos(
        GLOBAL_WORKSPACE_KEY,
        date,
        &[a.clone(), b.clone(), c.clone()],
    )
    .expect("sync initial group");

    let listed = db.list_todos_by_date(date).expect("list by date");
    assert_eq!(
        listed
            .iter()
            .map(|r| r.group_id.as_deref())
            .collect::<Vec<_>>(),
        vec![Some(gid.as_str()), Some(gid.as_str()), None]
    );
    assert_eq!(
        db.todo_by_id(&a.id)
            .expect("by id")
            .expect("exists")
            .group_id
            .as_deref(),
        Some(gid.as_str())
    );

    // 将 c 也并入聚合组、整体切为 Done 并重排为 [c, a, b]。
    let mut c_grouped = c.clone().with_group_id(Some(gid.clone()));
    c_grouped.status = TodoStatus::Done;
    let mut a_done = a.clone();
    a_done.status = TodoStatus::Done;
    let mut b_done = b.clone();
    b_done.status = TodoStatus::Done;
    db.sync_date_todos(GLOBAL_WORKSPACE_KEY, date, &[c_grouped, a_done, b_done])
        .expect("sync date todos");

    let synced = db.list_todos_by_date(date).expect("synced");
    assert_eq!(texts(&synced), vec!["fix style", "write api", "write test"]);
    assert_eq!(positions(&synced), vec![0, 1, 2]);
    for item in &synced {
        assert_eq!(item.group_id.as_deref(), Some(gid.as_str()));
        assert_eq!(item.status, TodoStatus::Done);
        assert_eq!(item.completed_date.as_deref(), Some(date));
    }
}

#[test]
fn delete_todo_clears_singleton_group_id() {
    let db = open_test_database();
    let date = "2026-11-10";
    let gid = new_todo_group_id();
    let a = TodoRecord::new_on(
        date,
        "member a",
        TodoStatus::InProgress,
        TodoPriority::P0,
        0,
    )
    .with_group_id(Some(gid.clone()));
    let b = TodoRecord::new_on(
        date,
        "member b",
        TodoStatus::InProgress,
        TodoPriority::P1,
        1,
    )
    .with_group_id(Some(gid));
    db.save_todo(&a).expect("save a");
    db.save_todo(&b).expect("save b");
    db.sync_date_todos(GLOBAL_WORKSPACE_KEY, date, &[a.clone(), b.clone()])
        .expect("sync group");

    assert!(db.delete_todo(&a.id).expect("delete a"));
    let remaining = db.list_todos_by_date(date).expect("remaining");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, b.id);
    assert_eq!(
        remaining[0].group_id, None,
        "2 条聚合组删掉 1 条后剩余单条必须自动清除 group_id"
    );
}

#[test]
fn restore_todos_cleans_up_singleton_group_when_partner_missing() {
    let db = open_test_database();
    let date = "2026-11-10";
    let gid = new_todo_group_id();
    let a = TodoRecord::new_on(date, "member a", TodoStatus::Todo, TodoPriority::P0, 0)
        .with_group_id(Some(gid.clone()));
    let b = TodoRecord::new_on(date, "member b", TodoStatus::Todo, TodoPriority::P1, 1)
        .with_group_id(Some(gid.clone()));
    db.save_todo(&a).expect("save a");
    db.save_todo(&b).expect("save b");
    db.sync_date_todos(GLOBAL_WORKSPACE_KEY, date, &[a.clone(), b.clone()])
        .expect("sync group");

    // 删除 a 后，数据库里幸存的 b 已自动退化为 group_id = None。
    assert!(db.delete_todo(&a.id).expect("delete a"));
    assert_eq!(
        db.list_todos_by_date(date).expect("after delete")[0].group_id,
        None
    );

    // 若仅恢复 a（未同时恢复伙伴 b 的 group_id），restore_todos 必须自动清理孤儿 group_id。
    db.restore_todos(std::slice::from_ref(&a))
        .expect("restore singleton a");
    let after_single_restore = db.list_todos_by_date(date).expect("after single restore");
    assert_eq!(texts(&after_single_restore), vec!["member a", "member b"]);
    assert_eq!(
        after_single_restore
            .iter()
            .map(|r| r.group_id.as_deref())
            .collect::<Vec<_>>(),
        vec![None, None],
        "仅恢复单条带 group_id 的记录时不得在库内残留单人孤儿组"
    );

    // 成对恢复 [a, b] 时，2 人聚合组完整恢复。
    db.restore_todos(&[a.clone(), b.clone()])
        .expect("restore pair");
    let after_pair_restore = db.list_todos_by_date(date).expect("after pair restore");
    assert_eq!(texts(&after_pair_restore), vec!["member a", "member b"]);
    assert_eq!(positions(&after_pair_restore), vec![0, 1]);
    assert_eq!(
        after_pair_restore
            .iter()
            .map(|r| r.group_id.as_deref())
            .collect::<Vec<_>>(),
        vec![Some(gid.as_str()), Some(gid.as_str())]
    );
}

#[test]
fn reorder_and_save_todo_enforce_contiguous_and_non_singleton_group_invariants() {
    let db = open_test_database();
    let date = "2026-11-10";
    let gid = new_todo_group_id();
    let a = TodoRecord::new_on(date, "a", TodoStatus::Todo, TodoPriority::P0, 0)
        .with_group_id(Some(gid.clone()));
    let b = TodoRecord::new_on(date, "b", TodoStatus::Todo, TodoPriority::P1, 1)
        .with_group_id(Some(gid.clone()));
    let c = TodoRecord::new_on(date, "c", TodoStatus::Todo, TodoPriority::P2, 2);
    for record in [&a, &b, &c] {
        db.save_todo(record).expect("save");
    }
    db.sync_date_todos(
        GLOBAL_WORKSPACE_KEY,
        date,
        &[a.clone(), b.clone(), c.clone()],
    )
    .expect("sync initial group");

    // 1. reorder_todos 传入把同组成员隔开的序列 [a, c, b] 时，必须按首次出现位置自动归拢为 [a, b, c]。
    db.reorder_todos(
        GLOBAL_WORKSPACE_KEY,
        date,
        &[a.id.clone(), c.id.clone(), b.id.clone()],
    )
    .expect("reorder");
    let reordered = db.list_todos_by_date(date).expect("list after reorder");
    assert_eq!(texts(&reordered), vec!["a", "b", "c"]);
    assert_eq!(positions(&reordered), vec![0, 1, 2]);
    assert_eq!(reordered[0].group_id.as_deref(), Some(gid.as_str()));
    assert_eq!(reordered[1].group_id.as_deref(), Some(gid.as_str()));

    // 2. save_todo 同日更新将 2 人组中一条改为 group_id = None 时，伙伴必须同步退化为 None。
    let mut a_ungrouped = a.clone();
    a_ungrouped.group_id = None;
    db.save_todo(&a_ungrouped).expect("save ungrouped a");
    let after_same_day_update = db.list_todos_by_date(date).expect("after same-day update");
    assert_eq!(
        after_same_day_update
            .iter()
            .map(|r| r.group_id.as_deref())
            .collect::<Vec<_>>(),
        vec![None, None, None]
    );

    // 3. save_todo 跨日移动 2 人组中一条时，源日期与目标日期均不得残留单条孤儿组。
    db.sync_date_todos(
        GLOBAL_WORKSPACE_KEY,
        date,
        &[a.clone(), b.clone(), c.clone()],
    )
    .expect("re-sync group");
    let mut a_moved = a.clone();
    a_moved.entry_date = "2026-11-11".to_string();
    a_moved.position = 0;
    db.save_todo(&a_moved).expect("move a across date");
    let old_day = db.list_todos_by_date(date).expect("old day");
    assert_eq!(texts(&old_day), vec!["b", "c"]);
    assert_eq!(old_day[0].group_id, None);
    let new_day = db.list_todos_by_date("2026-11-11").expect("new day");
    assert_eq!(texts(&new_day), vec!["a"]);
    assert_eq!(new_day[0].group_id, None);

    // 4. save_todo 新增插入单条携带孤立 group_id 的记录时，自动清理为 None。
    let lone = TodoRecord::new_on("2026-11-12", "lone", TodoStatus::Todo, TodoPriority::P1, 0)
        .with_group_id(Some(new_todo_group_id()));
    db.save_todo(&lone).expect("save lone");
    assert_eq!(
        db.list_todos_by_date("2026-11-12").expect("lone day")[0].group_id,
        None
    );
}

#[test]
fn scoped_list_and_past_incomplete_queries_isolate_scopes() {
    let db = open_test_database();
    let ws_a = "/repo/alpha";
    let g_past = TodoRecord::new_on(
        "2026-10-29",
        "g-past",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    );
    let a_past = TodoRecord::new_on(
        "2026-10-29",
        "a-past",
        TodoStatus::InProgress,
        TodoPriority::P0,
        0,
    )
    .with_workspace_key(ws_a);
    let a_done = TodoRecord::new_on(
        "2026-10-28",
        "a-done",
        TodoStatus::Done,
        TodoPriority::P1,
        0,
    )
    .with_workspace_key(ws_a);
    let a_today = TodoRecord::new_on(
        "2026-10-31",
        "a-today",
        TodoStatus::Todo,
        TodoPriority::P2,
        0,
    )
    .with_workspace_key(ws_a);

    for record in [&g_past, &a_past, &a_done, &a_today] {
        db.save_todo(record).expect("save");
    }

    let g_items = db
        .list_todos_by_scope_date(GLOBAL_WORKSPACE_KEY, "2026-10-29")
        .expect("global day");
    assert_eq!(texts(&g_items), vec!["g-past"]);
    let a_items = db
        .list_todos_by_scope_date(ws_a, "2026-10-29")
        .expect("ws_a day");
    assert_eq!(texts(&a_items), vec!["a-past"]);
    assert_eq!(a_items[0].workspace_key, ws_a);

    let a_past_open = db
        .list_past_incomplete_todos_in_scope(ws_a, "2026-10-31")
        .expect("ws_a past incomplete");
    assert_eq!(texts(&a_past_open), vec!["a-past"]);

    let all_past_open = db
        .list_past_incomplete_todos("2026-10-31")
        .expect("all past incomplete");
    assert_eq!(texts(&all_past_open), vec!["g-past", "a-past"]);
    assert_eq!(
        db.todo_by_id(&a_today.id)
            .expect("by id")
            .expect("exists")
            .workspace_key,
        ws_a
    );
}

#[test]
fn restore_todos_cross_partition_overwrite_renumbers_and_cleans_old_partition() {
    let db = open_test_database();
    let d1 = "2026-11-20";
    let d2 = "2026-11-21";
    let ws_a = "/repo/alpha";
    let ws_b = "/repo/beta";
    let gid = new_todo_group_id();

    let a1 = TodoRecord::new_on(d1, "a1", TodoStatus::Todo, TodoPriority::P0, 0)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid.clone()));
    let a2 = TodoRecord::new_on(d1, "a2", TodoStatus::Todo, TodoPriority::P1, 1)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid));
    let a3 = TodoRecord::new_on(d1, "a3", TodoStatus::Todo, TodoPriority::P2, 2)
        .with_workspace_key(ws_a);
    let b1 = TodoRecord::new_on(d1, "b1", TodoStatus::Todo, TodoPriority::P1, 0)
        .with_workspace_key(ws_b);

    for r in [&a1, &a2, &a3, &b1] {
        db.save_todo(r).expect("save");
    }
    db.sync_date_todos(ws_a, d1, &[a1.clone(), a2.clone(), a3.clone()])
        .expect("sync ws_a");

    // 模拟撤销恢复把原本在 (ws_a, d1) 的 a1 写回 (ws_b, d1)，同时把 a3 写回 (ws_a, d2)：
    // 旧分区 (ws_a, d1) 必须同步重排位置并清理退化为单成员的孤儿组。
    let mut a1_in_b = a1;
    a1_in_b.workspace_key = ws_b.to_string();
    a1_in_b.position = 1;
    let mut a3_in_d2 = a3;
    a3_in_d2.entry_date = d2.to_string();
    a3_in_d2.position = 0;

    db.restore_todos(&[a1_in_b, a3_in_d2])
        .expect("restore cross-partition");

    let left_a_d1 = db.list_todos_by_scope_date(ws_a, d1).expect("ws_a d1");
    assert_eq!(texts(&left_a_d1), vec!["a2"]);
    assert_eq!(positions(&left_a_d1), vec![0]);
    assert_eq!(left_a_d1[0].group_id, None);

    let new_a_d2 = db.list_todos_by_scope_date(ws_a, d2).expect("ws_a d2");
    assert_eq!(texts(&new_a_d2), vec!["a3"]);
    assert_eq!(positions(&new_a_d2), vec![0]);

    let new_b_d1 = db.list_todos_by_scope_date(ws_b, d1).expect("ws_b d1");
    assert_eq!(texts(&new_b_d1), vec!["b1", "a1"]);
    assert_eq!(positions(&new_b_d1), vec![0, 1]);
    assert_eq!(new_b_d1[1].group_id, None);
}
