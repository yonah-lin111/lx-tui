# 任务清单：lx 首页左右键切 Agent、Hybrid `@External` 模型/思考等级选择器与用户消息 `@` Tag 展示

> 关联设计文档：`docs/feature/lx-home-nav-hybrid-model-and-mention-tags/design.md`
> 评审报告：`docs/feature/lx-home-nav-hybrid-model-and-mention-tags/review.md`
> 状态：全部阶段（Phase 1–5）已完成、通过验证并合并至 `dev`

---

## Phase 1：需求 1 — lx 首页空输入框左右键切换 Agent

- [x] **T1.1 扩展 `LxEntry::prev()` 并接入键盘分发**
  - `src/app/state/lx.rs`：新增 `LxEntry::prev()` 反向循环；
  - `src/app/update/pane.rs`：拦截空输入框首页 `Left`/`Right`（含 `pending_shells` / 运行中本地 shell 守卫），保留 `Tab`；
  - 单元测试：`src/app/update/chat/tests/hybrid.rs` 覆盖正反向循环、非空输入、非首页、Shell 模式、面板打开与在途 `pending_shells` 拦截。

---

## Phase 2：需求 2 — Hybrid `@External` 模型/思考等级两级选择器与探测

- [x] **T2.1 新增 `src/config/hybrid.rs` 与 `src/config/hybrid/tests.rs`**
  - 实现 `~/.lx-t[-dev]/config/hybrid.json` 读写与原子保存（复用 `crate::platform::write_file_atomic`），加载校验控制字符，损坏时不覆写原文件。
- [x] **T2.2 新增 `src/chat/hybrid/probe.rs` 与 `src/chat/hybrid/probe/tests.rs`，扩展 ACP 协议**
  - 只读解析 `opencode.json[c]`（含 v2 对象型 `model`、`agents`/`agent`、`provider`/`providers` 及对象/数组型 `variants`）与 `model.json`；
  - 异步探测 `opencode api GET /api/model`（过滤 `enabled: false`）并回退 `opencode models`，子进程配置隔离进程组与超时清理；
  - `src/chat/hybrid/acp/{protocol,client}.rs`：支持 `models` 协议回退、`split_model_and_effort`、`parse_model_config` 合并 `effort`、`session_set_model` 拆分 `model` + `effort` 与复位。
- [x] **T2.3 `LxMention` 两级模型/思考等级选择器与搜索输入**
  - `src/app/state/lx/mention/{external,model,catalog}.rs`：支持 `Models`/`Variants` 两级切换、`TextInput` 模糊搜索与自定义模型输入、`has_configured_default` 首次 `Enter` / 后续 `Shift+Enter` 区分、`CatalogProbed` 实时刷新已打开面板；
  - `src/app/update/pane/external_model.rs` & `src/event/paste.rs`：闭环消费全部输入与剪贴板粘贴；
  - `src/ui/main_content/lx/mention.rs` & `src/ui/mention.rs` & `src/ui/text/agent.rs`：Subagent 风格 `> ` 搜索栏（含硬件光标）、`Variants` 渲染、默认模型副行展示与文案集中。
- [x] **T2.4 事件层异步探测、持久化、重试与 `stopped_by_user` 语义**
  - `src/event/chat/hybrid/{mod,model,lifecycle,snapshot,spawn_resume,stream,wait}.rs` 与 `src/event/config_reload/mod.rs`：异步探测、`SetExternalDefaultModel` 持久化/回滚/重载、`spawn` 回退默认模型、`model#effort` 切模校验、`stopped_by_user` 反重试语义与重试编号/复位修复。

---

## Phase 3：需求 3 — 用户消息下方 `@<Tab>: <content>` Tag、`@[refer-*]` 增强与历史修复

