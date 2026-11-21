//! Todo 作用域隔离、跨作用域移动与批量清理单元测试。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::db::Database;
use crate::db::todo::{
    GLOBAL_WORKSPACE_KEY, TodoPriority, TodoRecord, TodoStatus, new_todo_group_id,
};

fn open_test_database() -> Database {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let path: PathBuf = std::env::temp_dir()
        .join(format!("lx-tui-todo-scope-test-{nanos:x}-{sequence:x}"))
        .join("lx.db");
    Database::open(&path).expect("database opens")
}

fn texts(items: &[TodoRecord]) -> Vec<&str> {
    items.iter().map(|item| item.text.as_str()).collect()
}

fn positions(items: &[TodoRecord]) -> Vec<i64> {
    items.iter().map(|item| item.position).collect()
}

fn group_ids(items: &[TodoRecord]) -> Vec<Option<&str>> {
    items.iter().map(|item| item.group_id.as_deref()).collect()
}

#[test]
fn multi_scope_same_date_same_positions_are_independent() {
    let db = open_test_database();
    let date = "2026-11-21";
    let ws_a = "/repo/alpha";
    let ws_b = "/repo/beta";

    let g0 = TodoRecord::new_on(date, "g-0", TodoStatus::Todo, TodoPriority::P1, 0);
    let g1 = TodoRecord::new_on(date, "g-1", TodoStatus::Todo, TodoPriority::P1, 1);
    let a0 = TodoRecord::new_on(date, "a-0", TodoStatus::Todo, TodoPriority::P0, 0)
        .with_workspace_key(ws_a);
    let a1 = TodoRecord::new_on(date, "a-1", TodoStatus::InProgress, TodoPriority::P2, 1)
        .with_workspace_key(ws_a);
    let b0 = TodoRecord::new_on(date, "b-0", TodoStatus::Todo, TodoPriority::P3, 0)
        .with_workspace_key(ws_b);
    let b1 = TodoRecord::new_on(date, "b-1", TodoStatus::Done, TodoPriority::P1, 1)
        .with_workspace_key(ws_b);

    for record in [&g0, &g1, &a0, &a1, &b0, &b1] {
        db.save_todo(record).expect("save across scopes");
    }

    // 重排与顺延只影响目标作用域，其余作用域位置与顺序保持不变。
    db.reorder_todos(ws_a, date, &[a1.id.clone(), a0.id.clone()])
        .expect("reorder ws_a");
    let a_items = db.list_todos_by_scope_date(ws_a, date).expect("ws_a");
    assert_eq!(texts(&a_items), vec!["a-1", "a-0"]);
    assert_eq!(positions(&a_items), vec![0, 1]);

    let b_items = db.list_todos_by_scope_date(ws_b, date).expect("ws_b");
    assert_eq!(texts(&b_items), vec!["b-0", "b-1"]);
    assert_eq!(positions(&b_items), vec![0, 1]);

    let g_items = db.list_todos_by_date(date).expect("global");
    assert_eq!(texts(&g_items), vec!["g-0", "g-1"]);
    assert_eq!(positions(&g_items), vec![0, 1]);

    // 传入其他作用域的 ID 调用 rollover_todos_to_date 时必须被严格忽略。
    let cross_moved = db
        .rollover_todos_to_date(ws_a, std::slice::from_ref(&b0.id), "2026-11-22")
        .expect("rollover ignores foreign id");
    assert_eq!(cross_moved, 0);
    assert_eq!(
        texts(
            &db.list_todos_by_scope_date(ws_b, date)
                .expect("ws_b intact")
        ),
        vec!["b-0", "b-1"]
    );
}

