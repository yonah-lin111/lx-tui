# lx Hybrid Agent — 验收验证报告 (`verification.md`)

- **分支 / Worktree**：`feat/lx-hybrid-agent`（`.worktrees/lx-hybrid-agent`）
- **关联文档**：[`design.md`](design.md) / [`task.md`](task.md)
- **验收日期**：2026-11-25

---

## 1. 门禁与测试结果汇总

| 校验项 | 执行命令 | 结果 |
| :--- | :--- | :--- |
| **代码格式化** | `cargo fmt --check` | **通过（0 差异）** |
| **Clippy 静态检查** | `cargo clippy --all-targets -- -D warnings` | **通过（0 warnings / 0 errors）** |
| **全量库单元测试** | `cargo test --lib` | **6,998 passed, 0 failed, 7 ignored** |
| **全量集成测试** | `env -u LX_TUI_PANE cargo test --tests` | **全部通过（0 failed）**（注：宿主环境设置了 `LX_TUI_PANE`，取消该变量后 `prompt_copy` 与 `prompt_panel_interaction` 均 100% 通过） |
| **真实 `opencode acp` 冒烟测试** | `cargo test --lib real_opencode_acp_smoke -- --ignored --nocapture` | **1 passed, 0 failed（2.81s）**，验证本机 `opencode v2.2.7` 的 `initialize` → `session/new` → `session/close` → `shutdown()` 完整闭环与零残留进程 |
| **进程组防孤儿单测** | `cargo test --lib platform::process_group::` | **3 passed, 0 failed** |
| **Hybrid 领域/ACP/DB/事件单测** | `cargo test --lib chat::hybrid` + `event::chat::hybrid` | **27 passed, 0 failed** |
| **Hybrid UI 与状态单测** | `app::update::chat::tests::hybrid` + `ui::main_content::lx::tests::hybrid_mention` + `history::tool::hybrid::tests` + `task::tests::external_list` | **全部通过（0 failed）** |

---

## 2. 规范红线核查

- **文件行数核查（148 个受影响 `.rs` 文件全量扫描）**：
  - 生产文件超 1000 行：`0` 个（全部满足 ≤ 1000 行，其中临界文件 `src/ui/text.rs` 999 行、`src/app/update/chat/mod.rs` 998 行、`src/ui/main_content/lx/task.rs` 990 行）；
  - 测试文件超 1500 行：`0` 个（全部满足 ≤ 1500 行）。
- **错误处理与日志**：新增生产代码零 `unwrap()` / `expect()`，零 `println!` / `eprintln!`，ACP stderr 统一走 `tracing::debug!`。
- **文案语言**：所有模型可见提示词、工具 Schema 与错误码均为英文；TUI 用户可见文案全部收口至 `src/ui/text/hybrid.rs` 且为纯英文。
- **OS 专属代码**：进程组隔离与强杀全部收口至 `src/platform/process_group.rs` 并由 `#[cfg(unix)]` 门控。
- **Native 零回归**：`ToolSurface::Main` 仍精确保持 18 个工具，`PROMPT_VERSION` 未变更，`Native` 模式 `@` 面板保持 5 Tab、`TaskPage` 保持 3 Tab。

---

## 3. 待用户人工确认项

- 请在终端进入 `.worktrees/lx-hybrid-agent` 或合并后运行 `cargo run` 验证以下 TUI 交互与视觉呈现：
  1. `lx` 首页切至 `Hybrid` 入口发送消息；
  2. 在 `Hybrid` 输入框输入 `@` 切换至第 6 个 `External` Tab，选择 `opencode` 插入 `@[refer-external](opencode) ` 并验证整块退格删除；
  3. 触发 `hybrid_agent` 调用后观察主聊天区工具卡片呼吸方块、实时摘要与折叠/展开压暗 markdown 汇报；
  4. 打开后台任务页切至 `External` Tab 查看实时执行流并按 `x` 停止，以及 `WorkspaceWrite` 模式下外部权限弹出底部审批条的交互；
  5. 确认是否将分支 `feat/lx-hybrid-agent` 合并回 `dev`（并在合并后清理 worktree 及对应隔离库 `~/.lx-t-dev/db/worktrees/`）。
