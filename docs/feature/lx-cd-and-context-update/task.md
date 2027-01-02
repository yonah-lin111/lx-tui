# `/cd` 与 Context update 实施清单

> 状态：**全部实施、UI 细化、Review 修复与自动验证已完成（待用户实机 `cargo run` 验收及确认合并）** · 2027-01-02  
> 依据：[design.md](./design.md) D1–D7 · [review.md](./review.md)。勾选表示已有验证证据；未勾选项为待用户实机验收项。

## 0. 审核门槛

- [x] Grill Me 逐项确认分组、来源、工作树发现、项目参照、原位替换、空列表只读、模型净变化及真人发送边界。
- [x] 三个只读 explore 完成检索；核对 Codegraph、Codebase Memory 主 checkout 和关键路径覆盖。定位到 `app`、`event`、`db`、`daemon`、`chat/context` 与历史绘制的共同约束。
- [x] 编写设计与任务文档，按照设计 §2.1 的冲突表核对规范、源码与验收场景。
- [x] 用户审核两份文档并确认实施，完成 T1–T9 实施、4 笔 UI 细化及 3 路对抗式 Review 修复（见 [review.md](./review.md)）。
- [x] 实施前核对工作区用户改动与 DB 最新版本（v60 → v61）；所有改动均在独立 worktree 分支 `feat/lx-cd-and-context-update` 完成。

任务编号按领域组织，不代表执行顺序。**先做 T6 的共享迁移与兼容读写**，再做 T1–T2 面板、T3–T4 目录卡。T5–T8 同为模型更新契约，必须先接通真实发送的入口、事务、请求、回放和投影，再移除旧即时写入；不要交付一个新旧都写或都不写的中间版本。T9 收口验证与规范。

## T1. 目录归属与可用工作树发现（D1–D3）

### T1.1 收敛纯状态输入

- [x] `src/app/state/lx/cwd_switch.rs`：保留原访问历史顺序和启动根兜底；另按最新实际切入目标建立来源映射。若 `visited_history_newest_first` 还有仅需要路径的调用方，保持它的路径语义，复用内部遍历，不复制一套近似排序规则。
- [x] `src/app/state/lx/slash/cd.rs`：原 `is_project` 拆为 `is_start` 和 `group`。`is_current` 只跟随有效执行目录；`last_source` 只来自成功且 `from != to` 的 `to_cwd`。保留原 `path`，展示路径不反向解析为操作路径。
- [x] `src/app/update/chat/slash_cd.rs::build_cd_panel`：输入项目起点、active、历史、引用根兜底、可用工作树纯数据。已绑定会话优先使用 `cd_project_cwd`；无会话或旧库无可靠起点时按设计 §3.2.1 处理。`Start`、是否已切离及空参回根复用同一起点。
- [x] `src/db/chat/mod.rs`、`src/db/chat/user_shell.rs`：创建主会话时写入精确起点；客户端与 Daemon 传递起点，不能用 active 或 `repo_key` 顶替。`src/db/session_move.rs` 同事务改为迁移目标 `target_cwd`，`src/app/update/chat/slash_move.rs::apply_session_moved` 同步全部绑定窗格。`/resume` 回读、`/fork` 继承、`/new` 清理。
- [x] `src/event/chat/session_move.rs:76` 也消费 `visited_history_newest_first`。若提取共用候选逻辑，确保 `/move` 的历史来源、排序与信任不被 `/cd` 自动发现的未访问候选污染。
- [x] 规范路径去重、嵌套工作树最长根优先、独立仓库判别。禁止以字符串 `starts_with("/repo")` 认定 `/repo-two` 属于项目。不要从 `from_cwd` 推断操作者。

**最小固定样本**：启动 `/r`，另一棵树 `/r/.worktrees/a`，另一棵从未访问 `/w/b`。下表左列是按时序追加的事实，右列是该步结束的断言。

