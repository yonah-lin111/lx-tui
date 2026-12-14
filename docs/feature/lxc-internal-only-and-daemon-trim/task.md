# `lxc` 仅限 `lx` 内部打开与 Daemon 外部冗余精简任务清单

> 状态：**已合并至 `dev`（已完成 Phase 1–6 全部任务、Review 修复与定向验证）**  
> 关联设计文档：`docs/feature/lxc-internal-only-and-daemon-trim/design.md`  
> 日期：2026-12-14

---

## Phase 1：移除独立 `lxc` 二进制与外部包装脚本

- [x] **T1.1 移除 `Cargo.toml` 中的 `[[bin]] name = "lxc"`**
  - 文件：`Cargo.toml`（L17-20）
  - 变更：删除 `[[bin]] name = "lxc"` 配置及上方注释，仅保留 `lx-tui` 与 `lx`。
- [x] **T1.2 删除开发态包装脚本 `scripts/lxc`**
  - 文件：`scripts/lxc`
  - 变更：直接删除该文件。

---

## Phase 2：CLI 入口守卫与帮助文案收口

- [x] **T2.1 改造 `src/cli/mod.rs`：删除 `lxc` 二进制分支并增加 `LX_TUI_PANE` 守卫**
  - 文件：`src/cli/mod.rs`
  - 变更：
    - 新增常量 `pub const CHAT_REQUIRES_LX_PANE_ERROR: &str`（英文提示文案）。
    - 删除 `pub fn is_lxc_binary`（L31-45）与 `fn parse_lxc_cli`（L167-193）。
    - 修改 `parse_cli_with_nested`：
      - 删除 `is_lxc_binary(argv0)` 分支；
      - `"chat" | "agent"` 分支先调用 `parse_chat_with_cmd(tail, "lx chat", HelpTopic::Chat)?`，若结果为 `CliAction::Chat(_)` 且 `!nested_pane`，返回 `Err(CHAT_REQUIRES_LX_PANE_ERROR.to_string())`；`CliAction::Help(_)` 照常放行。
- [x] **T2.2 精简并更新 `src/cli/help.rs`**
  - 文件：`src/cli/help.rs`
  - 变更：
    - 删除 `HelpTopic::Lxc` 枚举项、`parse_help` 中的 `"lxc"` 分支、`help_text` 中的 `HelpTopic::Lxc` 分支以及 `const LXC_HELP`。
    - 更新 `ROOT_HELP` 与 `CHAT_HELP` 的 `Notes` 段落，明确 `lxc` / `lx chat` 仅限在 `lx-tui` 内部窗格运行。
- [x] **T2.3 精简 `src/main.rs`：移除 `error_prefix` 与 `run_standalone_lx` 的 Daemon 启动停顿**
  - 文件：`src/main.rs`
  - 变更：
    - 移除 `is_lxc_binary` 导入与 `error_prefix()`，顶层错误统一使用 `"lx-tui"` 前缀。
    - 从 `run_standalone_lx` 中删除 `announce_daemon_startup(persistence.database_path().as_deref());`（消除内部 `lxc` 窗格 400ms 停顿与闪字）。
    - 保留 `run_tui` 中的 `announce_daemon_startup(...)`。

---

## Phase 3：PTY Shim 加固、`PATH` 前置与内置命令探测简化

