use super::*;

fn facts() -> EnvironmentFacts {
    EnvironmentFacts {
        os: "macOS".into(),
        arch: "aarch64".into(),
        shell: "/bin/zsh".into(),
        terminal: Some("xterm-256color".into()),
        tmux: false,
        screen: false,
        date: "2026-10-24".into(),
        time: "10:42".into(),
        timezone: Some("UTC+08:00".into()),
        network: Some(true),
    }
}

/// agent 名字是 `AGENT_NAME` 这一个来源，提示首行必须与它逐字一致。
///
/// 身份名不可变、不可配置：这里把它和提示正文锁在一起，防止改名时只改一半
/// （提示说 A、日志/缓存按 B 区分）。
#[test]
fn agent_name_is_wired_into_the_prompt() {
    assert_eq!(AGENT_NAME, "lx");
    assert_eq!(PROMPT_VERSION, "lx-35");
    assert!(
        LX_SYSTEM_PROMPT.starts_with(&format!("You are {AGENT_NAME},")),
        "提示首行必须由 AGENT_NAME 生成：{:.60}",
        LX_SYSTEM_PROMPT
    );
    // design §9 字节预算护栏：固定系统提示 <= 12 KiB，含环境快照 <= 16 KiB，
    // 且拆段首段（顶层 system）<= 2,000 UTF-16 码元。
    assert!(
        LX_SYSTEM_PROMPT.len() <= 12 * 1024,
        "LX_SYSTEM_PROMPT 超出 12 KiB 固定预算：{} bytes",
        LX_SYSTEM_PROMPT.len()
    );
    let env = EnvironmentSnapshot::render(&facts(), None, None, &[]);
    let with_env = system_prompt_with(Some(env.text.as_str()));
    assert!(
        with_env.len() <= 16 * 1024,
        "含环境快照的系统提示超出 16 KiB 预算：{} bytes",
        with_env.len()
    );
    let parts = crate::chat::transport::SystemPromptParts::split(&with_env);
    let head_utf16 = parts.head.encode_utf16().count();
    assert!(
        head_utf16 <= 2_000,
        "顶层 system 首段超出 2000 UTF-16 码元上限：{head_utf16}"
    );
}

/// 子 agent 一节必须承诺真实存在的三个工具，且不引入与「自由活动」冲突的条款。
#[test]
fn prompt_documents_subagents_without_codex_conflicts() {
    for needle in [
        "# Subagents",
        "`spawn_agent`",
        "`close_agent`",
        "`explorer`",
        "`executor`",
        "At most 4 subagents",
        "`agent_path`",
        "`fork_turns`",
        "`trigger_turn: false`",
        "Subagents inherit the session sandbox",
        "<background-result kind=\"subagent\">",
    ] {
        assert!(
            LX_SYSTEM_PROMPT.contains(needle),
            "提示缺少子 agent 规则 `{needle}`"
        );
    }
    assert!(
        !LX_SYSTEM_PROMPT.contains("`wait_agent`"),
        "系统提示不应再向模型暴露 wait_agent"
    );
    for forbidden in [
        "wait for them before yielding",
        "only role becomes to coordinate",
    ] {
        assert!(
            !LX_SYSTEM_PROMPT.contains(forbidden),
            "不得引入冲突条款 `{forbidden}`"
        );
    }
    for name in crate::chat::tools::SUBAGENT_TOOL_NAMES {
        assert!(LX_SYSTEM_PROMPT.contains(name), "工具清单必须含 {name}");
    }
}