#[test]
fn save_todo_cross_scope_move_renumbers_and_cleans_singleton_groups() {
    let db = open_test_database();
    let date = "2026-11-21";
    let next_date = "2026-11-22";
    let ws_a = "/repo/alpha";
    let ws_b = "/repo/beta";
    let gid = new_todo_group_id();

    let a1 = TodoRecord::new_on(date, "a1", TodoStatus::Todo, TodoPriority::P0, 0)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid.clone()));
    let a2 = TodoRecord::new_on(date, "a2", TodoStatus::Todo, TodoPriority::P1, 1)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid));
    let a3 = TodoRecord::new_on(date, "a3", TodoStatus::Todo, TodoPriority::P2, 2)
        .with_workspace_key(ws_a);
    let b1 = TodoRecord::new_on(date, "b1", TodoStatus::Todo, TodoPriority::P1, 0)
        .with_workspace_key(ws_b);

    for record in [&a1, &a2, &a3, &b1] {
        db.save_todo(record).expect("save");
    }
    db.sync_date_todos(ws_a, date, &[a1.clone(), a2.clone(), a3.clone()])
        .expect("sync group");

    // save_todo 将 a1 从 ws_a 移动到 ws_b 的 position 0。
    let mut moved_a1 = a1.clone();
    moved_a1.workspace_key = ws_b.to_string();
    moved_a1.position = 0;
    db.save_todo(&moved_a1).expect("cross-scope save");

    let src = db.list_todos_by_scope_date(ws_a, date).expect("src");
    assert_eq!(texts(&src), vec!["a2", "a3"]);
    assert_eq!(positions(&src), vec![0, 1]);
    assert_eq!(
        group_ids(&src),
        vec![None, None],
        "源作用域原 2 人组迁出 1 条后剩余单条必须自动拆组"
    );

    let dst = db.list_todos_by_scope_date(ws_b, date).expect("dst");
    assert_eq!(texts(&dst), vec!["a1", "b1"]);
    assert_eq!(positions(&dst), vec![0, 1]);
    assert_eq!(group_ids(&dst), vec![None, None]);

    // 再通过 save_todo 同时跨作用域+跨日期移入 Global。
    let mut moved_to_global = dst[0].clone();
    moved_to_global.workspace_key = GLOBAL_WORKSPACE_KEY.to_string();
    moved_to_global.entry_date = next_date.to_string();
    moved_to_global.position = 0;
    db.save_todo(&moved_to_global)
        .expect("cross-scope and cross-date save");

    let dst_after = db.list_todos_by_scope_date(ws_b, date).expect("dst after");
    assert_eq!(texts(&dst_after), vec!["b1"]);
    assert_eq!(positions(&dst_after), vec![0]);

    let global_next = db.list_todos_by_date(next_date).expect("global next");
    assert_eq!(texts(&global_next), vec!["a1"]);
    assert_eq!(positions(&global_next), vec![0]);
}

#[test]
fn move_todos_to_scope_single_item_detaches_group_and_dissolves_two_item_source() {
    let db = open_test_database();
    let date = "2026-11-21";
    let ws_a = "/repo/alpha";
    let ws_b = "/repo/beta";
    let gid_two = new_todo_group_id();
    let gid_three = new_todo_group_id();

    let a1 = TodoRecord::new_on(date, "two-1", TodoStatus::Todo, TodoPriority::P0, 0)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid_two.clone()));
    let a2 = TodoRecord::new_on(date, "two-2", TodoStatus::Todo, TodoPriority::P1, 1)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid_two));
    let a3 = TodoRecord::new_on(date, "three-1", TodoStatus::InProgress, TodoPriority::P1, 2)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid_three.clone()));
    let a4 = TodoRecord::new_on(date, "three-2", TodoStatus::InProgress, TodoPriority::P1, 3)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid_three.clone()));
    let a5 = TodoRecord::new_on(date, "three-3", TodoStatus::InProgress, TodoPriority::P1, 4)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid_three.clone()));
    let b1 = TodoRecord::new_on(
        date,
        "target-existing",
        TodoStatus::Todo,
        TodoPriority::P2,
        0,
    )
    .with_workspace_key(ws_b);

    for record in [&a1, &a2, &a3, &a4, &a5, &b1] {
        db.save_todo(record).expect("save");
    }
    db.sync_date_todos(
        ws_a,
        date,
        &[a1.clone(), a2.clone(), a3.clone(), a4.clone(), a5.clone()],
    )
    .expect("sync groups");

    // 1. 单条拆出 2 人组中的 two-1：保留原日期、追加到目标末尾、清除 group_id，源 2 人组自动解散。
    db.move_todos_to_scope(std::slice::from_ref(&a1.id), ws_b, true)
        .expect("move single from 2-item group");

    let src_after_one = db.list_todos_by_scope_date(ws_a, date).expect("src 1");
    assert_eq!(
        texts(&src_after_one),
        vec!["two-2", "three-1", "three-2", "three-3"]
    );
    assert_eq!(positions(&src_after_one), vec![0, 1, 2, 3]);
    assert_eq!(
        group_ids(&src_after_one),
        vec![
            None,
            Some(gid_three.as_str()),
            Some(gid_three.as_str()),
            Some(gid_three.as_str())
        ]
    );

    let dst_after_one = db.list_todos_by_scope_date(ws_b, date).expect("dst 1");
    assert_eq!(texts(&dst_after_one), vec!["target-existing", "two-1"]);
    assert_eq!(positions(&dst_after_one), vec![0, 1]);
    assert_eq!(group_ids(&dst_after_one), vec![None, None]);
    assert_eq!(dst_after_one[1].entry_date, date);

    // 2. 单条拆出 3 人组中的 three-2：目标清空 group_id，源剩余 2 条继续保持聚合组。
    db.move_todos_to_scope(std::slice::from_ref(&a4.id), ws_b, true)
        .expect("move single from 3-item group");

    let src_after_two = db.list_todos_by_scope_date(ws_a, date).expect("src 2");
    assert_eq!(texts(&src_after_two), vec!["two-2", "three-1", "three-3"]);
    assert_eq!(positions(&src_after_two), vec![0, 1, 2]);
    assert_eq!(
        group_ids(&src_after_two),
        vec![None, Some(gid_three.as_str()), Some(gid_three.as_str())]
    );

    let dst_after_two = db.list_todos_by_scope_date(ws_b, date).expect("dst 2");
    assert_eq!(
        texts(&dst_after_two),
        vec!["target-existing", "two-1", "three-2"]
    );
    assert_eq!(positions(&dst_after_two), vec![0, 1, 2]);
    assert_eq!(group_ids(&dst_after_two), vec![None, None, None]);
}

