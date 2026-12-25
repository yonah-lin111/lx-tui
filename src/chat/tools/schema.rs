//! 全部内置工具的模型可见规格：稳定英文名、英文描述与严格 JSON Schema。
//!
//! Schema 只声明工具真正接受的字段（`additionalProperties: false`），`read` 的
//! `offset` 明确写为 1-based；运行时仍会重新校验，不信任模型遵守 schema。
//!
//! 三个进程/计划工具与 `ask` 的字段白名单、默认值与上限与 [`super::process`] /
//! [`super::plan`] / [`super::ask`] 的常量**同一来源**：schema 里的数字由常量生成，
//! 不手写第二份。

use serde_json::{Value, json};

use super::ask::{
    ASK_ASYNC_TOOL, ASK_TOOL, MAX_ASK_DESC_CHARS, MAX_ASK_HEADER_CHARS, MAX_ASK_ID_CHARS,
    MAX_ASK_LABEL_CHARS, MAX_ASK_OPTIONS, MAX_ASK_PREVIEW_BYTES, MAX_ASK_QUESTION_CHARS,
    MAX_ASK_QUESTIONS,
};
use super::types::ToolSpec;
use super::{MAX_READ_LINES, MAX_SEARCH_RESULTS};
use crate::chat::plan::{MAX_EXPLANATION_CHARS, MAX_PLAN_STEPS, MAX_STEP_CHARS};
use crate::chat::process::{
    DEFAULT_FOREGROUND_TIMEOUT_MS, DEFAULT_STDIN_YIELD_MS, MAX_OUTPUT_TOKENS, MAX_TIMEOUT_MS,
    MAX_YIELD_MS,
};

