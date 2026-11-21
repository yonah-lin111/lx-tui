//! `lx-tui prompt` 与 `lx-tui todo` 全链路 CRUD 单元测试。

use crate::db::todo::{TodoPriority, TodoStatus, today_date};

use super::{CliTestEnv, assert_exit_ok, path_str};

#[test]
fn prompt_folder_entry_page_and_ref_crud_end_to_end() {
    let env = CliTestEnv::new("prompt-crud");

    // 1. Folder CRUD (root folder + child folder)
    assert_exit_ok(env.exec(&["prompt", "folder", "create", "Backend"]));
    let db = env.open_db();
    let folders = db.list_folders(&env.workspace).expect("folders");
    assert_eq!(folders.len(), 1);
    let root_folder_id = folders[0].id.to_string();

    assert_exit_ok(env.exec(&[
        "prompt",
        "folder",
        "create",
        "API",
        "--parent",
        &root_folder_id,
    ]));
    assert_exit_ok(env.exec(&[
        "prompt",
        "folder",
        "rename",
        &root_folder_id,
        "Core Backend",
    ]));
    assert_exit_ok(env.exec(&["prompt", "folder", "list", "--json"]));

    // 2. Prompt CRUD + pages
    assert_exit_ok(env.exec(&[
        "prompt",
        "create",
        "System Prompt",
        "--folder",
        &root_folder_id,
        "--page-name",
        "Overview",
        "--content",
        "Initial prompt content",
    ]));
    let prompts = db.list_prompts(&env.workspace).expect("prompts");
    assert_eq!(prompts.len(), 1);
    let prompt_id = prompts[0].id.to_string();
    assert_eq!(prompts[0].pages[0].name, "Overview");
    assert_eq!(prompts[0].pages[0].content, "Initial prompt content");

    assert_exit_ok(env.exec(&["prompt", "list"]));
    assert_exit_ok(env.exec(&["prompt", "show", &prompt_id, "--json"]));

    // Edit prompt via file input
    let body_file = env.write_file("updated_prompt.md", "Updated via -f file");
    assert_exit_ok(env.exec(&["prompt", "edit", &prompt_id, "-f", path_str(&body_file)]));
    let updated = db.list_prompts(&env.workspace).expect("prompts");
    assert_eq!(updated[0].pages[0].content, "Updated via -f file");

    // Create second page, switch active page, rename page, delete page
    assert_exit_ok(env.exec(&[
        "prompt",
        "page",
        "create",
        &prompt_id,
        "Examples",
        "--content",
        "Page 2 body",
    ]));
    let with_two_pages = db.list_prompts(&env.workspace).expect("prompts");
    assert_eq!(with_two_pages[0].pages.len(), 2);
    let second_page_id = with_two_pages[0].pages[1].id.to_string();

    assert_exit_ok(env.exec(&["prompt", "page", "active", &prompt_id, &second_page_id]));
    assert_exit_ok(env.exec(&[
        "prompt",
        "page",
        "rename",
        &second_page_id,
        "Few-shot Examples",
    ]));
    assert_exit_ok(env.exec(&["prompt", "page", "list", &prompt_id]));
    assert_exit_ok(env.exec(&["prompt", "page", "delete", &second_page_id]));

    // Deleting the last remaining page must be rejected
    let first_page_id = with_two_pages[0].pages[0].id.to_string();
    let last_page_err = env
        .exec(&["prompt", "page", "delete", &first_page_id])
        .expect_err("must reject deleting last page");
    assert!(last_page_err.contains("must keep at least one page"));

    // Move prompt to root, rename, and delete
    assert_exit_ok(env.exec(&["prompt", "move", &prompt_id, "--root"]));
    assert_exit_ok(env.exec(&["prompt", "rename", &prompt_id, "Root System Prompt"]));
    assert_exit_ok(env.exec(&["prompt", "delete", &prompt_id]));
    assert!(db.list_prompts(&env.workspace).expect("empty").is_empty());

    // 3. Referenced folder add / list / remove
    let ref_dir = env.create_subdir("shared-docs");
    assert_exit_ok(env.exec(&["prompt", "ref", "add", path_str(&ref_dir)]));
    let refs = db.list_referenced_folders(&env.workspace).expect("refs");
    assert_eq!(refs.len(), 1);
    let ref_id = refs[0].id.to_string();
    assert_exit_ok(env.exec(&["prompt", "ref", "list", "--json"]));
    assert_exit_ok(env.exec(&["prompt", "ref", "remove", &ref_id]));
    assert!(
        db.list_referenced_folders(&env.workspace)
            .expect("refs after remove")
            .is_empty()
    );
}

