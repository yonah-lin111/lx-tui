# `lxc` 仅限 `lx` 内部打开与 Daemon 外部冗余精简设计文档

> 状态：**已合并至 `dev`（已完成 3 路对抗审查与 P1–P3 修复及定向自动化验证）**  
> 关联任务清单：`docs/feature/lxc-internal-only-and-daemon-trim/task.md`  
> 日期：2026-12-14  
> 数据库 Schema：无变更（不触及 `SCHEMA_VERSION` 与任何迁移脚本）  
> 参考规范：`docs/standards/project-directory-structure.md`、`docs/standards/code-writing-standards.md`

---

## 1. 背景、现状代码实证与目标边界

### 1.1 现状问题与代码实证

经 `codegraph` 与 `codebase-memory-mcp` 检索核实（覆盖度校验 `no_recorded_issue` / `metadata_match`），当前代码库为支持在任意外部终端直接启动独立内嵌 `lx` 对话窗口，保留了以下多处外部入口与配套逻辑：

| 类别 | 现状代码实证位置 | 问题 / 冗余说明 |
| --- | --- | --- |
| **独立 `lxc` 二进制编译产物** | `Cargo.toml:17-20`（`[[bin]] name = "lxc"`） | 与 `lx-tui`、`lx` 共享 `src/main.rs`，每次全量构建多编译一个独立可执行文件，允许用户在任意外部终端直接执行 `target/debug/lxc` 或安装到系统 `PATH`。 |
| **开发态外部包装脚本** | `scripts/lxc:1-66` | 在外部终端运行时会清空 `LX_TUI_HOST_*`、自动执行 `cargo build --bin lxc` 并拉起独立对话窗口；一旦禁止外部启动，`scripts/lxc` 失去存在意义，且旧软链会成为失效残留。 |
| **CLI 路由无 `LX_TUI_PANE` 守卫** | `src/cli/mod.rs:31-45`（`is_lxc_binary`）、`117-139`（`parse_cli_with_nested`）、`167-193`（`parse_lxc_cli`） | 1）`argv[0]` 为 `lxc` 时绕过 `nested_pane` 检查直接返回 `CliAction::Chat`；2）`lx chat` / `lx agent` 同样不检查 `nested_pane`，在外部终端可直接进入 `run_standalone_lx`；3）`lxc daemon ...` 暴露了额外的 daemon CLI 别名。 |
| **PTY shim 注入与 `PATH` 优先级** | `src/pty/mod.rs:58-76`（`resolve_host_lxc_exe`、`ensure_pane_lxc_bin_dir`）、`90-196`（`write_pane_lxc_shim`）、`199-213`（`append_dir_to_path_env`）、`305-310` | 1）shim 脚本仍探测同目录 `lxc`/`lxc.exe`；2）`<user_data_root>/bin` 追加在子 shell `PATH` **末尾**，若用户本机 `~/.local/bin/lxc` 残留旧二进制或失效软链，在 `lx` 内部手敲 `lxc` 会优先命中旧文件而非当前宿主 shim；3）外部直接执行 `<user_data_root>/bin/lxc` 时依赖后端拦截，缺少第一道明确报错。 |
| **内置命令探测依赖外部 `PATH`** | `src/detect/mod.rs:77-105`（`resolve_builtin_lx_command_with`）、`129-144`（`installed_agents_with`） | 1）`installed_agents_with` 扫描系统 `PATH` 查找 `lxc`，会命中用户残留的旧外部 `lxc`；2）`resolve_builtin_lx_command_with` 依次查找 `PATH` 中的 `lxc` → 同目录 `lxc` → `'<host_exe>' chat`，依赖已移除的独立 `lxc` 二进制。 |
| **Daemon 外部终端冗余** | `src/main.rs:150`（`run_standalone_lx` 调用 `announce_daemon_startup`）、`src/cli/mod.rs:190`（`lxc daemon`） | 1）`run_standalone_lx` 在进备用屏前同步调用 `announce_daemon_startup`，向 PTY 输出一行 `Daemon: ...` 并 **`sleep(400ms)`**；但 `lxc` 现在只能在 `lx-tui` 内部打开，宿主 `lx-tui` 启动时（`src/main.rs:117`）已确保 Daemon 就绪，这 400ms 纯属启动延迟与画面闪烁；2）`lxc daemon ...` 入口随 `parse_lxc_cli` 一并成为冗余。 |
| **帮助文案误导** | `src/cli/help.rs:15,52,77,128,147,152-170` | `ROOT_HELP`、`CHAT_HELP`、`LXC_HELP` 明确宣称可在任意外部终端（Ghostty / iTerm2 / tmux / IDE terminal）直接运行 `lxc`。 |
| **集成测试依赖 `CARGO_BIN_EXE_lxc`** | `tests/lx_plan_indent_agent_state_osc_and_flexoki_palette_verify.rs:246` | 移除了 `[[bin]] name = "lxc"` 后 `env!("CARGO_BIN_EXE_lxc")` 将编译报错，需改用 `env!("CARGO_BIN_EXE_lx-tui")` + `&["chat"]` + `LX_TUI_PANE=1`。 |