| 记录 | 面板断言 |
| --- | --- |
| User `/r` -> `/r/docs` | `/r` 在首位，`/r/docs` 为当前，均为 Project |
| Tool `/r/docs` -> `/r/.worktrees/a` | `a` 为 Worktrees、当前、有 Agent；自动发现的同一路径不重复 |
| Tool `a` -> `/tmp/demo` | `a` 仍有 Agent；`/tmp/demo` 为 External、当前、有 Agent；`/r/docs` 没被标 Agent |
| User `/tmp/demo` -> `/tmp/demo`，仅对齐 `@` | 来源不变；不生成注入卡 |
| User `/tmp/demo` -> `a` | `a` 去掉 Agent；`/tmp/demo` 仍标 Agent；`/w/b` 一直可见且无来源 |
| 回退最后一次真实切换 | 使用存活记录重算来源、当前项和相对顺序，无过期缓存 |

### T1.2 事件层工作树发现

- [x] `src/git/mod.rs::query_worktrees` 与 `checkout` 是查询、checkout 归属的复用入口。只在事件层后台查询。复用已有同根快照时确认包含主 checkout；只含 linked 树的候选列表不能完整覆盖从 linked 启动的情况。
- [x] 以一次打开为查询单位，必要时由 `src/app/effects.rs` 增加域内请求。后台处理 canonical 路径、存在性、bare、失效、同名别名与分支；`app` 收纯 DTO，不引入 `git` 依赖；不要逐次键入启动进程。
- [x] `Repository`：加入所有可用其他树根。`NotRepository`：按启动目录层级。`Failed`：不拿失败当“仓库已消失”；同根已有结果可继续用，否则仅用会话路径。查询失败和手动切换失败分开处理。
- [x] 回执核对面板仍开、窗格 ID、所属会话、启动根、打开代次；`None` session 也需要代次。重建取当前 query 和当前历史，以路径恢复选中项。按 §3.1.1 区分排序与精确默认选择。若所选路径消失，不得把原下标分配给其他目标并直接提交。无效回执原样丢弃，不弹 Toast。
- [x] 同会话多窗格切换、`/rewind`、`/resume`、`/new`、`/move` 后刷新或失效；不同 session 不能互串访问历史。禁止渲染时调用 `canonicalize`、Git、DB。

**验收**：在无历史的会话里仍能浏览同仓未访问工作树；在 B 仓临时执行时重新打开仍列 A 仓工作树；延迟结果不能把用户已选择的路径悄悄替换为其他路径。

## T2. 面板操作与空列表阻断（D5）

- [x] `src/ui/main_content/lx/slash_cd.rs::build_cd_panel_model`：复用 `GroupedPanelModel`，以 `Project` / `Worktrees` / `External` 作为独立禁用分组头（`disabled: true`、`pin_first_header: true`），来源与分支作为行末次要信息。`src/ui/main_content/lx/slash.rs` 透传 `disabled_mask` 跳过分组头。
- [x] `src/ui/text/sandbox.rs` 集中英文字符串，含 `Project`、`Worktrees`、`External`、`Start`、`Agent`、空占位与 `Send a message before using /cd.`。当前标记继续取统一资源。按显示列数裁剪，滚动条右边留槽。
- [x] `src/app/update/chat/slash_cd.rs:156-244` 与 `src/app/update/chat/slash.rs:522-641` 共用执行前守卫。面板打开、浏览、过滤不能触发守卫。所有有效确认在关闭面板、同目录短路、空参回根、投递 Effect 之前处理；无匹配 Tab 和占位点击不算确认。
- [x] `src/event/chat/cwd_switch.rs::finish_manual_cd` 在已有 pane/session/草稿版本校验后、写 DB 前复查列表非空；过期回执禁止提示到新会话。有效但已空的同会话回执只提示一次。
- [x] 忙碌、恢复中、同会话其他窗格生成中、路径无效及 `@` 根对齐保持原校验。仅浏览候选不能触发 `approved_external_dirs` 或开放工具权限。

关键顺序示意（伪代码，`true` 表示事件已消费）：

```rust
if from_tab && !has_matches { return true; }
if block_if_session_loading(state, pane, true) { return true; }
if block_empty_cd_execution(state, pane) { return true; }
if !has_matches { return submit_typed_path(state, pane); }
// 有匹配时继续当前项、busy、执行根与 mention 根的既有校验。
```