/// 固定工具表：顺序即给模型的呈现顺序。
static TOOLS: [ToolSpec; 24] = [
    ToolSpec::new(
        "read",
        "Read a UTF-8 text file, view an image file (PNG, JPEG, GIF, WebP, BMP, TIFF), or list a directory. \
         For text files, returns numbered lines as `{line}: {text}` with 1-based line numbers plus a \
         `file_version` token. The session automatically tracks read and written file versions: \
         if a file has been read in this session, subsequent edits/writes verify that it has not \
         been modified externally since (you may optionally pass `read_version` / `read_versions`). \
         For image files, attaches the decoded image directly to the conversation so you can inspect it visually. \
         `offset` is a 1-based first line (omitted = start at line 1) and `limit` caps \
         the number of returned lines. Output is capped at 2000 lines or 50 KiB per call, \
         whichever comes first; individual lines are clipped at 2000 characters, and \
         directory listings share the same 50 KiB cap. Truncation \
         is explicit and reports `next_offset` when more lines are available. A whole-file read \
         larger than 16 MiB (or image larger than 20 MiB) is rejected with `too_large`; pass \
         explicit `offset` and `limit` to stream a slice of a large text file, or use `search` first.",
        read_parameters,
    ),
    ToolSpec::new(
        "search",
        "Search file contents under a directory (default: the current session working directory) using a \
         regular expression, or a literal string when `literal` is true. Reaches the same \
         files ripgrep does by default: `.git/` and `.jj/` are always skipped, \
         `.gitignore`/`.ignore` rules are honored (only inside a real git repository), and \
         hidden files such as `.env` ARE searched. Returns `path:line: text` matches sorted \
         by path and line. Truncation (limit, file cap, depth cap or timeout) is reported \
         explicitly via `truncated`.",
        search_parameters,
    ),
    ToolSpec::new(
        "glob",
        "Fast filename/path pattern matching across a directory (default: current session working \
         directory; absolute paths may point anywhere readable). Honors `.gitignore`/`.ignore` in \
         git repos and always skips `.git/` and `.jj/`. Returns matching file paths sorted by \
         modification time (newest first). Prefer `glob` over `inspect_command(find/ls)` whenever \
         you want to locate files by name or extension.",
        glob_parameters,
    ),
    ToolSpec::new(
        "web_search",
        "Search the public internet for up-to-date, external, or specialized information not present in \
         the local workspace (such as recent releases, news, documentation, API changes, prices, or \
         facts that may have changed). Pass either a single `query` string or `queries` (1-4 distinct \
         queries executed concurrently in one call). Prefer batching related queries in `queries` to \
         gather evidence faster. When your final response relies on web results, cite every supported \
         claim inline with a Markdown link `[descriptive source title](https://...)` placed right after \
         the sentence or clause — never use bare URLs and never collect links at the end of the message.",
        web_search_parameters,
    ),
    edit_replace_spec(),
    ToolSpec::new(
        "write",
        "Create a file or replace its entire UTF-8 text content. `content` is the \
         complete new file body (an empty string clears the file); this never appends. \
         Missing parent directories are created. Creating a new file or overwriting an \
         empty file is always allowed; overwriting an existing non-empty file is allowed \
         once the file has been read, written, searched, or attached (`@file`) in this \
         session, and verifies no external changes occurred since any prior read \
         (`read_version` is optional). For partial edits to an existing file, prefer `edit`. \
         Returns whether the file was created and how many lines \
         were added or removed. Target files must belong to the active session working \
         directory/checkout (separate git worktrees such as `.worktrees/<name>` are \
         distinct workspaces); call `change_directory` first when modifying files in \
         another workspace.",
        write_parameters,
    ),
    ToolSpec::new(
        "exec_command",
        "Run a shell command in the session working directory and return its output. The command runs \
         inside the session sandbox; escalation requires user approval. `workdir` defaults to the current session \
         working directory and relative paths in it resolve against that directory. `tty: true` \
         runs the command in a dedicated pseudo terminal (fixed 120x40) so that it can be \
         driven with `write_stdin`; the default is a plain pipe. The call returns as soon \
         as the yield window expires: a still-running command comes back with \
         `process_state: \"running\"` and a `session_id` that can be used by `write_stdin` \
         in later turns. A non-zero exit code means the command ran and failed; it is \
         reported as an error result with the real output and exit code.",
        exec_command_parameters,
    ),
    ToolSpec::new(
        "write_stdin",
        "Write to the stdin of a process started by `exec_command`, or read its further \
         output. `chars` defaults to an empty string, which only reads new output; a \
         non-empty value is written verbatim and no newline is appended (include `\\n` to \
         submit a line). The explicit `terminate: true` extension stops the process by \
         `session_id` (it cannot be combined with non-empty `chars`) and returns its final \
         state and remaining output. Only output not yet returned to the model is \
         returned; `output_start`/`output_end` are byte offsets in the raw output and \
         `dropped_bytes` reports output that was discarded before it could be read.",
        write_stdin_parameters,
    ),
    ToolSpec::new(
        "update_plan",
        "Replace the whole Build-mode task progress checklist for this conversation (NOT read-only \
         Plan mode — do not confuse with `enter_plan`/`request_build`; disabled while Plan mode \
         is active). Every call replaces the previous checklist; there is no patching or matching \
         by text. Each step has a short `step` text and a `status` of `pending`, `in_progress`, \
         or `completed`, and at most one step may be `in_progress`. An empty `plan` array clears \
         the checklist (that does not mean every previous step is complete). The result contains \
         the normalized plan snapshot; the checklist is shown to the user.",
        update_plan_parameters,
    ),
    ToolSpec::new(
        "ask",
        "Ask the user 1-4 short questions and block the turn until they answer. Use it only \
         when a user preference really decides the outcome and the workspace cannot answer \
         it. Each question has 0-4 options (recommended first) plus automatic free-form \
         input; `multi_select` allows several choices. Optional `preview` is a plain-text \
         monospace sketch (useful for layout/design choices) without Markdown code fences \
         (never wrap in ```): keep lines <= 78 cols, close boxes cleanly with light \
         box-drawing chars (`┌ ┐ └ ┘ ─ │ ├ ┤ ┬ ┴ ┼`), never mix ASCII `|` with `│`, and \
         use ASCII tokens (`[+]`, `[v]`, `[x]`, `[ ]`, `[R]`) instead of ambiguous-width \
         symbols. The result is `{\"answers\":{\"<id>\":{\"answers\":[...]}}}`. Do not ask \
         permission questions.",
        ask_parameters,
    ),
    ToolSpec::new(
        ASK_ASYNC_TOOL,
        "Ask the user 1-4 short questions and return {\"accepted\":true} immediately without \
         blocking the turn. Continue independent work after calling it; do not poll, do not wait \
         for the answer in the same turn, and do not repeat the questions as plain text. Use the \
         blocking `ask` tool when the next step truly depends on the answer; do not use this for \
         permission requests. Each question has 0-4 options (recommended first) plus automatic \
         free-form input; `multi_select` allows several choices. Optional `preview` rules match \
         `ask`. Answers arrive later as a structured user message with the call_id.",
        ask_async_parameters,
    ),
    ToolSpec::new(
        "curr_time",
        "Return the current real-time UTC clock in `YYYY-MM-DD HH:MM:SS UTC` format. \
         Takes an empty JSON object `{}`.",
        curr_time_parameters,
    ),
    ToolSpec::new(
        "change_directory",
        "Switch the active session working directory for subsequent file and command tools. \
         Call this before modifying files (`write`/`edit`) in a directory outside the current \
         working directory. After switching, relative paths in `read`, `search`, `edit`, `write`, \
         and `exec_command` resolve against the new directory, and the active working directory \
         (rather than the previous one) becomes the writable directory root. In `workspace-write` \
         mode, switching outside the startup workspace, sibling worktrees, or configured writable \
         roots may ask the user for approval.",
        change_directory_parameters,
    ),
    ToolSpec::new(
        super::inspect_command::INSPECT_COMMAND_TOOL,
        "Run a restricted read-only inspection command without a shell inside an OS read-only \
         sandbox (no writes, no network). Supports structured argv for `rg`, read-only `git` \
         (`status`, `diff`, `log`, `show`, `rev-parse`, `ls-files`, `blame`, query-only `branch`, \
         `worktree list`), `wc`, `ls`, `stat`, `file`, `diff`, and read-only `find` (no \
         `-exec`/`-delete`/`-ok`/`-fprint*`). Accepts relative or readable absolute paths and \
         `cwd`. Prefer built-in `read`, `glob`, and `search` for ordinary file/directory lookup.",
        inspect_command_parameters,
    ),
    super::subagent::spawn_agent_spec(),
    super::subagent::send_input_spec(),
    super::subagent::interrupt_agent_spec(),
    super::subagent::resume_agent_spec(),
    super::subagent::close_agent_spec(),
    super::subagent::list_agents_spec(),
    super::subagent::cancel_agent_input_spec(),
    crate::chat::hybrid::schema::hybrid_agent_spec(),
    ToolSpec::new(
        crate::chat::work_mode::ENTER_PLAN_TOOL,
        "Enter read-only Plan mode as your VERY FIRST tool call whenever the user asks to design, \
         write design/task docs, or review/approve an implementation plan before coding — BEFORE \
         reading files, running MCP/subagent exploration, asking clarifying questions, or writing \
         docs. Do NOT confuse this with `update_plan` (the Build-mode task progress checklist) and \
         do NOT call `enter_plan` when the user only wants a step checklist or to test \
         `update_plan`. You may omit `bound_docs` on the initial call and call \
         `enter_plan(bound_docs=[...])` again later once the exact workspace-relative `.md`/`.txt` \
         plan file paths are decided (read-only MCP tools, `inspect_command`, `ask`, and \
         `explorer` subagents remain available in Plan mode). Fails if another writable task is \
         running. Call `enter_plan` alone in its own step; any sibling tool calls in the same \
         batch will be cancelled.",
        enter_plan_parameters,
    ),
    ToolSpec::new(
        crate::chat::work_mode::REQUEST_BUILD_TOOL,
        "Only valid while in Plan mode (rejected in Build mode). Submit a completed plan proposal \
         or verified bound plan documents for explicit user approval to switch from Plan mode to \
         Build mode. End your turn immediately after calling this tool; only the user's explicit \
         approval transitions the session to Build mode.",
        request_build_parameters,
    ),
];

/// 全部可用工具规格（固定二十四项：22 项原生工具 + `hybrid_agent` + `ask_async`）。
pub fn available_tools() -> &'static [ToolSpec] {
    &TOOLS
}