### 1.2 目标与非目标

- **本次目标**：
  1. **移除外部独立 `lxc` 产物**：删除 `Cargo.toml` 中的 `[[bin]] name = "lxc"` 与开发包装脚本 `scripts/lxc`，不再编译或分发独立 `lxc` 可执行文件。
  2. **强制仅限 `lx` 内部打开**：对所有进入独立单窗格对话 TUI（`CliAction::Chat` → `run_standalone_lx`）的交互入口（`lx chat`、`lx agent`、以及 PTY shim 转发的 `lxc`）实施 `LX_TUI_PANE=1` 强校验；外部终端调用统一向 `stderr` 输出清晰英文错误并以非零退出码（`EXIT_ERR`）退出（`--help` / `--version` 照常放行）。
  3. **保留并加固 `lx` 内部 `lxc` 体验**：
     - 保留 `<user_data_root>/bin/lxc`（Windows 为 `lxc.cmd`）PTY shim，精简掉陈旧同目录 `lxc` 探测，并增加 `LX_TUI_PANE` 校验与直接转发 `$LX_TUI_HOST_EXE chat "$@"`；
     - 将 `<user_data_root>/bin` **前置**到内部 PTY 子 shell 的 `PATH` 头部（`prepend_dir_to_path_env`），确保用户残留的外部 `lxc` 无法遮蔽宿主 shim；
     - `detect::resolve_builtin_lx_command` 与 `installed_agents_with` 不再探测外部 `PATH` 或同目录 `lxc`，内置面板统一使用 `'<host_exe>' chat`。
  4. **精简 Daemon 外部冗余（方案 A）**：保留独立共享 Daemon 及其全部多窗格同步、`/resume` 不断流、对等仲裁、`lx daemon` 管理命令、环境过滤与退出摘要能力；仅移除 `run_standalone_lx` 中的 `announce_daemon_startup`（消除内部窗格 400ms 停顿与闪字）和 `lxc daemon` 入口。

- **明确非目标（保持不变）**：
  - 不禁用 `lx` 主工作区 TUI 及任何无头 CLI 子命令（`lx exec`、`web`、`session`、`prompt`、`todo`、`workspace`、`model`、`mcp`、`skill`、`command`、`subagent`、`settings`、`daemon`）。
  - 不改变 Daemon 进程模型（继续保持独立按 `db_path` 隔离的本地 HTTP/SSE Daemon、`spawn_detached_daemon`、`service.json` / `daemon.lock`、120s 空闲自动退出、`lx daemon start|stop|restart|status|sessions|list`、`capture_sanitized_client_env`、退出摘要 `Daemon:` 状态行）。
  - 不破坏旧工作区布局恢复与历史会话恢复兼容：`detect::launch_names(AgentKind::Lx)` 保留 `&["lxc", "lx", "lx-tui"]`、`agent_session::command_is_lxc_binary` 与 `build_resume_command` 保留对 `lxc` 历史命令的识别；`restore_workspace_layout` 继续将旧库裸 `lx` / `lx-tui` 升级为当前 `resolve_builtin_lx_command()`。

---

## 2. Grill Me 已确认决策汇总表

