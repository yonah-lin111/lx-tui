# Right Panel Preview (`grill-me`) 实施任务清单

- **状态**：已合并进 `dev`（合并提交 `9bda12c1`，含 [`review.md`](./review.md) 全部 P0–P3 评审修复与回归验证），分支与 worktree 已清理
- **关联设计**：[`design.md`](./design.md) · [`review.md`](./review.md)
- **项目硬约束**：
  - 生产代码严禁 `unwrap()` / `expect()` / `println!` / `eprintln!`；
  - 新增单文件严格控制在 `< 1000` 行，单元测试分离到 `tests.rs`；
  - TUI 用户可见文案与工具 Schema/描述一律英文，集中收敛至 `src/ui/text/`；
  - `ui/` 层严禁修改状态或执行 IO。

---

## Phase 1：SQLite Schema v51 与持久层

- [x] `src/db/mod.rs` 将 `SCHEMA_VERSION` 推进至 `51`，注册 `pub mod preview;`。
- [x] `src/db/migration/v51_preview_and_global_btw.rs` 建表 `agent_preview_item` 并幂等补齐 `submit_message_id` 列。
- [x] `src/db/preview.rs` 实现 `insert_preview_pending`（原子作废旧 `Pending`）、`lock_preview_submitted`、`mark_preview_cancelled`、`list_preview_items`、`bind_preview_submit_message`、`reconcile_preview_on_rewind`。
- [x] `src/db/chat/rewind.rs` 在 `/rewind` 删消息事务中调用 `reconcile_preview_on_rewind`。
- [x] **Review 修复（P1-3）**：`src/db/preview.rs` 4 处写事务统一改为 `self.write_transaction()`（`IMMEDIATE`）。

---

## Phase 2：非阻塞 `preview` 工具协议与 Daemon / Standalone 桥接

- [x] `src/chat/tools/preview.rs` & `schema.rs`：注册 `preview`（`format: "grill_me"`）严格校验、仅在嵌套 `LX_TUI_PANE=1` 暴露；实现 `format_published_for_model`、`format_wakeup_report`、`format_report_for_ui`。
- [x] `src/chat/agent/report.rs`：实现 `SubagentReportView::preview_report` 与 `▲ Preview report` 卡片协议。
- [x] `src/chat/agent_loop/mod.rs` & `src/daemon/coordinator/engine.rs`：非阻塞发布并在唤醒回合写入 `subagent_report_json` 与绑定 `submit_message_id`。
- [x] **Review 修复（P0-1 / P1-1 / P1-2 / P2-1 / P2-4）**：
  - Daemon 新增非阻塞 `publish_preview_event` 广播，不再挂 `pending_attentions` 导致误报 `NeedsInput` 与 404；
  - 提交前检查会话忙态防止先锁库后丢弃唤醒回合；
  - Standalone 模式补齐 `Preview report`、`submit_message_id` 绑定与当前会话模型选择；
  - Daemon 写库失败直接返回错误，非 Daemon 终端窗格不驱动本地 `lx.chat`。

---

## Phase 3：状态机、键鼠路由与跨进程 OSC 777

- [x] `src/app/state/lx/preview.rs` & `src/app/update/preview.rs`：只读锁定不变量、回滚解锁草稿预填、自动作废旧轮次、`pending_open_round` / `pending_open_call_id` 抗异步加载竞态。
- [x] `src/event/chat/preview.rs` & `src/event/mod.rs`：会话打开/恢复/绑定/切换自动同步（`sync_active_pane`）。
- [x] `src/event/standalone_osc.rs`、`src/terminal/mod.rs`、`src/app/update/pane/runtime.rs`：`OSC 777;lx-open-preview;<round>|<call_id>` 跨进程跳转桥接。
- [x] **Review 修复（P1-4 / P1-5 / P1-6 / P1-7 / P1-8 / P2-2 / P2-3 / P2-5 / P2-6 / P2-7 / P3-1 / P3-3）**：
  - 补齐 `handle_paste_event` 对 `FocusedContainer::Preview` 的路由；
  - `drag.rs` 鼠标上报守卫补上 `preview_selection.is_none()`，并统一 `preview_press_hit` 清理时机；
  - 修复 `Cmd/Ctrl+C` 无选区时误清空自定义回答框；
  - 切走 Tab 清理选区、`Esc` 支持清除 `preview_selection`；
  - 仅激活窗格响应 `OSC 777;lx-open-preview`；
  - 落库失败回滚 `round.submitting = false`、折叠态禁止 `Enter` 插入换行、`on_session_deleted` 清理 `preview`、`open_round_target` 优先精确匹配 `call_id`、`parse_lx_open_preview` 宽松解析非法 round、清理废弃死代码。

---

## Phase 4：右栏 `Preview` UI 与主对话流卡片

- [x] `src/ui/right_panel/mod.rs`：5-Tab 顶栏（`Prompt │ Docs │ Todo │ Preview │ Web`）与琥珀 `?` 徽标（移除全局 `Btw` Tab）。
- [x] `src/ui/right_panel/preview.rs`：两段式 Round 头、3 列缩进、顶边 `▂` 分隔线、`Question N` + `[✓]`/`[○]`、黄粗标题、`Recommended:`/`Example:`/`Answer:`、全宽暗底多行输入框、展开 Pending 才显示的底栏（无 `Cancel`）、拖拽/双击/三击选区与复制。
- [x] `src/ui/main_content/lx/history/tool/preview.rs` & `report.rs`：排除出大折叠、固定 2 行无 JSON、`header_with_verb` 严格同色、无按钮整行点击跳转。
- [x] **Review 修复（P1-9 / P2-8 / P2-9 / P3-2）**：
  - `tool::group::is_groupable` 排除 `"preview"`，防止连续调用合并导致链接失效；
  - 修复满宽行尾硬件光标压回末字的问题；
  - 拆分 `src/ui/right_panel/preview.rs`（1045 行 → `< 1000` 行）；
  - 将 `"Preview"` 动词收敛到 `src/ui/text/agent.rs`（`VERB_TOOL_PREVIEW`）。

---

## Phase 5：验证与收尾

- [x] 执行 `cargo fmt`、`rtk cargo clippy --lib --tests -- -D warnings` 及定向/回归单测；
- [x] 更新 `review.md` 标记全部已修复项与验证结果。