#[test]
fn move_todos_to_scope_entire_group_preserves_group_and_order() {
    let db = open_test_database();
    let date = "2026-11-21";
    let ws_a = "/repo/alpha";
    let ws_b = "/repo/beta";
    let gid_src = new_todo_group_id();
    let gid_dst = new_todo_group_id();

    let a0 = TodoRecord::new_on(date, "src-solo", TodoStatus::Todo, TodoPriority::P2, 0)
        .with_workspace_key(ws_a);
    let a1 = TodoRecord::new_on(date, "src-g1", TodoStatus::InProgress, TodoPriority::P0, 1)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid_src.clone()));
    let a2 = TodoRecord::new_on(date, "src-g2", TodoStatus::InProgress, TodoPriority::P1, 2)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid_src.clone()));
    let a3 = TodoRecord::new_on(date, "src-g3", TodoStatus::InProgress, TodoPriority::P2, 3)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid_src.clone()));

    let b0 = TodoRecord::new_on(date, "dst-solo", TodoStatus::Todo, TodoPriority::P1, 0)
        .with_workspace_key(ws_b);
    let b1 = TodoRecord::new_on(date, "dst-g1", TodoStatus::Todo, TodoPriority::P0, 1)
        .with_workspace_key(ws_b)
        .with_group_id(Some(gid_dst.clone()));
    let b2 = TodoRecord::new_on(date, "dst-g2", TodoStatus::Todo, TodoPriority::P1, 2)
        .with_workspace_key(ws_b)
        .with_group_id(Some(gid_dst.clone()));

    for record in [&a0, &a1, &a2, &a3, &b0, &b1, &b2] {
        db.save_todo(record).expect("save");
    }
    db.sync_date_todos(
        ws_a,
        date,
        &[a0.clone(), a1.clone(), a2.clone(), a3.clone()],
    )
    .expect("sync ws_a");
    db.sync_date_todos(ws_b, date, &[b0.clone(), b1.clone(), b2.clone()])
        .expect("sync ws_b");

    // 边界空操作：空列表、缺失 ID、同作用域移动均不改现有顺序。
    db.move_todos_to_scope(&[], ws_b, false).expect("empty");
    db.move_todos_to_scope(&["missing-id".to_string(), a1.id.clone()], ws_a, false)
        .expect("same scope noop");

    // 整组移动到 ws_b：保留原 group_id 与内部顺序，追加到 ws_b 同日末尾。
    db.move_todos_to_scope(&[a1.id.clone(), a2.id.clone(), a3.id.clone()], ws_b, false)
        .expect("move entire group");

    let src = db.list_todos_by_scope_date(ws_a, date).expect("src");
    assert_eq!(texts(&src), vec!["src-solo"]);
    assert_eq!(positions(&src), vec![0]);

    let dst = db.list_todos_by_scope_date(ws_b, date).expect("dst");
    assert_eq!(
        texts(&dst),
        vec!["dst-solo", "dst-g1", "dst-g2", "src-g1", "src-g2", "src-g3"]
    );
    assert_eq!(positions(&dst), vec![0, 1, 2, 3, 4, 5]);
    assert_eq!(
        group_ids(&dst),
        vec![
            None,
            Some(gid_dst.as_str()),
            Some(gid_dst.as_str()),
            Some(gid_src.as_str()),
            Some(gid_src.as_str()),
            Some(gid_src.as_str()),
        ]
    );
}