| 编号 | 主题 | 决策项 | 确认结论 | 关键约束与不变量 |
| --- | --- | --- | --- | --- |
| **D1** | 拦截范围 | 外部终端拦截哪些入口 | **`lxc`、`lx chat`、`lx agent` 三条独立对话入口全部拦截** | 仅当 `LX_TUI_PANE` 非空且不为 `"0"` 时允许进入 `CliAction::Chat` → `run_standalone_lx`；外部终端统一输出英文错误并返回 `EXIT_ERR`；`--help` / `--version` 及所有其他 `lx` 无头子命令完全不受影响。 |
| **D2** | 二进制与脚本 | `[[bin]] name = "lxc"` 与 `scripts/lxc` 去留 | **彻底移除 `[[bin]] name = "lxc"` 与 `scripts/lxc`** | `lxc` 仅由 `lx` 在创建内部 PTY 时注入的 `<user_data_root>/bin/lxc`（Windows 为 `lxc.cmd`）shim 提供，内部转发至 `$LX_TUI_HOST_EXE chat ...`。 |
| **D3** | Daemon 架构 | Daemon 存留模式 | **方案 A：保留独立共享 Daemon，仅精简外部 `lxc` 冗余** | `lx` 内部多 `lxc` 窗格仍为独立 OS 进程，继续依赖 Daemon 实现实时流同步、`/resume` 不断流、对等 `ask`/`approval`/`preview` 仲裁及 `lx-tui` 重启热接管。 |
| **D4** | Daemon 清理清单 | 方案 A 下具体移除哪些 Daemon 逻辑 | **仅移除 2 处**：1）`run_standalone_lx` 中的 `announce_daemon_startup`；2）`lxc daemon` 入口 | 保留 `run_tui` 启动时的 `announce_daemon_startup`、保留 `capture_sanitized_client_env`（过滤外层 `lx-tui` 所在 tmux/iTerm/Kitty/WezTerm 变量）、保留 `discover_all_daemons` / `lx daemon list\|stop --all`（多 worktree 隔离库管理）、保留退出摘要 `Daemon:` 行。 |
| **D5** | PATH 与命令推导 | 内部 PTY `PATH` 优先级与 `detect::resolve_builtin_lx_command` | **PTY 前置 `<user_data_root>/bin` 到 `PATH` 头部 + `resolve_builtin_lx_command` 直接返回 `'<host_exe>' chat`** | 彻底免疫本机残留的旧 `~/.local/bin/lxc` 软链或二进制；`installed_agents_with` 不再扫描外部 `PATH` 的 `lxc`。 |

---

## 3. 总体架构与数据流

### 3.1 启动与拦截决策流

```text
  [外部终端: 未设置 LX_TUI_PANE 或 LX_TUI_PANE=0]
    ├── lx / lx-tui                  --> CliAction::Tui --> run_tui()
    │                                      ├── announce_daemon_startup() [保留]
    │                                      └── 启动主工作区 TUI + 内部 PTY
    ├── lx exec / session / daemon.. --> 对应无头 CLI 子命令 [完全不受影响]
    ├── lx chat --help / -h          --> CliAction::Help(HelpTopic::Chat) [放行]
    ├── lx chat / lx agent [args]    --> parse_cli_with_nested(..., nested_pane=false)
    │                                      └── ❌ 返回 Err: "lx chat can only be launched inside lx..." (EXIT_ERR)
    └── ~/.lx-t[-dev]/bin/lxc [args] --> shim 检查 LX_TUI_PANE != 1
                                           └── ❌ 直接打印错误并 exit 1（双重保险）

  [lx 内部 PTY 窗格: LX_TUI_PANE=1, PATH="<user_data_root>/bin:$PATH", LX_TUI_HOST_EXE="<host_exe>"]
    ├── 手敲 `lxc [args]`            --> 优先命中 <user_data_root>/bin/lxc (PATH 头部)
    │                                      └── exec "$host_exe" chat "$@"
    │                                            └── parse_cli_with_nested(..., nested_pane=true)
    │                                                  └── CliAction::Chat --> run_standalone_lx()
    │                                                        ├── [已移除 announce_daemon_startup 400ms 停顿]
    │                                                        └── Tui::init() + DaemonBridge::start()
    ├── 手敲 `lx` (无参数)           --> parse_cli_with_nested(..., nested_pane=true)
    │                                      └── CliAction::Chat --> run_standalone_lx()
    ├── 手敲 `lx chat [args]`        --> parse_cli_with_nested(..., nested_pane=true)
    │                                      └── CliAction::Chat --> run_standalone_lx()
    └── New agent / 布局恢复 / Report --> detect::resolve_builtin_lx_command()
                                           └── 返回 `'<host_exe>' chat` (不依赖外部 PATH)
```

### 3.2 模块改动清单与行数预算