/// Determine whether the active model prefers the `apply_patch` (`*** Begin Patch`) surface.
///
/// Enabled for OpenAI GPT-5 / Codex family models (`gpt-5`, `codex`);
/// Gemini, Claude, DeepSeek, and all other models default to `edit(path, old_string, new_string)`.
pub fn uses_patch_edit_surface(provider: Option<&str>, model_id: Option<&str>) -> bool {
    let Some(model) = model_id.map(str::trim).filter(|m| !m.is_empty()) else {
        return false;
    };
    let lower = model.to_ascii_lowercase();
    let is_openai_family = provider
        .map(str::to_ascii_lowercase)
        .is_some_and(|p| p.contains("openai") || p.contains("codex"))
        || lower.starts_with("gpt-")
        || lower.contains("/gpt-")
        || lower.contains("codex");
    if !is_openai_family {
        return false;
    }
    lower.contains("codex") || lower.contains("gpt-5") || lower.contains("gpt-6")
}

/// Exact/tolerant string-replacement `edit` tool specification (default for general models).
pub const fn edit_replace_spec() -> ToolSpec {
    ToolSpec::new(
        "edit",
        "Edit an existing UTF-8 text file by replacing `old_string` with `new_string`, or \
         apply multiple sequential edits to the same file atomically in one call via `edits: [...]`. \
         Prefer batching multiple changes to the same file into a single `edit` call with `edits` \
         instead of issuing many small sequential calls. \
         If the file was previously read in this session, edits verify external changes \
         (`read_version` is optional; the session tracks read/written versions automatically). \
         Copy `old_string` verbatim from the file (preserve indentation and omit line-number \
         prefixes such as `1: ` from `read` output). When `replace_all` is false (default), \
         `old_string` must match uniquely; provide enough surrounding lines to disambiguate, \
         or set `replace_all` to true to replace every occurrence. Target files must belong \
         to the active session working directory/checkout (separate git worktrees such as \
         `.worktrees/<name>` are distinct workspaces); call `change_directory` first when \
         modifying files in another workspace.",
        edit_replace_parameters,
    )
}

/// Structured multi-file patch tool specification (routed to GPT-5 / Codex models).
pub const fn apply_patch_spec() -> ToolSpec {
    ToolSpec::new(
        "apply_patch",
        "Apply a structured patch to one or more files. The patch must start with \
         `*** Begin Patch` and end with `*** End Patch`, using `*** Add File:`, \
         `*** Update File:` (optionally followed by `*** Move to:`), `*** Delete File:`, \
         and `@@` hunk blocks with `-`/`+`/space prefixed lines (plus optional trailing \
         `*** End of File`). Standard unified diff `@@ -old,len +new,len @@ [context]` \
         headers are also accepted. Minimal example:\n\
         *** Begin Patch\n\
         *** Update File: src/file.rs\n\
         @@\n\
         -old line\n\
         +new line\n\
         *** End Patch\n\
         Context lines must match uniquely unless disambiguated by a unified diff line hint. \
         If an existing file was previously read in this session, Update/Delete/Move verifies \
         no external changes occurred since (`read_versions` is optional). Target files \
         must belong to the active session working directory/checkout (separate git worktrees \
         such as `.worktrees/<name>` are distinct workspaces); call `change_directory` first \
         when modifying files in another workspace.",
        apply_patch_parameters,
    )
}

/// 按工具面过滤：顺序跟随 [`TOOLS`]，集合等于 `surface.names()`。
///
/// 过滤只按名字集合进行，`ToolSurface::ExecutorCoordinator`（未达深度上限的实现者）
/// 自动获得 7 项实现工具 + 8 项控制工具。
pub fn tools_for(surface: crate::chat::agent::ToolSurface) -> Vec<&'static ToolSpec> {
    TOOLS
        .iter()
        .filter(|spec| surface.names().contains(&spec.name))
        .collect()
}

/// 内置工具的本轮声明（顺序跟随 [`TOOLS`]）。
pub fn builtin_tools(surface: crate::chat::agent::ToolSurface) -> Vec<super::types::ToolDecl> {
    tools_for(surface)
        .into_iter()
        .map(super::types::ToolDecl::from)
        .collect()
}

/// 内置工具的本轮声明（主工具面下自动将 `SubagentsSection` 角色配置注入 `spawn_agent`）。
pub fn builtin_tools_with_subagents(
    surface: crate::chat::agent::ToolSurface,
    subagents: Option<&crate::config::subagents::SubagentsSection>,
) -> Vec<super::types::ToolDecl> {
    builtin_tools_for_model(surface, subagents, None)
}

/// 内置工具的本轮声明（按 `(provider, model_id)` 为当前模型路由 `edit` 或 `apply_patch`）。
pub fn builtin_tools_for_model(
    surface: crate::chat::agent::ToolSurface,
    subagents: Option<&crate::config::subagents::SubagentsSection>,
    model: Option<(&str, &str)>,
) -> Vec<super::types::ToolDecl> {
    let use_patch = model.is_some_and(|(provider, model_id)| {
        uses_patch_edit_surface(Some(provider), Some(model_id))
    });
    let mut decls: Vec<super::types::ToolDecl> = tools_for(surface)
        .into_iter()
        .map(|spec| {
            if use_patch && spec.name == "edit" {
                super::types::ToolDecl::from(&apply_patch_spec())
            } else {
                super::types::ToolDecl::from(spec)
            }
        })
        .collect();
    if let Some(subagents) = subagents {
        for decl in &mut decls {
            super::subagent::enrich_spawn_tool_decl(decl, subagents);
        }
    }
    decls
}

/// resources 三个工具的内置声明（仅在有 server 声明 resources capability 时加入）。
pub fn resource_tools() -> Vec<super::types::ToolDecl> {
    vec![
        super::types::ToolDecl {
            name: "list_resources".into(),
            description: "List data resources exposed by connected MCP servers (for example database schemas or documents). Only covers MCP servers; use `read` / `search` for local files. Omit `server` to list every server; pass `cursor` from a previous page to continue.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "server": {"type": "string", "description": "Configured server name; omit for all servers."},
                    "cursor": {"type": "string", "description": "Cursor from a previous page."}
                },
                "additionalProperties": false
            }),
        },
        super::types::ToolDecl {
            name: "list_resource_templates".into(),
            description: "List parameterized resource URI templates exposed by connected MCP servers. Fill a template's parameters to build a `uri`, then call `read_resource`. Only covers MCP servers.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "server": {"type": "string", "description": "Configured server name; omit for all servers."},
                    "cursor": {"type": "string", "description": "Cursor from a previous page."}
                },
                "additionalProperties": false
            }),
        },
        super::types::ToolDecl {
            name: "read_resource".into(),
            description: "Read one resource exposed by a connected MCP server. `server` is the configured server name and `uri` comes from `list_resources` or a filled-in template. Local files must use `read`.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "server": {"type": "string"},
                    "uri": {"type": "string"}
                },
                "required": ["server", "uri"],
                "additionalProperties": false
            }),
        },
    ]
}

