# Prompt Todo 栏解绑按钮与模板块复制误删修复 — Review 与合并记录

## 1. 代码审查结论

按项目规范（`AGENTS.md` 及 `docs/standards/`）逐项审查 `dev..HEAD` 全部变更，未发现阻塞或逻辑缺陷：

- **模块边界与架构**：`ui/right_panel/prompt/todo_bar.rs`、`frame.rs`、`ui/tooltip.rs` 仅做只读渲染与几何命中；解绑状态变更统一走 `app::update::set_current_page_todo_binding(state, None)`，无渲染层副作用。
- **安全性与健壮性**：生产代码无 `unwrap()` / `expect()`，所有坐标与宽度计算使用 `checked_sub` / `saturating_add` / `try_from` 防溢出。
- **文案规范**：新增可见文案（`PROMPT_TODO_UNBIND_LABEL = "[✕]"`、`PROMPT_TODO_UNBIND_TOOLTIP = "unbind todo"`）全英文，图标复用 `TEMPLATE_BUTTON_DEL` 保持视觉一致。
- **边界与回归**：
  - `[✕]─[↗]─[▼]`（折叠态 `[✕]─[↗]─[▲]`，失效态 `[✕]─[▼]`/`[✕]─[▲]`）窄宽按从左到右顺序降级，标题截断列 `limit_x` 取最左可见按钮左缘，不与 `todo` 标题重叠。
  - `clean_template_content` 仅对 `indent == 0` 占位标签执行空字段清理，缩进子项（含中英文冒号结尾）与顶层字段下的非列表缩进正文均完整保留。
- **数据库与迁移**：不涉及数据库 Schema 变更，无迁移版本号冲突。

## 2. 验证结果

- `cargo fmt --check`：通过
- `cargo clippy --all-targets -- -D warnings`：0 errors
- `cargo test --lib todo_bar`：32 passed
- `cargo test --lib prompt_todo`：47 passed
- `cargo test --lib markdown::template`：43 passed
- `cargo test --test prompt_template_commands`：6 passed
- 备注：`tests/prompt_copy.rs` 为真终端 PTY 集成测试，在无头沙箱环境中等待 `"Workspaces"` 超时，模板复制核心逻辑已由 `markdown::template` 与 `prompt_template_commands` 覆盖。

## 3. 合并与清理

- 分支 `feat/prompt-todo-unbind-and-template-copy-fix` 合并入 `dev`（无冲突）。
- 清理 `.worktrees/prompt-todo-unbind-and-template-copy-fix`、本地分支及对应隔离库 `~/.lx-t-dev/db/worktrees/prompt-todo-unbind-and-template-copy-fix-1172a2d2`。