#[test]
fn prompt_move_and_folder_move_update_database_parents() {
    let env = CliTestEnv::new("prompt-move");
    assert_exit_ok(env.exec(&["prompt", "folder", "create", "Target"]));
    assert_exit_ok(env.exec(&["prompt", "folder", "create", "Other"]));
    let db = env.open_db();
    let folders = db.list_folders(&env.workspace).expect("folders");
    let target_id = folders
        .iter()
        .find(|folder| folder.name == "Target")
        .expect("target folder")
        .id;
    let other_id = folders
        .iter()
        .find(|folder| folder.name == "Other")
        .expect("other folder")
        .id;

    assert_exit_ok(env.exec(&["prompt", "folder", "create", "Child"]));
    let child_id = db
        .list_folders(&env.workspace)
        .expect("folders")
        .into_iter()
        .find(|folder| folder.name == "Child")
        .expect("child folder")
        .id;

    assert_exit_ok(env.exec(&["prompt", "create", "Movable Prompt", "--content", "Move me"]));
    let prompt_id = db.list_prompts(&env.workspace).expect("prompts")[0]
        .id
        .to_string();

    assert_exit_ok(env.exec(&[
        "prompt",
        "move",
        &prompt_id,
        "--folder",
        &target_id.to_string(),
    ]));
    let moved = db.list_prompts(&env.workspace).expect("moved prompt");
    assert_eq!(moved[0].folder_id, Some(target_id));

    // P1-3 regression: folder move must read `--parent`, not the prompt `--folder` slot.
    assert_exit_ok(env.exec(&[
        "prompt",
        "folder",
        "move",
        &child_id.to_string(),
        "--parent",
        &other_id.to_string(),
    ]));
    let folders = db.list_folders(&env.workspace).expect("folders after move");
    assert_eq!(
        folders
            .iter()
            .find(|folder| folder.id == child_id)
            .expect("child folder")
            .parent_id,
        Some(other_id)
    );
}

#[test]
fn prompt_writes_are_isolated_to_the_current_workspace() {
    let env = CliTestEnv::new("prompt-isolation");
    let workspace_b = env.create_subdir("workspace-b");
    let workspace_b = path_str(&workspace_b);

    assert_exit_ok(env.exec(&[
        "prompt",
        "create",
        "Workspace A Prompt",
        "--content",
        "Original A body",
    ]));
    let db = env.open_db();
    let prompt = db.list_prompts(&env.workspace).expect("prompts")[0].clone();
    let prompt_id = prompt.id.to_string();
    let page_id = prompt.pages[0].id.to_string();

    // P1-4 regression: workspace B must not be able to edit/delete A's page or prompt.
    let err = env
        .exec_raw(&[
            "prompt",
            "-C",
            workspace_b,
            "page",
            "edit",
            &page_id,
            "--content",
            "hijacked",
        ])
        .expect_err("cross-workspace page edit must be rejected");
    assert!(err.contains("not found"), "unexpected error: {err}");
    let err = env
        .exec_raw(&["prompt", "-C", workspace_b, "page", "delete", &page_id])
        .expect_err("cross-workspace page delete must be rejected");
    assert!(err.contains("not found"), "unexpected error: {err}");
    let err = env
        .exec_raw(&["prompt", "-C", workspace_b, "delete", &prompt_id])
        .expect_err("cross-workspace prompt delete must be rejected");
    assert!(err.contains("not found"), "unexpected error: {err}");

    let prompts = db.list_prompts(&env.workspace).expect("prompts intact");
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0].id, prompt.id);
    assert_eq!(prompts[0].pages.len(), 1);
    assert_eq!(prompts[0].pages[0].id, prompt.pages[0].id);
    assert_eq!(prompts[0].pages[0].content, "Original A body");
    assert!(
        db.list_prompts(std::path::Path::new(workspace_b))
            .expect("workspace b prompts")
            .is_empty()
    );
}

#[test]
fn todo_text_flag_preserves_completion_and_rejects_rollover_for_done() {
    let env = CliTestEnv::new("todo-regressions");

    // P2-3 regression: `--text` is a valid alternative to the positional TEXT.
    assert_exit_ok(env.exec_raw(&["todo", "add", "--text", "From flag"]));
    let db = env.open_db();
    let todos = db.list_todos().expect("todos");
    assert_eq!(todos.len(), 1);
    assert_eq!(todos[0].text, "From flag");
    let todo_id = todos[0].id.clone();

    // Mark done with a historical completion date, then run `done` again.
    let mut done = todos[0].clone();
    done.status = TodoStatus::Done;
    done.completed_date = Some("2000-01-01".to_string());
    db.save_todo(&done).expect("seed completed todo");
    assert_exit_ok(env.exec_raw(&["todo", "done", &todo_id]));
    let completed = db
        .list_todos()
        .expect("todos")
        .into_iter()
        .find(|todo| todo.id == todo_id)
        .expect("todo");
    assert_eq!(completed.status, TodoStatus::Done);
    assert_eq!(
        completed.completed_date.as_deref(),
        Some("2000-01-01"),
        "repeated `todo done` must preserve the original completed_date"
    );

    // P2-3 regression: completed todos cannot be rolled over.
    let err = env
        .exec_raw(&["todo", "rollover", "--id", &todo_id])
        .expect_err("rollover of a done todo must be rejected");
    assert!(
        err.contains("cannot roll over completed todo"),
        "unexpected error: {err}"
    );
}

