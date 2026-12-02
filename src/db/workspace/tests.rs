use std::path::PathBuf;

use super::*;
use crate::db::chat;

#[test]
fn trust_is_scoped_per_workspace_path() {
    let db = Database::open_in_memory().expect("in-memory db");
    let trusted = PathBuf::from("/tmp/lx-test-ws-trusted");
    let other = PathBuf::from("/tmp/lx-test-ws-other");
    assert!(!db.is_trusted(&trusted).expect("query ok"));
    db.trust_workspace(&trusted, "trusted").expect("trust ok");
    assert!(db.is_trusted(&trusted).expect("query ok"));
    assert!(!db.is_trusted(&other).expect("query ok"));
    db.trust_workspace(&trusted, "renamed")
        .expect("trust again ok");
    assert!(db.is_trusted(&trusted).expect("query ok"));
}

#[test]
fn record_workspace_open_deduplicates_and_preserves_custom_name() {
    let db = Database::open_in_memory().expect("in-memory db");
    let alpha = PathBuf::from("/tmp/lx-ws-alpha");
    let beta = PathBuf::from("/tmp/lx-ws-beta");

    let saved_alpha = db
        .record_workspace_open(&alpha, "alpha")
        .expect("record alpha");
    assert_eq!(saved_alpha, "alpha");
    let saved_beta = db
        .record_workspace_open(&beta, "beta")
        .expect("record beta");
    assert_eq!(saved_beta, "beta");

    // 重命名 alpha 后，再次调用 ensure_workspace 或 record_workspace_open 不会覆盖自定义名称。
    db.rename_workspace(&alpha, "Custom Alpha")
        .expect("rename alpha");
    db.ensure_workspace(&alpha).expect("ensure alpha");
    let reopened_alpha = db
        .record_workspace_open(&alpha, "alpha")
        .expect("reopen alpha");
    assert_eq!(reopened_alpha, "Custom Alpha");

    let list = db.list_workspaces().expect("list workspaces");
    assert_eq!(list.len(), 2);
    let alpha_rec = list
        .iter()
        .find(|item| item.path == alpha)
        .expect("alpha present");
    assert_eq!(alpha_rec.name, "Custom Alpha");
}

#[test]
fn delete_workspace_cascades_folders_prompts_referenced_and_sessions() {
    let db = Database::open_in_memory().expect("in-memory db");
    let ws = PathBuf::from("/tmp/lx-ws-cascade-del");
    db.record_workspace_open(&ws, "cascade").expect("record ws");

    let folder_id = db.create_folder(&ws, None, "folder-a").expect("folder");
    let _prompt_id = db
        .create_prompt(
            &ws,
            Some(folder_id),
            "prompt-a",
            &[("Page 1".into(), "body".into())],
        )
        .expect("prompt");
    db.add_referenced_folder(&ws, "/tmp/ref-a")
        .expect("ref folder");
    let _turn = db
        .begin_turn(
            &ws,
            None,
            "hello",
            &chat::ModelSnapshot {
                provider: "openai".into(),
                model: "gpt-4o".into(),
                variant: None,
            },
        )
        .expect("begin chat turn");

    assert_eq!(db.list_folders(&ws).expect("folders").len(), 1);
    assert_eq!(db.list_prompts(&ws).expect("prompts").len(), 1);
    assert_eq!(db.list_referenced_folders(&ws).expect("refs").len(), 1);
    assert_eq!(
        db.list_chat_sessions(&ws, 0, 10).expect("sessions").len(),
        1
    );

    db.delete_workspace(&ws).expect("delete workspace");

    assert!(db.list_workspaces().expect("workspaces").is_empty());
    assert!(db.list_folders(&ws).expect("folders").is_empty());
    assert!(db.list_prompts(&ws).expect("prompts").is_empty());
    assert!(db.list_referenced_folders(&ws).expect("refs").is_empty());
    assert!(
        db.list_chat_sessions(&ws, 0, 10)
            .expect("sessions")
            .is_empty()
    );
}