#[test]
fn clear_scope_completed_deletes_only_target_scope_done_and_renumbers() {
    let db = open_test_database();
    let d1 = "2026-11-20";
    let d2 = "2026-11-21";
    let ws_a = "/repo/alpha";
    let ws_b = "/repo/beta";
    let gid_done = new_todo_group_id();
    let gid_mixed = new_todo_group_id();

    let a_d1_done1 = TodoRecord::new_on(d1, "a-d1-done1", TodoStatus::Done, TodoPriority::P1, 0)
        .with_workspace_key(ws_a);
    let a_d1_open = TodoRecord::new_on(d1, "a-d1-open", TodoStatus::Todo, TodoPriority::P0, 1)
        .with_workspace_key(ws_a);
    let a_d1_done2 = TodoRecord::new_on(d1, "a-d1-done2", TodoStatus::Done, TodoPriority::P2, 2)
        .with_workspace_key(ws_a);
    let a_d2_g1 = TodoRecord::new_on(d2, "a-d2-g1", TodoStatus::Done, TodoPriority::P1, 0)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid_done.clone()));
    let a_d2_g2 = TodoRecord::new_on(d2, "a-d2-g2", TodoStatus::Done, TodoPriority::P1, 1)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid_done));
    let a_d2_m1 = TodoRecord::new_on(d2, "a-d2-m1", TodoStatus::Todo, TodoPriority::P1, 2)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid_mixed.clone()));
    let a_d2_m2 = TodoRecord::new_on(d2, "a-d2-m2", TodoStatus::Todo, TodoPriority::P1, 3)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid_mixed));

    let g_done = TodoRecord::new_on(d1, "g-done", TodoStatus::Done, TodoPriority::P1, 0);
    let b_done = TodoRecord::new_on(d2, "b-done", TodoStatus::Done, TodoPriority::P1, 0)
        .with_workspace_key(ws_b);

    for record in [
        &a_d1_done1,
        &a_d1_open,
        &a_d1_done2,
        &a_d2_g1,
        &a_d2_g2,
        &a_d2_m1,
        &a_d2_m2,
        &g_done,
        &b_done,
    ] {
        db.save_todo(record).expect("save");
    }
    db.sync_date_todos(
        ws_a,
        d2,
        &[a_d2_g1, a_d2_g2, a_d2_m1.clone(), a_d2_m2.clone()],
    )
    .expect("sync d2");
    // 模拟脏/半完成组场景：把 m1 标成 done，验证清理后 m2 会自动清掉孤儿 group_id。
    db.connection()
        .execute(
            "UPDATE todo SET status = 'done' WHERE id = ?1",
            rusqlite::params![a_d2_m1.id.as_str()],
        )
        .expect("mark one group member done");

    let deleted = db.clear_scope_completed(ws_a).expect("clear completed");
    assert_eq!(deleted, 5);

    let left_d1 = db.list_todos_by_scope_date(ws_a, d1).expect("left d1");
    assert_eq!(texts(&left_d1), vec!["a-d1-open"]);
    assert_eq!(positions(&left_d1), vec![0]);

    let left_d2 = db.list_todos_by_scope_date(ws_a, d2).expect("left d2");
    assert_eq!(texts(&left_d2), vec!["a-d2-m2"]);
    assert_eq!(positions(&left_d2), vec![0]);
    assert_eq!(left_d2[0].group_id, None);

    // 其它作用域的 done 记录完整保留。
    assert_eq!(
        texts(&db.list_todos_by_date(d1).expect("global")),
        vec!["g-done"]
    );
    assert_eq!(
        texts(&db.list_todos_by_scope_date(ws_b, d2).expect("ws_b")),
        vec!["b-done"]
    );
}

