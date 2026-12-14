# `lxc` 仅限 `lx` 内部打开与 Daemon 外部冗余精简 — 代码审查报告

> 审查范围：`git diff dev...HEAD`（分支 `feat/lxc-internal-only-and-daemon-trim`，工作区 `.worktrees/lxc-internal-only-and-daemon-trim`）  
> 审查方式：3 路并行 `explore` 只读对抗审查（CLI/Main/Daemon、PTY shim/`detect`/恢复链路、测试与文档规范）  
> 日期：2026-12-14  
> 关联文档：`docs/feature/lxc-internal-only-and-daemon-trim/design.md`、`docs/feature/lxc-internal-only-and-daemon-trim/task.md`

---

## 问题总览（按 P0–P3 排序）

| 级别 | 编号 | 关键点 | 涉及文件 | 状态 |
| --- | --- | --- | --- | --- |
| **P0** | — | 无阻断性安全/数据损坏/编译失败问题 | — | — |
| **P1** | **P1-1** | Windows 下 `split_command_tokens` 使用 POSIX `shlex::split` 破坏 `'<host_exe>' chat` 反斜杠路径 | `src/agent_session/mod.rs`、`src/agent_session/tests.rs` | **已修复** |
| **P1** | **P1-2** | PTY `lxc` shim 在外部终端误拦截 `lxc chat --help` / `lxc agent -h` / `lxc -s s1 --help` | `src/pty/mod.rs`、`src/pty/tests.rs` | **已修复** |
| **P2** | **P2-1** | `LX_TUI_PANE` 判真逻辑分散且对空白及假值字符串（`" "`/`"false"`/`"no"`/`"off"`）失守 | `src/pty/mod.rs`、`src/main.rs`、`src/event/standalone_osc.rs`、`src/db/paths.rs` | **已修复** |
| **P2** | **P2-2** | Windows `lxc.cmd` shim 在 `LX_TUI_HOST_EXE` 指向失效路径时未回退 `{fallback}`，且缺少 `DisableDelayedExpansion` 与 `if not defined` 防护 | `src/pty/mod.rs`、`src/pty/tests.rs` | **已修复** |
| **P2** | **P2-3** | `design.md` / `task.md` 与实际改动存在清单偏差与两项未落地承诺（`run_standalone_lx` 防御断言、Windows shim 脚本文本单测） | `docs/feature/lxc-internal-only-and-daemon-trim/design.md`、`task.md`、`src/main.rs` | **已修复** |
| **P2** | **P2-4** | 测试覆盖缺口：`lxc agent` shim 分派、E2E `lx-tui agent` 被拒与 `lx daemon --help` 存活、`detect` 串联验证、带空格引号路径恢复 | `src/pty/tests.rs`、`src/detect/tests.rs`、`src/agent_session/tests.rs`、`tests/lx_plan_indent_agent_state_osc_and_flexoki_palette_verify.rs` | **已修复** |
| **P3** | **P3-1** | `ensure_pane_lxc_bin_dir` 失败静默吞错缺少 `tracing::warn!`；`ROOT_HELP` 的 `chat` 行未标注“仅限 `lx-tui` 窗格内” | `src/pty/mod.rs`、`src/cli/help.rs` | **已修复** |

---

## 详细分析与修复方案

### P1-1：Windows 下 `split_command_tokens` 使用 POSIX `shlex::split` 破坏 `'<host_exe>' chat` 路径

