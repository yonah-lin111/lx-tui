use super::*;
use crate::app::state::WorkspaceGit;

#[test]
fn skill_roots_tracks_git_refresh_and_multiple_workspaces() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo/.worktrees/wt"));
    state.workspaces[0].git = None;
    assert_eq!(
        skill_roots(&state),
        vec![Some(PathBuf::from("/repo/.worktrees/wt"))]
    );

    // 模拟 GitRefreshed 将 worktree 归位到主仓库根：skill_roots 必须变化以触发重扫。
    state.workspaces[0].git = Some(WorkspaceGit {
        repo_root: PathBuf::from("/repo"),
        checkout_path: PathBuf::from("/repo/.worktrees/wt"),
        branch: Some("feat".into()),
        main_branch: Some("dev".into()),
        is_linked: true,
    });
    assert_eq!(skill_roots(&state), vec![Some(PathBuf::from("/repo"))]);

    // 再打开第二个不同仓库的工作区（即使 prompt 钉在第一个工作区）：两个根都必须被收集。
    state.prompt_pinned = Some(0);
    let mut other = AppState::demo().workspaces.remove(0);
    other.cwd = Some(PathBuf::from("/other-repo"));
    other.git = None;
    state.workspaces.push(other);
    assert_eq!(
        skill_roots(&state),
        vec![
            Some(PathBuf::from("/repo")),
            Some(PathBuf::from("/other-repo"))
        ]
    );
}

#[test]
fn update_mcp_status_computes_live_ready_and_error_counts_and_clears_removed_errors() {
    let mut state = AppState::demo();
    let root = PathBuf::from("/repo");
    state.mcp_inventory.insert(
        root.clone(),
        StartupCount {
            total: 3,
            ready: 0,
            errors: 0,
            loading: true,
        },
    );
    let mut statuses = BTreeMap::new();
    statuses.insert(
        (root.clone(), "alpha".to_string()),
        McpStatusView {
            project: root.clone(),
            server: "alpha".to_string(),
            status: "ready".to_string(),
            error: None,
        },
    );
    update_mcp_status(&mut state, &root, &statuses);
    let count = state.mcp_inventory[&root];
    assert_eq!(count.ready, 1);
    assert_eq!(count.errors, 0);
    assert!(count.loading, "其余两个服务尚未结算时 loading 仍为 true");

    statuses.insert(
        (root.clone(), "beta".to_string()),
        McpStatusView {
            project: root.clone(),
            server: "beta".to_string(),
            status: "failed".to_string(),
            error: Some("boom".to_string()),
        },
    );
    statuses.insert(
        (root.clone(), "gamma".to_string()),
        McpStatusView {
            project: root.clone(),
            server: "gamma".to_string(),
            status: "ready".to_string(),
            error: None,
        },
    );
    update_mcp_status(&mut state, &root, &statuses);
    let count = state.mcp_inventory[&root];
    assert_eq!(count.ready, 2);
    assert_eq!(count.errors, 1);
    assert!(!count.loading, "3/3 已结算后 loading 结束");

    // 模拟用户在设置页禁用失败的 beta：剔除状态并更新 total=2 后，错误计数应立即归零。
    statuses.remove(&(root.clone(), "beta".to_string()));
    state.mcp_inventory.entry(root.clone()).or_default().total = 2;
    update_mcp_status(&mut state, &root, &statuses);
    let count = state.mcp_inventory[&root];
    assert_eq!(count.total, 2);
    assert_eq!(count.ready, 2);
    assert_eq!(count.errors, 0);
    assert!(!count.loading);
}