- [x] **T3.1 数据库 v40 → v41 迁移与 `MessageAttachmentKind` 扩展**
  - `src/db/{mod.rs,migration.rs,migration/schema/recent.rs,chat/attachment.rs}`：`SCHEMA_VERSION = 41`，重建 `agent_message_attachment` 扩展 `mcp`/`subagent`/`external`；
  - `src/db/chat/attachment/tests.rs`：补齐真实 v40 → v41 升级回归测试（行留存、CHECK 约束、索引、`ON DELETE CASCADE`、`integrity_check`）。
- [x] **T3.2 `@` 附件提取、`<user_references>` XML、系统提示与 `lx-guide`**
  - `src/chat/prepare.rs`：提取非空 `Mcp`/`Subagent`/`External` 附件；实现 `render_user_references_block`（`Image` 使用 `label`、目录末尾 `/` 归一去重、控制字符清洗），并在 `stream_start.rs` 与 `steer.rs` 注入；
  - `src/chat/prompt.rs` & `src/skills/assets/lx-guide/`：新增 `# User @ references`、`PROMPT_VERSION` 递增为 `"lx-21"`、同步 `SKILL.md` 与 `references/commands-and-mentions.md`。
- [x] **T3.3 历史分色渲染与 `prompt_history` 修复**
  - `src/ui/{style.rs,text/agent.rs,main_content/lx/history/paint.rs}`：用户消息底部渲染 `@<Tab>: <content>`，仅 `@<Tab>`（剪贴板图片为 `Image`）按 7 色高亮，`: <content>` 保持默认色；
  - `src/app/update/chat/{mod,openclaw}.rs` & `src/event/chat/steer.rs`：仅跳过非内联剪贴板粘贴图片，恢复全部 `@` 提及消息的 `prompt_history` 记录与 `↑`/`↓` 召回。

---

## Phase 4：验证与代码规范收口

- [x] `cargo fmt --check` 通过
- [x] `cargo clippy --all-targets -- -D warnings` 0 errors
- [x] 受影响模块单测全量通过（`config::hybrid`、`chat::hybrid`、`chat::prepare`、`chat::prompt`、`db::chat::attachment`、`app::state::lx`、`app::update::chat`、`app::update::pane`、`event::chat::hybrid`、`event::config_reload`、`event::paste`、`ui::main_content::lx`）
- [x] 全部修改/新增生产文件 ≤ 1000 行、测试文件 ≤ 1500 行、生产代码零 `unwrap()`/`expect()`

---

## Phase 5：评审报告（`review.md`）P0 → P3 修复

- [x] **P0-1**：活跃实例 `model#effort` 切模校验与 `parse_model_config` 合并 `effort`
- [x] **P0-2**：`to_item_view` 解耦 `interrupted_by_user`，严格绑定 `user_stopped`
- [x] **P1-1**：`@External` 模型面板空列表吞键与编辑器快捷键/粘贴隔离
- [x] **P1-2**：`spawn`/`resume` 切模失败不伪报生效模型；切回裸模型复位旧 `effort`
- [x] **P1-3**：`hybrid.json` 损坏不静默覆写，加载补充 `validate()`
- [x] **P1-4**：`wait()` 全等合并 `user_stopped`；`<external_agents>` 快照 `"stopped"` 高优先级
- [x] **P1-5**：`/api/model` 过滤 `enabled: false`；兼容 OpenCode v2 对象 `model`/`agent`/`providers`/数组 `variants`
- [x] **P2-1 ~ P2-8**：悬停不破坏视口、`"default"` 变体与自定义模型校验、弹窗 8 行高度预算、配置重载/失败回滚/面板实时刷新、`pending_spawns` 清理与取消优先级、`retry_count` 复位、`JoinSet` 防空转、`<user_references>` 路径与 `steer` 注入、`Automation` 历史记录、`PROMPT_VERSION = "lx-21"`、`lx-guide` 修正、超限生产文件拆分、测试抽离与 DB v40 → v41 升级测试
- [x] **P3-1 ~ P3-3**：空 `@[refer-*]()` 过滤与控制字符清洗、英文 UI 文案集中至 `src/ui/text/agent.rs`、首页 `pending_shells` 守卫与 `probe.rs` 进程组隔离清理