- **位置**：`src/agent_session/mod.rs:62-65`、`src/detect/mod.rs:80-88`、`src/db/service/layout.rs:135-141`
- **错误原因**：
  本次改造将 `detect::resolve_builtin_lx_command()` 收敛为始终返回 `'<host_exe>' chat`（不再返回裸 `"lxc"`）。在 Windows 上 `platform::shell_quote_path` 返回 `"C:\Users\...\lx.exe" chat`（双引号包裹且不转义 `\`）。然而布局恢复（`strip_resume_args`）与会话恢复（`build_resume_command`）都调用 `split_command_tokens`，其内部无条件使用 POSIX 语义的 `shlex::split`，会将双引号中的 `\` 当成转义符吞掉，导致 `"C:\Users\...\lx.exe"` 被破坏为 `C:Users...lx.exe`，Windows 下内置 `lx` 窗格的布局与 `--session` 恢复全部失效。
- **修复方案**：
  在 `src/agent_session/mod.rs` 新增独立纯函数 `split_windows_command_tokens(command: &str) -> Vec<String>`（按 Windows 双引号规则分词：保留反斜杠字面量，仅将 `\"` 视为转义双引号，支持空格包裹），并在 `split_command_tokens` 中以 `#[cfg(windows)]` 分派调用；在 `src/agent_session/tests.rs` 直接对 `split_windows_command_tokens` 与带空格引号路径做跨平台单测。

### P1-2：PTY `lxc` shim 在外部终端误拦截 `lxc chat --help` / `lxc agent -h` / `lxc -s s1 --help`

- **位置**：`src/pty/mod.rs:99-113`（Windows `lxc.cmd`）、`src/pty/mod.rs:140-159`（Unix `lxc`）
- **错误原因**：
  Rust 侧 `parse_chat_with_cmd` 扫描全部参数，只要任意位置出现 `-h` / `--help` 就返回 `CliAction::Help(HelpTopic::Chat)` 并在外部终端放行。但 Unix/Windows shim 均只在 `LX_TUI_PANE` 守卫**之前**检查第 1 个参数（`${1:-}` / `%~1`），导致在外部终端执行 `lxc chat --help`、`lxc agent -h`、`lxc -s s1 --help` 时全部落入 `outside_pane` 并以退出码 `1` 报错，与 `lx chat --help` 语义不一致。
- **修复方案**：
  - Unix shim 在进入 `LX_TUI_PANE` 守卫前遍历 `"$@"`，只要任一参数为 `-h` / `--help`（或首参数为 `help`）立即 `exec "$host_exe" chat --help`；
  - Windows `lxc.cmd` 同样在守卫前循环遍历 `%*` 检查 `-h` / `--help`（及 `%~1 == help`）并跳转 `:chat_help`；
  - 抽取纯函数 `render_pane_lxc_shim_unix(fallback_raw: &str)` 与 `render_pane_lxc_shim_windows(fallback_raw: &str)`，使两端脚本模板都能在任意平台上通过单元测试断言。

### P2-1：`LX_TUI_PANE` 判真逻辑分散且对空白与假值字符串失守

- **位置**：`src/main.rs:42-43`、`src/pty/mod.rs:105-106,148`、`src/event/standalone_osc.rs:22-26`、`src/db/paths.rs:53-54,99-100`
- **错误原因**：
  代码库多处重复写 `!val.is_empty() && val != "0"`。若外部终端设置了 `LX_TUI_PANE=" "`（纯空白）、`LX_TUI_PANE="false"`、`LX_TUI_PANE="no"` 或 `LX_TUI_PANE="off"`，都会被误判为 `true`，从而绕过外部终端拦截或将无参 `lx` 误路由进单窗格模式。
- **修复方案**：
  在 `src/pty/mod.rs` 统一提供 `pub fn is_lx_tui_pane_value(val: &OsStr) -> bool` 与 `pub fn is_lx_tui_pane_env_active() -> bool`（裁剪空白后，大小写不敏感地排除 `"" | "0" | "false" | "no" | "off"`）；`src/main.rs`、`src/event/standalone_osc.rs`、`src/db/paths.rs` 全部复用该函数；Unix 与 Windows shim 脚本同步裁剪空白并拒绝 `0`/`false`/`no`/`off`。

### P2-2：Windows `lxc.cmd` shim 回退路径与 cmd 边界防护不完整