#[test]
fn todo_add_update_status_reorder_rollover_and_stats_end_to_end() {
    let env = CliTestEnv::new("todo-crud");
    let today = today_date();

    assert_exit_ok(env.exec_raw(&[
        "todo",
        "add",
        "Write CLI design doc",
        "--date",
        "2026-11-01",
        "-p",
        "P0",
    ]));
    assert_exit_ok(env.exec_raw(&[
        "todo",
        "add",
        "Implement CLI commands",
        "--date",
        &today,
        "-p",
        "P1",
    ]));
    assert_exit_ok(env.exec_raw(&[
        "todo",
        "add",
        "Run cargo test",
        "--date",
        &today,
        "-p",
        "P2",
    ]));

    let db = env.open_db();
    let all = db.list_todos().expect("list todos");
    assert_eq!(all.len(), 3);
    let past_id = all
        .iter()
        .find(|t| t.entry_date == "2026-11-01")
        .expect("past todo")
        .id
        .clone();
    let today_ids: Vec<String> = all
        .iter()
        .filter(|t| t.entry_date == today)
        .map(|t| t.id.clone())
        .collect();
    assert_eq!(today_ids.len(), 2);

    // Update using unique prefix of ID (trim 1 char from end so sequence suffix stays unique)
    let prefix = &today_ids[0][..today_ids[0].len() - 1];
    assert_exit_ok(env.exec_raw(&[
        "todo",
        "update",
        prefix,
        "--text",
        "Implement full CLI commands",
        "-p",
        "P0",
    ]));
    assert_exit_ok(env.exec_raw(&["todo", "start", &today_ids[0]]));
    assert_exit_ok(env.exec_raw(&["todo", "done", &today_ids[0]]));

    let updated = db
        .list_todos()
        .expect("todos")
        .into_iter()
        .find(|t| t.id == today_ids[0])
        .expect("found");
    assert_eq!(updated.status, TodoStatus::Done);
    assert_eq!(updated.priority, TodoPriority::P0);
    assert_eq!(updated.completed_date.as_deref(), Some(today.as_str()));

    // Reopen and reorder
    assert_exit_ok(env.exec_raw(&["todo", "reopen", &today_ids[0]]));
    assert_exit_ok(env.exec_raw(&[
        "todo",
        "reorder",
        "--date",
        &today,
        &today_ids[1],
        &today_ids[0],
    ]));

    // Rollover past incomplete todo to today
    assert_exit_ok(env.exec_raw(&["todo", "rollover", "--to", &today]));
    let rolled = db
        .list_todos()
        .expect("todos")
        .into_iter()
        .find(|t| t.id == past_id)
        .expect("past");
    assert_eq!(rolled.entry_date, today);

    // List and stats in human and JSON modes
    assert_exit_ok(env.exec_raw(&["todo", "list", "--all"]));
    assert_exit_ok(env.exec_raw(&["todo", "list", "--json"]));
    assert_exit_ok(env.exec_raw(&["todo", "stats", "--days", "7", "--json"]));

    // Delete
    assert_exit_ok(env.exec_raw(&["todo", "delete", &past_id]));
    assert_eq!(db.list_todos().expect("after delete").len(), 2);
}

#[test]
fn cli_todo_group_ungroup_and_status_sync_across_group() {
    let env = CliTestEnv::new("todo-group-cli");
    let date = "2026-11-10";

    for (text, priority) in [
        ("Write login API", "P1"),
        ("Standalone task", "P2"),
        ("Write login unit tests", "P1"),
        ("Fix home page style", "P3"),
    ] {
        assert_exit_ok(env.exec_raw(&["todo", "add", text, "--date", date, "-p", priority]));
    }

    let db = env.open_db();
    let initial = db.list_todos_by_date(date).expect("initial todos");
    assert_eq!(initial.len(), 4);
    let id_api = initial[0].id.clone();
    let id_standalone = initial[1].id.clone();
    let id_test = initial[2].id.clone();
    let id_style = initial[3].id.clone();

    // Group non-adjacent items [id_api, id_test, id_style]: makes them contiguous and shares group_id.
    assert_exit_ok(env.exec_raw(&["todo", "group", &id_api, &id_test, &id_style]));
    let grouped = db.list_todos_by_date(date).expect("grouped todos");
    assert_eq!(
        grouped.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec![
            id_api.as_str(),
            id_test.as_str(),
            id_style.as_str(),
            id_standalone.as_str(),
        ]
    );
    let gid = grouped[0].group_id.clone().expect("group_id assigned");
    assert_eq!(grouped[1].group_id.as_deref(), Some(gid.as_str()));
    assert_eq!(grouped[2].group_id.as_deref(), Some(gid.as_str()));
    assert_eq!(grouped[3].group_id, None);

    // Status changes (`start`, `done`, `reopen`, `update --status`) sync across the whole group.
    assert_exit_ok(env.exec_raw(&["todo", "start", &id_test]));
    for item in &db.list_todos_by_date(date).expect("after start")[..3] {
        assert_eq!(item.status, TodoStatus::InProgress);
    }
    assert_exit_ok(env.exec_raw(&["todo", "done", &id_api]));
    for item in &db.list_todos_by_date(date).expect("after done")[..3] {
        assert_eq!(item.status, TodoStatus::Done);
        assert!(item.completed_date.is_some());
    }
    assert_exit_ok(env.exec_raw(&["todo", "update", &id_style, "--status", "todo"]));
    for item in &db.list_todos_by_date(date).expect("after update status")[..3] {
        assert_eq!(item.status, TodoStatus::Todo);
        assert_eq!(item.completed_date, None);
    }

    // Split one item (`ungroup <ID>`) detaches it to immediately after the remaining 2-item group.
    assert_exit_ok(env.exec_raw(&["todo", "ungroup", &id_test]));
    let after_split = db.list_todos_by_date(date).expect("after split");
    assert_eq!(
        after_split
            .iter()
            .map(|t| (t.id.as_str(), t.group_id.as_deref()))
            .collect::<Vec<_>>(),
        vec![
            (id_api.as_str(), Some(gid.as_str())),
            (id_style.as_str(), Some(gid.as_str())),
            (id_test.as_str(), None),
            (id_standalone.as_str(), None),
        ]
    );

    // Dissolve the remaining group with `ungroup <ID> --all`.
    assert_exit_ok(env.exec_raw(&["todo", "ungroup", &id_api, "--all"]));
    for item in db.list_todos_by_date(date).expect("after ungroup all") {
        assert_eq!(item.group_id, None);
    }

    // Passing multiple IDs to `ungroup` must return a clear single-ID error.
    let multi_err = env
        .exec_raw(&["todo", "ungroup", "--id", &id_api, "--id", &id_style])
        .expect_err("multiple IDs in ungroup must fail");
    assert!(
        multi_err.contains("expected a single <TODO_ID>"),
        "unexpected error: {multi_err}"
    );
}

