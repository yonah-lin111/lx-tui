use super::*;

fn lines(rows: &[&str]) -> Vec<String> {
    rows.iter().map(|row| (*row).to_string()).collect()
}

#[test]
fn identify_known_agents_with_aliases() {
    assert_eq!(identify_agent("lxc"), Some(AgentKind::Lx));
    assert_eq!(identify_agent("/usr/local/bin/lxc"), Some(AgentKind::Lx));
    assert_eq!(identify_agent("lxc.exe"), Some(AgentKind::Lx));
    assert_eq!(identify_agent("lx"), Some(AgentKind::Lx));
    assert_eq!(identify_agent("lx-tui"), Some(AgentKind::Lx));
    assert_eq!(identify_agent("/usr/local/bin/lx"), Some(AgentKind::Lx));
    assert_eq!(identify_agent("claude"), Some(AgentKind::Claude));
    assert_eq!(identify_agent("claude-code"), Some(AgentKind::Claude));
    assert_eq!(identify_agent("codex"), Some(AgentKind::Codex));
    assert_eq!(identify_agent("agy"), Some(AgentKind::Antigravity));
    assert_eq!(
        identify_agent("antigravity-cli"),
        Some(AgentKind::Antigravity)
    );
    assert_eq!(identify_agent("opencode"), Some(AgentKind::OpenCode));
    assert_eq!(identify_agent("opencode2"), Some(AgentKind::OpenCode));
    assert_eq!(identify_agent("open-code"), Some(AgentKind::OpenCode));
    assert_eq!(identify_agent("gemini"), None);
    assert_eq!(identify_agent("cursor"), None);
    assert_eq!(identify_agent("pi"), None);
    assert_eq!(identify_agent("kimi"), None);
}

#[test]
fn identify_accepts_paths_extensions_and_case() {
    assert_eq!(
        identify_agent("/usr/local/bin/Claude"),
        Some(AgentKind::Claude)
    );
    assert_eq!(
        identify_agent("C:\\Users\\herdr\\codex.cmd"),
        Some(AgentKind::Codex)
    );
    assert_eq!(
        identify_agent("/home/user/bin/opencode.js"),
        Some(AgentKind::OpenCode)
    );
    assert_eq!(identify_agent("agy.exe"), Some(AgentKind::Antigravity));
    assert_eq!(identify_agent("/opt/bin/lx"), Some(AgentKind::Lx));
}

#[test]
fn identify_rejects_shells_and_lookalikes() {
    assert_eq!(identify_agent("zsh"), None);
    assert_eq!(identify_agent("bash"), None);
    assert_eq!(identify_agent("node"), None);
    assert_eq!(identify_agent("vim"), None);
    assert_eq!(identify_agent("my-codex-helper"), None);
    assert_eq!(identify_agent("claude-code-thinking"), None);
    assert_eq!(identify_agent(""), None);
}

#[test]
fn snapshot_requires_known_process() {
    assert_eq!(
        pane_agent_snapshot("zsh", &lines(&["$ "]), None),
        None,
        "plain shell must not produce a snapshot"
    );

    let snapshot = pane_agent_snapshot("claude", &lines(&["hello"]), Some("✳ task"))
        .expect("claude is a known agent");
    assert_eq!(snapshot.kind, AgentKind::Claude);
    assert_eq!(snapshot.state, AgentState::Idle);
    assert_eq!(snapshot.title.as_deref(), Some("✳ task"));
}

#[test]
fn claude_states() {
    assert_eq!(
        arbitrate_state(AgentKind::Claude, &lines(&["❯ ", "? for shortcuts"])),
        AgentState::Idle
    );
    assert_eq!(
        arbitrate_state(
            AgentKind::Claude,
            &lines(&["✳ Simmering… (1m · esc to interrupt)"])
        ),
        AgentState::Working
    );
    assert_eq!(
        arbitrate_state(AgentKind::Claude, &lines(&["⠋ Running"])),
        AgentState::Working
    );
    assert_eq!(
        arbitrate_state(
            AgentKind::Claude,
            &lines(&["Do you want to proceed?", "❯ 1. Yes", "esc to cancel"])
        ),
        AgentState::Blocked
    );
}