**测试定位**：`src/app/state/lx/slash/cd/tests.rs`、`src/app/update/chat/tests/cd_panel.rs`、`src/app/update/chat/tests/cwd_switch.rs`、`src/ui/main_content/lx/tests/cd_panel.rs`、`src/event/tests/lx_cwd_switch.rs`、`src/event/chat/tests/cwd_switch/mod.rs`。

- [x] 先更新旧“空会话可执行”夹具：需要有效切换的测试建立真实非空消息；另外独立保留“旧草稿记录能恢复”的兼容测试，不把二者混为一谈。
- [x] 空列表覆盖：菜单浏览、`/dir `、`/cwd `、有匹配 Enter/Tab、点击、手敲无匹配 Enter、关闭面板后直接提交、当前目录、历史清空后迟到回执。断言无 `ChangeSessionCwd`、无 DB 修改、草稿不变、提示落 `pane.lx.toast`。
- [x] 非空覆盖：路径精确匹配、模糊筛选、未访问/嵌套/失效工作树、符号链接别名、同名尾段、中文和宽字符、40 列、极低视口、滚动后点击。每个有命中的视觉行，断言点击目标与键盘高亮确认目标相同。

## T3. 复用统一系统卡（D4、D6）

- [x] 在 `src/ui/main_content/lx/history/system_event.rs` 内提供统一 `context_update_card`：标题 `◆ Context update · <Directory|Model|Reasoning>`，折叠态 2 行（标题 + 单行截断摘要），展开态 `├─ <完整折行摘要>` + `└─ prompt inject:` + 剥离协议 XML 外壳后的压暗正文；存在非空正文或摘要截断时整卡文字行均可点击。
- [x] `history/cwd_switch.rs`、`history/model_switch.rs`、`history/tool/cwd.rs` 与 `history/snapshot/switches.rs` 负责把各自记录适配为公共构建参数。模型+思考等级同变合并单行归为 `· Model`，仅思考等级变化归为 `· Reasoning`，缺省等级 `Default`。同步统一 `user_shell` / `proc_exit_label` / `tool::external` 小写状态后缀。
- [x] `history/timeline.rs` 对真实 User 目录切换逐条投影，不再合并相邻手动切换；过滤仅 `@` 变化的空提示，不删除实际 DB 记录。`Move` 和旧独立模型事件保持原语义。调整 `src/app/update/chat/cwd_switch.rs` 的折叠定位，不能再把相邻用户卡当成同一点击组。
- [x] 核对 `history/source.rs` 与 `src/app/state/lx/status.rs` 的历史存在性，避免只有空提示记录却切走欢迎页。`history/context_injection.rs` 的旧状态通知和 `Code review` 特例保留原显隐与去重。
- [x] `src/ui/main_content/lx/history_hit.rs`、缓存签名及折叠目标同源。按记录 ID 或 `(message_id, call_id)` 定位，不能用变化的可视下标。点击、复制、滚动、sticky、工具大折叠互不干扰。

**验收**：默认摘要不直接铺满注入正文；点击第二张的 `Prompt` 不改变第一张。标题不带多余树连接符，最后节点续行无竖线，改宽度后点击区域与绘制一致。用 `history/tests/cwd_switch.rs`、`history/tests/model_switch.rs` 锁定缓冲区与点击行为。

## T4. Agent 切目录成功原位替换（D4）

### T4.1 取得真实反馈片段

- [x] `src/chat/tools/output.rs:122-135`：抽取显式切换成功的目录反馈格式化逻辑，供 `format_for_model` 与结构化结果复用；`:1221-1237` 原有 `from/to/changed/reason` 照常保留。
- [x] `src/chat/agent_loop/cwd_switch.rs`：仅在 `Moved` 后准备自动切换关联信息。合成步骤成功时可以显示目录摘要，**不可提前展示预计的 Prompt**。显式绑定父调用和合成调用；重定位失败仍把已切换的说明带给能够提交的父错误结果。
- [x] `src/chat/agent_loop/tool_batch.rs::commit_result_with_notes`：为目录片段预留预算，在最终 `model_output` 保留一次。父工具成功结算并保存后把已保留的片段与合成调用 ID 一并透传；父取消或结果丢失只有变更摘要。普通工具正文、敏感参数、hook 反馈不得混入卡片，不靠扫描模型文本判断来源。
- [x] `src/chat/agent_loop/streaming_step.rs` 与 `src/chat/agent_loop/mod.rs` 两条路径都验证。父操作失败和目录移动失败是两件事；不能因写失败抹掉已经成功的目录移动。
- [x] `src/app/state/lx/chat/tool_view.rs:422-427` 增加可选 `context_update_text` 并兼容缺字段，`src/event/chat/tool_calls.rs:565-581` 及 `src/chat/agent/exec/events.rs` 保持展示投影一致。检查实时态、结果 JSON 回放与旧历史兼容。