/// 一轮的完整工具声明：内置（按 surface 白名单）→ MCP（按 server/tool 排序）→ resources。
pub fn turn_tools(
    surface: crate::chat::agent::ToolSurface,
    mcp: &crate::mcp::McpToolSnapshot,
) -> Vec<super::types::ToolDecl> {
    turn_tools_with_subagents(surface, mcp, None)
}

/// 一轮的完整工具声明（支持注入 `SubagentsSection` 角色指导与枚举）。
pub fn turn_tools_with_subagents(
    surface: crate::chat::agent::ToolSurface,
    mcp: &crate::mcp::McpToolSnapshot,
    subagents: Option<&crate::config::subagents::SubagentsSection>,
) -> Vec<super::types::ToolDecl> {
    turn_tools_with_subagents_for_model(surface, mcp, subagents, None)
}

/// 一轮的完整工具声明（支持按模型族选择 `edit` / `apply_patch` 并注入 `SubagentsSection`）。
pub fn turn_tools_with_subagents_for_model(
    surface: crate::chat::agent::ToolSurface,
    mcp: &crate::mcp::McpToolSnapshot,
    subagents: Option<&crate::config::subagents::SubagentsSection>,
    model: Option<(&str, &str)>,
) -> Vec<super::types::ToolDecl> {
    turn_tools_for_subagent_model(
        surface,
        crate::config::subagents::RoleCapabilities::default(),
        mcp,
        subagents,
        model,
    )
}

/// Hybrid 主轮的完整工具声明：在 `turn_tools_with_subagents` 基础上向 `hybrid_agent`
/// 注入本机已探测到的外部 Agent 目录状态。
pub fn turn_tools_with_hybrid(
    surface: crate::chat::agent::ToolSurface,
    mcp: &crate::mcp::McpToolSnapshot,
    subagents: Option<&crate::config::subagents::SubagentsSection>,
    external_catalog: &[crate::chat::hybrid::ExternalAgentCatalogEntry],
) -> Vec<super::types::ToolDecl> {
    turn_tools_with_hybrid_for_model(surface, mcp, subagents, external_catalog, None)
}

/// Hybrid 主轮的完整工具声明（支持按模型族选择 `edit` / `apply_patch`）。
pub fn turn_tools_with_hybrid_for_model(
    surface: crate::chat::agent::ToolSurface,
    mcp: &crate::mcp::McpToolSnapshot,
    subagents: Option<&crate::config::subagents::SubagentsSection>,
    external_catalog: &[crate::chat::hybrid::ExternalAgentCatalogEntry],
    model: Option<(&str, &str)>,
) -> Vec<super::types::ToolDecl> {
    let mut decls = turn_tools_with_subagents_for_model(surface, mcp, subagents, model);
    for decl in &mut decls {
        crate::chat::hybrid::schema::enrich_hybrid_tool_decl(decl, external_catalog);
    }
    decls
}

/// 子 agent 轮次的完整工具声明（按 `RoleCapabilities` 执行细粒度能力收紧：只减不增）。
pub fn turn_tools_for_subagent(
    surface: crate::chat::agent::ToolSurface,
    capabilities: crate::config::subagents::RoleCapabilities,
    mcp: &crate::mcp::McpToolSnapshot,
    subagents: Option<&crate::config::subagents::SubagentsSection>,
) -> Vec<super::types::ToolDecl> {
    turn_tools_for_subagent_model(surface, capabilities, mcp, subagents, None)
}

/// 延迟加载模式的 `mcp_search` 工具声明（全英文，保持缓存稳定）。
pub fn mcp_search_decl() -> super::types::ToolDecl {
    super::types::ToolDecl {
        name: super::types::MCP_SEARCH_TOOL.to_string(),
        description: "Search connected MCP servers for deferred tool definitions and parameter schemas. Call this before using `mcp_call` when you need a tool's exact name or parameters.".to_string(),
        parameters: serde_json::json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Keywords, tool name, or server name to search (empty string lists available tools)."
                },
                "server": {
                    "type": "string",
                    "description": "Optional MCP server name filter."
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 20,
                    "description": "Maximum number of matching tools to return (default 5)."
                }
            },
            "required": ["query"],
            "additionalProperties": false
        }),
    }
}

/// 延迟加载模式的 `mcp_call` 代理工具声明（全英文，保持 `tools` 数组恒定）。
pub fn mcp_call_decl() -> super::types::ToolDecl {
    super::types::ToolDecl {
        name: super::types::MCP_CALL_TOOL.to_string(),
        description: "Invoke a deferred MCP tool by its qualified name (`mcp__<server>__<tool>` or `<server>:<tool>`). Use `mcp_search` first if you need to check its parameter schema.".to_string(),
        parameters: serde_json::json!({
            "type": "object",
            "properties": {
                "tool": {
                    "type": "string",
                    "description": "Target MCP tool name (`mcp__<server>__<tool>` or `<server>:<tool>`)."
                },
                "arguments": {
                    "type": "object",
                    "description": "JSON object of arguments matching the target tool's parameter schema."
                }
            },
            "required": ["tool"],
            "additionalProperties": false
        }),
    }
}