#[test]
fn codex_states() {
    assert_eq!(
        arbitrate_state(AgentKind::Codex, &lines(&["› "])),
        AgentState::Idle
    );
    assert_eq!(
        arbitrate_state(
            AgentKind::Codex,
            &lines(&["• Working (10s • esc to interrupt)"])
        ),
        AgentState::Working
    );
    assert_eq!(
        arbitrate_state(
            AgentKind::Codex,
            &lines(&["press enter to confirm or esc to cancel"])
        ),
        AgentState::Blocked
    );
    assert_eq!(
        arbitrate_state(AgentKind::Codex, &lines(&["Action Required"])),
        AgentState::Blocked
    );
}

#[test]
fn antigravity_states() {
    assert_eq!(
        arbitrate_state(AgentKind::Antigravity, &lines(&["agy ready"])),
        AgentState::Idle
    );
    assert_eq!(
        arbitrate_state(AgentKind::Antigravity, &lines(&["⠋ Generating code"])),
        AgentState::Working
    );
    assert_eq!(
        arbitrate_state(
            AgentKind::Antigravity,
            &lines(&["requesting permission for: run command"])
        ),
        AgentState::Blocked
    );
}

#[test]
fn opencode_states() {
    assert_eq!(
        arbitrate_state(AgentKind::OpenCode, &lines(&["Ask anything"])),
        AgentState::Idle
    );
    assert_eq!(
        arbitrate_state(AgentKind::OpenCode, &lines(&["esc to interrupt"])),
        AgentState::Working
    );
    assert_eq!(
        arbitrate_state(AgentKind::OpenCode, &lines(&["■■■■■■ 50%"])),
        AgentState::Working
    );
    assert_eq!(
        arbitrate_state(AgentKind::OpenCode, &lines(&["△ Permission required"])),
        AgentState::Blocked
    );
}

#[test]
fn lx_states() {
    assert_eq!(
        arbitrate_state(AgentKind::Lx, &lines(&["lx", "> "])),
        AgentState::Idle,
        "欢迎页/输入等待是空闲"
    );
    for working in [
        "Working...",
        "Thinking...",
        "Running tools...",
        "Waiting for agents...",
        "Compacting context...",
        "Generating report...",
        "Searching the web: \"ratatui\"",
        "Generating recap...",
        "Reconnecting... 1/5",
        "◐ Reconnecting…",
        "Server is busy, reconnecting 2/5 (30s)",
        "◐ Server is busy, reconnect…",
        "Press esc again to stop",
        "(3s · ↓320 tok)",
    ] {
        assert_eq!(
            arbitrate_state(AgentKind::Lx, &lines(&[working])),
            AgentState::Working,
            "{working:?} 应判定为运行中"
        );
    }
    for blocked in [
        "↑↓ select · ↵ confirm · y/a/n · esc deny",
        "Sandbox escalation",
        "⇆ tab · ↑↓ select · ↵ confirm",
        "↑↓ select · ↵ submit",
        "esc again to cancel",
        "1 subagent · 1 blocked",
    ] {
        assert_eq!(
            arbitrate_state(AgentKind::Lx, &lines(&[blocked])),
            AgentState::Blocked,
            "{blocked:?} 应判定为阻塞"
        );
    }
    assert_eq!(
        arbitrate_state(AgentKind::Lx, &lines(&["esc cancel", "(•) yes", "( ) no"])),
        AgentState::Blocked,
        "ask 面板的选项标记 + esc cancel"
    );
    assert_eq!(
        arbitrate_state(AgentKind::Lx, &lines(&["/model", "↑↓ select · esc close"])),
        AgentState::Idle,
        "普通斜杠面板的 esc close 不得误判为阻塞"
    );
    assert_eq!(
        arbitrate_state(
            AgentKind::Lx,
            &lines(&["Thinking...", "1 subagent · 1 blocked"])
        ),
        AgentState::Blocked,
        "阻塞优先于运行"
    );
    assert_eq!(
        arbitrate_state(
            AgentKind::Lx,
            &lines(&["- [ ] todo item", "- [x] done item", "@src  esc cancel"])
        ),
        AgentState::Idle,
        "聊天历史中的 Markdown 复选框搭配普通面板 esc cancel 不得误判为阻塞"
    );
    for elapsed in ["Investigating detect rules (3s)", "Building index (1m 05s)"] {
        assert_eq!(
            arbitrate_state(AgentKind::Lx, &lines(&[elapsed])),
            AgentState::Working,
            "带计划步骤且首 token 尚未抵达时的纯计时行 {elapsed:?} 应判定为运行中"
        );
    }
    for non_stats in ["Summary (see docs)", "Release notes (v2)"] {
        assert_eq!(
            arbitrate_state(AgentKind::Lx, &lines(&[non_stats])),
            AgentState::Idle,
            "普通括号说明 {non_stats:?} 不得误判为运行中"
        );
    }
}