#[test]
fn clear_scope_all_deletes_only_target_scope() {
    let db = open_test_database();
    let d1 = "2026-11-20";
    let d2 = "2026-11-21";
    let ws_a = "/repo/alpha";
    let ws_b = "/repo/beta";

    for record in [
        TodoRecord::new_on(d1, "g", TodoStatus::Todo, TodoPriority::P1, 0),
        TodoRecord::new_on(d1, "a1", TodoStatus::Todo, TodoPriority::P1, 0)
            .with_workspace_key(ws_a),
        TodoRecord::new_on(d2, "a2", TodoStatus::Done, TodoPriority::P0, 0)
            .with_workspace_key(ws_a),
        TodoRecord::new_on(d1, "b1", TodoStatus::InProgress, TodoPriority::P2, 0)
            .with_workspace_key(ws_b),
    ] {
        db.save_todo(&record).expect("save");
    }

    assert_eq!(db.clear_scope_all(ws_a).expect("clear ws_a"), 2);
    assert_eq!(db.clear_scope_all(ws_a).expect("clear ws_a again"), 0);
    assert!(
        db.list_todos_by_scope_date(ws_a, d1)
            .expect("d1")
            .is_empty()
    );
    assert!(
        db.list_todos_by_scope_date(ws_a, d2)
            .expect("d2")
            .is_empty()
    );

    assert_eq!(
        texts(&db.list_todos_by_date(d1).expect("global")),
        vec!["g"]
    );
    assert_eq!(
        texts(&db.list_todos_by_scope_date(ws_b, d1).expect("ws_b")),
        vec!["b1"]
    );
}

#[test]
fn move_all_scope_todos_to_global_preserves_dates_groups_and_appends() {
    let db = open_test_database();
    let d1 = "2026-11-20";
    let d2 = "2026-11-21";
    let ws_a = "/repo/alpha";
    let ws_b = "/repo/beta";
    let gid = new_todo_group_id();

    let g_d1 = TodoRecord::new_on(d1, "global-d1", TodoStatus::Todo, TodoPriority::P1, 0);
    let g_d2 = TodoRecord::new_on(d2, "global-d2", TodoStatus::Done, TodoPriority::P2, 0);

    let a_d1_1 = TodoRecord::new_on(d1, "ws-a-g1", TodoStatus::Todo, TodoPriority::P0, 0)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid.clone()));
    let a_d1_2 = TodoRecord::new_on(d1, "ws-a-g2", TodoStatus::Todo, TodoPriority::P1, 1)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid.clone()));
    let a_d1_3 = TodoRecord::new_on(d1, "ws-a-solo", TodoStatus::InProgress, TodoPriority::P2, 2)
        .with_workspace_key(ws_a);
    let a_d2_1 = TodoRecord::new_on(d2, "ws-a-d2", TodoStatus::Todo, TodoPriority::P1, 0)
        .with_workspace_key(ws_a);

    let b_d1 = TodoRecord::new_on(d1, "ws-b-stay", TodoStatus::Todo, TodoPriority::P1, 0)
        .with_workspace_key(ws_b);

    for record in [&g_d1, &g_d2, &a_d1_1, &a_d1_2, &a_d1_3, &a_d2_1, &b_d1] {
        db.save_todo(record).expect("save");
    }
    db.sync_date_todos(ws_a, d1, &[a_d1_1, a_d1_2, a_d1_3])
        .expect("sync ws_a d1");

    assert_eq!(
        db.move_all_scope_todos_to_global(GLOBAL_WORKSPACE_KEY)
            .expect("global noop"),
        0
    );
    let moved = db
        .move_all_scope_todos_to_global(ws_a)
        .expect("move all to global");
    assert_eq!(moved, 4);

    assert!(
        db.list_todos_by_scope_date(ws_a, d1)
            .expect("ws_a d1")
            .is_empty()
    );
    assert!(
        db.list_todos_by_scope_date(ws_a, d2)
            .expect("ws_a d2")
            .is_empty()
    );
    assert_eq!(
        texts(&db.list_todos_by_scope_date(ws_b, d1).expect("ws_b")),
        vec!["ws-b-stay"]
    );

    let global_d1 = db.list_todos_by_date(d1).expect("global d1");
    assert_eq!(
        texts(&global_d1),
        vec!["global-d1", "ws-a-g1", "ws-a-g2", "ws-a-solo"]
    );
    assert_eq!(positions(&global_d1), vec![0, 1, 2, 3]);
    assert_eq!(
        group_ids(&global_d1),
        vec![None, Some(gid.as_str()), Some(gid.as_str()), None]
    );

    let global_d2 = db.list_todos_by_date(d2).expect("global d2");
    assert_eq!(texts(&global_d2), vec!["global-d2", "ws-a-d2"]);
    assert_eq!(positions(&global_d2), vec![0, 1]);
}