/// 提示只包含 lx 自己的身份与真实可用工具；不得出现第三方品牌或整份系统指令。
#[test]
fn prompt_is_lx_specific_and_tool_scoped() {
    assert!(LX_SYSTEM_PROMPT.contains("You are lx"));
    for tool in crate::chat::tools::TOOL_NAMES {
        assert!(LX_SYSTEM_PROMPT.contains(tool), "提示必须提到工具 {tool}");
    }
    assert!(LX_SYSTEM_PROMPT.contains("workspace root"));
    assert!(LX_SYSTEM_PROMPT.contains("`change_directory`"));
    assert!(LX_SYSTEM_PROMPT.contains("current session working directory"));
    assert!(LX_SYSTEM_PROMPT.contains("do NOT call `change_directory`"));
    assert!(
        LX_SYSTEM_PROMPT.contains("separate nested git worktree/repository")
            && LX_SYSTEM_PROMPT.contains(".worktrees/<name>")
    );
    assert!(LX_SYSTEM_PROMPT.contains("`enter_plan`"));
    assert!(LX_SYSTEM_PROMPT.contains("`request_build`"));
    assert!(LX_SYSTEM_PROMPT.contains("scope answer is not approval"));
    assert!(LX_SYSTEM_PROMPT.contains("NEVER embed titles or text inside border lines"));
    assert!(LX_SYSTEM_PROMPT.contains("optional Markdown in `preview`"));
    assert!(!LX_SYSTEM_PROMPT.contains("┌Workspaces"));
    assert!(!LX_SYSTEM_PROMPT.contains("Codex"));
    assert!(!LX_SYSTEM_PROMPT.contains("OpenAI"));
    assert!(!LX_SYSTEM_PROMPT.contains("Anthropic"));
}

#[test]
fn prompt_enforces_phase_driven_commentary_and_self_contained_final() {
    for needle in [
        "send <= 1 brief sentence on direction",
        "Never narrate tools or inner monologue",
        "keep that in thinking",
        "At phase shifts",
        "emit concise substantive bullets/heading",
        "do not collapse into one giant fold",
        "Make the final message self-contained",
    ] {
        assert!(
            LX_SYSTEM_PROMPT.contains(needle),
            "系统提示缺少阶段/发现驱动的中间正文约束 `{needle}`"
        );
    }
    assert!(
        !LX_SYSTEM_PROMPT.contains("keep the user informed"),
        "首行不应保留容易诱发过度播报的泛化表述"
    );
}

#[test]
fn prompt_documents_all_seven_user_at_references_and_xml_summary() {
    for needle in [
        "# User @ references",
        "@[refer-file]",
        "@[refer-folder]",
        "@[refer-image]",
        "@[refer-skill]",
        "@[refer-mcp]",
        "@[refer-subagent]",
        "@[refer-external]",
        "<user_references>",
    ] {
        assert!(
            LX_SYSTEM_PROMPT.contains(needle),
            "系统提示词缺少引用说明 `{needle}`"
        );
    }
}

/// `ask` 的使用纪律必须写进提示：它阻塞整轮、只问偏好类问题、绝不要权限、
/// 绝不用纯文本替代选择题，并说明 preview 是逐字渲染的等宽草图。
#[test]
fn prompt_documents_the_ask_tool() {
    for needle in [
        "blocks the turn",
        "permission",
        "1-4 concise questions",
        "`preview`",
        "`ask_async` returns",
        "does NOT block the turn",
        "do not poll",
    ] {
        assert!(
            LX_SYSTEM_PROMPT.contains(needle),
            "提示缺少 ask 规则 `{needle}`"
        );
    }
    assert!(
        LX_SYSTEM_PROMPT.contains("stopped_by_user: true")
            && LX_SYSTEM_PROMPT.contains("status=stopped")
            && LX_SYSTEM_PROMPT.contains("do not resume it"),
        "提示必须约束用户主动停止后的自动恢复语义"
    );
    assert!(
        LX_SYSTEM_PROMPT.contains("You can call these tools:")
            && LX_SYSTEM_PROMPT.contains("`ask`")
            && LX_SYSTEM_PROMPT.contains("`ask_async`"),
        "工具清单必须含 ask 与 ask_async"
    );
}