#[test]
fn blocked_wins_over_working_when_both_visible() {
    assert_eq!(
        arbitrate_state(
            AgentKind::Codex,
            &lines(&[
                "esc to interrupt",
                "press enter to confirm or esc to cancel"
            ])
        ),
        AgentState::Blocked
    );
}

/// `launch_names` 是进程识别与安装探测的唯一别名来源：每种 Agent 至少一个名字且内部不重复。
#[test]
fn launch_names_cover_every_kind_without_duplicates() {
    assert_eq!(ALL_AGENT_KINDS.len(), 5);
    for kind in ALL_AGENT_KINDS {
        let names = launch_names(kind);
        assert!(!names.is_empty(), "{kind:?} 必须有启动候选名");
        let mut unique = names.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "{kind:?} 的候选名不得重复");
        assert_eq!(identify_agent(names[0]), Some(kind));
    }
}

/// 安装探测按 `ALL_AGENT_KINDS` 顺序产出，每种只出现一次，并记录命中的候选名。
#[test]
fn installed_agents_dedupe_per_kind_and_keep_hit_name() {
    let found = installed_agents_with(|names| {
        for name in names {
            if matches!(*name, "opencode2" | "claude" | "agy") {
                return Some((
                    (*name).to_string(),
                    std::path::PathBuf::from("/bin").join(name),
                ));
            }
        }
        None
    });
    assert_eq!(
        found,
        vec![
            InstalledAgent {
                kind: AgentKind::OpenCode,
                command: "opencode2".to_string(),
            },
            InstalledAgent {
                kind: AgentKind::Claude,
                command: "claude".to_string(),
            },
            InstalledAgent {
                kind: AgentKind::Antigravity,
                command: "agy".to_string(),
            },
        ],
        "同一 AgentKind 只保留首个命中，顺序跟随 ALL_AGENT_KINDS"
    );
}

/// 一个都没装时返回空列表（弹窗据此显示空态）。
#[test]
fn installed_agents_empty_when_nothing_found() {
    assert!(installed_agents_with(|_| None).is_empty());
}

/// PATH 未命中 lx 时追加当前可执行文件兜底，并放在列表首位。
#[test]
fn builtin_lx_fallback_leads_when_path_has_no_lx() {
    let found = with_builtin_lx_cmd(
        vec![InstalledAgent {
            kind: AgentKind::Claude,
            command: "claude".to_string(),
        }],
        Some("/opt/lx-tui chat".to_string()),
    );
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].kind, AgentKind::Lx);
    assert_eq!(found[0].command, "/opt/lx-tui chat");
    assert_eq!(found[1].kind, AgentKind::Claude);
}

/// 列表中已存在 `AgentKind::Lx` 时不重复追加。
#[test]
fn builtin_lx_fallback_dedupes_existing_lx_entry() {
    let found = with_builtin_lx_cmd(
        vec![InstalledAgent {
            kind: AgentKind::Lx,
            command: "/opt/lx-tui chat".to_string(),
        }],
        Some("/other/lx-tui chat".to_string()),
    );
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].command, "/opt/lx-tui chat");
}

/// 读不到当前可执行文件时保持原列表，不伪造启动命令。
#[test]
fn builtin_lx_fallback_skips_without_exe() {
    assert!(with_builtin_lx_cmd(Vec::new(), None).is_empty());
}

/// 即使外部 PATH 存在旧 `lx` 或 `lxc`，`installed_agents_with` 也跳过 `AgentKind::Lx`，
/// 避免命中外部残留二进制；内置 `lx` 统一由 `installed_agents_with_builtin_lx` 注入。
#[test]
fn installed_agents_skips_external_lx_and_lxc_on_path() {
    let found = installed_agents_with(|names| {
        for name in names {
            if matches!(*name, "lx" | "lxc" | "claude") {
                return Some((
                    (*name).to_string(),
                    std::path::PathBuf::from("/usr/local/bin").join(name),
                ));
            }
        }
        None
    });
    assert_eq!(
        found,
        vec![InstalledAgent {
            kind: AgentKind::Claude,
            command: "claude".to_string(),
        }]
    );

    let only_lxc = installed_agents_with(|names| {
        names
            .iter()
            .find(|name| **name == "lxc")
            .map(|name| ((*name).to_string(), std::path::PathBuf::from("/bin/lxc")))
    });
    assert!(
        only_lxc.is_empty(),
        "external lxc on PATH must never be returned as installed agent"
    );
}