#[test]
fn list_workspace_history_entries_discovers_git_worktrees_and_heals_main_repo_name() {
    use std::process::Command;

    if !Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
    {
        return;
    }
    let base = std::env::temp_dir().join(format!(
        "lx-ws-git-tree-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let repo = base.join("lx-tui");
    let wt1 = repo.join(".worktrees").join("workspace-history-list");
    std::fs::create_dir_all(&repo).expect("repo dir");

    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .output()
            .expect("run git");
        assert!(out.status.success());
    };
    run_git(&["init", "--quiet", "-b", "dev"]);
    run_git(&[
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "user.name=Test",
        "commit",
        "--quiet",
        "--allow-empty",
        "-m",
        "init",
    ]);
    run_git(&[
        "worktree",
        "add",
        "--quiet",
        "-b",
        "feature/workspace-history-list",
        wt1.to_str().expect("utf8"),
    ]);

    let canon_repo = std::fs::canonicalize(&repo).expect("canon repo");
    let canon_wt1 = std::fs::canonicalize(&wt1).expect("canon wt1");

    let db = Database::open_in_memory().expect("in-memory db");
    // 模拟旧版 startup_trust 将主工作区路径错误写入子 worktree 名字，并登记子 worktree 与已删除历史 worktree。
    db.trust_workspace(&canon_repo, "workspace-history-list")
        .expect("trust polluted");
    db.record_workspace_open(&canon_wt1, "workspace-history-list")
        .expect("record wt1");
    let deleted_wt = canon_repo.join(".worktrees").join("deleted-feature");
    db.record_workspace_open(&deleted_wt, "deleted-feature")
        .expect("record deleted wt");

    let entries = db
        .list_workspace_history_entries()
        .expect("history entries");
    assert_eq!(entries.len(), 3);
    // 父节点必须恢复为主工作区名称 lx-tui（而非子工作区名称 workspace-history-list）。
    assert_eq!(entries[0].path, canon_repo);
    assert_eq!(entries[0].name, "lx-tui");
    assert!(!entries[0].name_is_manual);
    assert!(entries[0].trusted, "主仓库行已信任");
    assert!(entries[0].git.as_ref().is_some_and(|g| !g.is_linked));

    // 实时扫描到的 git worktree 子节点：
    assert_eq!(entries[1].path, canon_wt1);
    assert!(entries[1].exists);
    assert!(entries[1].trusted, "仓库根已信任时子 worktree 视为已信任");
    assert!(entries[1].git.as_ref().is_some_and(|g| g.is_linked));
    assert_eq!(
        entries[1].display_label(true),
        "feature/workspace-history-list"
    );

    // 已删除的历史 worktree 子节点（标红且归属主仓库之下）：
    assert_eq!(entries[2].path, deleted_wt);
    assert!(!entries[2].exists);
    assert!(entries[2].git.as_ref().is_some_and(|g| g.is_linked));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn workspace_positions_append_and_save_order_round_trips() {
    let db = Database::open_in_memory().expect("in-memory db");
    let alpha = PathBuf::from("/tmp/lx-order-alpha");
    let beta = PathBuf::from("/tmp/lx-order-beta");
    let gamma = PathBuf::from("/tmp/lx-order-gamma");
    for (path, name) in [(&alpha, "alpha"), (&beta, "beta"), (&gamma, "gamma")] {
        db.record_workspace_open(path, name).expect("record");
    }

    let order = |db: &Database| -> Vec<PathBuf> {
        db.list_workspaces()
            .expect("list")
            .into_iter()
            .map(|record| record.path)
            .collect()
    };
    assert_eq!(order(&db), vec![alpha.clone(), beta.clone(), gamma.clone()]);

    // 重复打开已有项不改变全局顺序。
    db.record_workspace_open(&alpha, "alpha").expect("reopen");
    assert_eq!(order(&db), vec![alpha.clone(), beta.clone(), gamma.clone()]);

    // 拖拽写回：整表重排为 0..n。
    db.save_workspace_order(&[
        (gamma.clone(), "gamma".into()),
        (alpha.clone(), "alpha".into()),
        (beta.clone(), "beta".into()),
    ])
    .expect("save order");
    assert_eq!(order(&db), vec![gamma.clone(), alpha.clone(), beta.clone()]);

    // 新记录追加到末尾，不受 updated_at 影响。
    let delta = PathBuf::from("/tmp/lx-order-delta");
    db.record_workspace_open(&delta, "delta").expect("record");
    assert_eq!(
        order(&db),
        vec![gamma.clone(), alpha.clone(), beta.clone(), delta.clone()]
    );
}

#[test]
fn save_workspace_order_registers_unopened_worktrees_untrusted() {
    let db = Database::open_in_memory().expect("in-memory db");
    let repo = PathBuf::from("/tmp/lx-order-repo");
    let worktree = PathBuf::from("/tmp/lx-order-repo/.worktrees/feat");
    db.record_workspace_open(&repo, "repo").expect("record");
    db.save_workspace_order(&[
        (repo.clone(), "repo".into()),
        (worktree.clone(), "feat".into()),
    ])
    .expect("save order");

    let list = db.list_workspaces().expect("list");
    assert_eq!(list.len(), 2);
    assert_eq!(list[1].path, worktree);
    assert_eq!(list[1].position, 1);
    assert!(
        !db.is_trusted(&worktree).expect("trust query"),
        "历史列表补建的 worktree 行不得隐式授予信任"
    );
}

#[test]
fn remote_workspace_crud_history_order_and_cascade_delete() {
    let db = Database::open_in_memory().expect("in-memory db");
    let local = PathBuf::from("/tmp/lx-remote-mix-local");
    let remote = PathBuf::from("remote://host-1");

    db.record_workspace_open(&local, "local")
        .expect("record local");
    let saved_name = db
        .record_workspace_open(&remote, "root@10.0.0.1")
        .expect("record remote");
    assert_eq!(saved_name, "root@10.0.0.1");
    assert!(db.is_trusted(&remote).expect("remote defaults trusted"));

    let list = db.list_workspaces().expect("list workspaces");
    assert_eq!(list.len(), 2);
    assert!(!list[0].is_remote);
    assert!(list[1].is_remote);
    assert_eq!(list[1].path, remote);

    db.rename_workspace(&remote, "prod-box")
        .expect("rename remote");
    db.save_workspace_order(&[
        (remote.clone(), "prod-box".into()),
        (local.clone(), "local".into()),
    ])
    .expect("save order");

    let history = db
        .list_workspace_history_entries()
        .expect("history entries");
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].path, remote);
    assert_eq!(history[0].name, "prod-box");
    assert_eq!(history[0].remote_host_id.as_deref(), Some("host-1"));
    assert!(history[0].is_remote());
    assert!(history[0].exists);
    assert!(history[0].trusted);

    // Cascade delete removes prompts/folders/sessions scoped to remote://host-1.
    let folder_id = db
        .create_folder(&remote, None, "remote-folder")
        .expect("folder");
    db.create_prompt(
        &remote,
        Some(folder_id),
        "remote-prompt",
        &[("Page 1".into(), "body".into())],
    )
    .expect("prompt");
    db.delete_workspace(&remote).expect("delete remote");
    assert!(db.list_folders(&remote).expect("folders").is_empty());
    assert!(db.list_prompts(&remote).expect("prompts").is_empty());
    assert_eq!(db.list_workspaces().expect("list after delete").len(), 1);
}