/// 将 MCP 工具追加到工具声明列表：未超阈值时直出；超过延迟阈值时仅直出 `always_load` server 工具并附带 `mcp_search` + `mcp_call`。
fn append_mcp_tool_decls(
    decls: &mut Vec<super::types::ToolDecl>,
    mcp: &crate::mcp::McpToolSnapshot,
    read_only_only: bool,
) {
    if mcp.is_deferred_mode() {
        let mut has_deferred = false;
        for tool in mcp.tools() {
            if read_only_only && !super::is_mcp_tool_read_only(tool) {
                continue;
            }
            if mcp.is_server_always_load(&tool.server) {
                decls.push(super::types::ToolDecl {
                    name: tool.qualified.clone(),
                    description: tool.description.clone(),
                    parameters: tool.parameters.clone(),
                });
            } else {
                has_deferred = true;
            }
        }
        if has_deferred {
            decls.push(mcp_search_decl());
            decls.push(mcp_call_decl());
        }
    } else {
        decls.extend(
            mcp.tools()
                .iter()
                .filter(|tool| !read_only_only || super::is_mcp_tool_read_only(tool))
                .map(|tool| super::types::ToolDecl {
                    name: tool.qualified.clone(),
                    description: tool.description.clone(),
                    parameters: tool.parameters.clone(),
                }),
        );
    }
    if mcp.has_resources() {
        decls.extend(resource_tools());
    }
}

/// 子 agent 轮次的完整工具声明（按模型族路由 `edit` / `apply_patch` 与 `RoleCapabilities` 裁剪）。
pub fn turn_tools_for_subagent_model(
    surface: crate::chat::agent::ToolSurface,
    capabilities: crate::config::subagents::RoleCapabilities,
    mcp: &crate::mcp::McpToolSnapshot,
    subagents: Option<&crate::config::subagents::SubagentsSection>,
    model: Option<(&str, &str)>,
) -> Vec<super::types::ToolDecl> {
    let mut decls = builtin_tools_for_model(surface, subagents, model);
    if !capabilities.allow_web_search {
        decls.retain(|decl| decl.name != "web_search");
    }
    if capabilities.allow_mcp {
        let read_only_only = matches!(surface, crate::chat::agent::ToolSurface::Explorer);
        append_mcp_tool_decls(&mut decls, mcp, read_only_only);
    }
    decls
}

/// 旁路问答（`/btw`）的完整工具声明：只读内置工具 + 只读策略允许的 MCP 工具。
///
/// 未通过只读策略的 MCP 工具一律不声明；resources 三个工具本身只读。
pub fn turn_tools_for_btw(mcp: &crate::mcp::McpToolSnapshot) -> Vec<super::types::ToolDecl> {
    let mut decls = builtin_tools(crate::chat::agent::ToolSurface::Btw);
    append_mcp_tool_decls(&mut decls, mcp, true);
    decls
}

/// 按当前工作模式（Build / Plan）与默认 Plan 配置裁剪工具声明面。
pub fn filter_tools_for_work_mode(
    decls: Vec<super::types::ToolDecl>,
    mode: crate::chat::work_mode::WorkMode,
    has_bound_docs: bool,
    mcp: &crate::mcp::McpToolSnapshot,
) -> Vec<super::types::ToolDecl> {
    let default_cfg = crate::config::plan_mode::PlanModeConfig::default();
    filter_tools_for_work_mode_with_config(decls, mode, has_bound_docs, mcp, &default_cfg)
}

/// 按当前工作模式（Build / Plan）、绑定文档集合与用户 [`PlanModeConfig`] 裁剪工具声明面。
pub fn filter_tools_for_work_mode_with_config(
    mut decls: Vec<super::types::ToolDecl>,
    mode: crate::chat::work_mode::WorkMode,
    has_bound_docs: bool,
    mcp: &crate::mcp::McpToolSnapshot,
    plan_config: &crate::config::plan_mode::PlanModeConfig,
) -> Vec<super::types::ToolDecl> {
    match mode {
        crate::chat::work_mode::WorkMode::Build => {
            decls.retain(|d| d.name != crate::chat::work_mode::REQUEST_BUILD_TOOL);
            decls
        }
        crate::chat::work_mode::WorkMode::Plan => {
            let allow_subagent = plan_config.is_builtin_enabled("spawn_agent");
            let allow_resources = plan_config.is_builtin_enabled("mcp_resources");
            let allow_inspect = plan_config.is_builtin_enabled("inspect_command")
                && !plan_config.inspect_programs.is_empty();
            decls.retain(|d| {
                let name = d.name.as_str();
                if matches!(name, "read" | "search" | "glob")
                    || name == crate::chat::work_mode::ENTER_PLAN_TOOL
                    || name == crate::chat::work_mode::REQUEST_BUILD_TOOL
                {
                    return true;
                }
                if name == super::inspect_command::INSPECT_COMMAND_TOOL {
                    return allow_inspect;
                }
                if matches!(
                    name,
                    "web_search" | "curr_time" | ASK_TOOL | "change_directory"
                ) {
                    return plan_config.is_builtin_enabled(name);
                }
                if name == ASK_ASYNC_TOOL {
                    return plan_config.is_builtin_enabled("ask");
                }
                if matches!(
                    name,
                    "spawn_agent"
                        | "interrupt_agent"
                        | "close_agent"
                        | "list_agents"
                        | "cancel_agent_input"
                ) {
                    return allow_subagent;
                }
                if matches!(
                    name,
                    "list_resources" | "list_resource_templates" | "read_resource"
                ) {
                    return allow_resources;
                }
                if has_bound_docs && matches!(name, "edit" | "write" | "apply_patch") {
                    return true;
                }
                if name.starts_with("mcp__") {
                    return mcp.tools().iter().any(|t| {
                        t.qualified == name && super::is_mcp_tool_allowed_in_plan(t, plan_config)
                    });
                }
                false
            });
            // 动态收窄 `inspect_command` 的 program 枚举，与 Settings -> Plan Mode 配置一致。
            for decl in &mut decls {
                if decl.name == super::inspect_command::INSPECT_COMMAND_TOOL {
                    decl.parameters = inspect_command_parameters_for(&plan_config.inspect_programs);
                }
            }
            // 从 Build 轮中通过 `enter_plan` 切入 Plan 时，`request_build` 此前在 Build 装配阶段已被裁剪，
            // 这里必须补回 `request_build` 声明，确保模型在同一轮内可以正常提交审批提案。
            if !decls
                .iter()
                .any(|d| d.name == crate::chat::work_mode::REQUEST_BUILD_TOOL)
                && let Some(spec) = available_tools()
                    .iter()
                    .find(|s| s.name == crate::chat::work_mode::REQUEST_BUILD_TOOL)
            {
                decls.push(super::types::ToolDecl::from(spec));
            }
            decls
        }
    }
}