/// 内置 `lx` 命令始终直接指向当前宿主可执行文件的 `chat` 子命令（不探测外部 PATH 或同目录 `lxc`）。
#[test]
fn resolve_builtin_lx_command_always_uses_host_exe_chat() {
    let unique = format!(
        "lx-detect-builtin-lx-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    );
    let dir = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let lx_tui_bin = dir.join("lx-tui");
    std::fs::write(&lx_tui_bin, b"tui").expect("write lx-tui");

    // 即使同目录存在 `lxc`，也直接返回 `'<host_exe>' chat`。
    let sibling_name = if cfg!(windows) { "lxc.exe" } else { "lxc" };
    let lxc_bin = dir.join(sibling_name);
    std::fs::write(&lxc_bin, b"lxc").expect("write lxc");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&lxc_bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }

    assert_eq!(
        resolve_builtin_lx_command_with(Some(lx_tui_bin.clone())),
        Some(format!(
            "{} chat",
            crate::platform::shell_quote_path(&lx_tui_bin)
        ))
    );

    // 缺失宿主 exe 时返回 None。
    assert_eq!(resolve_builtin_lx_command_with(None), None);

    // 串联验证：即便外部 PATH 存在旧 `lxc`，组合链路仍注入宿主 `'<host_exe>' chat`。
    let external = installed_agents_with(|names| {
        names
            .iter()
            .find(|name| **name == "lxc" || **name == "claude")
            .map(|name| {
                (
                    (*name).to_string(),
                    std::path::PathBuf::from("/bin").join(name),
                )
            })
    });
    let combined = with_builtin_lx_cmd(
        external,
        resolve_builtin_lx_command_with(Some(lx_tui_bin.clone())),
    );
    assert_eq!(combined.len(), 2);
    assert_eq!(combined[0].kind, AgentKind::Lx);
    assert_eq!(
        combined[0].command,
        format!("{} chat", crate::platform::shell_quote_path(&lx_tui_bin))
    );
    assert_eq!(combined[1].kind, AgentKind::Claude);

    std::fs::remove_dir_all(&dir).expect("cleanup");
}

/// 独立 lx 窗口通过 OSC 0 标题通告的模式标签必须可稳定解析。
#[test]
fn parse_lx_mode_title_extracts_known_modes() {
    for mode in LX_MODE_LABELS {
        assert_eq!(parse_lx_mode_title(Some(mode)), Some(mode));
        let with_title = format!("{mode} · Fix auth");
        assert_eq!(parse_lx_mode_title(Some(&with_title)), Some(mode));
    }
    assert_eq!(
        parse_lx_mode_title(Some("lx-automation:lily")),
        Some("lx-automation")
    );
    assert_eq!(
        parse_lx_mode_title(Some("lx-automation:main · Daily brief")),
        Some("lx-automation")
    );
    assert_eq!(parse_lx_mode_title(None), None);
    assert_eq!(parse_lx_mode_title(Some("lx")), None);
    assert_eq!(parse_lx_mode_title(Some("zsh")), None);
}