- **位置**：`src/pty/mod.rs:94-98,105-106`
- **错误原因**：
  1. `LX_TUI_HOST_EXE` 非空但指向已失效/已删除文件时，Windows shim 仅判断 `== ""` 而不回退 `{fallback}`，直接 `exit /b 127`（与 Unix `[ ! -x "$host_exe" ]` 回退行为不一致）；
  2. `setlocal` 未启用 `DisableDelayedExpansion`，路径含 `!` 时可能被误展开；
  3. `if "%LX_TUI_PANE%"==""` 在环境变量含 `"` 时会触发 `cmd.exe` 语法错误。
- **修复方案**：
  改为 `setlocal DisableDelayedExpansion`、`if not exist "%LX_SHIM_HOST%" set "LX_SHIM_HOST={fallback}"`、先 `if not defined LX_TUI_PANE goto :outside_pane` 再用安全字符串清洗比对假值，并通过 `render_pane_lxc_shim_windows` 单测验证。

### P2-3：`design.md` / `task.md` 与实际代码清单及承诺不一致

- **位置**：`docs/feature/lxc-internal-only-and-daemon-trim/design.md:89-106,378-393`、`task.md:64,91-95,111`、`src/main.rs:120-158`
- **错误原因**：
  1. 遗漏了实际修改的 `src/app/update/pane/runtime.rs`、`tests/lx_plan_indent_...rs:223`（`spawn_session`）以及另外 5 个补齐 `LX_TUI_PANE=1` 的 PTY 集成测试；
  2. `design.md` 承诺在 `run_standalone_lx` 添加防御性守卫、并对 Windows `lxc.cmd` 生成文本加单测，但尚未落地；
  3. `task.md` T3.3 列出了未改动的 `src/event/chat/web/report.rs`；`design.md` 标注 `src/cli/daemon.rs` 行号为 `L672-681`（实为 `L672-680`）。
- **修复方案**：
  落地 `run_standalone_lx` 中的 `debug_assert!(lx_tui::pty::is_lx_tui_pane_env_active(), ...)` 与 Windows shim 脚本文本单测，并同步修正 `design.md` 与 `task.md` 的改动文件清单、行号及 Review 修复清单。

### P2-4：测试覆盖缺口

- **位置**：`src/pty/tests.rs`、`src/detect/tests.rs`、`src/agent_session/tests.rs`、`tests/lx_plan_indent_agent_state_osc_and_flexoki_palette_verify.rs`
- **错误原因**：
  缺少对 `lxc chat --help` / `lxc agent -h` / `lxc -s s1 --help` 外部放行、`LX_TUI_PANE=false|no|off|" "` 拒绝、`lxc agent` 经 shim 转发、Windows shim 脚本文本断言、Windows/带空格引号路径恢复、`detect` 串联验证以及 E2E `lx-tui agent` 被拒与 `lx-tui daemon --help` 存活的测试覆盖。
- **修复方案**：在对应测试文件中逐一补全上述单元与端到端测试。

### P3-1：`ensure_pane_lxc_bin_dir` 失败静默吞错与 `ROOT_HELP` 摘要落差

- **位置**：`src/pty/mod.rs:61-66`、`src/cli/help.rs:100`
- **错误原因**：
  1. `ensure_pane_lxc_bin_dir` 对 `write_pane_lxc_shim(...).ok()?` 静默丢弃错误，权限或磁盘异常时无日志可查；
  2. `ROOT_HELP` 的 `chat` 摘要未注明“仅限 `lx-tui` 内部窗格”，与 `CHAT_HELP` 存在轻微落差。
- **修复方案**：
  1. `ensure_pane_lxc_bin_dir` 失败时调用 `tracing::warn!(target: "lx::pty", %error, ...)`；
  2. `src/cli/help.rs:100` 更新为 `Launch the standalone lx agent window inside an lx-tui pane (alias: agent)`。