### T4.2 只在消息内绘制一次

- [x] `src/ui/main_content/lx/history/tool/cwd.rs`、`src/app/state/lx/chat/steps.rs`、`history/snapshot/steps.rs`：真实成功且 `changed=true` 时走 T3，新自动步骤先出摘要，确认父反馈保存再补同卡的 `Prompt`。运行、未移动、失败维持工具卡；旧缺损记录按 §4.2 兼容。保留步骤 position、计数和审计，不并入相邻工具摘要。
- [x] `src/event/chat/cwd_switch.rs`、`src/chat/agent/exec/cwd_switch.rs` 的 `Tool` 记录仍不保存第二份轮间 prompt。`src/chat/context/switches.rs` 保留 `User | Move` 过滤，`src/chat/context/replay.rs` 保留跳过 `auto-cd:` 合成工具的约束。
- [x] 纠正把自动切换描述为独立 `Working directory` 卡的过期注释。`change_directory` 审批、拒绝、Plan 标旧、沙箱与相对路径重定位、`mention_cwd` 解耦继续跑已有用例。

验证不变量：

```text
successful_moves = user_directory_cards + agent_directory_cards
agent_success_at_same_position = 1
extra_tool_source_system_updates = 0
auto_cd_synthetic_pairs_in_model_replay = 0
```

第一条针对新产生且已确认成功的真实移动，不统计 `/move`、只对齐 `@`、同目录及旧缺损记录。`src/chat/agent_loop/tests/cwd_switch.rs` 与 `src/app/state/lx/chat/tool_view/tests.rs` 同时比对父工具片段和重新加载后的卡片文本；测试不能只搜标题字符串。

## T5. 模型选择与新用户轮分离（D6–D7）

### T5.1 选择时禁止生成模型更新

- [x] `src/app/update/chat/slash_model.rs::commit_model_switch_now` 去掉选择时的 `render_model_switch_update`、取号调用、即时 `ModelSwitchNoticeView` 和含提示词的 commit。保留 `next_pane_sequence` 供 `permission_switch.rs` 使用，保留选择规范化、保存默认偏好、工作区记忆、底栏及输入 token 重置。
- [x] `src/app/update/chat/pending_actions.rs` 保留流中最后一次选择、切回清空、Esc 撤回与轮末 FIFO 生效。`commit_pending_model_switch` 只提交选择，不创建注入卡。`src/event/chat/compact.rs:829-881` 同步移除绕过发送的写入。
- [x] `src/db/service/chat.rs:935-1013` 使用 `set_chat_session_model` 持久化选择。清理生产路径不再需要的预览 commit/回填；选择持久化失败给发起窗格错误反馈，不能静默伪造成功记录。
- [x] 检查已有 `active_session_model_switch_records_notice_and_toggles_card`、`streaming_model_switch_defers_coalesces_and_flushes_at_turn_end`、`pending_model_switch_flushes_before_steer_promotion`，改为分别断言“选择已变”“待生效项已清”“开轮之前没有记录和卡”。

### T5.2 判定提交来源