#[test]
fn opencode_background_states() {
    // 正向：截图原场景与默认 ↓ 前缀后台计数（含单复数、组合、窄屏、尾随空行与 UTF-8 中文路径）
    for working in [
        vec![
            ".../pane-remote-termi... design.md ↓ 1 shell · 226.9K (22%) · $10.02 ctrl+p commands",
        ],
        vec!["~/proj ↓ 1 subagent"],
        vec!["~/proj ↓ 2 subagents"],
        vec!["~/proj ↓ 1 script"],
        vec!["~/proj ↓ 1 script · 1 subagent · 2 shells"],
        vec!["~/proj ↓ 1 shell"],
        vec!["~/proj ↓ 1 shell", "", "   "],
        vec!["~/工作区/中文项目 ↓ 1 shell · 12K (5%) ctrl+p commands"],
        // 正向：自定义快捷键无 ↓，但位于最底 2 个非空行且携带底栏锚点
        vec![
            "chat history line",
            "~/proj ctrl+j 1 subagent · 45K (22%) · $0.12 ctrl+p commands",
        ],
        vec!["~/proj 1 subagent · 1 shell", "ctrl+p commands"],
    ] {
        assert_eq!(
            arbitrate_state(AgentKind::OpenCode, &lines(&working)),
            AgentState::Working,
            "OpenCode 后台状态应判定为 Working: {working:?}"
        );
    }

    // 阻塞优先：权限弹窗与后台任务并存时判定为 Blocked
    assert_eq!(
        arbitrate_state(
            AgentKind::OpenCode,
            &lines(&[
                "△ Permission required",
                "~/proj ↓ 1 shell · 226.9K (22%) · $10.02 ctrl+p commands",
            ])
        ),
        AgentState::Blocked,
        "OpenCode 权限阻塞应优先于后台 shell"
    );

    // 负向防误报：聊天正文（底部 5 行之上或第 5 非空行）、0 计数、词边界、输入框文本、中文普通文本
    for idle in [
        vec![
            "I ran 1 shell and 2 subagents",
            "1 shell · finished",
            "line 3",
            "line 4",
            "line 5",
            "Ask anything",
            "> ",
            "~/proj 226.9K (22%) · $10.02 ctrl+p commands",
        ],
        vec![
            "I ran 1 shell and 2 subagents",
            "1 shell · finished",
            "Ask anything",
            "> ",
            "~/proj 226.9K (22%) · $10.02 ctrl+p commands",
        ],
        vec!["~/proj ↓ 0 shells · $0.00 ctrl+p commands"],
        vec!["~/proj 0 shells · $0.00 ctrl+p commands"],
        vec!["~/proj ↓ v1 shell · $0.00 ctrl+p commands"],
        vec!["~/proj ↓ 1.5 shells · $0.00 ctrl+p commands"],
        vec!["~/proj ↓ 1 shellscript · $0.00 ctrl+p commands"],
        vec!["~/proj ↓ phase-1 subagent · $0.00 ctrl+p commands"],
        vec![
            "Ask anything",
            "> fix 1 shell bug",
            "~/proj 226.9K (22%) · $10.02 ctrl+p commands",
        ],
        vec![
            "刚才运行了 1 shell 并完成清理",
            "Ask anything",
            "~/proj 226.9K (22%) · $10.02 ctrl+p commands",
        ],
        vec!["中文说明：1 shell 测试结束", "~/proj ctrl+p commands"],
    ] {
        assert_eq!(
            arbitrate_state(AgentKind::OpenCode, &lines(&idle)),
            AgentState::Idle,
            "OpenCode 非后台场景不应误报 Working: {idle:?}"
        );
    }
}

#[test]
fn claude_background_states() {
    // 正向：底栏任务胶囊、模式前缀、窄屏独行胶囊、ultraplan 运行态与尾随空行
    for working in [
        vec!["1 shell · ↓ to view"],
        vec!["2 shells · ↓ to view"],
        vec!["1 local agent · ↓ to view"],
        vec!["3 local agents · ↓ to view"],
        vec!["2 background tasks · ↓ to view"],
        vec!["1 background workflow · ↓ to view"],
        vec!["1 monitor · ↓ to view"],
        vec!["⏵⏵ bypass permissions on · 1 shell"],
        vec!["⏸ plan mode on · 2 local agents"],
        vec!["1 shell"],
        vec!["2 background tasks"],
        vec!["◇ 1 cloud session"],
        vec!["◇ ultraplan"],
        vec!["1 shell · ↓ to view", "", "   "],
        vec!["中文对话上下文 1 shell 说明", "❯ ", "1 shell · ↓ to view"],
    ] {
        assert_eq!(
            arbitrate_state(AgentKind::Claude, &lines(&working)),
            AgentState::Working,
            "Claude Code 后台状态应判定为 Working: {working:?}"
        );
    }

    // 阻塞优先：ultraplan 等待用户输入
    assert_eq!(
        arbitrate_state(AgentKind::Claude, &lines(&["◇ ultraplan needs your input"])),
        AgentState::Blocked
    );
    assert_eq!(
        arbitrate_state(
            AgentKind::Claude,
            &lines(&[
                "2 background tasks · ↓ to view",
                "◇ ultraplan needs your input"
            ])
        ),
        AgentState::Blocked,
        "Claude ultraplan 待输入阻塞应优先于后台任务"
    );

    // 负向防误报：ultraplan 已就绪、6+ 行之上聊天正文、0 计数、词边界、普通句子与输入草稿
    for idle in [
        vec!["◇ ultraplan ready"],
        vec![
            "1 shell · ↓ to view",
            "chat line 1",
            "chat line 2",
            "chat line 3",
            "chat line 4",
            "❯ ",
            "? for shortcuts",
        ],
        vec!["0 shells · ↓ to view"],
        vec!["0 shells"],
        vec!["ran 1 shell command"],
        vec!["v1 shell · ↓ to view"],
        vec!["1.5 shells · ↓ to view"],
        vec!["1 shellscript · ↓ to view"],
        vec!["phase-1 local agent · ↓ to view"],
        vec!["中文说明 ran 1 shell command", "? for shortcuts"],
        vec!["❯ fix 1 shell bug", "? for shortcuts"],
    ] {
        assert_eq!(
            arbitrate_state(AgentKind::Claude, &lines(&idle)),
            AgentState::Idle,
            "Claude Code 非后台场景不应误报 Working: {idle:?}"
        );
    }
}