/// 当轮中从无绑定文档的 Plan 模式通过 `enter_plan(bound_docs)` 绑定计划文档后，
/// 补回该模型对应的写工具声明（`write` + `edit`/`apply_patch`），确保同轮下一步即可写入绑定文档。
pub fn ensure_plan_bound_write_tools(
    decls: &mut Vec<super::types::ToolDecl>,
    model: Option<(&str, &str)>,
) {
    let use_patch = model.is_some_and(|(provider, model_id)| {
        uses_patch_edit_surface(Some(provider), Some(model_id))
    });
    let edit_spec = if use_patch {
        apply_patch_spec()
    } else {
        edit_replace_spec()
    };
    if !decls.iter().any(|d| d.name == edit_spec.name) {
        decls.push(super::types::ToolDecl::from(&edit_spec));
    }
    if !decls.iter().any(|d| d.name == "write")
        && let Some(spec) = available_tools().iter().find(|s| s.name == "write")
    {
        decls.push(super::types::ToolDecl::from(spec));
    }
}

fn inspect_command_parameters() -> Value {
    let all: std::collections::BTreeSet<String> =
        crate::config::plan_mode::INSPECT_PROGRAMS_CATALOG
            .iter()
            .map(|(name, _)| (*name).to_string())
            .collect();
    inspect_command_parameters_for(&all)
}

fn inspect_command_parameters_for(allowed: &std::collections::BTreeSet<String>) -> Value {
    let programs: Vec<Value> = crate::config::plan_mode::INSPECT_PROGRAMS_CATALOG
        .iter()
        .filter(|(name, _)| allowed.contains(*name))
        .map(|(name, _)| Value::String((*name).to_string()))
        .collect();
    json!({
        "type": "object",
        "properties": {
            "program": {
                "type": "string",
                "enum": programs,
                "description": "Restricted read-only binary to run directly without a shell."
            },
            "args": {
                "type": "array",
                "maxItems": super::inspect_command::MAX_INSPECT_ARGS,
                "items": {
                    "type": "string",
                    "maxLength": super::inspect_command::MAX_INSPECT_ARG_CHARS
                },
                "description": "Structured argv list (for git: status, diff, log, show, rev-parse, ls-files, blame, query-only branch, worktree list; for find: no -exec/-delete/-ok)."
            },
            "cwd": {
                "type": "string",
                "description": "Optional working directory (relative to session cwd or readable absolute path)."
            }
        },
        "required": ["program", "args"],
        "additionalProperties": false
    })
}

fn enter_plan_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "reason": {
                "type": "string",
                "maxLength": crate::chat::work_mode::MAX_ENTER_PLAN_REASON_CHARS,
                "description": "Concise reason for entering read-only Plan mode."
            },
            "bound_docs": {
                "type": "array",
                "maxItems": crate::chat::work_mode::MAX_BOUND_PLAN_DOCS,
                "items": {
                    "type": "string",
                    "maxLength": crate::chat::work_mode::MAX_BOUND_DOC_PATH_CHARS
                },
                "description": "Optional workspace-relative .md/.txt plan document paths ONLY (e.g. 'docs/feature/<slug>/design.md'); absolute paths and '..' are not allowed — call `change_directory` first if targeting an external directory."
            }
        },
        "required": [],
        "additionalProperties": false
    })
}

fn request_build_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "title": {
                "type": "string",
                "maxLength": crate::chat::work_mode::MAX_REVIEW_TITLE_CHARS,
                "description": "Short title of the plan ready for user review."
            },
            "proposal": {
                "type": "string",
                "maxLength": crate::chat::work_mode::MAX_REVIEW_PROPOSAL_CHARS,
                "description": "Complete proposal summary when no bound plan documents are used."
            },
            "files": {
                "type": "array",
                "maxItems": crate::chat::work_mode::MAX_BOUND_PLAN_DOCS,
                "items": {
                    "type": "string",
                    "maxLength": crate::chat::work_mode::MAX_BOUND_DOC_PATH_CHARS
                },
                "description": "Workspace-relative bound plan document paths to verify and submit for user approval."
            }
        },
        "required": ["title"],
        "additionalProperties": false
    })
}

/// `read` 参数 schema。
fn read_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": "File or directory path; relative paths resolve against the current session working directory."
            },
            "offset": {
                "type": "integer",
                "minimum": 1,
                "description": "1-based first line to read (default 1)."
            },
            "limit": {
                "type": "integer",
                "minimum": 1,
                "description": format!("Maximum number of lines to return (default and cap {MAX_READ_LINES}).")
            }
        },
        "required": ["path"],
        "additionalProperties": false
    })
}

/// `search` 参数 schema。
fn search_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "pattern": {
                "type": "string",
                "description": "Regular expression, or a literal string when `literal` is true."
            },
            "path": {
                "type": "string",
                "description": "Directory or file to search (default '.' = current session working directory); absolute paths may point anywhere."
            },
            "include": {
                "type": "string",
                "description": "Glob filter applied to candidate paths, e.g. '*.rs' or 'src/**/*.ts'."
            },
            "literal": {
                "type": "boolean",
                "description": "Treat `pattern` as a literal string instead of a regular expression."
            },
            "case_sensitive": {
                "type": "boolean",
                "description": "Match case sensitively (default false = case insensitive)."
            },
            "limit": {
                "type": "integer",
                "minimum": 1,
                "description": format!("Maximum number of matches to return (default and cap {MAX_SEARCH_RESULTS}).")
            }
        },
        "required": ["pattern"],
        "additionalProperties": false
    })
}

fn glob_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "pattern": {
                "type": "string",
                "description": "Glob pattern to match file paths, e.g. '**/*.rs', 'src/**/*.ts', or '*.md'."
            },
            "path": {
                "type": "string",
                "description": "Directory to search (default '.' = current session working directory); absolute paths may point anywhere readable."
            },
            "limit": {
                "type": "integer",
                "minimum": 1,
                "maximum": super::MAX_GLOB_RESULTS_CAP,
                "description": format!("Maximum number of file paths to return (default {}, cap {}).", super::MAX_GLOB_RESULTS, super::MAX_GLOB_RESULTS_CAP)
            }
        },
        "required": ["pattern"],
        "additionalProperties": false
    })
}