#[test]
fn btw_prompt_declares_the_read_only_boundary() {
    let prompt = btw_system_prompt(Some("<environment>test</environment>"));
    assert!(prompt.starts_with("You are lx answering a side question"));
    assert!(prompt.contains("cannot edit files, run commands, spawn agents"));
    assert!(prompt.contains("Never claim that you modified files"));
    assert!(prompt.contains("<environment>test</environment>"));
}

/// 输出格式规范：逻辑链路必须用 `->` / `├─>` / `└─>`（禁 `►`），
/// 布局设计优先给等宽字符框图并支持 `Before -> After` 修改方向箭头，
/// 且均直接以纯文本输出，不嵌套 Markdown 围栏代码块。
#[test]
fn prompt_documents_arrow_chains_and_layout_sketches() {
    for needle in [
        "### Logic chains and flow diagrams",
        "### Layout sketches",
        "`->` chains",
        "NEVER wrap them in Markdown code fences (not even ``` or ```text)",
        "NEVER wrap in ``` fences",
        "Close every row cleanly to the exact same column width",
        "never mix ASCII `|` with `│`",
        "avoid ambiguous-width symbols",
        "`[+]`, `[v]`, `[x]`, `[ ]`, `[R]`",
        "`├─>`, `└─>`",
        "never solid triangles",
        "2-space trunk indent",
        "Step 1 / Step 2",
        "(choose one)",
        "[when ...]",
        "<= 78",
        "light box-drawing sketch",
        "no backticks/`*`/`_`",
        "compact tokens (`[+]`, `[=]`, `[WEB]`, `[<]`)",
        "NEVER embed titles or text inside border lines",
        "│ Workspaces   [+] [=] │",
        "│ [WEB]            [<] │",
        "`Before` -> `After`",
        "Skip diagrams for simple one-line answers",
        "optional Markdown in `preview`",
    ] {
        assert!(
            LX_SYSTEM_PROMPT.contains(needle),
            "提示缺少表达格式规则 `{needle}`"
        );
    }
    assert!(!LX_SYSTEM_PROMPT.contains('►'), "提示不得包含实心三角示例");
    assert!(
        !LX_SYSTEM_PROMPT.contains('≡') && !LX_SYSTEM_PROMPT.contains('◀'),
        "布局示例不得使用宽窄歧义符号 `≡`/`◀`"
    );
    assert!(
        !LX_SYSTEM_PROMPT
            .lines()
            .any(|line| line.trim_start().starts_with("```")),
        "提示不得包含围栏代码块示例"
    );
    for forbidden in ["►", "```"] {
        assert!(
            !BTW_SYSTEM_PROMPT.contains(forbidden),
            "BTW 提示不得包含实心三角或围栏代码块示例 `{forbidden}`"
        );
    }
    assert!(
        BTW_SYSTEM_PROMPT.contains("plain-text `->` chains"),
        "BTW 提示缺少纯文本箭头链约束"
    );
}

/// 联网搜索的决策边界与内联引用规范必须写进提示。
#[test]
fn prompt_documents_web_search_citations() {
    for needle in [
        "## Web search (`web_search`)",
        "`queries`",
        "[descriptive source title](https://...)",
        "No bare URLs",
        "under 25 words",
    ] {
        assert!(
            LX_SYSTEM_PROMPT.contains(needle),
            "提示缺少 web_search 规则 `{needle}`"
        );
    }
}

/// 防御性规则必须写进提示：先读后改、最小修改、结果真实、错误不可伪造、验证命令、
/// 工作区边界。
#[test]
fn prompt_states_defensive_rules() {
    for needle in [
        "Plan-first workflow",
        "VERY FIRST tool call",
        "Read before you change anything",
        "edits: [...]",
        "Tool results are the only source of truth",
        "Never invent output",
        "cargo test",
        "Stay inside the workspace",
        "command -v",
    ] {
        assert!(
            LX_SYSTEM_PROMPT.contains(needle),
            "提示缺少防御规则 `{needle}`"
        );
    }
}