#[test]
fn codex_background_states() {
    // 正向：后台终端底栏、轮询等待与尾随空行
    for working in [
        vec!["1 background terminal running · /ps to view · /stop to close"],
        vec!["3 background terminals running · /ps to view · /stop to close"],
        vec!["Waiting for background terminal"],
        vec![
            "1 background terminal running · /ps to view · /stop to close",
            "",
            "  ",
        ],
    ] {
        assert_eq!(
            arbitrate_state(AgentKind::Codex, &lines(&working)),
            AgentState::Working,
            "Codex 后台终端状态应判定为 Working: {working:?}"
        );
    }

    // 阻塞优先：子 agent 待审批且高于后台终端运行态
    assert_eq!(
        arbitrate_state(
            AgentKind::Codex,
            &lines(&[
                "! Approval needed in Robie [explorer]",
                "/subagents to review requests",
            ])
        ),
        AgentState::Blocked
    );
    assert_eq!(
        arbitrate_state(
            AgentKind::Codex,
            &lines(&[
                "1 background terminal running · /ps to view · /stop to close",
                "! Approval needed in Robie [explorer]",
                "/subagents to review requests",
            ])
        ),
        AgentState::Blocked,
        "Codex 子 agent 审批阻塞应优先于后台终端"
    );

    // 负向防误报：0 计数、词边界、6+ 行之上旧输出与空闲提示符
    for idle in [
        vec!["0 background terminals running"],
        vec!["0 background terminals running · /ps to view · /stop to close"],
        vec!["v1 background terminal running · /ps to view · /stop to close"],
        vec!["1.5 background terminals running · /ps to view · /stop to close"],
        vec![
            "1 background terminal running · /ps to view · /stop to close",
            "Waiting for background terminal",
            "chat line 1",
            "chat line 2",
            "chat line 3",
            "chat line 4",
            "chat line 5",
            "› ",
        ],
    ] {
        assert_eq!(
            arbitrate_state(AgentKind::Codex, &lines(&idle)),
            AgentState::Idle,
            "Codex 非后台场景不应误报 Working: {idle:?}"
        );
    }
}