#[test]
fn refresh_agents_md_updates_count_when_workspace_becomes_trusted() {
    let dir = std::env::temp_dir().join(format!(
        "lx-inventory-agents-md-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    std::fs::write(dir.join("AGENTS.md"), "# Project rules\n").expect("write AGENTS.md");
    let db_path = dir.join("lx.db");
    let database = crate::db::Database::open(&db_path).expect("open db");
    let mut persistence = Persistence::with_database(database);

    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(dir.clone());
    state.workspaces[0].git = None;

    refresh_agents_md(&mut state, &persistence);
    let untrusted_count = state.agents_md_inventory[&Some(dir.clone())];

    state.effects.push(crate::app::effects::Effect::GrantTrust {
        path: dir.clone(),
        name: "repo".to_string(),
    });
    assert!(persistence.pump(&mut state));
    refresh_agents_md(&mut state, &persistence);
    let trusted_count = state.agents_md_inventory[&Some(dir.clone())];
    assert_eq!(
        trusted_count,
        untrusted_count + 1,
        "授予信任后项目级非空 AGENTS.md 应计入"
    );
    let sources = &state.agents_md_sources[&Some(dir.clone())];
    assert!(
        sources.len() >= trusted_count,
        "agents_md_sources 至少包含生效项及可选空全局文件: {sources:?}"
    );
    assert!(
        sources
            .iter()
            .any(|entry| entry.is_global && entry.path.ends_with("AGENTS.md")),
        "global AGENTS.md path must always be recorded for modal reveal: {sources:?}"
    );
    assert!(
        sources
            .iter()
            .any(|entry| !entry.is_global && !entry.is_empty && entry.path.ends_with("AGENTS.md")),
        "trusted project AGENTS.md path must be recorded: {sources:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn refresh_agents_md_isolates_linked_worktree_and_subdirectory_counts() {
    let base = std::env::temp_dir().join(format!(
        "lx-inventory-agents-worktree-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let repo_root = base.join("repo");
    let pkg_dir = repo_root.join("packages").join("pkg-a");
    let worktree_dir = base.join("wt-1");
    std::fs::create_dir_all(&pkg_dir).expect("pkg dir");
    std::fs::create_dir_all(&worktree_dir).expect("wt dir");
    std::fs::create_dir_all(repo_root.join(".git")).expect("repo .git");
    // linked worktree 的 .git 是文件，指示 collect_search_dirs 在 worktree 根止步。
    std::fs::write(
        worktree_dir.join(".git"),
        "gitdir: ../repo/.git/worktrees/wt-1\n",
    )
    .expect("wt .git");

    std::fs::write(repo_root.join("AGENTS.md"), "# Root rules\n").expect("root AGENTS.md");
    std::fs::write(pkg_dir.join("AGENTS.md"), "# Package rules\n").expect("pkg AGENTS.md");
    // worktree_dir 不写 AGENTS.md，验证它不会误把主 checkout 的 AGENTS.md 算进来。

    let db_path = base.join("lx.db");
    let database = crate::db::Database::open(&db_path).expect("open db");
    let mut persistence = Persistence::with_database(database);

    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(repo_root.clone());
    state.workspaces[0].git = Some(WorkspaceGit {
        repo_root: repo_root.clone(),
        checkout_path: repo_root.clone(),
        branch: Some("dev".into()),
        main_branch: Some("dev".into()),
        is_linked: false,
    });

    let mut sub_ws = AppState::demo().workspaces.remove(0);
    sub_ws.cwd = Some(pkg_dir.clone());
    sub_ws.git = Some(WorkspaceGit {
        repo_root: repo_root.clone(),
        checkout_path: repo_root.clone(),
        branch: Some("dev".into()),
        main_branch: Some("dev".into()),
        is_linked: false,
    });
    state.workspaces.push(sub_ws);

    let mut wt_ws = AppState::demo().workspaces.remove(0);
    wt_ws.cwd = Some(worktree_dir.clone());
    wt_ws.git = Some(WorkspaceGit {
        repo_root: repo_root.clone(),
        checkout_path: worktree_dir.clone(),
        branch: Some("feat".into()),
        main_branch: Some("dev".into()),
        is_linked: true,
    });
    state.workspaces.push(wt_ws);

    // 信任主仓库根：同仓库子目录与 linked worktree 均应视为已信任。
    state.effects.push(crate::app::effects::Effect::GrantTrust {
        path: repo_root.clone(),
        name: "repo".to_string(),
    });
    let _ = persistence.pump(&mut state);

    refresh_agents_md(&mut state, &persistence);
    assert!(state.sync_lx_inventory());

    let root_count = state.agents_md_inventory[&Some(repo_root.clone())];
    let pkg_count = state.agents_md_inventory[&Some(pkg_dir.clone())];
    let wt_count = state.agents_md_inventory[&Some(worktree_dir.clone())];

    assert_eq!(
        pkg_count,
        root_count + 1,
        "子目录工作区应累计 repo_root + pkg_dir 两层 AGENTS.md"
    );
    assert_eq!(
        wt_count + 1,
        root_count,
        "linked worktree 无自身 AGENTS.md 时不应误计主 checkout 的 AGENTS.md"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn drain_mcp_events_updates_open_mcp_panel_and_suppresses_toast_on_disabled_pane() {
    use crate::app::state::{
        Direction, McpCatalogEntry, McpRuntimeState, McpServerState, SlashCommand, SlashPanel,
    };

    let mut state = AppState::demo_lx();
    let root = PathBuf::from("/repo");
    state.workspaces[0].cwd = Some(root.clone());
    state.workspaces[0].git = None;
    state.mcp_catalog.insert(
        root.clone(),
        vec![
            McpCatalogEntry {
                name: "alpha".into(),
                summary: "stdio: alpha".into(),
                config_enabled: true,
                runtime: McpRuntimeState::Connecting,
                scope: crate::config::mcp::McpScope::User,
                config_path: PathBuf::from("/tmp/mcp.json"),
            },
            McpCatalogEntry {
                name: "beta".into(),
                summary: "stdio: beta".into(),
                config_enabled: true,
                runtime: McpRuntimeState::Connecting,
                scope: crate::config::mcp::McpScope::Project,
                config_path: PathBuf::from("/tmp/project-mcp.json"),
            },
        ],
    );

    let pane1 = state.active_tab().layout.focus();
    let pane2 = state
        .active_tab_mut()
        .split_pane(pane1, Direction::Horizontal)
        .expect("split pane");

    // Disable "beta" in pane1, keep it enabled in pane2; open `/mcp` panel in pane1.
    state
        .pane_mut_anywhere(pane1)
        .expect("pane1")
        .lx
        .set_mcp_server_disabled("beta", true);
    assert!(update::apply_slash_command(
        &mut state,
        pane1,
        SlashCommand::Mcp
    ));

    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let _ = sender.send(McpEvent::Status {
        project: root.clone(),
        server: "alpha".into(),
        status: ServerStatus::Ready { tools: 5 },
    });
    let _ = sender.send(McpEvent::Status {
        project: root,
        server: "beta".into(),
        status: ServerStatus::Failed {
            error: "timeout".into(),
        },
    });

    let mut statuses = BTreeMap::new();
    let mut toasted = HashSet::new();
    assert!(drain_mcp_events(
        &mut receiver,
        &mut state,
        None,
        &mut statuses,
        &mut toasted
    ));

    // Open `/mcp` panel in pane1 updates "alpha" to Connected { tools: 5 } and keeps "beta" DisabledInPane.
    let p1 = &state.pane_anywhere(pane1).expect("pane1").lx;
    let Some(SlashPanel::Mcp(panel)) = &p1.slash else {
        panic!("mcp panel open");
    };
    assert_eq!(
        panel.entries[0].state,
        McpServerState::Connected { tools: 5 }
    );
    assert_eq!(panel.entries[1].state, McpServerState::DisabledInPane);

    // Failure toast for "beta" is suppressed on pane1 (where "beta" is disabled) and shown on pane2.
    assert!(p1.toast.is_none(), "disabled pane must not receive toast");
    assert!(
        state
            .pane_anywhere(pane2)
            .expect("pane2")
            .lx
            .toast
            .is_some(),
        "enabled pane receives failure toast"
    );

    // Clearing toast on pane2, emitting Starting -> Failed with the same error re-triggers toast (P2-2).
    state.pane_mut_anywhere(pane2).expect("pane2").lx.toast = None;
    let _ = sender.send(McpEvent::Status {
        project: PathBuf::from("/repo"),
        server: "beta".into(),
        status: ServerStatus::Starting,
    });
    let _ = sender.send(McpEvent::Status {
        project: PathBuf::from("/repo"),
        server: "beta".into(),
        status: ServerStatus::Failed {
            error: "timeout".into(),
        },
    });
    assert!(drain_mcp_events(
        &mut receiver,
        &mut state,
        None,
        &mut statuses,
        &mut toasted
    ));
    assert!(
        state
            .pane_anywhere(pane2)
            .expect("pane2")
            .lx
            .toast
            .is_some(),
        "retrying a failed server must re-arm failure toast for the same error"
    );
}

#[test]
fn refresh_subagent_mentions_syncs_user_and_trusted_project_roles_to_panes() {
    let dir = std::env::temp_dir().join(format!(
        "lx-inventory-subagent-mentions-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let project_agents_dir = dir.join(".lx").join("agents");
    std::fs::create_dir_all(&project_agents_dir).expect("create .lx/agents");
    std::fs::write(
        project_agents_dir.join("sec_auditor.json"),
        r#"{"name":"sec_auditor","baseRole":"explorer","description":"Project security auditor","systemPrompt":"Audit security."}"#,
    )
    .expect("write sec_auditor.json");

    let db_path = dir.join("lx.db");
    let database = crate::db::Database::open(&db_path).expect("open db");
    let mut persistence = Persistence::with_database(database);

    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(dir.clone());
    state.workspaces[0].git = None;
    state
        .subagents_config
        .roles
        .push(crate::config::subagents::CustomRoleConfig {
            name: "user_auditor".into(),
            base_role: crate::config::subagents::BaseRole::Explorer,
            description: "User global auditor".into(),
            system_prompt: String::new(),
            model: None,
            lock_model: false,
            nickname_candidates: Vec::new(),
            capabilities: crate::config::subagents::RoleCapabilities::default(),
            is_project_scoped: false,
        });

    // 未授信时仅同步内置角色 + 用户全局自定义角色，不包含项目级 reviewer。
    refresh_subagent_mentions(&mut state, &persistence);
    let untrusted_roles: Vec<String> = state
        .active_pane()
        .expect("pane")
        .lx
        .mention_subagent_roles()
        .into_iter()
        .map(|r| r.name)
        .collect();
    assert!(untrusted_roles.contains(&"user_auditor".to_string()));
    assert!(!untrusted_roles.contains(&"sec_auditor".to_string()));

    // 授予工作区信任后，项目级角色 sec_auditor 一并同步进窗格 `@` 提及候选。
    state.effects.push(crate::app::effects::Effect::GrantTrust {
        path: dir.clone(),
        name: "repo".to_string(),
    });
    assert!(persistence.pump(&mut state));
    refresh_subagent_mentions(&mut state, &persistence);
    let trusted_roles = state
        .active_pane()
        .expect("pane")
        .lx
        .mention_subagent_roles();
    assert!(
        trusted_roles
            .iter()
            .any(|r| r.name == "sec_auditor" && r.is_project_scoped),
        "授信后应包含项目级自定义角色 sec_auditor: {trusted_roles:?}"
    );
    assert!(
        trusted_roles
            .iter()
            .any(|r| r.name == "user_auditor" && !r.is_project_scoped),
        "应保留用户级自定义角色 user_auditor: {trusted_roles:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn drain_settings_events_applies_openclaw_changed() {
    use crate::config::openclaw::OpenClawSettings;

    let mut state = AppState::demo_lx();
    let persistence = Persistence::without_database();
    let mut config = Config::default();
    let mut commands_reload = false;
    let mut skills_reload = false;
    let mut mcp_statuses = BTreeMap::new();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

    let updated = OpenClawSettings {
        enabled: true,
        gateway_url: "ws://127.0.0.1:19999".to_string(),
        auth_token: "tok-updated".to_string(),
        default_agent: "lily".to_string(),
        desktop_notifications: false,
        in_app_alerts: true,
        background_connect: true,
        ..OpenClawSettings::default()
    }
    .normalize();
    tx.send(SettingsEvent::OpenClawChanged(Box::new(updated.clone())))
        .expect("send OpenClawChanged");

    assert!(drain_settings_events(
        &mut rx,
        &mut state,
        &persistence,
        &mut config,
        &mut commands_reload,
        &mut skills_reload,
        &mut false,
        &mut mcp_statuses,
        None,
    ));
    assert_eq!(state.openclaw_config, updated);

    let mut next_prompts = crate::config::web::AiWebPromptsConfig::default();
    next_prompts.deepseek.enabled = false;
    next_prompts.deepseek.prompt = "Keep concise.".into();
    next_prompts.grok.prompt = "Use timeline.".into();
    tx.send(SettingsEvent::AiWebPromptsChanged(Box::new(
        next_prompts.clone(),
    )))
    .expect("send AiWebPromptsChanged");

    assert!(drain_settings_events(
        &mut rx,
        &mut state,
        &persistence,
        &mut config,
        &mut commands_reload,
        &mut skills_reload,
        &mut false,
        &mut mcp_statuses,
        None,
    ));
    assert_eq!(state.ai_web_prompts, next_prompts);

    let next_remote = crate::config::remote::RemoteSettings {
        hosts: vec![crate::config::remote::RemoteHostConfig {
            id: "remote-1".into(),
            name: String::new(),
            os: None,
            ip: "192.168.1.20".into(),
            username: "ubuntu".into(),
            password: "pw".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };
    tx.send(SettingsEvent::RemoteChanged(Box::new(next_remote.clone())))
        .expect("send RemoteChanged");
    assert!(drain_settings_events(
        &mut rx,
        &mut state,
        &persistence,
        &mut config,
        &mut commands_reload,
        &mut skills_reload,
        &mut false,
        &mut mcp_statuses,
        None,
    ));
    assert_eq!(state.remote_config, next_remote);
}

#[tokio::test]
async fn sync_docs_mentions_runs_skills_preload_asynchronously_and_applies_result() {
    let dir = std::env::temp_dir().join(format!(
        "lx-inventory-docs-skills-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let persistence = Persistence::without_database();
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(dir.clone());
    state.workspaces[0].git = None;

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    sync_docs_mentions(&mut state, &persistence, Some(&tx));

    let event = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
        .await
        .expect("timed out waiting for SkillsLoaded")
        .expect("channel closed before SkillsLoaded");
    match event {
        AppEvent::SkillsLoaded {
            root,
            total,
            errors,
            entries,
        } => {
            assert_eq!(root, Some(dir.clone()));
            let custom = vec![crate::skills::SkillEntry {
                name: "docs-skill".into(),
                description: "Helper skill".into(),
                path: dir.join("SKILL.md"),
                scope: crate::skills::SkillScope::User,
                source: crate::skills::SkillSource::Lx,
                enabled: true,
                shadowed_by: None,
            }];
            apply_skills_loaded(&mut state, root, total, errors, &custom);
            let skills = state.docs.mention_filtered_skills();
            assert_eq!(skills.len(), 1);
            assert_eq!(skills[0].name, "docs-skill");
            let _ = entries;
        }
        other => panic!("expected SkillsLoaded, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sync_mcp_catalog_for_root_populates_scope_and_config_path() {
    use crate::config::mcp::{EffectiveServer, McpScope, McpServerConfig, McpTransportConfig};

    let mut state = AppState::demo();
    let root = PathBuf::from("/tmp/lx-mcp-catalog-root");
    let effective = vec![
        EffectiveServer {
            name: "user_srv".into(),
            scope: McpScope::User,
            config: McpServerConfig {
                enabled: true,
                transport: McpTransportConfig::Stdio {
                    command: "npx".into(),
                    args: vec!["user-srv".into()],
                    cwd: None,
                    env: Default::default(),
                    env_vars: Vec::new(),
                },
                startup_timeout_sec: None,
                tool_timeout_sec: None,
                enabled_tools: None,
                disabled_tools: Vec::new(),
                always_load: false,
            },
            shadowed_user: false,
        },
        EffectiveServer {
            name: "proj_srv".into(),
            scope: McpScope::Project,
            config: McpServerConfig {
                enabled: true,
                transport: McpTransportConfig::Http {
                    url: "https://example.com/mcp".into(),
                    auth: Default::default(),
                    bearer_token: None,
                    bearer_token_env_var: None,
                    http_headers: Default::default(),
                    env_http_headers: Default::default(),
                    scopes: Vec::new(),
                    client_id: None,
                    client_secret: None,
                },
                startup_timeout_sec: None,
                tool_timeout_sec: None,
                enabled_tools: None,
                disabled_tools: Vec::new(),
                always_load: false,
            },
            shadowed_user: false,
        },
    ];
    sync_mcp_catalog_for_root(&mut state, &root, &effective, &BTreeMap::new());
    let entries = &state.mcp_catalog[&root];
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].scope, McpScope::User);
    assert_eq!(
        entries[0].config_path,
        crate::config::mcp::user_mcp_path().unwrap_or_default()
    );
    assert_eq!(entries[1].scope, McpScope::Project);
    assert_eq!(
        entries[1].config_path,
        crate::config::mcp::project_mcp_path(&root).unwrap_or_default()
    );
}