#[test]
fn cli_todo_group_preserves_existing_member_order_and_rollover_keeps_group() {
    let env = CliTestEnv::new("todo-group-order-rollover");
    let past_date = "2026-11-08";
    let target_date = "2026-11-10";

    for text in ["Step 1", "Step 2", "Step 3"] {
        assert_exit_ok(env.exec_raw(&["todo", "add", text, "--date", past_date]));
    }
    let db = env.open_db();
    let initial = db.list_todos_by_date(past_date).expect("initial todos");
    let id_1 = initial[0].id.clone();
    let id_2 = initial[1].id.clone();
    let id_3 = initial[2].id.clone();

    // Group [id_1, id_2], then merge id_3 into the existing group via `todo group id_1 id_3`.
    assert_exit_ok(env.exec_raw(&["todo", "group", &id_1, &id_2]));
    assert_exit_ok(env.exec_raw(&["todo", "group", &id_1, &id_3]));
    let grouped = db.list_todos_by_date(past_date).expect("after 2nd group");
    assert_eq!(
        grouped.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec![id_1.as_str(), id_2.as_str(), id_3.as_str()],
        "merging into an existing group must preserve existing member order [id_1, id_2]"
    );
    let gid = grouped[0].group_id.clone().expect("group_id");
    assert!(
        grouped
            .iter()
            .all(|t| t.group_id.as_deref() == Some(gid.as_str()))
    );

    // Seed historical completed_date on id_1 and verify `update --status done` preserves and syncs it.
    let mut seeded = grouped.clone();
    for item in &mut seeded {
        item.status = TodoStatus::Done;
        item.completed_date = Some("2000-01-01".to_string());
    }
    db.sync_date_todos(crate::db::todo::GLOBAL_WORKSPACE_KEY, past_date, &seeded)
        .expect("seed done");
    assert_exit_ok(env.exec_raw(&["todo", "update", &id_1, "--status", "done"]));
    for item in db.list_todos_by_date(past_date).expect("after update done") {
        assert_eq!(item.status, TodoStatus::Done);
        assert_eq!(item.completed_date.as_deref(), Some("2000-01-01"));
    }

    // Reopen the group and roll over by specifying only one member `--id <id_2>`:
    // all incomplete groupmates on the same date must roll over together and keep their group_id.
    assert_exit_ok(env.exec_raw(&["todo", "reopen", &id_1]));
    assert_exit_ok(env.exec_raw(&["todo", "rollover", "--to", target_date, "--id", &id_2]));
    assert!(
        db.list_todos_by_date(past_date)
            .expect("past empty")
            .is_empty()
    );
    let rolled = db.list_todos_by_date(target_date).expect("target todos");
    assert_eq!(
        rolled.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec![id_1.as_str(), id_2.as_str(), id_3.as_str()]
    );
    for item in &rolled {
        assert_eq!(item.group_id.as_deref(), Some(gid.as_str()));
    }
}

