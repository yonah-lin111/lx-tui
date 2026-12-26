//! 提示词标记与失败/中断轮次引导原语测试。

use super::{
    AgentRole, EXECUTOR_PROMPT, EXPLORER_PROMPT, MONITOR_PROMPT, SUBAGENT_TURN_ABORTED_MARKER,
    compose_subagent_prompt_with_capabilities, format_turn_failed_marker, has_cjk,
};

#[test]
fn turn_failed_marker_formats_with_and_without_reason() {
    let with_reason = format_turn_failed_marker(Some("timeout"));
    assert!(with_reason.starts_with("<turn_failed reason=\"timeout\">\n"));
    assert!(with_reason.ends_with("\n</turn_failed>"));
    assert!(with_reason.contains("failed before completion"));
    assert!(!has_cjk(&with_reason));

    let without_reason = format_turn_failed_marker(None);
    assert!(without_reason.starts_with("<turn_failed>\n"));
    assert!(!without_reason.contains("reason="));
    assert!(without_reason.ends_with("\n</turn_failed>"));

    let blank_reason = format_turn_failed_marker(Some("   \t\n "));
    assert_eq!(blank_reason, without_reason);

    // 现有中断标记保持逐字不变且全英文。
    assert!(SUBAGENT_TURN_ABORTED_MARKER.starts_with("<turn_aborted>\n"));
    assert!(SUBAGENT_TURN_ABORTED_MARKER.ends_with("\n</turn_aborted>"));
    assert!(!has_cjk(SUBAGENT_TURN_ABORTED_MARKER));
}

#[test]
fn turn_failed_marker_escapes_xml_special_chars_and_control_chars() {
    let marker = format_turn_failed_marker(Some("  http \"503\" <bad>&'x'\n\r\t  "));
    assert!(
        marker.starts_with(
            "<turn_failed reason=\"http &quot;503&quot; &lt;bad&gt;&amp;&#39;x&#39;\">\n"
        ),
        "actual: {marker}"
    );
    assert!(!has_cjk(&marker));

    let embedded_ctrl = format_turn_failed_marker(Some("err\nline\x07two"));
    assert!(
        embedded_ctrl.starts_with("<turn_failed reason=\"err line two\">\n"),
        "actual: {embedded_ctrl}"
    );
}

#[test]
fn turn_failed_marker_omits_control_only_reason_and_caps_long_error_code() {
    let ctrl_only = format_turn_failed_marker(Some("\x00\x07\x1b\n\r"));
    assert!(ctrl_only.starts_with("<turn_failed>\n"));
    assert!(!ctrl_only.contains("reason="));

    let long = "E".repeat(400);
    let capped = format_turn_failed_marker(Some(&long));
    let expected_prefix = format!("<turn_failed reason=\"{}...\">\n", "E".repeat(200));
    assert!(
        capped.starts_with(&expected_prefix),
        "expected capped reason, got len={}",
        capped.len()
    );
}

#[test]
fn subagent_prompts_layer_role_instructions_and_prioritize_mcp() {
    use crate::chat::prompt::PromptParts;
    use crate::config::subagents::{BaseRole, RoleCapabilities};

    let parts = PromptParts {
        model_identity: Some("# Your Model\n- Name: Gemini"),
        environment: None,
        instructions: Some(
            "# AGENTS.md instructions for /work\n\n<INSTRUCTIONS>\nRule\n</INSTRUCTIONS>",
        ),
        skills: Some("## Skills\n- lx-guide: help"),
        mcp: Some("## MCP servers\n### codegraph"),
        compact: None,
    };

    for (role, expected_base) in [
        (AgentRole::Explorer, EXPLORER_PROMPT),
        (AgentRole::Executor, EXECUTOR_PROMPT),
        (AgentRole::Monitor, MONITOR_PROMPT),
        (
            AgentRole::Custom {
                name: "reviewer",
                base: BaseRole::Executor,
            },
            EXECUTOR_PROMPT,
        ),
    ] {
        // 无自定义提示词且无限制时：仅保留基础角色提示与 MCP 优先尾部。
        let plain = compose_subagent_prompt_with_capabilities(
            role,
            None,
            RoleCapabilities::default(),
            parts,
        );
        assert!(plain.starts_with(expected_base), "{role:?}");
        assert!(!plain.contains("# Role Instructions"), "{role:?}");
        assert!(!plain.contains("# Capability Restrictions"), "{role:?}");

        // 有自定义提示词 + 能力限制时：基础角色在前，# Role Instructions 叠加其后，再接限制与尾部。
        let layered = compose_subagent_prompt_with_capabilities(
            role,
            Some("  Focus on security boundaries.  "),
            RoleCapabilities {
                allow_web_search: false,
                allow_mcp: true,
                allow_skills: false,
            },
            parts,
        );
        assert!(layered.starts_with(expected_base), "{role:?}");
        let base_end = expected_base.len();
        let role_inst = layered
            .find("\n\n# Role Instructions\n\nFocus on security boundaries.")
            .expect("role instructions");
        let restrictions = layered
            .find("\n\n# Capability Restrictions\n\n")
            .expect("restrictions");
        let model = layered.find("\n\n# Your Model\n").expect("model");
        let mcp = layered.find("\n\n## MCP servers\n").expect("mcp");
        let instructions = layered
            .find("\n\n# AGENTS.md instructions")
            .expect("instructions");
        let skills = layered.find("\n\n## Skills\n").expect("skills");
        assert!(
            base_end <= role_inst
                && role_inst < restrictions
                && restrictions < model
                && model < mcp
                && mcp < instructions
                && instructions < skills,
            "unexpected section order for {role:?}:\n{layered}"
        );
        assert!(!has_cjk(&layered));
    }

    // 空白自定义提示词不应注入空 `# Role Instructions` 段。
    let blank = compose_subagent_prompt_with_capabilities(
        AgentRole::Executor,
        Some("   \n\t "),
        RoleCapabilities::default(),
        parts,
    );
    assert!(blank.starts_with(EXECUTOR_PROMPT));
    assert!(!blank.contains("# Role Instructions"));
}

#[test]
fn explorer_and_executor_prompts_include_english_mcp_first_guidance() {
    assert!(!has_cjk(EXPLORER_PROMPT));
    assert!(!has_cjk(EXECUTOR_PROMPT));
    assert!(!has_cjk(MONITOR_PROMPT));

    let norm_explorer = EXPLORER_PROMPT
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(norm_explorer.contains("code-intelligence"));
    assert!(norm_explorer.contains("`mcp__*`"));
    assert!(norm_explorer.contains("`## MCP servers`"));
    assert!(norm_explorer.contains("never repeat identical `read` calls"));
    assert!(norm_explorer.contains("Batch independent `read`/`search`/`glob` calls"));
    assert!(norm_explorer.contains("`Findings`"));
    assert!(norm_explorer.contains("`Evidence`"));
    assert!(norm_explorer.contains("`Open questions`"));
    assert!(norm_explorer.contains("`Stop reason`"));
    assert!(norm_explorer.contains("only call MCP tools that read data"));

    let norm_executor = EXECUTOR_PROMPT
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(norm_executor.contains("code-intelligence"));
    assert!(norm_executor.contains("`mcp__*`"));
    assert!(norm_executor.contains("`## MCP servers`"));
    assert!(norm_executor.contains("trace callers, dependencies, and affected files"));
}