| 文件 | 操作 | 变更内容摘要 |
| --- | --- | --- |
| `Cargo.toml` | 修改 | 删除 `[[bin]] name = "lxc"` 段（L17-20）。 |
| `scripts/lxc` | **删除** | 删除开发态外部 `lxc` 包装脚本。 |
| `src/cli/mod.rs` | 修改 | 删除 `is_lxc_binary`、`parse_lxc_cli`；在 `parse_cli_with_nested` 中对 `"chat" \| "agent"` 传入 `nested_pane`：非 `--help` 且 `!nested_pane` 时返回英文错误。 |
| `src/cli/help.rs` | 修改 | 删除 `HelpTopic::Lxc` 与 `LXC_HELP`；更新 `ROOT_HELP` 与 `CHAT_HELP` 的 Notes 文案，明确仅限在 `lx` 内部窗格运行。 |
| `src/main.rs` | 修改 | 删除 `is_lxc_binary` 导入与 `error_prefix()`（统一使用 `"lx-tui"`）；在 `run_standalone_lx` 中移除 `announce_daemon_startup(...)` 调用（同时加防御性 `debug_assert!` 或显式 `nested_pane` 守卫防止未来误调）。 |
| `src/pty/mod.rs` | 修改 | 1）新增统一 `is_lx_tui_pane_value` / `is_lx_tui_pane_env_active`（裁剪空白并排除 `0`/`false`/`no`/`off`）；2）删除 `resolve_host_lxc_exe`，`ensure_pane_lxc_bin_dir` 失败打 `tracing::warn!`；3）拆分纯函数 `render_pane_lxc_shim_unix` / `render_pane_lxc_shim_windows`（全参扫描 `-h`/`--help`、加固 Windows 回退与 `DisableDelayedExpansion`、删同目录 `lxc` 探测）；4）将 `append_dir_to_path_env` 改为 `prepend_dir_to_path_env`。 |
| `src/detect/mod.rs` | 修改 | 1）`resolve_builtin_lx_command` / `resolve_builtin_lx_command_with` 移除外部 `PATH` 和 `resolve_host_lxc_exe` 探测，直接由 `resolve_host_lx_exe(current_exe)` 生成 `'<host_exe>' chat`；2）`installed_agents_with` 跳过 `AgentKind::Lx`，由 `installed_agents_with_builtin_lx` 始终注入内置命令。 |
| `src/agent_session/mod.rs` | 修改 | 新增 `split_windows_command_tokens`（`#[cfg(windows)]` 保留双引号内反斜杠字面量），避免 Windows 下 `"C:\...\lx.exe" chat` 经 `shlex::split` 丢失路径分隔符。 |
| `src/event/standalone_osc.rs`、`src/db/paths.rs` | 修改 | 复用 `crate::pty::is_lx_tui_pane_env_active()`，消除分散的 `LX_TUI_PANE` 判真逻辑。 |
| `src/app/update/pane/runtime.rs`、`src/db/service/layout.rs` | 修改 | 更新内置 `lx` 命令回退与布局迁移注释。 |
| `src/cli/tests/args_and_help_tests.rs` | 修改 | 移除旧 `lxc` 外部解析用例与 `HelpTopic::Lxc` 用例；补充外部终端 `lx chat`/`lx agent` 被拒、`--help` 放行、嵌套 `nested_pane=true` 放行的完整单测。 |
| `src/cli/daemon.rs` | 修改 | 删除单测中 `parse_cli(["lxc", "daemon", ...])` 用例（L672-680），保留 `lx daemon ...` 全部用例。 |
| `src/pty/tests.rs` | 修改 | 删除 `resolve_host_lxc_exe_*` 测试；更新 shim 跨平台（Unix 实跑 + Windows 脚本文本）测试、`is_lx_tui_pane_value` 与 `prepend_dir_to_path_env` 测试。 |
| `src/detect/tests.rs`、`src/agent_session/tests.rs` | 修改 | 更新 `detect` 单测并新增串联测试；补充带空格引号路径与 Windows 路径分词恢复测试。 |
| `tests/lx_plan_indent_agent_state_osc_and_flexoki_palette_verify.rs` 及 5 个 PTY 集成测试 | 修改 | `spawn_nested_with_outer` 改用 `CARGO_BIN_EXE_lx-tui` + `["chat"]`、`spawn_session` 补 `Some("1")` 并新增外部拒绝（`chat`/`agent`/`false`）与 `daemon --help` 存活 E2E 测试；同步为 `cursor_steady.rs`、`lx_cwd_switch_e2e.rs`、`lx_message_ux_and_wait_filtering_verify.rs`、`lx_paste.rs`、`lx_tool_error_edit_and_subagent_reliability_verify.rs` 补齐 `LX_TUI_PANE=1`。 |

> 所有改动文件均为精简或小幅修改，无任何文件接近 1000 行红线，不新增外部依赖。

---

## 4. 详细设计与关键代码

### 4.1 统一错误文案与 `LX_TUI_PANE` 判定不变量

- **判定规则（唯一口径）**：与 `src/main.rs:53-54`、`src/event/standalone_osc.rs:22-26`、`src/db/paths.rs:53-54` 保持完全一致：
  ```rust
  let nested_pane = std::env::var_os(lx_tui::pty::LX_TUI_PANE_ENV)
      .is_some_and(|val| !val.is_empty() && val != "0");
  ```
- **外部拒绝英文错误文案**（遵循项目规则：所有面向用户文案一律英文）：
  ```rust
  pub const CHAT_REQUIRES_LX_PANE_ERROR: &str =
      "lx chat (lxc) can only be launched inside an lx terminal pane; run 'lx' to start the workspace TUI";
  ```