#[test]
fn lx_background_and_blocked_states() {
    // 正向：独立 lx 底栏后台进程与子 agent 计数（含窄屏独行与尾随空行）
    for working in [
        vec!["deepseek-v4.1-flash · high · 720k(72%) · 1 process"],
        vec!["M · 500(50%) · 2 processes · 1 subagent"],
        vec!["M · 2 subagents"],
        vec!["1 process"],
        vec!["M · 2 subagents", "", "  "],
    ] {
        assert_eq!(
            arbitrate_state(AgentKind::Lx, &lines(&working)),
            AgentState::Working,
            "独立 lx 后台状态应判定为 Working: {working:?}"
        );
    }

    // 阻塞与优先级：单独 blocked（无 subagent 字样）以及与 process/subagent 并列
    for blocked in [
        vec!["M · 500(50%) · 1 blocked"],
        vec!["1 blocked"],
        vec!["M · 1 process · 1 subagent · 1 blocked"],
        vec!["M · 500(50%) · 2 processes", "M · 1 blocked"],
    ] {
        assert_eq!(
            arbitrate_state(AgentKind::Lx, &lines(&blocked)),
            AgentState::Blocked,
            "独立 lx 阻塞指标应判定为 Blocked: {blocked:?}"
        );
    }

    // 负向防误报：6+ 行之上聊天正文、0 计数、词边界与无锚点输入文本
    for idle in [
        vec![
            "this subagent is blocked",
            "1 process completed",
            "chat line 1",
            "chat line 2",
            "chat line 3",
            "chat line 4",
            "chat line 5",
            "M · 500(50%)",
        ],
        vec!["this subagent is blocked on IO", "M · 500(50%)"],
        vec!["M · 0 processes"],
        vec!["M · 0 subagents"],
        vec!["M · 0 blocked"],
        vec!["M · v1 process"],
        vec!["M · 1.5 processes"],
        vec!["M · phase-1 subagent"],
        vec!["> fix 1 process bug", "M · 500(50%)"],
    ] {
        assert_eq!(
            arbitrate_state(AgentKind::Lx, &lines(&idle)),
            AgentState::Idle,
            "独立 lx 非后台/非阻塞场景不应误报: {idle:?}"
        );
    }
}

#[test]
fn antigravity_background_states() {
    // 正向：底栏 task(s) / subagent(s)、输入框下方活跃子 agent 行与尾随空行
    for working in [
        vec!["accept-edits · Gemini 3.8 Flash · high · 1 task"],
        vec!["accept-edits · Gemini 3.8 Flash · high · 2 tasks"],
        vec![
            "-- INSERT -- ? for shortcuts   accept-edits · Gemini 3.8 Flash · high · 1 subagent(s)",
        ],
        vec!["  ● Agent(self: Command Runner)  Sleep command · 10s"],
        vec!["● Agent(DeepCoder)  Generating · 12m31s"],
        vec!["accept-edits · Gemini 3.8 Flash · high · 1 task", "", "  "],
    ] {
        assert_eq!(
            arbitrate_state(AgentKind::Antigravity, &lines(&working)),
            AgentState::Working,
            "Antigravity 后台状态应判定为 Working: {working:?}"
        );
    }

    // 阻塞优先：权限审批与后台任务并存
    assert_eq!(
        arbitrate_state(
            AgentKind::Antigravity,
            &lines(&[
                "requesting permission for: run command",
                "accept-edits · Gemini 3.8 Flash · high · 1 task",
            ])
        ),
        AgentState::Blocked
    );

    // 负向防误报：6+ 行之上旧记录、非合法耗时后缀、0 计数与词边界
    for idle in [
        vec![
            "● Agent(DeepCoder)  Generating · 12m31s",
            "chat line 1",
            "chat line 2",
            "chat line 3",
            "chat line 4",
            "chat line 5",
            "agy ready",
        ],
        vec!["● Agent(self) Done · summary"],
        vec!["accept-edits · 0 tasks"],
        vec!["accept-edits · 0 subagent(s)"],
        vec!["accept-edits · v1 task"],
        vec!["accept-edits · 1.5 tasks"],
        vec!["accept-edits · 1 tasklist"],
    ] {
        assert_eq!(
            arbitrate_state(AgentKind::Antigravity, &lines(&idle)),
            AgentState::Idle,
            "Antigravity 非后台场景不应误报 Working: {idle:?}"
        );
    }
}

#[test]
fn footer_lines_windows_skip_blank_lines_from_bottom() {
    let raw = lines(&[
        "line 1", "line 2", "", "line 3", "   ", "line 4", "line 5", "\t", "line 6", "", "   ",
    ]);
    let tail = Tail::new(&raw);

    let bottom5: Vec<&str> = tail.footer_lines(FOOTER_NON_EMPTY_LINES).collect();
    assert_eq!(
        bottom5,
        vec!["line 6", "line 5", "line 4", "line 3", "line 2"]
    );

    let strict2: Vec<&str> = tail.footer_lines(OPENCODE_STRICT_FOOTER_LINES).collect();
    assert_eq!(strict2, vec!["line 6", "line 5"]);
}