- [x] `src/app/update/chat/mod.rs::try_send_internal` 按 `SendOrigin` 和真实发送动作确定是否真人独立提示词，显式传入 `BeginChatTurn`。不得直接使用 `user_initiated` 判定排队消息；禁止拿 `draft` 的文本开头猜来源。
- [x] `src/app/update/chat/steer.rs::promote_after_finish` 仅在原始用户批次晋升为新轮时为真；同轮追加 `src/db/chat/steer.rs` 明确为假。命令触发的自动轮、自动 Report、Build 审批、仅切模式和合成轮均为假。
- [x] 透传到 `src/event/daemon.rs`、`src/daemon/protocol.rs::StartTurnRequest`、`src/daemon/coordinator/engine.rs`。带附件与无附件两路相同。新建会话还要携带精确项目起点。按设计 §5.5.1 复核并递增协议版本；新协议缺失来源拒绝，不兼容忙实例沿用 `src/daemon/discovery.rs` 的保护，不能默认为真人。
- [x] `src/chat/agent/exec/mod.rs::record_model_switch_if_changed` 的复用会话路径改为新提交契约，删除 begin 前的重复写入和提前取旧列表。用户显式输入与内部自动请求区分。

**验收**：选 B 后只执行 `/compact`、`!pwd` 或后台报告，`agent_session` 可为 B，但 `agent_model_switch` 不增加，上一真人轮仍是 A；下一条用户独立消息才出现 A -> B。

## T6. 事务、锚点与升级兼容（D6–D7）

- [x] `src/db/mod.rs`、`src/db/migration.rs`：核对当前 `SCHEMA_VERSION`、最新迁移和新库初始化入口。评审时为 60，不事先占用下一个版本号。一次增量迁移添加三个可空字段和非空锚点唯一索引；起点用于 T1，后两列用于 T5–T8。
- [x] 拟议迁移核心（示意，版本/存在性判断走项目迁移框架）：

```sql
ALTER TABLE agent_session ADD COLUMN cd_project_cwd TEXT;
ALTER TABLE agent_message ADD COLUMN is_prompt_turn INTEGER
    CHECK (is_prompt_turn IS NULL OR is_prompt_turn IN (0, 1));
ALTER TABLE agent_model_switch ADD COLUMN after_user_sequence INTEGER
    CHECK (after_user_sequence IS NULL OR after_user_sequence >= 0);
CREATE UNIQUE INDEX idx_model_switch_user_anchor
    ON agent_model_switch(session_id, after_user_sequence)
    WHERE after_user_sequence IS NOT NULL;
```

- [x] `src/db/chat/mod.rs::begin_turn_with_attachments_and_mode` 接收可信来源与冻结模型，受事务已有 session/workspace 检查保护。依据最近 `is_prompt_turn=1` 的 user 与同轮 assistant 取基线；新合成轮写 `0`。首次无基线或相同配置只写消息。历史 `NULL` 按设计 §5.3 兼容。
- [x] `src/db/chat/model_switch.rs` 提供事务内插入路径，显式传 `from`、`to`、物理序号、用户锚点和唯一提示词。`ModelSwitchRecord` 与 `src/app/state/lx/model_switch.rs` 双向映射保留锚点。保留旧记录读取；不得在开轮事务中再开启独立 `record_model_switch` 事务。
- [x] 按设计 §5.3.1，将 `src/event/chat/stream_start.rs` 的有效 cwd 校验、选择冻结、可信指令准备提到开轮事务前；复用 `src/event/chat/mod.rs` 的 guard 生命周期，防止异步准备时提前清理。准备失败、切会话、关闭、取消时清理暂存。流启动不得重新读另一个选择；DB/广播不得携带 `FrozenModel` 凭据。
- [x] 事务内只在净变化时格式化。复用 `src/chat/agent/model_switch.rs`，覆盖 variant-only、模型变化、两者变化、provider 切换同名模型、特殊字符。统一使用英文及现有转义，防止重复包裹。
- [x] `src/db/service/chat.rs:651-727` 与 `src/app/update/chat/mod.rs::on_turn_committed` 把新卡和 user 同批交付；`stream_start` 构建请求前必须已看见该记录。提交失败无半条 user、assistant、附件、卡或基线，输入可重发。不能在 UI 乐观插入后等待 DB 修正。
- [x] 验证新消息和切换记录的物理序号分别为 `N`、`N+1`、`N+2`，后续共享事件取 `N+3`。锚点为 `N`，包括 `N=0` 时不能用零代表无锚点。旧无锚点记录仍通过旧序号独立回放。

**数据库定向验证**：使用临时库或旧库副本，核对新建、旧版升级、重复打开、旧行内容与数量、唯一锚点冲突、事务注入失败回滚、`user_version` 和 `PRAGMA integrity_check`。不拿真实开发库试迁移。旧版本二进制不直接打开升级后的库；必要回退使用升级前副本，不手改版本号。