/// `web_search` 参数 schema：`query` / `queries` 均为可选，运行时至少提供一个。
fn web_search_parameters() -> Value {
    use super::web_search::{
        DEFAULT_NUM_RESULTS, MAX_NUM_RESULTS, MAX_QUERIES, MAX_QUERY_CHARS, MIN_NUM_RESULTS,
    };
    json!({
        "type": "object",
        "properties": {
            "query": {
                "type": "string",
                "description": format!(
                    "Single search query (1-{MAX_QUERY_CHARS} chars). Provide either `query` or `queries`."
                )
            },
            "queries": {
                "type": "array",
                "minItems": 1,
                "maxItems": MAX_QUERIES,
                "items": { "type": "string" },
                "description": format!(
                    "Batch of 1-{MAX_QUERIES} search queries executed concurrently in a single call. \
                     Use this when you need to look up multiple topics or angles at once."
                )
            },
            "num_results": {
                "type": "integer",
                "minimum": MIN_NUM_RESULTS,
                "maximum": MAX_NUM_RESULTS,
                "description": format!(
                    "Maximum number of results per query ({MIN_NUM_RESULTS}-{MAX_NUM_RESULTS}, default {DEFAULT_NUM_RESULTS})."
                )
            },
            "type": {
                "type": "string",
                "enum": ["auto", "fast", "deep"],
                "description": "Search depth mode: `auto` (default), `fast`, or `deep`."
            }
        },
        "required": [],
        "additionalProperties": false
    })
}

/// `edit` 精确/宽容替换参数 schema（支持单处 `old_string`/`new_string` 与同文件原子批量 `edits[]`）。
fn edit_replace_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": "Target file path; relative paths resolve against the current session working directory."
            },
            "old_string": {
                "type": "string",
                "description": "Exact text to find and replace (single-edit mode; omit when using `edits`). Preserve indentation and omit line-number prefixes such as `1: ` from `read` output."
            },
            "new_string": {
                "type": "string",
                "description": "Replacement text (single-edit mode; must differ from `old_string`)."
            },
            "replace_all": {
                "type": "boolean",
                "description": "Replace every occurrence of `old_string` when true; when false (default), `old_string` must match uniquely."
            },
            "edits": {
                "type": "array",
                "minItems": 1,
                "maxItems": 64,
                "description": "Batch multiple sequential replacements in this single file atomically in one call (mutually exclusive with top-level `old_string`/`new_string`). Each item operates on the result of the previous item; if any item fails to match uniquely, zero changes are written.",
                "items": {
                    "type": "object",
                    "properties": {
                        "old_string": {
                            "type": "string",
                            "description": "Exact text to find and replace."
                        },
                        "new_string": {
                            "type": "string",
                            "description": "Replacement text."
                        },
                        "replace_all": {
                            "type": "boolean",
                            "description": "Replace every occurrence of `old_string` when true (default false)."
                        }
                    },
                    "required": ["old_string", "new_string"],
                    "additionalProperties": false
                }
            },
            "read_version": {
                "type": "string",
                "description": "Optional `file_version` token from `read`. The session tracks read/written versions automatically."
            }
        },
        "required": ["path"],
        "additionalProperties": false
    })
}

/// `apply_patch` 参数 schema：`patch` 与可选 `read_versions`。
fn apply_patch_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "patch": {
                "type": "string",
                "description": "Complete patch text from '*** Begin Patch' to '*** End Patch'."
            },
            "read_versions": {
                "type": "object",
                "description": "Optional map of path (as written in the patch) to a `file_version` \
                              returned by `read`. The session tracks read/written versions automatically; \
                              when supplied, entries are still checked against the recorded version.",
                "additionalProperties": { "type": "string" }
            }
        },
        "required": ["patch"],
        "additionalProperties": false
    })
}

/// `write` 参数 schema。
fn write_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": "Target file path; relative paths resolve against the current session working directory."
            },
            "content": {
                "type": "string",
                "description": "Complete new file content (empty string clears the file)."
            },
            "read_version": {
                "type": "string",
                "description": "Optional `file_version` token from `read`. The session tracks \
                              read/written versions automatically; when supplied, it is still \
                              checked against the recorded version."
            }
        },
        "required": ["path", "content"],
        "additionalProperties": false
    })
}

/// `exec_command` 参数 schema。
fn exec_command_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "cmd": {
                "type": "string",
                "description": "Shell command to run verbatim; blank commands are rejected."
            },
            "workdir": {
                "type": "string",
                "description": "Working directory (default: the current session working directory); relative paths resolve against the current session working directory."
            },
            "shell": {
                "type": "string",
                "description": "Shell program to use (default: the platform shell)."
            },
            "login": {
                "type": "boolean",
                "description": "Start a login shell so the user's PATH and aliases apply (default true; pass false for a bare non-login shell)."
            },
            "tty": {
                "type": "boolean",
                "description": "Run in a dedicated pseudo terminal so the command can be driven with `write_stdin` (default false)."
            },
            "background": {
                "type": "boolean",
                "description": "Run the command in the background and return immediately (useful for dev servers and long-running builds). You will be notified automatically via `<background-result kind=\"shell\">` when it completes. DO NOT poll for completion."
            },
            "timeout_ms": {
                "type": "integer",
                "minimum": 1,
                "maximum": MAX_TIMEOUT_MS,
                "description": format!("Optional timeout in milliseconds (default {DEFAULT_FOREGROUND_TIMEOUT_MS} for foreground commands). When it expires, a foreground command moves to the background without being killed and notifies you on completion; a `background: true` command is stopped on expiry.")
            },
            "max_output_tokens": {
                "type": "integer",
                "minimum": 1,
                "maximum": MAX_OUTPUT_TOKENS,
                "description": format!("Approximate token budget for the returned output (max {MAX_OUTPUT_TOKENS}); the rest stays readable with `write_stdin`.")
            },
            "sandbox_permissions": {
                "type": "string",
                "enum": ["use_default", "with_additional_permissions", "require_escalated"],
                "description": "Sandbox posture for this command. `require_escalated` asks the user to run it without the sandbox; `with_additional_permissions` asks for extra network or writable roots for this command only."
            },
            "justification": {
                "type": "string",
                "description": "Short user-facing reason for the escalation request; required for both request kinds and never shown back to the model."
            },
            "prefix_rule": {
                "type": "array",
                "items": {"type": "string"},
                "description": "Optional command prefix (1-6 tokens) that may be approved for the rest of the session; only valid with `require_escalated`."
            },
            "additional_permissions": {
                "type": "object",
                "description": "Extra permissions for this command only; only valid with `with_additional_permissions`. Each list allows at most 16 entries and 4096 bytes; deny-only requests are applied without approval.",
                "properties": {
                    "network": {
                        "type": "object",
                        "properties": {"enabled": {"type": "boolean"}},
                        "additionalProperties": false
                    },
                    "file_system": {
                        "type": "object",
                        "properties": {
                            "read": {
                                "type": "array",
                                "items": {"type": "string"},
                                "description": "Absolute paths to grant read access inside writable roots for this command."
                            },
                            "write": {
                                "type": "array",
                                "items": {"type": "string"},
                                "description": "Absolute paths to grant write access for this command (max 16 entries)."
                            },
                            "deny": {
                                "type": "array",
                                "items": {"type": "string"},
                                "description": "Absolute paths or globs to deny for this command; deny wins over read/write and needs no approval."
                            }
                        },
                        "additionalProperties": false
                    }
                },
                "additionalProperties": false
            }
        },
        "required": ["cmd"],
        "additionalProperties": false
    })
}

