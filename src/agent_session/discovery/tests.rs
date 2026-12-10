//! 外部 CLI Agent 跨 linked worktree 会话发现与主/子工作区隔离单元测试。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, params};

use crate::agent_session::matcher::{PaneProbeInput, match_workspace_sessions};
use crate::app::state::{AppState, WorkspaceGit};
use crate::app::update;
use crate::db::external_agents::{
    is_same_or_under_normalized_path, normalize_fs_path, opencode_session_directory_at,
};
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};
use crate::git::WorktreeEntry;

use super::*;

fn temp_dir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "lx-discovery-wt-{name}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    std::fs::canonicalize(&dir).unwrap_or(dir)
}

fn git_ok(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn normalized_path_prefix_check_enforces_separator_boundary() {
    assert!(is_same_or_under_normalized_path("/repo/wt-1", "/repo/wt-1"));
    assert!(is_same_or_under_normalized_path(
        "/repo/wt-1/packages/app",
        "/repo/wt-1"
    ));
    assert!(!is_same_or_under_normalized_path(
        "/repo/wt-10",
        "/repo/wt-1"
    ));
    assert!(!is_same_or_under_normalized_path(
        "/repo/wt-1-extra",
        "/repo/wt-1"
    ));
    // P1-14: 空 base 绝不得匹配非空绝对路径。
    assert!(!is_same_or_under_normalized_path("/other/repo", ""));
    assert!(is_same_or_under_normalized_path("", ""));
    assert!(is_same_or_under_normalized_path("/repo/a", "/"));
}

#[test]
fn opencode_codex_and_claude_in_scope_include_linked_worktrees_without_prefix_leak() {
    let base = temp_dir("scope");
    let repo = base.join("repo");
    let wt1 = repo.join(".worktrees/wt-1");
    let wt1_sub = wt1.join("packages/app");
    let wt10 = repo.join(".worktrees/wt-10");
    let other = base.join("other");
    for d in [&repo, &wt1, &wt1_sub, &wt10, &other] {
        std::fs::create_dir_all(d).expect("mkdir");
    }
    let repo_s = normalize_fs_path(&repo);
    let wt1_s = normalize_fs_path(&wt1);
    let wt1_sub_s = normalize_fs_path(&wt1_sub);
    let wt10_s = normalize_fs_path(&wt10);
    let other_s = normalize_fs_path(&other);

    // 1. OpenCode
    let oc_db = base.join("opencode.db");
    {
        let conn = Connection::open(&oc_db).expect("open db");
        conn.execute_batch(
            "CREATE TABLE session_v2 (
                id TEXT PRIMARY KEY,
                directory TEXT NOT NULL,
                title TEXT,
                parent_id TEXT,
                time_updated INTEGER NOT NULL,
                time_archived INTEGER,
                time_viewed INTEGER
            );",
        )
        .expect("ddl");
        for (id, dir, title, ts) in [
            ("oc_main", &repo_s, "Main task", 1000i64),
            ("oc_wt1", &wt1_s, "Worktree 1 task", 2000),
            ("oc_wt1_sub", &wt1_sub_s, "Worktree 1 subdir task", 3000),
            ("oc_wt10", &wt10_s, "Prefix trap wt-10", 4000),
            ("oc_other", &other_s, "Other repo", 5000),
        ] {
            conn.execute(
                "INSERT INTO session_v2 VALUES (?1, ?2, ?3, NULL, ?4, NULL, NULL)",
                params![id, dir, title, ts],
            )
            .expect("insert");
        }
    }
    let oc_main =
        discover_opencode_sessions_in_scope(&oc_db, &repo, std::slice::from_ref(&wt1), 10);
    let oc_ids: HashSet<&str> = oc_main.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(oc_ids, HashSet::from(["oc_main", "oc_wt1", "oc_wt1_sub"]));

    // 子 worktree 保持独立隔离（linked_worktrees 为空），不混入主仓库会话。
    let oc_child = discover_opencode_sessions_in_scope(&oc_db, &wt1, &[], 10);
    assert_eq!(oc_child.len(), 1);
    assert_eq!(oc_child[0].id, "oc_wt1");

    // 2. Codex
    let codex_day = base.join("codex/sessions/2026/12/03");
    std::fs::create_dir_all(&codex_day).expect("codex dir");
    for (file, id, cwd) in [
        ("r1.jsonl", "cx_main", &repo_s),
        ("r2.jsonl", "cx_wt1", &wt1_s),
        ("r3.jsonl", "cx_wt1_sub", &wt1_sub_s),
        ("r4.jsonl", "cx_wt10", &wt10_s),
        ("r5.jsonl", "cx_other", &other_s),
    ] {
        std::fs::write(
            codex_day.join(file),
            format!("{{\"type\":\"session_meta\",\"payload\":{{\"session_id\":\"{id}\",\"cwd\":\"{cwd}\"}}}}\n"),
        )
        .expect("write rollout");
    }
    let codex_main = discover_codex_sessions_in_scope(
        &base.join("codex/sessions"),
        None,
        &repo,
        std::slice::from_ref(&wt1),
        10,
    );
    let cx_ids: HashSet<&str> = codex_main.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(cx_ids, HashSet::from(["cx_main", "cx_wt1", "cx_wt1_sub"]));

    // 3. Claude (projects 目录 + history.jsonl)
    let claude_projects = base.join("claude/projects");
    for (dir_s, id, summary) in [
        (&repo_s, "cl_main", "Claude main"),
        (&wt1_s, "cl_wt1", "Claude wt1"),
        (&wt10_s, "cl_wt10", "Claude wt10"),
    ] {
        let pdir = claude_projects.join(encode_claude_project_dir(Path::new(dir_s)));
        std::fs::create_dir_all(&pdir).expect("claude proj");
        std::fs::write(
            pdir.join(format!("{id}.jsonl")),
            format!("{{\"type\":\"summary\",\"summary\":\"{summary}\"}}\n"),
        )
        .expect("claude jsonl");
    }
    let claude_hist = base.join("claude/history.jsonl");
    std::fs::write(
        &claude_hist,
        format!(
            "{{\"project\":\"{wt1_sub_s}\",\"sessionId\":\"cl_wt1_sub\",\"timestamp\":1796000000,\"display\":\"Subdir fix\"}}\n\
             {{\"project\":\"{wt10_s}\",\"sessionId\":\"cl_wt10_hist\",\"timestamp\":1796000001,\"display\":\"Trap\"}}\n"
        ),
    )
    .expect("claude hist");
    let claude_main = discover_claude_sessions_in_scope(
        &claude_projects,
        Some(&claude_hist),
        &repo,
        std::slice::from_ref(&wt1),
        10,
    );
    let cl_ids: HashSet<&str> = claude_main.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(cl_ids, HashSet::from(["cl_main", "cl_wt1", "cl_wt1_sub"]));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn resolve_main_linked_worktrees_expands_only_for_main_checkout_and_isolates_linked_worktree() {
    let base = temp_dir("git-wt");
    let repo = base.join("repo");
    let wt = repo.join(".worktrees/feat-auto-bind");
    let non_git = base.join("plain");
    std::fs::create_dir_all(&repo).expect("repo");
    std::fs::create_dir_all(&non_git).expect("plain");

    git_ok(&repo, &["init", "-b", "main"]);
    git_ok(&repo, &["config", "user.email", "test@example.com"]);
    git_ok(&repo, &["config", "user.name", "Test"]);
    std::fs::write(repo.join("README.md"), "hello\n").expect("readme");
    git_ok(&repo, &["add", "README.md"]);
    git_ok(&repo, &["commit", "-m", "init"]);
    git_ok(
        &repo,
        &[
            "worktree",
            "add",
            "-b",
            "feat/auto-bind",
            wt.to_str().expect("utf8"),
        ],
    );

    let main_linked = resolve_main_linked_worktrees(&repo);
    assert_eq!(main_linked.len(), 1);
    assert_eq!(normalize_fs_path(&main_linked[0]), normalize_fs_path(&wt));

    // 子 worktree 工作区不扩展，保持自身目录隔离。
    assert!(resolve_main_linked_worktrees(&wt).is_empty());
    // 非 Git 目录不扩展。
    assert!(resolve_main_linked_worktrees(&non_git).is_empty());

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn end_to_end_opencode_moved_session_long_title_auto_binds_agent_worktree() {
    let base = temp_dir("e2e-opencode");
    let repo = base.join("lx-tui");
    let wt = repo.join(".worktrees/input-highlight-todo-rollover-and-agent-fuzzy");
    std::fs::create_dir_all(&wt).expect("wt");
    let wt_canon = std::fs::canonicalize(&wt).expect("canon");

    let oc_db = base.join("opencode.db");
    {
        let conn = Connection::open(&oc_db).expect("open db");
        conn.execute_batch(
            "CREATE TABLE session_v2 (
                id TEXT PRIMARY KEY,
                directory TEXT NOT NULL,
                title TEXT,
                parent_id TEXT,
                time_updated INTEGER NOT NULL,
                time_archived INTEGER,
                time_viewed INTEGER
            );",
        )
        .expect("ddl");
        conn.execute(
            "INSERT INTO session_v2 VALUES ('ses_moved', ?1, 'UI input highlight, todo time, and agent fuzzy search', NULL, 5000, NULL, 5001)",
            params![wt_canon.to_string_lossy().as_ref()],
        )
        .expect("insert");
    }

    // 1. 主仓库作用域发现迁入 linked worktree 的会话。
    let sessions =
        discover_opencode_sessions_in_scope(&oc_db, &repo, std::slice::from_ref(&wt), 10);
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, "ses_moved");

    // 2. OpenCode >40 字符截断后的 OSC 标题成功走 Level 2 绑定会话。
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    state.workspaces[0].cwd = Some(repo.clone());
    state.workspaces[0].git = Some(WorkspaceGit {
        repo_root: repo.clone(),
        checkout_path: repo.clone(),
        is_linked: false,
        branch: Some("dev".into()),
        main_branch: Some("dev".into()),
    });
    state.repo_worktrees.insert(
        repo.clone(),
        vec![
            WorktreeEntry {
                path: repo.clone(),
                branch: Some("dev".into()),
                is_bare: false,
            },
            WorktreeEntry {
                path: wt_canon.clone(),
                branch: Some("feat/input-highlight-todo-rollover-and-agent-fuzzy".into()),
                is_bare: false,
            },
        ],
    );
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::OpenCode,
            state: AgentState::Idle,
            title: None,
        });
        target.terminal_agent_pid = Some(777);
        target.terminal_agent_cwd = Some(repo.clone());
    }

    let mut ts = Some(5001);
    let updates = match_workspace_sessions(
        &[PaneProbeInput {
            pane_id: pane,
            kind: AgentKind::OpenCode,
            pid: Some(777),
            argv: vec!["opencode".into()],
            osc_title: Some("OC | UI input highlight, todo time, and ag…".into()),
            osc_reset_to_default: false,
            is_focused: true,
            is_working: false,
            was_working_since_sync: false,
            current_session_id: None,
            current_title: None,
            manual: false,
            consumed_argv_session: None,
        }],
        &sessions,
        &HashMap::new(),
        &HashSet::new(),
        &mut ts,
    );
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].session_id.as_deref(), Some("ses_moved"));

    update::sync_pane_agent_session(
        &mut state,
        pane,
        AgentKind::OpenCode,
        updates[0].session_id.clone().expect("session_id"),
        updates[0].title.clone(),
    );

    // 3. 会话源 cwd 补采读出 session_v2.directory 并通过规则 A 自动绑定 worktree。
    let session_dir = opencode_session_directory_at(&oc_db, "ses_moved").expect("session dir");
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.terminal_session_cwd = Some(session_dir.clone());
    }
    assert!(update::apply_agent_cwd_signal(
        &mut state,
        pane,
        AgentKind::OpenCode,
        &session_dir,
    ));
    let bound = state
        .pane_anywhere(pane)
        .and_then(|p| p.bound_worktree(AgentKind::OpenCode))
        .expect("auto-bound worktree");
    assert_eq!(bound.path, wt_canon);
    assert_eq!(
        bound.branch.as_deref(),
        Some("feat/input-highlight-todo-rollover-and-agent-fuzzy")
    );
    assert!(!bound.manual);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn claude_subdir_jsonl_agy_scope_limit_zero_and_bare_prunable_guards() {
    let base = temp_dir("review-p1-p2");
    let repo = base.join("repo");
    let wt1 = repo.join(".worktrees/wt-1");
    let wt1_sub = wt1.join("packages/app");
    let wt1_extra = repo.join(".worktrees/wt-1-extra");
    for d in [&repo, &wt1, &wt1_sub, &wt1_extra] {
        std::fs::create_dir_all(d).expect("mkdir");
    }
    let wt1_sub_s = normalize_fs_path(&wt1_sub);
    let wt1_extra_s = normalize_fs_path(&wt1_extra);

    // 1. P1-15: Claude linked worktree 子目录 `.jsonl`（无 history.jsonl）可被发现，
    //    且前缀相近的 `-wt-1-extra` 不被误匹配。
    let claude_projects = base.join("claude/projects");
    let sub_pdir = claude_projects.join(encode_claude_project_dir(Path::new(&wt1_sub_s)));
    let extra_pdir = claude_projects.join(encode_claude_project_dir(Path::new(&wt1_extra_s)));
    std::fs::create_dir_all(&sub_pdir).expect("sub pdir");
    std::fs::create_dir_all(&extra_pdir).expect("extra pdir");
    std::fs::write(
        sub_pdir.join("cl_sub_only.jsonl"),
        format!(
            "{{\"type\":\"user\",\"cwd\":\"{wt1_sub_s}\",\"message\":{{\"content\":\"Fix subdir\"}}}}\n\
             {{\"type\":\"summary\",\"summary\":\"Subdir summary title\"}}\n"
        ),
    )
    .expect("sub jsonl");
    std::fs::write(
        extra_pdir.join("cl_extra_trap.jsonl"),
        format!(
            "{{\"type\":\"user\",\"cwd\":\"{wt1_extra_s}\",\"message\":{{\"content\":\"Trap\"}}}}\n"
        ),
    )
    .expect("extra jsonl");
    let claude = discover_claude_sessions_in_scope(
        &claude_projects,
        None,
        &repo,
        std::slice::from_ref(&wt1),
        10,
    );
    assert_eq!(claude.len(), 1);
    assert_eq!(claude[0].id, "cl_sub_only");
    assert_eq!(claude[0].title.as_deref(), Some("Subdir summary title"));

    // 2. P2-10: limit == 0 严格返回空（含 OpenCode v1 回退与空 base 路径过滤）。
    let oc_v1 = base.join("opencode_v1.db");
    {
        let conn = Connection::open(&oc_v1).expect("open v1");
        conn.execute_batch(
            "CREATE TABLE session (
                id TEXT PRIMARY KEY,
                directory TEXT NOT NULL,
                title TEXT NOT NULL,
                parent_id TEXT,
                time_updated INTEGER NOT NULL,
                time_archived INTEGER
            );",
        )
        .expect("ddl");
        conn.execute(
            "INSERT INTO session VALUES ('v1_wt', ?1, 'V1 wt', NULL, 2000, NULL)",
            params![wt1_sub_s.as_str()],
        )
        .expect("insert v1");
    }
    assert!(
        crate::db::external_agents::list_opencode_sessions_in_scope(
            &oc_v1,
            &repo,
            std::slice::from_ref(&wt1),
            0,
        )
        .is_empty()
    );
    let v1_found =
        discover_opencode_sessions_in_scope(&oc_v1, &repo, &[PathBuf::new(), wt1.clone()], 10);
    assert_eq!(v1_found.len(), 1);
    assert_eq!(v1_found[0].id, "v1_wt");

    // 3. P2-12: Antigravity 支持主仓库纳入 linked worktree 会话（DB + history）。
    let agy_db = base.join("agy.db");
    {
        let conn = Connection::open(&agy_db).expect("open agy");
        conn.execute_batch(
            "CREATE TABLE conversation_summaries (
                conversation_id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                preview TEXT NOT NULL,
                last_modified_time TEXT NOT NULL,
                workspace_uris TEXT NOT NULL,
                parent_conversation_id TEXT NOT NULL
            );",
        )
        .expect("ddl");
        let uri_json =
            serde_json::to_string(&vec![format!("file://localhost{wt1_sub_s}")]).expect("json");
        conn.execute(
            "INSERT INTO conversation_summaries VALUES ('agy_wt', 'Agy wt', '', '2026-12-03 10:00:00+00:00', ?1, '')",
            params![uri_json],
        )
        .expect("agy row");
    }
    let agy_found =
        discover_agy_sessions_in_scope(&agy_db, None, &repo, std::slice::from_ref(&wt1), 10);
    assert_eq!(agy_found.len(), 1);
    assert_eq!(agy_found[0].id, "agy_wt");

    // 4. P2-10: bare 仓库不展开，磁盘已删但未 prune 的 worktree 被跳过。
    let bare = base.join("bare.git");
    std::fs::create_dir_all(&bare).expect("bare");
    git_ok(&bare, &["init", "--bare"]);
    assert!(resolve_main_linked_worktrees(&bare).is_empty());

    let git_repo = base.join("git-prunable");
    let wt_gone = git_repo.join(".worktrees/gone");
    std::fs::create_dir_all(&git_repo).expect("git_repo");
    git_ok(&git_repo, &["init", "-b", "main"]);
    git_ok(&git_repo, &["config", "user.email", "test@example.com"]);
    git_ok(&git_repo, &["config", "user.name", "Test"]);
    std::fs::write(git_repo.join("a.txt"), "1\n").expect("a");
    git_ok(&git_repo, &["add", "a.txt"]);
    git_ok(&git_repo, &["commit", "-m", "init"]);
    git_ok(
        &git_repo,
        &[
            "worktree",
            "add",
            "-b",
            "feat/gone",
            wt_gone.to_str().expect("utf8"),
        ],
    );
    assert_eq!(resolve_main_linked_worktrees(&git_repo).len(), 1);
    std::fs::remove_dir_all(&wt_gone).expect("remove gone wt");
    assert!(
        resolve_main_linked_worktrees(&git_repo).is_empty(),
        "deleted unpruned worktree must be excluded"
    );

    // 5. P2-10: 已删尾段目录通过最长存活祖先 canonicalize 仍可归属到其 worktree。
    let deleted_leaf = wt1.join("removed-sub");
    assert!(is_same_or_under_normalized_path(
        &normalize_fs_path(&deleted_leaf),
        &normalize_fs_path(&wt1)
    ));

    let _ = std::fs::remove_dir_all(&base);
}