- [x] **T3.1 改造 `src/pty/mod.rs`**
  - 文件：`src/pty/mod.rs`
  - 变更：
    - 删除 `pub fn resolve_host_lxc_exe`（L58-64）。
    - 简化 `ensure_pane_lxc_bin_dir`：直接取 `host.host_exe.as_ref()?` 传给 `write_pane_lxc_shim`。
    - 加固 `write_pane_lxc_shim`（Unix `lxc` 与 Windows `lxc.cmd`）：
      - 移除同目录 `lxc` / `lxc.exe` 探测分支；
      - 先放行 `-V` / `--version` / `version` 与 `-h` / `--help` / `help`；
      - 对其余调用强制校验 `LX_TUI_PANE` 非空且不为 `"0"`，否则向 stderr 输出英文错误并 `exit 1`；
      - `chat` / `agent` 直接转发，其他参数前置 `chat` 转发给 `$host_exe`。
    - 将 `append_dir_to_path_env` 重构为 `prepend_dir_to_path_env`：把 `<user_data_root>/bin` 置于 `PATH` 头部并对已有重复项去重；同步更新 `PtySession::spawn_with_host` 中的调用与注释。
- [x] **T3.2 简化 `src/detect/mod.rs`**
  - 文件：`src/detect/mod.rs`
  - 变更：
    - 简化 `resolve_builtin_lx_command_with(current_exe: Option<PathBuf>) -> Option<String>`：移除外部 `PATH` 查找与 `resolve_host_lxc_exe` 分支，直接通过 `crate::pty::resolve_host_lx_exe(current_exe)` 返回 `'<host_exe>' chat`。
    - 修改 `installed_agents_with`：跳过 `AgentKind::Lx`，不再扫描外部 `PATH` 中的 `lxc`；`installed_agents_with_builtin_lx` 始终通过 `with_builtin_lx_cmd` 在首位注入内置命令。
    - 保留 `launch_names(AgentKind::Lx) => &["lxc", "lx", "lx-tui"]`（保证内部窗格进程检测与历史布局兼容）。
- [x] **T3.3 核对并更新调用点注释**
  - 文件：`src/db/service/layout.rs`、`src/app/update/pane/runtime.rs`（`src/event/chat/web/report.rs` 经核对无需修改）
  - 变更：核对 `resolve_builtin_lx_command()` 调用签名兼容，更新过时注释中关于“独立 `lxc` 二进制”的描述。

---

## Phase 4：单测与集成测试更新

- [x] **T4.1 更新 CLI 单测**
  - 文件：`src/cli/tests/args_and_help_tests.rs`、`src/cli/daemon.rs`
  - 变更：
    - 移除旧 `is_lxc_binary`、`parse_cli(["lxc", ...])`、`HelpTopic::Lxc`、`parse_cli(["lxc", "daemon", ...])` 用例。
    - 新增测试：
      - 外部终端（`nested_pane = false`）执行 `lx chat`、`lx chat -s s1`、`lx agent` 返回 `Err(CHAT_REQUIRES_LX_PANE_ERROR)`；
      - 外部终端执行 `lx chat --help`、`lx agent -h`、`lx help chat` 正常返回 `Ok(CliAction::Help(HelpTopic::Chat))`；
      - 内部窗格（`nested_pane = true`）执行 `lx`、`lx chat`、`lx chat -s s1 --entry hybrid`、`lx agent` 均正常返回 `Ok(CliAction::Chat(...))`；
      - 外部终端执行 `lx`、`lx exec`、`lx daemon status` 等无头子命令不受影响。
- [x] **T4.2 更新 PTY 单测**
  - 文件：`src/pty/tests.rs`
  - 变更：
    - 删除 `resolve_host_lxc_exe_*` 测试。
    - 更新 `write_pane_lxc_shim` 测试：验证脚本不再包含同目录 `lxc` 探测，且包含 `LX_TUI_PANE` 守卫与 `chat` 转发逻辑。
    - 将 `append_dir_to_path_env` 测试更新为 `prepend_dir_to_path_env`：覆盖空 `PATH`、未包含时前置到头部、已在头部返回 `None`、已存在但位于靠后位置时提升到头部并去重。
- [x] **T4.3 更新 Detect 单测**
  - 文件：`src/detect/tests.rs`
  - 变更：
    - 更新 `resolve_builtin_lx_command_with` 用例（直接返回 `'<host_exe>' chat`，无 `find` 参数）。
    - 更新 `installed_agents_with` 用例，验证即便外部 `PATH` 存在 `lxc` 也不会被扫入外部列表，必须由 `installed_agents_with_builtin_lx` 注入宿主命令。