- **放行例外**：
  - `lx chat -h` / `lx chat --help` / `lx agent -h` / `lx agent --help` / `lx help chat` 在外部终端**必须放行**并返回 `Ok(CliAction::Help(HelpTopic::Chat))`，确保用户能查帮助而不会困惑。
  - `lxc -h` / `lxc --help` / `lxc -V` / `lxc --version` 在 shim 层同样先处理帮助与版本，或者仅对启动交互窗口检查 `LX_TUI_PANE`（见 4.4 节）。

### 4.2 `src/cli/mod.rs` 与 `src/cli/help.rs`

#### 4.2.1 `src/cli/mod.rs` 关键改造

删除 `is_lxc_binary`（L31-45）与 `parse_lxc_cli`（L167-193）。`parse_cli_with_nested` 在解析 `"chat" | "agent"` 时先调用 `parse_chat_with_cmd`：若解析结果是 `CliAction::Help(_)` 直接返回；若是 `CliAction::Chat(_)` 且 `!nested_pane`，返回 `Err(CHAT_REQUIRES_LX_PANE_ERROR.to_string())`。

```rust
/// 外部终端启动独立对话窗口时的统一报错文案。
pub const CHAT_REQUIRES_LX_PANE_ERROR: &str =
    "lx chat (lxc) can only be launched inside an lx terminal pane; run 'lx' to start the workspace TUI";

/// 解析进程命令行参数；`nested_pane` 为真（运行在 lx-tui 窗格终端内）且无子命令时
/// 路由至独立 `lx` 单窗口模式，避免嵌套启动第二层工作区 TUI。
/// 独立对话入口（`chat` / `agent`）仅允许在 `nested_pane == true` 时启动。
pub fn parse_cli_with_nested<I, T>(args: I, nested_pane: bool) -> Result<CliAction, String>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    let Some(first) = args.get(1) else {
        return Ok(if nested_pane {
            CliAction::Chat(ChatCli::default())
        } else {
            CliAction::Tui
        });
    };
    let sub = args::utf8(first)?;
    let tail = &args[2..];
    match sub {
        "-h" | "--help" => Ok(CliAction::Help(HelpTopic::Root)),
        "-V" | "--version" | "version" => Ok(CliAction::Version),
        "help" => help::parse_help(tail),
        "chat" | "agent" => {
            let action = parse_chat_with_cmd(tail, "lx chat", HelpTopic::Chat)?;
            if matches!(action, CliAction::Chat(_)) && !nested_pane {
                return Err(CHAT_REQUIRES_LX_PANE_ERROR.to_string());
            }
            Ok(action)
        }
        // 其余无头子命令保持完全不变：exec / web / session / prompt / todo /
        // workspace / model / mcp / skill / command / subagent / settings / daemon
        ...
    }
}
```

**关键边界检查**：
- `lx chat --bad-flag` 在外部终端：先经 `parse_chat_with_cmd` 报参数错误，不吞掉语法错误。
- `lx chat --help` 在外部终端：`action` 为 `CliAction::Help(HelpTopic::Chat)`，不命中 `matches!(action, CliAction::Chat(_))`，正常打印帮助并以 `EXIT_OK` 退出。
- `lx chat` / `lx chat -s ses_1` / `lx agent` 在外部终端（`nested_pane == false`）：命中守卫，返回 `Err(CHAT_REQUIRES_LX_PANE_ERROR)`，由 `main.rs` 输出 `lx-tui: lx chat (lxc) can only be launched inside an lx terminal pane; run 'lx' to start the workspace TUI` 并以 `EXIT_ERR` 退出。
- `lx`（无参数）在外部终端：`CliAction::Tui`（正常启动主工作区）。
- `lx`（无参数）在内部窗格（`nested_pane == true`）：`CliAction::Chat(ChatCli::default())`（防套娃，打开单窗格对话）。

#### 4.2.2 `src/cli/help.rs` 关键改造

1. 删除 `HelpTopic::Lxc` 枚举变体、`parse_help` 中的 `(Some("lxc"), None)` 分支、`help_text` 中的 `HelpTopic::Lxc` 分支以及 `const LXC_HELP`。
2. 更新 `ROOT_HELP`（L127-129）：
   ```text
   Notes:
     Run `lxc` or `lx` inside an lx-tui terminal pane to open the embedded lx agent window.
   ```
3. 更新 `CHAT_HELP`（L146-150）：
   ```text
   Notes:
     Must be launched inside an lx-tui terminal pane (LX_TUI_PANE=1).
     Inside an lx-tui pane, `lxc` and `lx` open this window automatically.
     Exit with /exit, Ctrl+D on an empty input, or Ctrl+C twice.
   ```