/// `write_stdin` 参数 schema。
fn write_stdin_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "session_id": {
                "type": "integer",
                "minimum": 1,
                "description": "Process session id returned by `exec_command`."
            },
            "chars": {
                "type": "string",
                "description": "Bytes to write to stdin; empty (default) only reads new output. No newline is appended."
            },
            "terminate": {
                "type": "boolean",
                "description": "Stop the process instead of writing (default false); cannot be combined with non-empty `chars`."
            },
            "yield_time_ms": {
                "type": "integer",
                "minimum": 0,
                "maximum": MAX_YIELD_MS,
                "description": format!("How long to wait for new output (default {DEFAULT_STDIN_YIELD_MS}, max {MAX_YIELD_MS}).")
            },
            "max_output_tokens": {
                "type": "integer",
                "minimum": 1,
                "maximum": MAX_OUTPUT_TOKENS,
                "description": format!("Approximate token budget for the returned output (max {MAX_OUTPUT_TOKENS}).")
            }
        },
        "required": ["session_id"],
        "additionalProperties": false
    })
}

/// `update_plan` 参数 schema。
fn update_plan_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "explanation": {
                "type": "string",
                "description": format!("Optional short explanation of the change (max {MAX_EXPLANATION_CHARS} characters).")
            },
            "plan": {
                "type": "array",
                "maxItems": MAX_PLAN_STEPS,
                "description": format!("Complete plan; replaces the previous one (max {MAX_PLAN_STEPS} steps, empty array clears it)."),
                "items": {
                    "type": "object",
                    "properties": {
                        "step": {
                            "type": "string",
                            "description": format!("Short step description (max {MAX_STEP_CHARS} characters).")
                        },
                        "status": {
                            "type": "string",
                            "enum": ["pending", "in_progress", "completed"],
                            "description": "Step status; at most one step may be `in_progress`."
                        }
                    },
                    "required": ["step", "status"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["plan"],
        "additionalProperties": false
    })
}

/// `ask` 参数 schema。
fn ask_parameters() -> Value {
    ask_questions_parameters()
}

/// `ask_async` 参数 schema（与 `ask` 共用 questions 结构）。
fn ask_async_parameters() -> Value {
    ask_questions_parameters()
}

/// `ask` / `ask_async` 共用的 questions 参数 schema。
fn ask_questions_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "questions": {
                "type": "array",
                "minItems": 1,
                "maxItems": MAX_ASK_QUESTIONS,
                "description": "Questions to show the user, in order. Prefer 1.",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": {
                            "type": "string",
                            "description": format!(
                                "Optional stable identifier used to map answers (auto-assigned as q1..qN if omitted; max {MAX_ASK_ID_CHARS} ASCII letters/digits/underscores/hyphens)."
                            )
                        },
                        "header": {
                            "type": "string",
                            "description": format!("Short tab label (recommended <= 16 characters, max {MAX_ASK_HEADER_CHARS}; longer labels are ellipsized in the tab bar).")
                        },
                        "question": {
                            "type": "string",
                            "description": format!("Self-contained question text (max {MAX_ASK_QUESTION_CHARS} characters).")
                        },
                        "multi_select": {
                            "type": "boolean",
                            "description": "Allow selecting more than one option (default false)."
                        },
                        "options": {
                            "type": "array",
                            "maxItems": MAX_ASK_OPTIONS,
                            "description": format!(
                                "0-{MAX_ASK_OPTIONS} choices. Put the recommended one first. Do not add an 'Other' option: the client adds free-form input automatically."
                            ),
                            "items": {
                                "type": "object",
                                "properties": {
                                    "label": {
                                        "type": "string",
                                        "description": format!("Concise option title (recommended 1-5 words or <= 60 characters, max {MAX_ASK_LABEL_CHARS}).")
                                    },
                                    "description": {
                                        "type": "string",
                                        "description": format!("Optional explanation of trade-offs or implications (recommended <= 240 characters, max {MAX_ASK_DESC_CHARS}).")
                                    },
                                    "preview": {
                                        "type": "string",
                                        "description": format!(
                                            "Optional Markdown preview rendered in the preview pane when this option is focused (code blocks, tables, bullet summaries, diffs, or clean ASCII diagrams — keep horizontal borders pure lines, never embed titles inside ┌─┐/├─┤/└─┘ borders). Use only when visual comparison helps; omit for simple text choices. Max {MAX_ASK_PREVIEW_BYTES} bytes."
                                        )
                                    }
                                },
                                "required": ["label"],
                                "additionalProperties": false
                            }
                        }
                    },
                    "required": ["header", "question"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["questions"],
        "additionalProperties": false
    })
}

/// `curr_time` 参数 schema（严格空对象）。
fn curr_time_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {},
        "required": [],
        "additionalProperties": false
    })
}

/// `change_directory` 参数 schema。
fn change_directory_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "directory": {
                "type": "string",
                "minLength": 1,
                "description": "Target working directory path (absolute, relative to current directory, or `~`)."
            },
            "reason": {
                "type": "string",
                "description": "Optional short reason for switching directories (shown if approval is required)."
            }
        },
        "required": ["directory"],
        "additionalProperties": false
    })
}

#[cfg(test)]
mod tests;