#[test]
fn positive_count_phrase_primitives_enforce_boundaries_and_utf8() {
    // starts_with_positive_count_phrase
    assert_eq!(
        starts_with_positive_count_phrase("1 shell", OPENCODE_LIVE_UNITS),
        Some("1 shell".len())
    );
    assert_eq!(
        starts_with_positive_count_phrase("12\t local agents · ↓ to view", CLAUDE_BG_UNITS),
        Some("12\t local agents".len())
    );
    assert_eq!(
        starts_with_positive_count_phrase("1 subagent(s)", ANTIGRAVITY_BG_UNITS),
        Some("1 subagent".len())
    );
    assert_eq!(
        starts_with_positive_count_phrase("1 shell中文", OPENCODE_LIVE_UNITS),
        Some("1 shell".len())
    );
    for invalid in [
        "",
        "0 shells",
        "01 shell",
        "1",
        "1 ",
        "1shell",
        "1 shellscript",
        "1 shell_v2",
    ] {
        assert_eq!(
            starts_with_positive_count_phrase(invalid, OPENCODE_LIVE_UNITS),
            None,
            "{invalid:?} 不应匹配前缀正整数短语"
        );
    }

    // contains_positive_count_phrase
    assert!(contains_positive_count_phrase(
        "1 background terminal running",
        CODEX_BG_TERMINAL_PHRASES
    ));
    assert!(contains_positive_count_phrase(
        "~/工作区 ↓1 shell · $0.10",
        OPENCODE_LIVE_UNITS
    ));
    assert!(contains_positive_count_phrase(
        "[2 shells]",
        OPENCODE_LIVE_UNITS
    ));
    for invalid in [
        "~/proj v1 shell",
        "~/proj 1.5 shells",
        "phase-1 subagent",
        "task_1 shell",
        "0 shells",
        "中文 1 shellscript",
    ] {
        assert!(
            !contains_positive_count_phrase(invalid, OPENCODE_LIVE_UNITS),
            "{invalid:?} 不应误匹配正整数短语"
        );
    }

    // contains_prefixed_positive_count
    assert!(contains_prefixed_positive_count(
        "~/工作区 ↓ 1 shell · $1.00",
        '↓',
        OPENCODE_LIVE_UNITS
    ));
    assert!(contains_prefixed_positive_count(
        "m · high · 500(50%) · 1 process",
        '·',
        LX_ACTIVITY_UNITS
    ));
    assert!(!contains_prefixed_positive_count(
        "m · 0 processes · v1 subagent · 1.5 processes",
        '·',
        LX_ACTIVITY_UNITS
    ));

    // is_exact_positive_count_phrase
    assert!(is_exact_positive_count_phrase(
        "2 background tasks",
        CLAUDE_BG_UNITS
    ));
    assert!(!is_exact_positive_count_phrase(
        "ran 1 shell command",
        CLAUDE_BG_UNITS
    ));
    assert!(!is_exact_positive_count_phrase(
        "1 subagent(s)",
        ANTIGRAVITY_BG_UNITS
    ));
}

#[test]
fn opencode_footer_anchor_and_antigravity_duration_helpers() {
    assert!(is_opencode_footer_anchor("~/proj ctrl+p commands"));
    assert!(is_opencode_footer_anchor("~/proj 1 subagent · 1 shell"));
    assert!(is_opencode_footer_anchor("~/proj 1 shell · 45k (22%)"));
    assert!(is_opencode_footer_anchor("~/proj 1 shell · $0.12"));
    assert!(!is_opencode_footer_anchor("中文说明：1 shell 测试结束"));
    assert!(!is_opencode_footer_anchor("ran 1 shell command"));

    for dur in ["10s", "7m2s", "12m31s", "1h2m", "1h02m03s"] {
        assert!(
            is_compact_duration_token(dur),
            "{dur:?} 应判定为合法紧凑耗时"
        );
    }
    for bad in ["", "summary", "10", "s", "1s2m", "1s2s", "10ms", "10秒"] {
        assert!(
            !is_compact_duration_token(bad),
            "{bad:?} 不应判定为合法紧凑耗时"
        );
    }

    assert!(is_antigravity_active_subagent_row(
        "● agent(self: command runner)  sleep command · 10s"
    ));
    assert!(is_antigravity_active_subagent_row(
        "● agent(deepcoder)  generating · 12m31s"
    ));
    assert!(!is_antigravity_active_subagent_row(
        "● agent(self) done · summary"
    ));
    assert!(!is_antigravity_active_subagent_row(
        "agent(self) generating · 10s"
    ));
}