### 4.3 `src/main.rs`（移除 `error_prefix` 与 `run_standalone_lx` 的 400ms 停顿）

1. 移除 `is_lxc_binary` 导入与 `error_prefix()` 函数，所有顶层 `eprintln!` 统一使用 `"lx-tui: ..."`。
2. `run_standalone_lx` 中删除 L150 的 `announce_daemon_startup(persistence.database_path().as_deref());`：
   ```rust
   fn run_standalone_lx(
       config: Config,
       cli: &lx_tui::cli::ChatCli,
       db_worktree: Option<&Path>,
   ) -> Result<(), Box<dyn std::error::Error>> {
       if let Some(dir) = cli.cwd.as_deref() {
           std::env::set_current_dir(dir)?;
       }
       if let Ok(root) = lx_tui::config::user_data_root() {
           let _ = lx_tui::chat::agent::ensure_global_agents_md(&root);
       }
       let mut state = AppState::standalone_lx();
       let persistence = Persistence::start(db_worktree);
       persistence.load_prompt_history(&mut state);
       if !event::startup_trust(&persistence, &mut state)? {
           eprintln!("lx: {}", lx_tui::ui::text::TRUST_REFUSED_MESSAGE);
           return Ok(());
       }
       apply_standalone_chat_cli(&mut state, cli);
       // 宿主 lx-tui 启动时已确保同库 Daemon 就绪，内部 lxc 窗格直接进屏，
       // 避免每次新建窗格白等 400ms 并在 PTY 中闪过一行控制台提示；
       // 实际事件循环中仍由 DaemonBridge::start 异步建连与按需自愈。
       let mut tui = Tui::init()?;
       let result = event::run_standalone_with_session(
           &mut tui,
           &mut state,
           &config,
           persistence,
           cli.session.as_deref(),
       );
       ...
   ```
   - **安全与自愈保障**：即使运行期间 Daemon 曾被外部手动 `lx daemon stop` 停掉，`event::standalone::run_loop`（`src/event/standalone.rs:139`）中的 `DaemonBridge::start` → `DaemonClient::resolve_service` / `spawn_sse_subscriber` 仍会在后台自动调用 `ensure_daemon` 重新拉起，不会因为去掉前台 `announce_daemon_startup` 而失去容错能力。
   - **宿主保留**：`run_tui`（`src/main.rs:117`）仍调用 `announce_daemon_startup`，保证启动 `lx` 主工作区时控制台提示完整保留。

### 4.4 `src/pty/mod.rs`（PTY Shim 加固与 `PATH` 前置）

#### 4.4.1 删除 `resolve_host_lxc_exe` 与简化 `ensure_pane_lxc_bin_dir`

不再存在同目录独立 `lxc` 二进制，直接以 `host.host_exe` 作为 shim 回退路径：

```rust
/// 为内部终端 PTY 准备内置 `lxc` shim 目录：
/// 始终使用 `<user_data_root>/bin/` 承载唯一入口 `lxc` shim，绝不把 `current_exe.parent()`
/// （如开发态 `target/debug`）整目录暴露给子 shell `PATH`。
pub(crate) fn ensure_pane_lxc_bin_dir(host: &PtyHostContext) -> Option<PathBuf> {
    let fallback_host_exe = host.host_exe.as_ref()?;
    let bin_dir = crate::config::user_data_root().ok()?.join("bin");
    write_pane_lxc_shim(&bin_dir, Some(fallback_host_exe)).ok()?;
    Some(bin_dir)
}
```

#### 4.4.2 加固 `write_pane_lxc_shim`（Unix & Windows）

- **Unix (`lxc`)**：
  1. 解析 `host_exe`（优先 `LX_TUI_HOST_EXE`，缺失时回退固化路径）。
  2. 先放行 `-V | --version | version` 和 `-h | --help | help`（不需要 `LX_TUI_PANE` 也能看帮助/版本）。
  3. 对其余调用：强制检查 `LX_TUI_PANE` 非空且不为 `"0"`，否则直接输出错误到 stderr 并 `exit 1`（第一道防线；即便绕过 shim 直接调用 `$host_exe chat`，Rust 侧仍有第二道防线）。
  4. `chat | agent` 直接 `exec "$host_exe" "$@"`，其他全部 `exec "$host_exe" chat "$@"`；彻底删除旧的 `$host_dir/lxc` 探测分支。