## T7. 真实请求、历史与预算（D7）

- [x] `src/event/chat/stream_start.rs`、`src/chat/agent/exec/mod.rs` 传真实当前 user 序号；没有当轮 user 的计数、预览或压缩调用不能借用上次锚点。`src/chat/context/mod.rs` 为当前 draft 与历史 user 复用同一条插入逻辑。
- [x] `src/chat/context/switches.rs::collect_retained_updates` 对锚定记录和旧独立记录分流，包含裁剪分支里的 `rfind`。权限、hook、目录、旧模型的前置排序不动。历史项按 `PlannedTurn.user_sequence` 对应，非真人组不得匹配。
- [x] `UserText` 或完整 `UserContent` 后调用 `synthetic_user_indices.insert(items.len())` 再 push 模型更新，当前轮在 skill 前，历史在 `turn.items` 前。图片索引、真正用户识别、最后一条真人消息、失败状态标记与工具调用配对逐个验证。
- [x] `current_turn_tokens` / `draft_exceeds` 含当前包裹后提示；历史预算和 `ContextGroup` 含各自的更新。`max_pre_update_sequence` 不包括锚定更新的物理 `N+2`。压缩时不会把完整消息组错误判成有跨界前置更新。裁掉宿主则裁掉卡对应模型项，不漂移到下一条用户消息。
- [x] 在 `src/chat/context/tests/model_switch.rs` 保留原 `model_switch_injects_system_update_in_sequence_order_before_draft` 作为**旧独立记录**兼容用例，另测新锚点。保留 `tool_source_cwd_switches_are_never_replayed_as_system_updates`，避免误移动所有系统更新。
- [x] 在 `src/chat/context/tests/cache_stability.rs` 对固定环境、无动态 skill 的样本比较当轮和下一轮历史的相同请求前缀；在 `src/chat/context/tests/compact.rs` 检查压缩边界与最新用户消息未被更新替代。

**建议请求断言**（伪代码）：

```rust
assert_eq!(model_updates_for(user_id).len(), 1);
assert_eq!(position_of(update), position_of(real_user) + 1);
assert!(synthetic_user_indices.contains(&position_of(update)));
assert!(!synthetic_user_indices.contains(&position_of(real_user)));
assert_eq!(replayed_update_text, first_request_update_text);
assert_eq!(expanded_card_text, first_request_update_text);
```

## T8. 历史投影、跨端和会话生命周期

- [x] `src/ui/main_content/lx/history/timeline.rs` 将锚定模型记录排除于常规 `min(sequence)` 外层游标与旧卡合并，只在对应 `TimelineEntry::Message(user)` 后插入一次。现有状态注入在 user 前的特例照旧，不能抢占 user 后第一张卡的位置。缺失宿主暂不展示。
- [x] `src/daemon/protocol.rs`、`src/daemon/coordinator.rs`、`src/daemon/live_state.rs`：提交回执 `StartTurnResponse`、`SessionExecutionStarted`、`LiveTurnSnapshot` 覆盖模型更新投影；`src/app/update/chat/daemon.rs` 与 `daemon/projection.rs` 按 session/代次/ID 幂等合并。Steer 切段清除当前段投影，历史锚点不迁移。不要在每个 token 增量中复制整段提示。
- [x] 模拟 HTTP 先到、广播先到、重复广播、流中重连、旧窗格已关闭、同一会话两个观察端。每个客户端都能在对应 user 后看到一张相同的卡，DB 只有一行。普通 user 与 assistant 序号关系仍与 `ensure_turn_messages_ordered` 一致。
- [x] `src/db/service/chat_load.rs`、`src/db/service/tests/resume.rs`：未再发送前退出并恢复只还原选择；已发送恢复后卡不漂移，原提示词不重新渲染。读取失败与成功读取空记录分开，不能 `unwrap_or_default()` 后覆盖现有历史。切换其他会话不继承当前选择差异。
- [x] `src/app/update/chat/rewind.rs:209-251`、`src/app/update/chat/rewind_system.rs::select_model_switch` 共用独立候选，不可第二次 `.last()` 取错目标；`src/db/chat/model_switch.rs::revert_model_switch` 拒绝独立删除锚定更新。`src/db/chat/rewind.rs` 按宿主逻辑序号删除、恢复存活基线及选择；文件单独回退不移除对话记录。旧独立切换仅在原有条件满足时可单独撤销。
- [x] `src/db/chat/fork.rs`、`src/db/chat/model_switch.rs::copy_model_switches_for_fork`：同一窗口复制 user 来源与更新锚点，裁剪窗口边界以宿主为准，检查模型选择的边界查询也使用逻辑顺序。保留旧记录 ID 重生和会话隔离。
- [x] 对所有读取 `agent_model_switch.sequence` 的恢复、fork、压缩、撤销和展示查询做一次归属审计：**分配与同步游标用物理序号，轮边界用宿主序号**。基线检索不应被 compact 隐藏或尾部自动轮覆盖。保留 `history/anchor.rs` 的真实下标和 ID，检查 `history/paint.rs` 撤销高亮不把已锚定模型卡当独立操作。