#[test]
fn restore_todos_across_multiple_scopes_isolates_buckets_and_cleans_singletons() {
    let db = open_test_database();
    let date = "2026-11-21";
    let ws_a = "/repo/alpha";
    let gid = new_todo_group_id();

    let g1 = TodoRecord::new_on(date, "g1", TodoStatus::Todo, TodoPriority::P1, 0);
    let g2 = TodoRecord::new_on(date, "g2", TodoStatus::Todo, TodoPriority::P1, 1);
    let g3 = TodoRecord::new_on(date, "g3", TodoStatus::Todo, TodoPriority::P1, 2);

    let w1 = TodoRecord::new_on(date, "w1", TodoStatus::Todo, TodoPriority::P0, 0)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid.clone()));
    let w2 = TodoRecord::new_on(date, "w2", TodoStatus::Todo, TodoPriority::P1, 1)
        .with_workspace_key(ws_a)
        .with_group_id(Some(gid.clone()));
    let w3 = TodoRecord::new_on(date, "w3", TodoStatus::Todo, TodoPriority::P2, 2)
        .with_workspace_key(ws_a);

    for record in [&g1, &g2, &g3, &w1, &w2, &w3] {
        db.save_todo(record).expect("save");
    }
    db.sync_date_todos(ws_a, date, &[w1.clone(), w2.clone(), w3.clone()])
        .expect("sync ws_a");

    assert!(db.delete_todo(&g2.id).expect("delete g2"));
    assert!(db.delete_todo(&w1.id).expect("delete w1"));

    // 同一次 restore_todos 恢复跨两个作用域的记录：各自回原位且孤儿组仅在本作用域内清理。
    db.restore_todos(&[g2.clone(), w1.clone()])
        .expect("restore across scopes");

    let global = db.list_todos_by_date(date).expect("global");
    assert_eq!(texts(&global), vec!["g1", "g2", "g3"]);
    assert_eq!(positions(&global), vec![0, 1, 2]);

    let ws_items = db.list_todos_by_scope_date(ws_a, date).expect("ws_a");
    assert_eq!(texts(&ws_items), vec!["w1", "w2", "w3"]);
    assert_eq!(positions(&ws_items), vec![0, 1, 2]);
    assert_eq!(group_ids(&ws_items), vec![None, None, None]);

    // 再次跨作用域恢复成对组 [w1, w2]，组结构在 ws_a 内恢复而 Global 不受干扰。
    assert!(db.delete_todo(&g2.id).expect("delete g2 again"));
    assert!(db.delete_todo(&w1.id).expect("delete w1 again"));
    assert!(db.delete_todo(&w2.id).expect("delete w2 again"));
    db.restore_todos(&[g2, w1, w2])
        .expect("restore paired group and global");

    let global_after = db.list_todos_by_date(date).expect("global after");
    assert_eq!(texts(&global_after), vec!["g1", "g2", "g3"]);
    assert_eq!(positions(&global_after), vec![0, 1, 2]);

    let ws_after = db.list_todos_by_scope_date(ws_a, date).expect("ws_a after");
    assert_eq!(texts(&ws_after), vec!["w1", "w2", "w3"]);
    assert_eq!(positions(&ws_after), vec![0, 1, 2]);
    assert_eq!(
        group_ids(&ws_after),
        vec![Some(gid.as_str()), Some(gid.as_str()), None]
    );
}