```sh
#!/bin/sh
set -eu
host_exe="${LX_TUI_HOST_EXE:-}"
if [ "$host_exe" = "" ] || [ ! -x "$host_exe" ]; then
    host_exe='<escaped_fallback>'
fi
if [ "$host_exe" = "" ] || [ ! -x "$host_exe" ]; then
    echo "lxc: host executable unavailable" >&2
    exit 127
fi
case "${1:-}" in
-V | --version | version)
    exec "$host_exe" "$@"
    ;;
-h | --help | help)
    exec "$host_exe" chat --help
    ;;
esac
if [ "${LX_TUI_PANE:-}" = "" ] || [ "${LX_TUI_PANE:-}" = "0" ]; then
    echo "lxc: lxc can only be launched inside an lx terminal pane; run 'lx' to start the workspace TUI" >&2
    exit 1
fi
case "${1:-}" in
chat | agent)
    exec "$host_exe" "$@"
    ;;
*)
    exec "$host_exe" chat "$@"
    ;;
esac
```

- **Windows (`lxc.cmd`)**：与 Unix 逻辑完全对称：
  - 先处理 `-V`/`--version`/`version` 与 `-h`/`--help`/`help`；
  - 校验 `%LX_TUI_PANE%` 非空且不为 `0`，否则输出同类英文错误并 `exit /b 1`；
  - 删除 `lxc.exe` 同目录探测，按 `chat`/`agent` 或默认前置 `chat` 转发给 `%LX_SHIM_HOST%`。

#### 4.4.3 `append_dir_to_path_env` → `prepend_dir_to_path_env`

将 `<user_data_root>/bin` **前置**到子 shell `PATH` 头部，并移除原 `PATH` 中已有的重复项（保证即便 `bin_dir` 原本排在靠后位置，也会被提到第一位，彻底压过用户残留的 `~/.local/bin/lxc`）：

```rust
/// 将内置 shim 目录 `bin_dir` 前置到 `PATH` 头部（若已在头部返回 `None` 避免冗余写入；
/// 若存在于靠后位置则提升到头部，确保内部终端手敲 `lxc` 始终优先命中当前宿主 shim）。
pub(crate) fn prepend_dir_to_path_env(
    existing_path: Option<&std::ffi::OsStr>,
    bin_dir: &Path,
) -> Option<std::ffi::OsString> {
    let existing: Vec<PathBuf> = existing_path
        .map(std::env::split_paths)
        .into_iter()
        .flatten()
        .collect();
    if existing.first().is_some_and(|first| first == bin_dir) {
        return None;
    }
    let mut entries = Vec::with_capacity(existing.len() + 1);
    entries.push(bin_dir.to_path_buf());
    entries.extend(existing.into_iter().filter(|entry| entry != bin_dir));
    std::env::join_paths(entries).ok()
}
```

在 `PtySession::spawn_with_host`（`src/pty/mod.rs:305-310`）中调用 `prepend_dir_to_path_env`。

### 4.5 `src/detect/mod.rs`（移除外部 `lxc` PATH 探测）

1. **`resolve_builtin_lx_command` / `resolve_builtin_lx_command_with`**：
   不再需要 `find` 闭包参数，直接由 `resolve_host_lx_exe(current_exe)` 构造 `'<host_exe>' chat`：
   ```rust
   /// 推导内部面板打开内置 `lx` 的统一命令：
   /// 始终直接指向当前宿主可执行文件的 `chat` 子命令（`'<host_exe>' chat`），
   /// 不依赖外部 `PATH`，避免被系统残留的旧 `lxc` 遮蔽。
   pub fn resolve_builtin_lx_command() -> Option<String> {
       resolve_builtin_lx_command_with(std::env::current_exe().ok())
   }

   pub(crate) fn resolve_builtin_lx_command_with(
       current_exe: Option<std::path::PathBuf>,
   ) -> Option<String> {
       let host_exe = crate::pty::resolve_host_lx_exe(current_exe)?;
       Some(format!(
           "{} chat",
           crate::platform::shell_quote_path(&host_exe)
       ))
   }
   ```
2. **`installed_agents_with`**：
   跳过 `AgentKind::Lx`（外部 `PATH` 不应再提供独立的 `lxc` Agent 项），由 `installed_agents_with_builtin_lx()` 统一通过 `with_builtin_lx_cmd` 在列表首位注入内置 `'<host_exe>' chat`：
   ```rust
   fn installed_agents_with(
       mut find: impl FnMut(&[&str]) -> Option<(String, std::path::PathBuf)>,
   ) -> Vec<InstalledAgent> {
       ALL_AGENT_KINDS
           .iter()
           .filter(|kind| **kind != AgentKind::Lx)
           .filter_map(|kind| {
               let (command, _path) = find(launch_names(*kind))?;
               Some(InstalledAgent {
                   kind: *kind,
                   command,
               })
           })
           .collect()
   }
   ```