- [x] **T4.4 迁移并补充集成测试**
  - 文件：`tests/lx_plan_indent_agent_state_osc_and_flexoki_palette_verify.rs`、`tests/cursor_steady.rs`、`tests/lx_cwd_switch_e2e.rs`、`tests/lx_message_ux_and_wait_filtering_verify.rs`、`tests/lx_paste.rs`、`tests/lx_tool_error_edit_and_subagent_reliability_verify.rs`
  - 变更：
    - 将 `spawn_nested_with_outer` 的 `env!("CARGO_BIN_EXE_lxc")` + `&[]` 改为 `env!("CARGO_BIN_EXE_lx-tui")` + `&["chat"]`（保持 `LX_TUI_PANE=1`），`spawn_session` 及另外 5 个 `lx chat` PTY 集成测试补齐 `LX_TUI_PANE=1`。
    - 新增外部拒绝端到端测试：覆盖 `lx-tui chat` / `lx-tui agent` 在无 `LX_TUI_PANE`、空串、空白、`0`、`false` 下均非零退出，以及 `lx-tui chat --help` 与 `lx-tui daemon --help` 正常退出。

---

## Phase 6：Code Review（P1–P3）修复回溯

> 关联审查报告：`docs/feature/lxc-internal-only-and-daemon-trim/review.md`

- [x] **R1（P1-1）**：`src/agent_session/mod.rs` 新增 `split_windows_command_tokens`（`#[cfg(windows)]` 保留反斜杠字面量），并补充 `src/agent_session/tests.rs` 跨平台与带空格引号路径单测。
- [x] **R2（P1-2 & P2-1 & P2-2 & P3-1）**：`src/pty/mod.rs` 统一 `is_lx_tui_pane_value` / `is_lx_tui_pane_env_active` 并在 `main.rs` / `standalone_osc.rs` / `db/paths.rs` 复用；shim 守卫前全参扫描 `-h`/`--help`、Windows `.cmd` 增加 `DisableDelayedExpansion` + `not exist` 回退 + `if not defined` 防护；`ensure_pane_lxc_bin_dir` 失败补 `tracing::warn!`；`src/cli/help.rs` `ROOT_HELP` 补注 `inside an lx-tui pane`；`src/main.rs` `run_standalone_lx` 补 `debug_assert!`。
- [x] **R3（P2-3 & P2-4）**：补齐 `src/pty/tests.rs`（含 Windows shim 脚本文本、外部 `chat --help` / `agent -h` / 假值守卫、`agent` 转发）、`src/detect/tests.rs` 串联测试、E2E `agent`/`daemon` 校验，并同步更新 `design.md`、`task.md`、`review.md`。

---

## Phase 5：定向校验与收尾

- [x] **T5.1 运行格式与 Clippy 校验**
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
- [x] **T5.2 运行定向单测与集成测试**
  - `cargo test --lib cli::`
  - `cargo test --lib pty::`
  - `cargo test --lib detect::`
  - `cargo test --lib db::service::layout::`
  - `cargo test --lib event::chat::web::`
  - `cargo test --test lx_plan_indent_agent_state_osc_and_flexoki_palette_verify`
  - `cargo test --test lx_paste`、`cargo test --test cursor_steady`（同步为其余 `lx chat` PTY 集成测试补齐 `LX_TUI_PANE=1`）
- [ ] **T5.3 交付用户实机确认清单**
  - 外部终端运行 `cargo run -- chat` / `cargo run -- chat --help` / `cargo run`；
  - `lx-tui` 内部窗格运行 `lxc` / `lx` / `lx chat` / `New agent` 并确认无 400ms 停顿且多窗格 Daemon 同步正常。