## T9. 验收矩阵与检查顺序

以 `A/Low` 为上次真实用户配置。每个场景独立开始；“新增”只数本次动作，不含旧历史。所有 UI 测试同时核验位置、点击热区与摘要，不只匹配卡名。

| ID | 操作 | 预期 |
| --- | --- | --- |
| C01 | 无消息，打开 `/cd` 后浏览未访问树，再点选 | 允许浏览；一次窗格 Toast，零切换、零授权 |
| C02 | 手敲 `/cwd /new` 无匹配，Tab 后 Enter | Tab 无动作；空列表 Enter 提示，非空走标准手动解析 |
| C03 | 从 linked tree 启动并切到另一独立仓库 | 启动项置顶，主 checkout 在 Worktrees，外部路径标当前 |
| C04 | Agent 切同仓嵌套树，用户对齐 `@`，离开，再用户切回 | 首次一行带 Agent；对齐不改来源，实际用户切回才去标 |
| C05 | 打开后过滤、键盘移动、关闭再重开，旧查询迟到 | 保留最新选择和 query，旧结果不覆盖，不自动执行 |
| C06 | 手动连续切目录两次，展开第二张并恢复 | 两张独立记录，第二张正文匹配第二次提示；无空提示卡 |
| C07 | 显式工具成功、无变化、拒绝、失败 | 只有真实成功原位替换，失败原因仍可见，无重复系统卡 |
| C08 | 自动切换成功后父写失败，再恢复历史 | 原位目录卡 + 父工具错误；无伪造的额外工具请求或轮间注入 |
| C09 | 启动目录模糊命中，外部路径完全命中；用户移动高亮后 Git 回执重排 | 精确项初始选中；手动选择不被重排抢走；原项消失时不能误提交另一项 |
| C10 | linked 子目录启动，从主 checkout 恢复；多窗格同仓 `/move` 后再恢复 | Start 和分类基准精确一致；`repo_key` 不代替起点。旧库有证据走兼容，缺证据按设计兜底 |
| C11 | 合成步骤已成功，父工具未结束、重定位失败、输出超长、取消分别验证 | 等反馈保存再补同卡正文；没有可靠片段只有摘要，不能展示计划中的 note |
| C12 | 折叠 2 行与展开态、超宽截断、协议 XML 剥离、点击切换与缩放 | 存在非空正文或摘要截断时整卡文字行可点；展开不泄露外层 XML 标签（保留代码围栏）；`auto-cd:` 阶段一短路径无正文不可点 |
| C13 | 只有 Shell 消息的会话执行 `/cd` 后发送第一条真人提示词 | 允许切换，首次模型只建立基线。只有系统通知而消息数组为空仍拦截 |
| M01 | 首条提示前任意选模型，再发送 | 初始配置，无变更卡 |
| M02 | 选 B/Max，再 B/High，静置、结束流或重启 | 无新增更新记录；选中 B/High，基线 A/Low |
| M03 | M02 后发送真实提示词 | 用户下方一张，Model 与 Reasoning 各一行；请求对应位置仅一个更新 |
| M04 | 只改 High；另测切到 B 后回 A/Low | 前者仅 Reasoning；后者零卡、零注入 |
| M05 | A 生成中选 B，同轮 Steer 被 A 接收 | 本轮无卡；A 继续。等用户再次独立发给 B 才出卡 |
| M06 | 未送达的真人输入出队或晋升独立轮 | 入队不出卡，真正作为新轮提交时按冻结配置最多一张 |
| M07 | 选 B 后自动报告先运行，再由用户发提示词 | 报告不消费 A；真人轮仍正确显示 A -> B |
| M08 | 提交前校验失败、DB 回滚、网络失败、请求重试 | 未提交无卡；已提交保留原卡，重试不重复 |
| M09 | 同轮有图片、skill、目录更新、权限更新 | 图片留在 user，模型紧随 user，其他事件顺序与预算正确 |
| M10 | 恢复、压缩、裁剪、分叉、撤回再发送 | 不把旧更新挪到新 user 下；无孤儿、漏算或重复 |
| M11 | Daemon HTTP/SSE 乱序、重连、第二窗格观察 | 用户序号不漂移，两个视图各显示同一条记录一次 |
| M12 | 升级带旧独立模型切换和空 prompt 的旧会话 | 旧记录顺序不变，空提示无假卡，首次新发送不重复旧变更 |
| M13 | 准备快照时模型配置变化、cwd 失效、切会话或取消 | 快照要么被安全丢弃，要么与实际模型和来源一致；无残留 guard、无过期卡 |
| M14 | user 43、assistant 44、锚定更新物理 45，checkpoint 截至 44，fork 窗口 `[43,45)` | 45 属于 43；压缩后不漂移，分叉包含且只含一张；下一物理序号 46 |
| M15 | 缺来源请求、旧协议忙实例、HTTP 回执丢失、Steer 切段后重连 | 无自动按真人处理，无重复开轮；前段卡还在原 user 下，后段不复制 |
| M16 | 旧库升级、重复打开、新库对照、读取失败、锚点冲突 | 三列与唯一索引一致；成功空结果和读取错误不同；失败事务无半写 |
| M17 | 发送前 B 被禁用，或 A/B 展示名相同但 provider 不同 | 按实际规范身份比较，回退到原配置无卡，真实跨 provider 变化可辨识 |
| X01 | 完整执行设计 §6.2：空列表、切模型、用户切目录、恢复、发送、Agent 切目录、对齐引用根、再发送 | 最终 3 张新卡。逐一比对 User 轮间提示、真人消息后模型更新、Agent 工具反馈；复制用户输入不含任一注入正文 |