3. **保留项核对**：
   - `launch_names(AgentKind::Lx)` 保持 `&["lxc", "lx", "lx-tui"]`：用户在 `lx` 内部终端手敲 `lxc` 启动、或恢复历史会话记录的 `lxc` 仍可被进程识别与布局逻辑正确识别为 `AgentKind::Lx`。
   - `src/agent_session/mod.rs` 中的 `command_is_lxc_binary` 与 `build_resume_command` 保持不变：若旧布局持久化了 `lxc` 或自定义路径，恢复会话时仍正确拼接 `--session <id>`。
   - `src/db/service/layout.rs:144-156`：继续将旧库遗留的 `"lx" | "lx-tui" | "lx chat" | ...` 升级为 `resolve_builtin_lx_command().unwrap_or_else(|| "lxc".to_string())`。
   - `src/event/chat/web/report.rs:151-157`：继续使用 `resolve_builtin_lx_command()` 生成 `'<host_exe>' chat --entry ... --report-file ...`。

### 4.6 集成测试迁移

`tests/lx_plan_indent_agent_state_osc_and_flexoki_palette_verify.rs:244-252`：
- 将 `env!("CARGO_BIN_EXE_lxc")` + `&[]` 改为 `env!("CARGO_BIN_EXE_lx-tui")` + `&["chat"]`（`lx_tui_pane` 保持 `Some("1")`），继续在真实 PTY 中验证内嵌对话窗口的 plan 缩进、OSC 777 状态同步与配色。
- 新增一条端到端测试：以 `env!("CARGO_BIN_EXE_lx-tui")` + `&["chat"]` 在**不设置 `LX_TUI_PANE`**（以及 `LX_TUI_PANE=0`）环境下执行，断言退出码非零且 `stderr` 包含 `can only be launched inside an lx terminal pane`。

---

## 5. 风险与边界核对

| 风险点 | 影响 | 缓解措施 |
| --- | --- | --- |
| 用户本机 `~/.local/bin/lxc` 仍留有指向 `scripts/lxc` 的旧软链 | 删除 `scripts/lxc` 后，用户在外部终端敲 `lxc` 会报 broken symlink / command not found | 符合预期（外部本就不允许运行 `lxc`）；在 `lx` 内部因 `PATH` 已前置 `<user_data_root>/bin`，手敲 `lxc` 仍完全正常不受影响。 |
| 已有外部脚本或自动化测试依赖 `lx chat` 在非 `lx` 终端运行 | 外部调用 `lx chat` 将报错退出 | 符合 D1 确认边界；自动化无头场景应使用 `lx exec`（完全不受影响）。 |
| `run_standalone_lx` 去掉 `announce_daemon_startup` 后，若 Daemon 恰好被人工停掉 | 窗格首帧不会提前阻塞拉起 Daemon | `DaemonBridge::start` 在事件循环启动瞬间即异步执行 `ensure_daemon`，且所有请求经 `DaemonClient::resolve_service` 自动重试拉起，不影响功能正确性。 |
| Windows `cmd` shim 转义与 `LX_TUI_PANE` 判空 | `cmd` 中 `%LX_TUI_PANE%` 未定义时展开为空串 | 使用 `if "%LX_TUI_PANE%"=="" goto :outside_pane` 与 `if "%LX_TUI_PANE%"=="0" goto :outside_pane` 双判断，并用单测断言生成脚本文本。 |

---

## 6. 验证策略

代码实施完成后，按影响范围执行以下定向与回归验证：

1. **格式与静态检查**：
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
2. **定向单元测试**：
   - `cargo test --lib cli::`（覆盖 `parse_cli_with_nested` 外部拦截、`--help` 放行、`nested_pane=true` 放行、`daemon` 子命令）
   - `cargo test --lib pty::`（覆盖 shim 内容、`LX_TUI_PANE` 守卫、`prepend_dir_to_path_env` 前置与去重）
   - `cargo test --lib detect::`（覆盖 `resolve_builtin_lx_command_with`、`installed_agents_with` 不扫外部 `lxc`）
   - `cargo test --lib db::service::layout::` 与 `cargo test --lib event::chat::web::`
3. **集成测试**：
   - `cargo test --test lx_plan_indent_agent_state_osc_and_flexoki_palette_verify`
4. **实机人工确认（用户执行）**：
   - 外部终端执行 `cargo run -- chat` → 立即报错退出；`cargo run -- chat --help` → 正常显示帮助；`cargo run` → 正常启动 `lx-tui`。
   - 在 `lx-tui` 内部终端窗格手敲 `lxc`、`lxc -h`、`lx`、`lx chat` 以及通过 `New agent` 新建 `lx` 窗格 → 均正常秒开（无 400ms 停顿）且多窗格 Daemon 同步正常。