#[test]
fn move_todos_to_scope_remaps_colliding_and_partially_split_group_ids() {
    let db = open_test_database();
    let d1 = "2026-11-21";
    let d2 = "2026-11-20";
    let ws_a = "/repo/alpha";
    let ws_b = "/repo/beta";

    // 1. 同日混合状态碰撞（ws_b 已有 Done 的 grp-mix，ws_a 移入 Todo 的 grp-mix）。
    let b1 = TodoRecord::new_on(d1, "b-done-1", TodoStatus::Done, TodoPriority::P1, 0)
        .with_workspace_key(ws_b)
        .with_group_id(Some("grp-mix".into()));
    let b2 = TodoRecord::new_on(d1, "b-done-2", TodoStatus::Done, TodoPriority::P1, 1)
        .with_workspace_key(ws_b)
        .with_group_id(Some("grp-mix".into()));
    // 2. 跨日碰撞（ws_b 在 d2 已有 grp-xdate，ws_a 在 d1 有 grp-xdate）。
    let b3 = TodoRecord::new_on(d2, "b-old-1", TodoStatus::Todo, TodoPriority::P1, 0)
        .with_workspace_key(ws_b)
        .with_group_id(Some("grp-xdate".into()));
    let b4 = TodoRecord::new_on(d2, "b-old-2", TodoStatus::Todo, TodoPriority::P1, 1)
        .with_workspace_key(ws_b)
        .with_group_id(Some("grp-xdate".into()));

    let a1 = TodoRecord::new_on(d1, "a-mix-1", TodoStatus::Todo, TodoPriority::P0, 0)
        .with_workspace_key(ws_a)
        .with_group_id(Some("grp-mix".into()));
    let a2 = TodoRecord::new_on(d1, "a-mix-2", TodoStatus::Todo, TodoPriority::P1, 1)
        .with_workspace_key(ws_a)
        .with_group_id(Some("grp-mix".into()));
    let a3 = TodoRecord::new_on(d1, "a-xd-1", TodoStatus::InProgress, TodoPriority::P1, 2)
        .with_workspace_key(ws_a)
        .with_group_id(Some("grp-xdate".into()));
    let a4 = TodoRecord::new_on(d1, "a-xd-2", TodoStatus::InProgress, TodoPriority::P1, 3)
        .with_workspace_key(ws_a)
        .with_group_id(Some("grp-xdate".into()));

    // 3. 部分拆组（4 人组 grp-part 仅移走 p1, p2；再单独移走 p3 且 detach_group=false）。
    let p1 = TodoRecord::new_on(d1, "p1", TodoStatus::Todo, TodoPriority::P1, 4)
        .with_workspace_key(ws_a)
        .with_group_id(Some("grp-part".into()));
    let p2 = TodoRecord::new_on(d1, "p2", TodoStatus::Todo, TodoPriority::P1, 5)
        .with_workspace_key(ws_a)
        .with_group_id(Some("grp-part".into()));
    let p3 = TodoRecord::new_on(d1, "p3", TodoStatus::Todo, TodoPriority::P1, 6)
        .with_workspace_key(ws_a)
        .with_group_id(Some("grp-part".into()));
    let p4 = TodoRecord::new_on(d1, "p4", TodoStatus::Todo, TodoPriority::P1, 7)
        .with_workspace_key(ws_a)
        .with_group_id(Some("grp-part".into()));

    for r in [&b1, &b2, &b3, &b4, &a1, &a2, &a3, &a4, &p1, &p2, &p3, &p4] {
        db.save_todo(r).expect("save");
    }
    db.sync_date_todos(ws_b, d1, &[b1.clone(), b2.clone()])
        .expect("sync b d1");
    db.sync_date_todos(ws_b, d2, &[b3.clone(), b4.clone()])
        .expect("sync b d2");
    db.sync_date_todos(
        ws_a,
        d1,
        &[
            a1.clone(),
            a2.clone(),
            a3.clone(),
            a4.clone(),
            p1.clone(),
            p2.clone(),
            p3.clone(),
            p4.clone(),
        ],
    )
    .expect("sync a d1");

    db.move_todos_to_scope(
        &[
            a1.id.clone(),
            a2.id.clone(),
            a3.id.clone(),
            a4.id.clone(),
            p1.id.clone(),
            p2.id.clone(),
        ],
        ws_b,
        false,
    )
    .expect("move with collision & partial split");

    let b_d1 = db.list_todos_by_scope_date(ws_b, d1).expect("b d1");
    assert_eq!(
        texts(&b_d1),
        vec![
            "b-done-1", "b-done-2", "a-mix-1", "a-mix-2", "a-xd-1", "a-xd-2", "p1", "p2"
        ]
    );
    assert_eq!(
        group_ids(&b_d1),
        vec![
            Some("grp-mix"),
            Some("grp-mix"),
            Some("grp-mix~1"),
            Some("grp-mix~1"),
            Some("grp-xdate~1"),
            Some("grp-xdate~1"),
            Some("grp-part~1"),
            Some("grp-part~1"),
        ]
    );
    assert_eq!(b_d1[0].status, TodoStatus::Done);
    assert_eq!(b_d1[2].status, TodoStatus::Todo);

    // 跨日组不被合并：query_todo_groups 仍返回 6 个独立组（ws_b 5组 + ws_a 剩余 grp-part）。
    let groups = db
        .query_todo_groups(&crate::db::todo::TodoFilter::default())
        .expect("groups");
    assert_eq!(groups.len(), 6);

    // 再从剩余 2 人组 [p3, p4] 仅迁出 p3（detach_group=false）：双方均退化为孤立条目。
    db.move_todos_to_scope(std::slice::from_ref(&p3.id), ws_b, false)
        .expect("move single from remaining pair");
    let a_d1_after = db.list_todos_by_scope_date(ws_a, d1).expect("a d1 after");
    assert_eq!(texts(&a_d1_after), vec!["p4"]);
    assert_eq!(group_ids(&a_d1_after), vec![None]);
    let b_d1_after = db.list_todos_by_scope_date(ws_b, d1).expect("b d1 after");
    assert_eq!(
        b_d1_after.last().map(|r| r.id.as_str()),
        Some(p3.id.as_str())
    );
    assert_eq!(b_d1_after.last().and_then(|r| r.group_id.as_deref()), None);
}