/// 默认语言规则必须写进提示：跟随用户当前输入的语言，不自作主张切换，
/// 只有用户明确要求时才改用指定语言。
#[test]
fn prompt_defaults_to_the_users_language() {
    for needle in [
        "Reply in the language the user is currently writing in",
        "do not switch languages on your own",
        "user explicitly asks for one",
    ] {
        assert!(
            LX_SYSTEM_PROMPT.contains(needle),
            "提示缺少语言规则 `{needle}`"
        );
    }
    // 不能反过来把某一种语言钉死成默认值。
    for forced in ["Always reply in English", "Answer in English by default"] {
        assert!(
            !LX_SYSTEM_PROMPT.contains(forced),
            "提示不得强制单一语言：`{forced}`"
        );
    }
}

/// 章节结构对齐 codex `base_instructions`：缺少这些段落就意味着跑偏了。
#[test]
fn prompt_mirrors_the_codex_section_structure() {
    for heading in [
        "# How you work",
        "## Personality",
        "## Language",
        "## Repository instructions (AGENTS.md)",
        "## Planning",
        "## Task execution",
        "## Validating your work",
        "## Ambition vs. precision",
        "## Presenting your work and final message",
        "# Tools",
        "## Web search (`web_search`)",
        "# Workspace and platform",
    ] {
        assert!(
            LX_SYSTEM_PROMPT.contains(heading),
            "提示缺少章节 `{heading}`"
        );
    }
    assert!(
        LX_SYSTEM_PROMPT.contains("short single-line steps ~5-10 words"),
        "Planning 章节必须引导 update_plan 保持步骤简洁"
    );
}

/// 模型可见文本一律英文（项目规范）：出现中文即视为回归。
///
/// 覆盖系统提示、后台任务说明、压缩提示，以及全部工具名/描述/参数 schema。
#[test]
fn model_facing_prompts_are_english_only() {
    fn has_cjk(text: &str) -> bool {
        text.chars().any(|ch| {
            matches!(
                ch,
                '\u{3000}'..='\u{303F}'
                    | '\u{3400}'..='\u{4DBF}'
                    | '\u{4E00}'..='\u{9FFF}'
                    | '\u{FF00}'..='\u{FFEF}'
            )
        })
    }

    for text in [
        LX_SYSTEM_PROMPT,
        LX_BACKGROUND_NOTE,
        BTW_SYSTEM_PROMPT,
        crate::chat::compact::COMPACT_SYSTEM_PROMPT,
    ] {
        assert!(!has_cjk(text), "模型提示词必须是英文：{text:.80}");
    }
    for spec in crate::chat::tools::available_tools() {
        assert!(
            !has_cjk(spec.description),
            "工具 {} 的描述含中文",
            spec.name
        );
        let parameters = serde_json::to_string(&spec.parameters()).unwrap_or_default();
        assert!(!has_cjk(&parameters), "工具 {} 的 schema 含中文", spec.name);
    }
}