### 自动检查与人工检查

- [x] 按影响面逐段运行。以下命令是**后续计划**，不代表已通过。确认过滤器确实命中目标用例，禁止用 `0 tests` 当通过。新测试写同层 `tests.rs` 或 `tests/`，不内联生产文件。

```bash
rtk cargo test cd_panel
rtk cargo test cwd_switch
rtk cargo test change_directory
rtk cargo test auto_switch_before_write
rtk cargo test model_switch
rtk cargo test pending_actions
rtk cargo test chat::context::tests::compact
rtk cargo test chat::context::tests::cache_stability
```

- [x] 对新增升级、Daemon、恢复、fork、rewind、无头入口用实际新增测试名精确执行；涉及公共类型改动后检查 `rtk cargo fmt --check` 和 `rtk cargo clippy --all-targets -- -D warnings`，按项目提交要求完成相应测试。记录命中数及失败原因。
- [x] 按设计 §6.1 更新 `docs/standards/tui-design-requirements.md` 与 `docs/standards/lx-message-block-display.md` 里 `/cd`、目录工具、系统事件和模型切换口径，保留明确标注的旧卡兼容规则。若新增源模块，同步 `docs/standards/project-directory-structure.md`。
- [ ] 用户运行 `cargo run` 人工确认宽窄窗格、顶部欢迎页空列表 Toast、工作树发现、目录卡原位替换与模型卡发送后展示。Agent 记录自动测试和未实机核验项。

**完成条件**：D1–D7 均有对应自动化证据；UI 和模型请求顺序能够通过同一条用户消息关联；旧记录可读；迁移与异常路径已验证；实际代码、文档、测试三者口径一致。