fn git_available() -> bool {
    std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

fn run_git(dir: &std::path::Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn parse_json_stdout(stdout: &str) -> serde_json::Value {
    let start = stdout.find('{').expect("JSON object start");
    let end = stdout.rfind('}').expect("JSON object end");
    serde_json::from_str(&stdout[start..=end])
        .unwrap_or_else(|error| panic!("invalid JSON ({error}); stdout:\n{stdout}"))
}

fn add_ws_todo(env: &CliTestEnv, ws: &std::path::Path, text: &str, date: &str) {
    assert_exit_ok(env.exec_raw(&[
        "todo",
        "add",
        "--workspace",
        path_str(ws),
        text,
        "--date",
        date,
    ]));
}

#[test]
fn cli_todo_scope_flag_validation_and_todo_json_workspace_field() {
    use std::path::PathBuf;

    use crate::cli::{CliAction, parse_cli};
    use crate::db::todo::TodoRecord;

    // 1. `--workspace` and `--global` must be mutually exclusive.
    let err = parse_cli([
        "lx-tui",
        "todo",
        "list",
        "--workspace",
        "/tmp/ws",
        "--global",
    ])
    .expect_err("combining --workspace and --global must fail");
    assert!(err.contains("cannot combine '--workspace' with '--global'"));

    let err = parse_cli([
        "lx-tui",
        "todo",
        "add",
        "--global",
        "--workspace=/tmp/ws",
        "Task",
    ])
    .expect_err("combining --global and --workspace= must fail");
    assert!(err.contains("cannot combine '--workspace' with '--global'"));

    // 2. `--workspace` requires a non-empty value.
    let missing_val =
        parse_cli(["lx-tui", "todo", "list", "--workspace"]).expect_err("missing value");
    assert!(missing_val.contains("requires a value"));
    let empty_val =
        parse_cli(["lx-tui", "todo", "list", "--workspace", "   "]).expect_err("empty value");
    assert!(empty_val.contains("requires a non-empty value"));

    // 3. Valid parsing captures `workspace` or `global`.
    match parse_cli(["lx-tui", "todo", "add", "--workspace", "/tmp/ws", "Task"])
        .expect("parse --workspace")
    {
        CliAction::Todo(cli) => {
            assert_eq!(cli.command.workspace, Some(PathBuf::from("/tmp/ws")));
            assert!(!cli.command.global);
        }
        other => panic!("expected Todo action, got {other:?}"),
    }
    match parse_cli(["lx-tui", "todo", "list", "--global"]).expect("parse --global") {
        CliAction::Todo(cli) => {
            assert_eq!(cli.command.workspace, None);
            assert!(cli.command.global);
        }
        other => panic!("expected Todo action, got {other:?}"),
    }

    // 4. Execution rejects non-existent `--workspace` directory.
    let env = CliTestEnv::new("todo-scope-validation");
    let missing_dir = env.workspace.join("does-not-exist");
    let err = env
        .exec_raw(&["todo", "list", "--workspace", path_str(&missing_dir)])
        .expect_err("non-existent workspace must fail");
    assert!(err.contains("not accessible") || err.contains("not a directory"));

    // 5. `todo_json` emits `"workspace": null` for global and `"workspace": "<path>"` for scoped.
    let global_record = TodoRecord::new_on(
        "2026-11-20",
        "Global",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    );
    let global_json = crate::cli::todo::todo_json(&global_record);
    assert_eq!(global_json["id"], global_record.id);
    assert_eq!(global_json["workspace"], serde_json::Value::Null);
    assert_eq!(global_json["date"], "2026-11-20");
    assert_eq!(global_json["text"], "Global");
    assert_eq!(global_json["status"], "todo");
    assert_eq!(global_json["priority"], "P1");
    assert_eq!(global_json["completed_date"], serde_json::Value::Null);
    assert_eq!(global_json["position"], 0);
    assert_eq!(global_json["group_id"], serde_json::Value::Null);

    let ws_record = TodoRecord::new_on(
        "2026-11-20",
        "Scoped",
        TodoStatus::Done,
        TodoPriority::P0,
        2,
    )
    .with_workspace_key("/repo/alpha");
    let ws_json = crate::cli::todo::todo_json(&ws_record);
    assert_eq!(ws_json["workspace"], "/repo/alpha");
    assert_eq!(ws_json["status"], "done");
    assert_eq!(ws_json["priority"], "P0");
    assert_eq!(ws_json["completed_date"], "2026-11-20");
    assert_eq!(ws_json["position"], 2);
}

#[test]
fn cli_todo_workspace_and_global_isolation_list_stats_and_git_repo_root() {
    let env = CliTestEnv::new("todo-scope-list-stats");
    let date = "2026-11-18";

    let ws_a = env.create_subdir("repo-a");
    let ws_a_sub = ws_a.join("packages").join("api");
    std::fs::create_dir_all(&ws_a_sub).expect("create repo-a subdir");
    let ws_b = env.create_subdir("plain-b");
    let rel_ws = env.workspace.join("rel-proj");
    std::fs::create_dir_all(&rel_ws).expect("create rel-proj");
    let rel_ws_canon = std::fs::canonicalize(&rel_ws).expect("canonical rel-proj");

    let mut worktree_a = None;
    if git_available() {
        run_git(&ws_a, &["init", "--quiet", "-b", "main"]);
        run_git(
            &ws_a,
            &[
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "user.name=Test",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                "init",
            ],
        );
        let wt = env.create_subdir("repo-a-wt");
        std::fs::remove_dir_all(&wt).expect("clear wt placeholder");
        run_git(
            &ws_a,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "feat/todo",
                path_str(&wt),
            ],
        );
        worktree_a = Some(std::fs::canonicalize(&wt).expect("canonical wt"));
    }

    assert_exit_ok(env.exec_raw(&["todo", "add", "--global", "Explicit global", "--date", date]));
    assert_exit_ok(env.exec_raw(&["todo", "add", "Implicit global", "--date", date]));
    assert_exit_ok(env.exec_raw(&[
        "todo",
        "add",
        "--workspace",
        path_str(&ws_a),
        "Repo A root",
        "--date",
        date,
        "-p",
        "P0",
    ]));
    assert_exit_ok(env.exec_raw(&[
        "todo",
        "add",
        "--workspace",
        path_str(&ws_a_sub),
        "Repo A subdir",
        "--date",
        date,
        "--status",
        "done",
    ]));
    if let Some(ref wt) = worktree_a {
        add_ws_todo(&env, wt, "Repo A worktree", date);
    }
    add_ws_todo(&env, &ws_b, "Plain B task", date);
    assert_exit_ok(env.exec_raw(&[
        "todo",
        "-C",
        path_str(&env.workspace),
        "add",
        "--workspace",
        "rel-proj",
        "Relative task",
        "--date",
        date,
    ]));

    let db = env.open_db();
    let global_todos = db
        .list_todos_by_scope_date(crate::db::todo::GLOBAL_WORKSPACE_KEY, date)
        .expect("global todos");
    assert_eq!(global_todos.len(), 2);
    assert_eq!((global_todos[0].position, global_todos[1].position), (0, 1));

    let ws_a_key = path_str(&ws_a);
    let ws_a_todos = db
        .list_todos_by_scope_date(ws_a_key, date)
        .expect("repo-a todos");
    let expected_a_count = if worktree_a.is_some() { 3 } else { 2 };
    assert_eq!(ws_a_todos.len(), expected_a_count);
    assert!(ws_a_todos.iter().all(|t| t.workspace_key == ws_a_key));
    assert_eq!(
        db.list_todos_by_scope_date(path_str(&rel_ws_canon), date)
            .expect("rel todos")
            .len(),
        1
    );

    // `todo list --workspace <ws_a> --json` returns only repo-a todos with `"workspace": <ws_a>`.
    let ws_list = parse_json_stdout(
        &env.exec_captured(&[
            "todo",
            "list",
            "--workspace",
            path_str(&ws_a),
            "--date",
            date,
            "--json",
        ])
        .expect("scoped list json"),
    );
    assert_eq!(ws_list["count"], expected_a_count);
    assert!(
        ws_list["todos"]
            .as_array()
            .expect("ws todos array")
            .iter()
            .all(|item| item["workspace"] == ws_a_key)
    );

    // `todo list --global --json` returns only global todos with `"workspace": null`.
    let global_list = parse_json_stdout(
        &env.exec_captured(&["todo", "list", "--global", "--date", date, "--json"])
            .expect("global list json"),
    );
    assert_eq!(global_list["count"], 2);
    assert!(
        global_list["todos"]
            .as_array()
            .expect("global array")
            .iter()
            .all(|item| item["workspace"].is_null())
    );

    // Unscoped `todo list --date <date> --json` returns ALL scopes together for compatibility.
    let all_day = parse_json_stdout(
        &env.exec_captured(&["todo", "list", "--date", date, "--json"])
            .expect("unscoped day list json"),
    );
    assert_eq!(all_day["count"], 2 + expected_a_count + 1 + 1);

    // `todo list --all --workspace <ws_b> --json` filters `--all` by scope.
    let ws_b_all = parse_json_stdout(
        &env.exec_captured(&[
            "todo",
            "list",
            "--all",
            "--workspace",
            path_str(&ws_b),
            "--json",
        ])
        .expect("ws_b --all json"),
    );
    assert_eq!(ws_b_all["count"], 1);
    assert_eq!(ws_b_all["todos"][0]["workspace"], path_str(&ws_b));

    // `todo stats --workspace <ws_a>` vs unscoped `todo stats`.
    let ws_stats = parse_json_stdout(
        &env.exec_captured(&[
            "todo",
            "stats",
            "--workspace",
            path_str(&ws_a),
            "--from",
            date,
            "--to",
            date,
            "--json",
        ])
        .expect("ws stats json"),
    );
    assert_eq!(ws_stats["planned"], expected_a_count);
    assert_eq!(ws_stats["completed"], 1);

    let all_stats = parse_json_stdout(
        &env.exec_captured(&["todo", "stats", "--from", date, "--to", date, "--json"])
            .expect("unscoped stats json"),
    );
    assert_eq!(all_stats["planned"], 2 + expected_a_count + 1 + 1);
    assert_eq!(all_stats["completed"], 1);
}

#[test]
fn cli_todo_mutations_preserve_own_workspace_and_isolate_groups() {
    use crate::db::todo::TodoRecord;

    let env = CliTestEnv::new("todo-scope-mutations");
    let ws_a = env.create_subdir("ws-a");
    let ws_b = env.create_subdir("ws-b");
    let date = "2026-11-15";
    let next_date = "2026-11-16";

    assert_exit_ok(env.exec_raw(&["todo", "add", "--global", "G1", "--date", date]));
    for text in ["A1", "A2", "A3"] {
        add_ws_todo(&env, &ws_a, text, date);
    }
    add_ws_todo(&env, &ws_b, "B1", date);

    let db = env.open_db();
    let g1 = db
        .list_todos_by_scope_date(crate::db::todo::GLOBAL_WORKSPACE_KEY, date)
        .expect("g")[0]
        .id
        .clone();
    let a_items = db
        .list_todos_by_scope_date(path_str(&ws_a), date)
        .expect("a");
    let (a1, a2, a3) = (
        a_items[0].id.clone(),
        a_items[1].id.clone(),
        a_items[2].id.clone(),
    );
    let b1 = db
        .list_todos_by_scope_date(path_str(&ws_b), date)
        .expect("b")[0]
        .id
        .clone();

    // Cross-workspace grouping must be rejected cleanly.
    let cross_err = env
        .exec_raw(&["todo", "group", &a1, &b1])
        .expect_err("cannot group todos across workspaces");
    assert!(cross_err.contains("different workspaces"));

    // Grouping [a1, a3] without `--workspace` uses their own workspace_key (`ws_a`).
    assert_exit_ok(env.exec_raw(&["todo", "group", &a1, &a3]));
    let a_grouped = db
        .list_todos_by_scope_date(path_str(&ws_a), date)
        .expect("a grouped");
    assert_eq!(
        a_grouped.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec![a1.as_str(), a3.as_str(), a2.as_str()]
    );
    let gid = a_grouped[0].group_id.clone().expect("group_id");
    assert_eq!(a_grouped[1].group_id.as_deref(), Some(gid.as_str()));
    assert_eq!(a_grouped[2].group_id, None);

    // `done` without `--workspace` syncs the group inside `ws_a` without touching Global or `ws_b`.
    assert_exit_ok(env.exec_raw(&["todo", "done", &a1]));
    let after_done = db
        .list_todos_by_scope_date(path_str(&ws_a), date)
        .expect("after done");
    assert_eq!(after_done[0].status, TodoStatus::Done);
    assert_eq!(after_done[1].status, TodoStatus::Done);
    assert_eq!(after_done[2].status, TodoStatus::Todo);
    assert_eq!(
        db.todo_by_id(&g1).expect("g1").expect("exists").status,
        TodoStatus::Todo
    );
    assert_eq!(
        db.todo_by_id(&b1).expect("b1").expect("exists").status,
        TodoStatus::Todo
    );

    // Passing `--global` when targeting a workspace todo must reject as not found.
    let scope_miss = env
        .exec_raw(&["todo", "start", "--global", &a1])
        .expect_err("wrong scope must not match");
    assert!(scope_miss.contains("not found"));

    // Scope flag disambiguates shared ID prefixes across Global and workspace.
    let mut shared_g =
        TodoRecord::new_on(next_date, "Prefix G", TodoStatus::Todo, TodoPriority::P1, 0);
    shared_g.id = "todo-shared-prefix-g".to_string();
    let mut shared_a =
        TodoRecord::new_on(next_date, "Prefix A", TodoStatus::Todo, TodoPriority::P1, 0)
            .with_workspace_key(path_str(&ws_a));
    shared_a.id = "todo-shared-prefix-a".to_string();
    db.save_todo(&shared_g).expect("seed shared_g");
    db.save_todo(&shared_a).expect("seed shared_a");
    let ambig = env
        .exec_raw(&["todo", "done", "todo-shared-prefix"])
        .expect_err("unscoped prefix must be ambiguous");
    assert!(ambig.contains("ambiguous"));
    assert_exit_ok(env.exec_raw(&[
        "todo",
        "done",
        "--workspace",
        path_str(&ws_a),
        "todo-shared-prefix",
    ]));
    assert_eq!(
        db.todo_by_id("todo-shared-prefix-a")
            .expect("a")
            .expect("exists")
            .status,
        TodoStatus::Done
    );
    assert_eq!(
        db.todo_by_id("todo-shared-prefix-g")
            .expect("g")
            .expect("exists")
            .status,
        TodoStatus::Todo
    );

    // `update --date` preserves `workspace_key` when moving to another date.
    assert_exit_ok(env.exec_raw(&[
        "todo", "update", &a2, "--date", next_date, "--text", "A2 moved",
    ]));
    let moved_a2 = db.todo_by_id(&a2).expect("a2").expect("exists");
    assert_eq!(moved_a2.entry_date, next_date);
    assert_eq!(moved_a2.workspace_key, path_str(&ws_a));
    assert_eq!(moved_a2.text, "A2 moved");

    // `ungroup`, `reorder`, and `delete` operate within `ws_a` only.
    assert_exit_ok(env.exec_raw(&["todo", "ungroup", &a1]));
    assert_exit_ok(env.exec_raw(&[
        "todo",
        "reorder",
        "--workspace",
        path_str(&ws_a),
        "--date",
        date,
        &a3,
        &a1,
    ]));
    let reordered = db
        .list_todos_by_scope_date(path_str(&ws_a), date)
        .expect("reordered");
    assert_eq!(
        reordered.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        vec![a3.as_str(), a1.as_str()]
    );
    assert_exit_ok(env.exec_raw(&["todo", "delete", &a3]));
    let remaining_a = db
        .list_todos_by_scope_date(path_str(&ws_a), date)
        .expect("after delete");
    assert_eq!(remaining_a.len(), 1);
    assert_eq!(remaining_a[0].id, a1);
    assert_eq!(remaining_a[0].position, 0);
    assert!(db.todo_by_id(&g1).expect("g1 intact").is_some());
    assert!(db.todo_by_id(&b1).expect("b1 intact").is_some());
}

#[test]
fn cli_todo_rollover_respects_workspace_and_global_boundaries() {
    let env = CliTestEnv::new("todo-scope-rollover");
    let ws_a = env.create_subdir("roll-a");
    let ws_b = env.create_subdir("roll-b");
    let past = "2026-11-01";
    let target = "2026-11-20";

    assert_exit_ok(env.exec_raw(&["todo", "add", "--global", "G past", "--date", past]));
    add_ws_todo(&env, &ws_a, "A past 1", past);
    add_ws_todo(&env, &ws_a, "A past 2", past);
    assert_exit_ok(env.exec_raw(&[
        "todo",
        "add",
        "--workspace",
        path_str(&ws_a),
        "A done past",
        "--date",
        past,
        "--status",
        "done",
    ]));
    add_ws_todo(&env, &ws_b, "B past", past);

    let db = env.open_db();
    let a_past = db
        .list_todos_by_scope_date(path_str(&ws_a), past)
        .expect("ws_a past");
    assert_exit_ok(env.exec_raw(&["todo", "group", &a_past[0].id, &a_past[1].id]));
    let gid = db
        .todo_by_id(&a_past[0].id)
        .expect("a0")
        .expect("exists")
        .group_id
        .expect("group_id");

    // `rollover --workspace <ws_a>` moves ONLY ws_a's incomplete past todos.
    assert_exit_ok(env.exec_raw(&[
        "todo",
        "rollover",
        "--workspace",
        path_str(&ws_a),
        "--to",
        target,
    ]));
    let ws_a_target = db
        .list_todos_by_scope_date(path_str(&ws_a), target)
        .expect("ws_a target");
    assert_eq!(ws_a_target.len(), 2);
    assert!(ws_a_target.iter().all(|t| {
        t.workspace_key == path_str(&ws_a) && t.group_id.as_deref() == Some(gid.as_str())
    }));
    assert_eq!(
        db.list_todos_by_scope_date(path_str(&ws_a), past)
            .expect("ws_a past remaining")
            .len(),
        1
    );
    assert_eq!(
        db.list_todos_by_scope_date(crate::db::todo::GLOBAL_WORKSPACE_KEY, past)
            .expect("global untouched")
            .len(),
        1
    );
    assert_eq!(
        db.list_todos_by_scope_date(path_str(&ws_b), past)
            .expect("ws_b untouched")
            .len(),
        1
    );

    // Scoped `list --past-incomplete` respects `--workspace` vs `--global`.
    let b_past_json = parse_json_stdout(
        &env.exec_captured(&[
            "todo",
            "list",
            "--past-incomplete",
            "--workspace",
            path_str(&ws_b),
            "--json",
        ])
        .expect("ws_b past incomplete json"),
    );
    assert_eq!(b_past_json["count"], 1);
    assert_eq!(b_past_json["todos"][0]["workspace"], path_str(&ws_b));

    // Unscoped `todo rollover` defaults to Global and leaves ws_b untouched.
    assert_exit_ok(env.exec_raw(&["todo", "rollover", "--to", target]));
    assert!(
        db.list_todos_by_scope_date(crate::db::todo::GLOBAL_WORKSPACE_KEY, past)
            .expect("global past empty")
            .is_empty()
    );
    assert_eq!(
        db.list_todos_by_scope_date(crate::db::todo::GLOBAL_WORKSPACE_KEY, target)
            .expect("global target")
            .len(),
        1
    );
    assert_eq!(
        db.list_todos_by_scope_date(path_str(&ws_b), past)
            .expect("ws_b still untouched")
            .len(),
        1
    );
}

#[test]
fn cli_todo_rollover_by_id_skips_items_already_on_target_date() {
    let env = CliTestEnv::new("todo-rollover-id-count");
    let past = "2026-11-18";
    let target = "2026-11-20";

    assert_exit_ok(env.exec_raw(&["todo", "add", "--global", "On target", "--date", target]));
    assert_exit_ok(env.exec_raw(&["todo", "add", "--global", "From past", "--date", past]));

    let db = env.open_db();
    let on_target_id = db
        .list_todos_by_date(target)
        .expect("target todos")
        .into_iter()
        .next()
        .expect("on target")
        .id;
    let past_id = db
        .list_todos_by_date(past)
        .expect("past todos")
        .into_iter()
        .next()
        .expect("past")
        .id;

    // 仅传入已在目标日期的条目：不计数、不报告为已移动。
    let noop_json = parse_json_stdout(
        &env.exec_captured(&[
            "todo",
            "rollover",
            "--to",
            target,
            "--id",
            &on_target_id,
            "--json",
        ])
        .expect("rollover already-on-target"),
    );
    assert_eq!(noop_json["count"], 0);
    assert_eq!(noop_json["ids"], serde_json::json!([]));

    // 混传已在目标日期与历史日期条目：只计数真正顺延的条目。
    let partial_json = parse_json_stdout(
        &env.exec_captured(&[
            "todo",
            "rollover",
            "--to",
            target,
            "--id",
            &on_target_id,
            "--id",
            &past_id,
            "--json",
        ])
        .expect("rollover mixed"),
    );
    assert_eq!(partial_json["count"], 1);
    assert_eq!(partial_json["ids"], serde_json::json!([past_id]));
}