#[test]
fn move_all_scope_todos_to_global_remaps_colliding_group_ids() {
    let db = open_test_database();
    let d1 = "2026-11-21";
    let d2 = "2026-11-20";
    let ws_a = "/repo/alpha";

    let g1 = TodoRecord::new_on(d1, "g-done-1", TodoStatus::Done, TodoPriority::P1, 0)
        .with_group_id(Some("grp-same".into()));
    let g2 = TodoRecord::new_on(d1, "g-done-2", TodoStatus::Done, TodoPriority::P1, 1)
        .with_group_id(Some("grp-same".into()));
    let g3 = TodoRecord::new_on(d2, "g-old-1", TodoStatus::Todo, TodoPriority::P1, 0)
        .with_group_id(Some("grp-xdate".into()));
    let g4 = TodoRecord::new_on(d2, "g-old-2", TodoStatus::Todo, TodoPriority::P1, 1)
        .with_group_id(Some("grp-xdate".into()));

    let a1 = TodoRecord::new_on(d1, "a-todo-1", TodoStatus::Todo, TodoPriority::P0, 0)
        .with_workspace_key(ws_a)
        .with_group_id(Some("grp-same".into()));
    let a2 = TodoRecord::new_on(d1, "a-todo-2", TodoStatus::Todo, TodoPriority::P1, 1)
        .with_workspace_key(ws_a)
        .with_group_id(Some("grp-same".into()));
    let a3 = TodoRecord::new_on(d1, "a-xd-1", TodoStatus::InProgress, TodoPriority::P1, 2)
        .with_workspace_key(ws_a)
        .with_group_id(Some("grp-xdate".into()));
    let a4 = TodoRecord::new_on(d1, "a-xd-2", TodoStatus::InProgress, TodoPriority::P1, 3)
        .with_workspace_key(ws_a)
        .with_group_id(Some("grp-xdate".into()));
    let a5 = TodoRecord::new_on(d1, "a-ok-1", TodoStatus::Todo, TodoPriority::P2, 4)
        .with_workspace_key(ws_a)
        .with_group_id(Some("grp-clean".into()));
    let a6 = TodoRecord::new_on(d1, "a-ok-2", TodoStatus::Todo, TodoPriority::P2, 5)
        .with_workspace_key(ws_a)
        .with_group_id(Some("grp-clean".into()));

    for r in [&g1, &g2, &g3, &g4, &a1, &a2, &a3, &a4, &a5, &a6] {
        db.save_todo(r).expect("save");
    }
    db.sync_date_todos(GLOBAL_WORKSPACE_KEY, d1, &[g1, g2])
        .expect("sync g d1");
    db.sync_date_todos(GLOBAL_WORKSPACE_KEY, d2, &[g3, g4])
        .expect("sync g d2");
    db.sync_date_todos(ws_a, d1, &[a1, a2, a3, a4, a5, a6])
        .expect("sync a d1");

    assert_eq!(
        db.move_all_scope_todos_to_global(ws_a).expect("move all"),
        6
    );

    let g_d1 = db.list_todos_by_date(d1).expect("global d1");
    assert_eq!(
        texts(&g_d1),
        vec![
            "g-done-1", "g-done-2", "a-todo-1", "a-todo-2", "a-xd-1", "a-xd-2", "a-ok-1", "a-ok-2"
        ]
    );
    assert_eq!(
        group_ids(&g_d1),
        vec![
            Some("grp-same"),
            Some("grp-same"),
            Some("grp-same~1"),
            Some("grp-same~1"),
            Some("grp-xdate~1"),
            Some("grp-xdate~1"),
            Some("grp-clean"),
            Some("grp-clean"),
        ]
    );
    assert_eq!(g_d1[0].status, TodoStatus::Done);
    assert_eq!(g_d1[2].status, TodoStatus::Todo);
    assert_eq!(g_d1[4].status, TodoStatus::InProgress);

    let groups = db
        .query_todo_groups(&crate::db::todo::TodoFilter::default())
        .expect("groups");
    assert_eq!(groups.len(), 5);
}