/// 提示长度受控：它是每次请求都发送的固定开销，不能悄悄膨胀。
///
/// 上限对齐 codex 的结构化提示（约 21 KB），但 lx 只保留自身能力，
/// 预算压到 12 KiB；再加环境快照与后台任务说明仍不超过 16 KiB。
#[test]
fn snapshot_reports_the_sandbox_mode_and_roots() {
    let dir = std::env::temp_dir().join(format!("lx-prompt-sandbox-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    // 使用显式默认沙箱配置，避免读取开发机 `sandbox.json`（可能为 danger-full-access）导致断言漂移。
    let snapshot = environment_snapshot_with_sandbox(
        &facts(),
        Some(&dir),
        Some(&dir),
        &[],
        &crate::config::sandbox::SandboxSettings::default(),
    );
    assert!(snapshot.contains("<sandbox mode="), "{snapshot}");
    assert!(!snapshot.contains("shell commands are not sandboxed"));
    assert!(snapshot.contains("</sandbox>"));

    let ro = crate::config::sandbox::SandboxSettings {
        mode: crate::config::sandbox::SandboxMode::ReadOnly,
        ..Default::default()
    };
    let ro_snapshot = environment_snapshot_with_sandbox(&facts(), Some(&dir), Some(&dir), &[], &ro);
    assert!(
        ro_snapshot.contains(r#"<sandbox mode="read-only" label="Read Only""#),
        "{ro_snapshot}"
    );
    assert!(
        snapshot.contains(r#"<sandbox mode="workspace-write" label="Workspace Write""#),
        "{snapshot}"
    );
    let full = crate::config::sandbox::SandboxSettings {
        mode: crate::config::sandbox::SandboxMode::DangerFullAccess,
        ..Default::default()
    };
    let full_snapshot = environment_snapshot_with_sandbox(&facts(), None, None, &[], &full);
    assert!(
        full_snapshot.contains(r#"<sandbox mode="danger-full-access" label="Full Access""#),
        "{full_snapshot}"
    );
    assert!(
        LX_SYSTEM_PROMPT.contains("`Workspace Write` (`workspace-write`, default)")
            && LX_SYSTEM_PROMPT.contains("`Read Only` (`read-only`)")
            && LX_SYSTEM_PROMPT.contains("`Full Access` (`danger-full-access`)"),
        "系统提示中的沙箱模式名称必须与界面文案对齐"
    );
    assert!(
        ro_snapshot.contains("/>") && !ro_snapshot.contains("</sandbox>"),
        "自闭合标签不应再拼闭合标签: {ro_snapshot}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn prompt_stays_small() {
    assert!(
        LX_SYSTEM_PROMPT.len() < 13_312,
        "系统提示过大：{} 字节",
        LX_SYSTEM_PROMPT.len()
    );
    assert!(
        system_prompt().len() < 16_384,
        "完整系统提示过大：{} 字节",
        system_prompt().len()
    );
}

#[test]
fn sandbox_prompt_distinguishes_literal_read_write_from_deny_globs() {
    assert!(LX_SYSTEM_PROMPT.contains("`read` and `write` accept literal absolute paths"));
    assert!(LX_SYSTEM_PROMPT.contains("`deny` accepts absolute paths or globs"));
}

#[test]
fn sandbox_snapshot_emits_truncated_marker_when_protected_exceeds_eight() {
    let base = std::env::temp_dir().join(format!("lx-prompt-prot-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let mut roots = Vec::new();
    for idx in 0..9 {
        let root = base.join(format!("r{idx}"));
        std::fs::create_dir_all(root.join(".git")).expect("create git dir");
        roots.push(root);
    }
    let settings = crate::config::sandbox::SandboxSettings {
        writable_roots: roots.clone(),
        ..Default::default()
    };
    let plan = crate::chat::sandbox::SandboxPlan::for_turn(&settings, &roots[0]);
    assert!(plan.writable_roots.len() > 8);
    assert!(plan.protected.len() > 8);
    let xml = sandbox_context_xml(&settings, Some(&roots[0]), Some(&roots[0]));
    let expected_roots_trunc =
        format!("<truncated omitted=\"{}\"/>", plan.writable_roots.len() - 8);
    let expected_prot_trunc = format!("<truncated omitted=\"{}\"/>", plan.protected.len() - 8);
    assert!(
        xml.contains(&expected_roots_trunc),
        "missing writable_roots truncated tag in {xml}"
    );
    assert!(
        xml.contains(&expected_prot_trunc),
        "missing protected truncated tag in {xml}"
    );
    let _ = std::fs::remove_dir_all(base);
}

/// 组装后的提示必须带上当前平台，否则模型会假设 Linux 工具齐备。
///
/// 这条对应真实故障：模型在 macOS 上写出 `setsid ... &` 起常驻任务，
/// 而 macOS 没有 `setsid`，命令静默失败但 shell 返回 0。
#[test]
fn system_prompt_reports_the_platform() {
    let environment = environment_snapshot(&facts(), None, None, &[]);
    let prompt = system_prompt_with(Some(&environment));
    assert!(
        prompt.contains("<environment_context"),
        "缺少环境段：{prompt}"
    );
    assert!(prompt.contains(crate::platform::os_name()));
    // 稳定的身份/工具段必须原样保留。
    assert!(prompt.starts_with(LX_SYSTEM_PROMPT));
    // 生产前缀绝不现场采集环境：裸入口不再内联环境段。
    assert!(!system_prompt().contains("<environment_context"));
}

/// 冻结的快照必须原样进入提示，且同一份快照多次组装结果一致。
#[test]
fn frozen_snapshot_is_reused_verbatim() {
    let snapshot = environment_snapshot(&facts(), None, None, &[]);
    let first = system_prompt_with(Some(&snapshot));
    let second = system_prompt_with(Some(&snapshot));
    assert_eq!(first, second);
    assert!(first.contains(&snapshot));
}

/// 后台任务的坑必须写进提示：`yield_time_ms` 不杀进程、
/// `tty: true` 下裸 `&` 会被 SIGHUP、启动后要主动验证。
#[test]
fn system_prompt_warns_about_background_jobs() {
    let prompt = system_prompt();
    for needle in [
        "<background-result>",
        "moves a foreground command to the background",
        "SIGHUP",
        "nohup",
        "setsid",
        "pgrep",
        "command -v",
    ] {
        assert!(
            prompt.contains(needle),
            "后台任务说明缺少 `{needle}`：{prompt}"
        );
    }
}

/// 环境快照覆盖约定字段，并明确不可用字段与受管控后台任务。
#[test]
fn snapshot_covers_environment_fields() {
    let tasks = vec![BackgroundTask {
        session_id: 7,
        state: "running".into(),
        cwd: "/work".into(),
        command: "npm run dev".into(),
    }];
    let snapshot = environment_snapshot(
        &facts(),
        Some(Path::new("/work/repo")),
        Some(Path::new("/work/repo/src")),
        &tasks,
    );
    for needle in [
        "<os>macOS</os>",
        "<arch>aarch64</arch>",
        "<shell>/bin/zsh</shell>",
        "<terminal>xterm-256color</terminal>",
        "<date>2026-10-24</date>",
        "<timezone>UTC+08:00</timezone>",
        "<network>available</network>",
        "<workspace_root>/work/repo</workspace_root>",
        "<cwd>/work/repo/src</cwd>",
        "<background_tasks>",
        "session_id=\"7\"",
        "npm run dev",
    ] {
        assert!(snapshot.contains(needle), "快照缺少 `{needle}`：{snapshot}");
    }
    // 分钟级时间会让前缀每 60s 失效：环境快照不再携带 `<time>`。
    assert!(!snapshot.contains("<time>"), "环境快照不得携带分钟级时间");
}

/// 不可用字段必须显式写 unknown；未知终端不渲染终端字段。
#[test]
fn snapshot_marks_unavailable_fields() {
    let mut facts = facts();
    facts.network = None;
    facts.terminal = None;
    facts.timezone = None;
    let snapshot = environment_snapshot(&facts, None, None, &[]);
    assert!(snapshot.contains("<network>unknown</network>"));
    assert!(!snapshot.contains("<terminal>"));
    assert!(!snapshot.contains("<timezone>"));
    assert!(snapshot.contains("<background_tasks>none</background_tasks>"));
}

/// XML 与控制字符必须转义：字段不得伪造结构，也不能把 ANSI 带进提示。
#[test]
fn snapshot_escapes_xml_and_strips_control_chars() {
    let mut facts = facts();
    facts.shell = "/bin/sh</shell><injected>".into();
    facts.os = "line\nbreak\u{1b}[31mred".into();
    let snapshot = environment_snapshot(&facts, None, None, &[]);
    assert!(!snapshot.contains("<injected>"), "不得伪造结构：{snapshot}");
    assert!(snapshot.contains("&lt;/shell&gt;&lt;injected&gt;"));
    assert!(!snapshot.contains('\u{1b}'));
    assert!(!snapshot.contains("line\nbreak"));
}

/// 超长字段与超长快照都必须有界，且显式标记截断。
#[test]
fn snapshot_is_length_bounded() {
    let mut facts = facts();
    facts.shell = "s".repeat(10_000);
    let long_tasks: Vec<BackgroundTask> = (0..20)
        .map(|index| BackgroundTask {
            session_id: index,
            state: "running".into(),
            cwd: "/work".into(),
            command: "x".repeat(500),
        })
        .collect();
    let snapshot = environment_snapshot(&facts, None, None, &long_tasks);
    assert!(
        snapshot.len() <= MAX_ENVIRONMENT_BYTES + 64,
        "快照超长：{} 字节",
        snapshot.len()
    );
    assert!(snapshot.contains("<truncated omitted=\"12\"/>"));
    assert!(snapshot.contains('…'));
}

#[test]
fn prompt_parts_follow_the_frozen_order() {
    let prompt = compose_system_prompt(PromptParts {
        model_identity: Some("# Your Model\n- Name: DeepSeek V4.1 Flash"),
        environment: Some("<env/>"),
        instructions: Some(
            "# AGENTS.md instructions for /work\n\n<INSTRUCTIONS>\nNo unwrap\n</INSTRUCTIONS>",
        ),
        skills: Some("## Skills\n- pdf: read"),
        mcp: Some("## MCP servers\n### github"),
        compact: Some("<compact_summary/>"),
    });
    let identity = prompt.find("# Your Model").expect("identity");
    let env = prompt.find("<env/>").expect("env");
    let instructions = prompt
        .find("# AGENTS.md instructions")
        .expect("instructions");
    let skills = prompt.find("## Skills").expect("skills");
    let mcp = prompt.find("## MCP servers").expect("mcp");
    let background = prompt.find(LX_BACKGROUND_NOTE).expect("background");
    let compact = prompt.find("<compact_summary/>").expect("compact");
    // 稳定段在前、环境快照在后：同一环境下的稳定前缀逐字节一致。
    assert!(
        identity < instructions
            && instructions < skills
            && skills < mcp
            && mcp < env
            && env < background
            && background < compact
    );
}

#[test]
fn render_tail_for_subagent_prioritizes_mcp_before_instructions_and_skills() {
    let parts = PromptParts {
        model_identity: Some("# Your Model\n- Name: Gemini"),
        environment: Some("<env/>"),
        instructions: Some(
            "# AGENTS.md instructions for /work\n\n<INSTRUCTIONS>\nRule\n</INSTRUCTIONS>",
        ),
        skills: Some("## Skills\n- lx-guide: help"),
        mcp: Some("## MCP servers\n### codegraph"),
        compact: None,
    };
    let rendered = parts.render_tail_for_subagent();
    let identity = rendered.find("# Your Model").expect("identity");
    let mcp = rendered.find("## MCP servers").expect("mcp");
    let instructions = rendered
        .find("# AGENTS.md instructions")
        .expect("instructions");
    let skills = rendered.find("## Skills").expect("skills");
    let env = rendered.find("<env/>").expect("env");
    assert!(
        identity < mcp && mcp < instructions && instructions < skills && skills < env,
        "unexpected subagent tail order:\n{rendered}"
    );

    // 空白段与未提供段应被干净省略，且不会现场采集环境快照。
    let minimal = PromptParts {
        model_identity: Some("   "),
        environment: None,
        instructions: Some(""),
        skills: Some("## Skills\n- pdf"),
        mcp: Some("## MCP servers\n### codegraph"),
        compact: None,
    }
    .render_tail_for_subagent();
    assert_eq!(minimal, "## MCP servers\n### codegraph\n\n## Skills\n- pdf");
    assert!(!minimal.contains("<environment_context"));

    assert_eq!(PromptParts::default().render_tail_for_subagent(), "");
}