#[test]
fn workspace_rows_resolve_canonical_equivalent_paths() {
    let base = std::env::temp_dir().join(format!("lx-ws-canonical-{}", std::process::id()));
    let real = base.join("real");
    std::fs::create_dir_all(&real).expect("create real dir");
    let non_canonical = real.join("..").join("real");
    let db = Database::open_in_memory().expect("in-memory db");

    db.record_workspace_open(&non_canonical, "real")
        .expect("record");
    db.trust_workspace(&real, "real").expect("trust canonical");
    assert!(
        db.is_trusted(&non_canonical).expect("trust query"),
        "canonical 等价路径必须命中同一行"
    );
    db.rename_workspace(&real, "renamed")
        .expect("rename canonical");
    let list = db.list_workspaces().expect("list");
    assert_eq!(list.len(), 1, "不得为同一目录插入第二行");
    assert_eq!(list[0].path, non_canonical);
    assert_eq!(list[0].name, "renamed");

    db.delete_workspace(&real).expect("delete canonical");
    assert!(db.list_workspaces().expect("list").is_empty());
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn repo_subdirectory_stays_top_level_in_history() {
    use std::process::Command;

    if !Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
    {
        return;
    }
    let base = std::env::temp_dir().join(format!("lx-ws-subdir-{}", std::process::id()));
    let repo = base.join("repo");
    let src = repo.join("src");
    std::fs::create_dir_all(&src).expect("create src");
    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .output()
            .expect("run git");
        assert!(out.status.success());
    };
    run_git(&["init", "--quiet", "-b", "dev"]);
    run_git(&[
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "user.name=Test",
        "commit",
        "--quiet",
        "--allow-empty",
        "-m",
        "init",
    ]);

    let canon_repo = std::fs::canonicalize(&repo).expect("canon repo");
    let canon_src = std::fs::canonicalize(&src).expect("canon src");
    let db = Database::open_in_memory().expect("in-memory db");
    db.record_workspace_open(&canon_repo, "repo")
        .expect("record repo");
    db.record_workspace_open(&canon_src, "src")
        .expect("record src");

    let entries = db.list_workspace_history_entries().expect("entries");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].path, canon_repo);
    assert!(entries[0].git.as_ref().is_some_and(|git| !git.is_linked));
    assert_eq!(entries[1].path, canon_src);
    assert!(
        entries[1].git.is_none(),
        "仓库子目录不能伪装成 linked worktree"
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn hidden_workspace_paths_persist_until_unhidden() {
    let db = Database::open_in_memory().expect("in-memory db");
    let path = std::path::PathBuf::from("/tmp/lx-hidden-worktree");
    db.hide_workspace(&path).expect("hide");
    assert!(db.hidden_workspace_paths().expect("hidden").contains(&path));
    db.unhide_workspace(&path).expect("unhide");
    assert!(db.hidden_workspace_paths().expect("hidden").is_empty());
}

#[test]
fn hidden_remote_workspace_is_omitted_from_history_until_unhidden() {
    let db = Database::open_in_memory().expect("in-memory db");
    let remote = PathBuf::from("remote://host-hidden");
    db.record_workspace_open(&remote, "ops@10.0.0.2")
        .expect("record remote");
    assert_eq!(
        db.list_workspace_history_entries()
            .expect("before hide")
            .len(),
        1
    );

    db.hide_workspace(&remote).expect("hide remote");
    assert!(
        db.list_workspace_history_entries()
            .expect("after hide")
            .is_empty(),
        "hidden remote workspace must not appear in history"
    );

    db.unhide_workspace(&remote).expect("unhide remote");
    let restored = db.list_workspace_history_entries().expect("after unhide");
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].path, remote);
}
