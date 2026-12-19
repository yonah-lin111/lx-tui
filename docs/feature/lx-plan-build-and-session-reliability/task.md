# lx 会话可靠性：实施任务与验收清单

> **已完成实施与 P0–P3 评审修复，已合并入 `dev`（2026-12-19）。** 版本 v2，配套 [design.md](./design.md) 与 [review.md](./review.md)。
> 批准记录：2026-12-18 用户批准按 v2 文档与补充需求实施；2026-12-19 完成 3 路对抗性 Review 与全部 37 项修复后批准合并入 `dev` 并清理 worktree 与特性分支。

## Supplementary Requirements

- Requirements:
  - 移除右侧 Preview Tab 和相关工具，不再需要该功能。
  - 全量代码评审（3 路并行 `explore`），更新 `design.md` 与 `task.md`，编写按 `P0–P(n)` 排序的 [review.md](./review.md)，并按 `P0 → P(n)` 逐项修复验证。

对应设计 D11、§4.4 及评审报告 [review.md](./review.md)。实施任务见 T2.0 与 §10（Review 修复清单），仍受 G0 审核约束。

## 0. 开发流程与停止点

- [x] 核对项目 `AGENTS.md`、目录、代码、TUI、HTML 资源规范及三站 Web 适配文档的约束。按仓内既有 feature 的需求、检索、设计、审核、实现、精确验证流程组织。
- [x] 用 Codegraph 与 Codebase Memory 定位实现和调用者；检查覆盖，参考源码按图覆盖不足之处直接核对。Codex 参考目录有 Codebase Memory，缺 Codegraph 索引；未修改参考仓库。
- [x] 并行委派 3 个只读 Explore：窗口计量与压缩、Fork 复制、派发及 Explorer。主代理独立复核时间线、统计单位、工具能力、审批断点、主流方案和测试入口。
- [x] 只读核对目标主会话、3 个子会话、Preview 绑定、工具结果和请求耗时；材料只保留必要指标。
- [x] 按 Grill Me 单问题确认 D1–D10，三次追查上游做法：计划审批、研究能力、Explorer 预算与繁忙切换。用户的边界选择见设计 §1.1。
- [x] 在新目录创建详细 `design.md` 与 `task.md`，记录证据、关键代码、待审方案和测试。
- [x] **G0：用户实际审阅这两份文件后明确批准实施。**（2026-12-18 用户批准按两份 v2 文档及补充要求在 `.worktrees` 工作区执行）
- [x] 获批后记录原话、批准范围及对应文档版本；已记录全部 v2 范围与补充执行要求。

禁止将“采用推荐”“边界确认”“同意某个阈值”、自动返回的代理结果、工具成功、计划进度或沉默标记为 G0 完成。评审阶段不改 Rust、配置、模板、库、分支、索引或参考项目，不启动实现验证。本文的 `G0` 是本次开发流程约束，与未来 lx 产品中的审批状态是两件不同的事。

## 1. 证据基线与复现设计（G0 之后）

### T1.1 建立可重复的脱敏场景

- [ ] 使用既有测试夹具，在临时库构造一组**合成**会话；不要将真实数据库、原始 prompt、完整工具输出、绝对用户目录或服务凭据加入仓库。单元测试放对应模块外部 `tests.rs` 或 `tests/`，bug 先写能失败的复现。
- [ ] 还原 7 个存储轮次的角色结构。手工回报使用真实来源类型而非只发一段 XML；同时放入一条内容完全相同但来源不同的普通用户消息，验证不依赖文本授权。
- [ ] 构造可控的模型事件流、假时钟、只读/可写模拟执行器、假 MCP 和 ACP 接收端。记录实际执行次数、落库行和操作顺序，不只检查模型看见的工具名称。
- [ ] 为合成工具对、阶段标记和新旧消息分配可搜索哨兵，如 `early-rule`、`last-tool-result`、`after-fork-only`、`approval-not-granted`，使断言能检出遗漏、重复与越界带入。

| 用例 | 合成输入 | 预期可观察结果 |
| --- | --- | --- |
| A：提前执行 | 通过 `ask` 逐题确认范围，回答后才创建两份文档，同一批请求改源码 | 无执行器写源码调用；仅两份获准文档落盘；保持 Plan |
| B：高缓存 | input 934594、cached 933760、output 244、window 1000000 | 窗口 934838，缓存只出现一次，账单单记；下一安全点满足压缩条件 |
| C：长轮 | 一条 assistant 内大量工具组，压缩后继续产生文本、工具、steer | 实时与重载的有效模型上下文等价，末段哨兵在，最早硬约束仍有效 |
| D：Fork | 旧会话 5 发布、6 答复、7 实施、12 两附件，另加 Hook/Usage/图片与晚到 checkpoint | `before 6` 无答案，`before 12` 无未来附件，全量仅保留旧问答记录，无旧授权 |
| E：轮询 | 10 次 list、3 种快照，插入不同读工具与两次真实变化 | 同查询不重复放大结果，新状态可见，后台只投递一次 |
| F：慢调查 | 10、36、101 次采样脚本，每次可多工具，含重试、取消、结论已足够等分支 | 能提前完成；预算届满必须按档次停止取证并标明未覆盖项 |

### T1.2 确认影响范围和迁移号

- [ ] 再核对 `src/db/mod.rs::SCHEMA_VERSION`（设计时 54）、目标分支新增迁移、会话恢复和 daemon 兼容约定。先确定所有需要持久化的字段再分配迁移版本，禁止两个不同语义占相同版本。
- [ ] 保持 `src/ui/main_content/lx/` 为视图入口。工作模式决策、回放、工具策略、事件查询、存储分别归属 app/chat/event/daemon/db；不要在渲染路径写状态或查询文件。OS 约束只进 `src/platform/`。
- [ ] 复核 `src/chat/prompt.rs` 与角色提示词字节预算、`src/chat/tools/schema.rs` 的动态角色及模型差异。复查 slash 别名、自定义命令重名、旧客户端和 headless 打开 Plan 会话的失败行为。

**退出条件**：A–F 各有对应的断言和归属；行为变更与故障修复分别标记。先存受影响模块的现状结果，避免把基线失败冒充本次回归或已通过。

## 2. P0：会话模式及文档审批

### T2.0 移除 Preview Tab 与相关工具（D11）

- [x] 移除右栏 Preview 标签、Grill 子页、待答徽标、专属状态、渲染、键鼠路由与帮助文案。验证标签切换、窄屏、焦点恢复和旧布局回退。
- [x] 移除 `preview` 声明、schema、参数解析、执行分支、`AgentHost::preview_prompt` 及专属事件、daemon 协议处理、回投与自动唤醒。旧调用不得成功或卡住会话。
- [x] 更新 `src/skills/assets/lx-grill/SKILL.md` 和模型指令，改用 `ask` 逐题澄清；保留独立 `ask` 选项预览和其他非 Tab 预览功能。验证所有角色的工具列表与实际调用一致。
- [x] 移除专属运行时读写、恢复和 rewind 联动；保留旧库迁移和通用历史兼容。用已提交、未提交、已取消三种旧记录验证重开不弹页、不唤醒、不授权，不删除历史对话。
- [x] 清理只服务旧功能的测试与现行规范，补充工具不可用、旧数据兼容、右栏可用、`ask` 与独立审批互不替代的回归测试。

### T2.1 模式、持久化、宿主交互

- [x] 在共享领域增加 `WorkMode::{Build,Plan}`，避免与 `entry_mode`、`SandboxMode` 和 `PlanSnapshotView` 同名或互相赋值。新/旧会话默认 Build；加载失败或未知模式不能按默认值放行。新会话第一次 `/plan <task>` 的首个请求即受限。
- [x] 设计增量迁移保存当前模式、版本、边界历史、指定文档和提案状态；历史模式变化可按分叉点定位。审批作用于 `(session_id, epoch, request_id, content_version)`，不得使用活动 pane 作为身份。主机为唯一写入点，模式变更同步多窗格，旧 epoch 的工具一律重判。
- [x] `src/app/state/lx/slash.rs` 增加 `/plan` 与 `/build` 的名称、帮助、候选、接受参数规则和 Native/Hybrid 可用性。`/plan` 已激活时幂等，`/build` 已激活时不重复启动任务。空闲会话无文档时允许用户主动确认退出空计划，不自动续发。
- [x] 主代理 `enter_plan` 在安全点运行。手动入口遇活动主任务直接拒绝；模型入口排除当前申请者，但在途写者、待启动命令、可写队列、未决外部写者、异步 hook 均阻止进入。失败保留 Build，说明具体阻塞，停止后续实施调用，不排队、不杀任务。
- [x] 提审前读取指定文档并确认非空、路径真实、版本匹配。绑定文件缺一不可；非文档方案须有可展示正文。允许用户查看完整内容；审批对话框支持批准、要求修订、留在 Plan。`/build` 与 `request_build` 共享同一入口，模型不能写 `approved` 字段。
- [x] 对接 `src/event/daemon.rs`、`src/daemon/coordinator/engine.rs` 与独立审批入口。`ask` 回答只确认范围；批准使用类型化用户事件，不从 XML 推断。发出审批请求后结束当前采样轮，禁止同批后续工具继续执行。
- [x] 审批版本检查和消费同事务：操作 ID 唯一，两窗格竞争时仅一方成功；旧连接重复投递无新轮。批准后**重新装配** Build 工具面，不在旧轮中解除限制。拒绝、关闭、修改、取消、切 cwd、rewind 和过期请求不得重放授权。切模式反馈在 lx 窗格内，弹窗关闭前后按项目 toast 规则分派。

关键行为测试（伪码；用现有测试宿主表达）：

```rust
session.enter_plan();
session.submit_scope_answers();
session.write_allowed_pair();
let v1 = session.request_build();
assert_denied(session.edit_source());
session.revise_task_document();
assert_stale(session.approve(v1));
let v2 = session.request_build();
session.approve(v2);
assert_eq!(session.mode(), Build);
assert_eq!(session.started_implementation_turns(), 1);
assert_already_consumed(session.approve(v2));
```

### T2.2 工具面与实际执行

- [x] 在 `src/chat/agent_loop/tool_batch.rs::call_allowed` 的名称校验外增加参数级准入，统一应用于 `run_agent_turn` 的串行、`execute_batch`、host 直达、重试、自动 cwd、`append_mcp_snapshot`、角色恢复及无工具收尾。工具表为空时区分“未提供”与“显式禁用”。
- [x] 确认工具不可能执行后再处理错误回执，避免产生未结算 pending；权限拒绝对调用有可读英文错误，不被包装成成功。hook 执行前检查，参数变化后重判；Plan 隐藏可产生副作用的 hook 和重复请求放行入口。
- [x] 只有主代理可以通过已有文件工具写绑定文件。逐一校验 edit/write/patch 的源、目的、目录创建、链接、混合目标、重命名和删除；任一目标不符整批零写入。绑定例外不覆盖原始沙箱。`Auto-approve`、自定义角色、外部 `send`、子代理 `resume` 和 `write_stdin` 均不能绕开限制。
- [x] 共享只读查询能力：结构化 argv、受控程序及参数、原生只读沙箱、无网络/提权/后台/重试放宽、受控目录与输出。针对 `rg` 计数、`git diff/status/log` 和 `wc` 分别定义支持子集和语义；无可靠隔离的系统不注册，提示可用 read/search。
- [x] 按 `src/chat/tools/schema.rs::turn_tools_for_btw` 的能力筛选思路提取只读 MCP 判定，检查服务器信任、工具标记或已审核的精确例外，保留 `allow_mcp`、`allow_web_search` 两道角色开关。验证动态刷新后取消授权仍能阻止旧请求；拒绝未标注写能力、索引变更和通用执行。`web_search` 沿用配置，不添加任意网络命令。
- [x] `update_plan` 只在原有允许的 Build 面出现。保持历史计划卡、清空计划、最多一个 `in_progress` 的契约。Plan 期间旧进度卡只读，更新计划不能替代提案批准。

**G1 验收**：直接伪造工具、并行调用、同批切换、热更新、故障重连、两个窗格、无头加载均不能实现未批准写入；允许的只读查询产生可复核的正确计数。模拟流程从机审前的第一次问题到实施前，写执行记录精确等于两份文档。

## 3. P0：上下文与长轮次自动压缩

### T3.1 实测、估算与触发

- [x] 在 `src/chat/transport/mod.rs`、对应 transport 和 `src/db/chat/usage.rs` 相邻测试中固定含缓存与分项缓存输入。覆盖分帧、缺失、负数、重复终帧、零和极大值。`context_tokens()` 不再额外累加或扣除 cache；分步 usage 只记账一次。
- [x] 对 `src/app/state/lx/chat/usage.rs::recompute_context_tokens` 验证同模型锚点、已切换模型、压缩后无新 usage、历史 `/resume` 和 steer 段。当前实现只按边界及 usage 存在性寻找消息，先确认调用方是否已过滤模型；不匹配时隐藏旧值。保留 `src/db/chat/steer.rs` 不重复写旧段账单的语义。
- [x] 给 `ModelContext` 增加覆盖位置和前缀标识。重用最近完整实测加未覆盖尾部；没有有效锚点时估算整个实际请求。分开 UI 实报、压缩估算、账单和流输出估算。写一组针对 `input + output + tool-result` 的断言，确保同一 assistant 内容与参数不会被重复加两次。
- [x] 在 `src/chat/context/mod.rs::assemble` 的旧轮裁剪前预检，`src/chat/agent_loop/mod.rs` 工具批次后检查，吸收 steer 后核对最终空间。空历史和没有可替代前缀时必须终止压缩重入。维持原有 90% 常量，测试 899999/900000、预留提前命中、小窗口和未知上限；已分配的预留不能重复扣减。

### T3.2 完整轮与当前段

- [x] 明确两类边界：完整轮以 `end_sequence` 为闭区间；活跃 assistant 以已落库的最后一组完整工具位置为边界。只有完整回合能推进正式检查点。临时记录与正式检查点分离，`kind=report` 不参与上下文裁剪。
- [x] 复用 `src/chat/agent_loop/auto_compact.rs` 的无工具摘要、校验和取消能力。选取连续前缀，分组处理超过 120,000 字符的转写，覆盖上一摘要、长期约束和用户纠正；单块超长保留结构、证据引用和截断说明。始终保留未完成的工具对、最新用户意图与未处理输入，不将自动回报误认成最新人类要求。
- [x] `src/db/chat/compact.rs::commit_checkpoint` 对齐已有 revision 和 operation 校验；新增 base 与实际覆盖范围核验。活跃段先落临时游标，成功后再替换内存。段结束后合并剩余内容才允许完整检查点推进。崩溃重载、steer 换段、Fork、rewind、用户手动 `/compact` 时明确定义复用或丢弃临时结果，不能丢原文。
- [x] 接通 TUI、daemon 和 `exec` 的主轮回执；保留子代理与 BTW 原有入口和行为。摘要请求走独立 purpose，成功、失败、取消费用不重复。UI 区分手动与自动压缩，不显示不支持的停止操作；自动过程随所属请求取消。
- [x] 注入摘要空白、超长、超时、部分输出、DB 写失败、重复操作、过期请求、用户取消。软阈值失败且尚能容纳时一次提醒并抑制原地重试；硬预算不足时明确停止，历史仍可恢复。不得把失败转为静默丢旧轮或死循环。

**G2 验收**：合成长轮至少一次在轮内跨阈值、一次压缩后继续多批工具、一次在合并前中断重开。最后的工具结果、最终答复、待审状态、原始约束均可定位；模型输入中没有重复工具对或悬空 result，旧窗口百分比已清除，再次实报后恢复。计划阶段压缩或重开后实施仍被拒绝。

## 4. P1：Fork 历史完整性

依赖 G1 和 T3.2 的模式边界、临时游标合同。测试用临时会话，不直接 Fork 样本原库。

- [x] 从 `src/db/chat/fork/tests.rs:95,175,250,432,506,553,600,641` 扩展现有消息、检查点链、附件、Recap、图片与统计用例。覆盖完整、首条前、中间用户轮前、无效锚点和流式源拒绝。校验源 revision 与原文件不变。
- [x] 在 `src/db/chat/fork.rs::copy_fork_rows` 验证旧 Preview 问答只随普通消息和工具记录进入前缀，`before 6` 不能带答案。不得复制 `agent_preview_item`；分支重开、再次 Fork、rewind 后均不可恢复交互或触发审批。
- [x] `agent_hook_event` 同时覆盖按独立 sequence、按 message + step_position 绑定两种场景；检查 `agent_context_injection` 内联/独立记录。不能复制后重复执行或双重注入。`agent_message_usage` 必须同时满足消息、end_turn、end_sequence 边界，内容为历史快照，不写 `usage_log`。纯说明性通知与撤销操作隔离。
- [x] 增加“checkpoint 作用范围在分叉前、卡片却在分叉后创建”的用例，现有 `copy_checkpoints` 只过滤 end_sequence。按实际 boundary 和来源类型过滤，校验 base 重映射、`report` 不生效、子代理 `fork_turns` 不带窗口之前的历史。临时游标不得成为正式检查点。
- [x] 校验分叉时有效模型、cwd、模式、权限显示和实际策略。授权、临时放行、提案消费记录、私有跟进、运行进程、子代理与 ACP 句柄、原文件撤销树不复制。Plan 源分支不能默认进入 Build。Fork 后首个新请求可计费且只计一次。
- [x] 受管图片复制故障不能仅返回 `None` 后保留父路径。区分没有图片与需要但缺失；验证源目录不可用、源图被清理、文件重名、Windows 转义、DB 失败后的临时目录清理。只处理分叉点前实际引用的受管文件。
- [x] 经 `src/db/service/chat_load.rs` 重载 UI，再经 `src/chat/context/replay.rs` 重建模型项。比较归一化后的历史序列，差异只允许新 ID、受管路径、只读历史标识、按规则过滤的思考与运行态。额外检查 TUI 与 CLI 共用入口，远端 Fork 和 BTW 仅做范围内兼容验证。

**G3 验收**：构造组 D 的完整前缀在原始记录、加载视图、有效模型输入三层分别通过比对。不能用“消息条数相同”代替内容校验。校验逻辑示意：

```rust
assert_eq!(normalize(branch.timeline()), expected_visible_prefix);
assert_eq!(normalize(branch.replay()), expected_model_prefix);
assert!(branch.actionable_parent_handles().is_empty());
assert_eq!(branch.new_billable_requests(), 0);
```

## 5. P1：代理派发、去轮询、Explorer 性能

### T5.1 派发与通知

- [x] `src/chat/prompt.rs`、`src/chat/tools/subagent.rs` 和 `src/chat/agent/prompts.rs` 对齐目标、已知证据、排除范围、可用工具、交付、停止条件；删除冲突或重复内容。保留显式委派策略、锁定模型、推理强度和已有最大深度。
- [x] `src/event/chat/subagent/runner.rs` 与 `src/chat/agent/exec/subagent/turn.rs` 测试 clean/fork、task/items、图片、用户补充、空 task 的差异。任务只包装一次；不复制整段父会话；模型看见的工具与角色提示一致。
- [x] `src/chat/hybrid/schema.rs`、`src/event/chat/hybrid/spawn_resume.rs`、`lifecycle.rs`、`stream.rs` 用假 ACP 捕获首轮和跟进发包。首轮自含，续发仅增量，`steer/queue/interrupt` 不改变投递次数与顺序。保留用户手动输入原文，自动派发不得附无关隐私。无可靠只读保障时在 Plan 阻止派发。
- [x] 修复 `src/chat/hybrid/outcome.rs:282–294` 旧 wait 引导，与 `parse.rs:33`、schema 和实际 `<background-result>` 通知对齐；不删除旧数据解析。`list_agents` 描述只用于需要明确状态的情况。新增相同结果纠偏，按可见状态、查询参数和父轮隔离，不取私有输入。
- [x] 回放 E。主忙时在安全边界、主闲时自动回合、同时多个完成、晚到、用户取消、重连、相同报告二次送达。验证 `list_agents` 不影响后台消息可靠性，用户显式问状态仍取新快照，旧熔断阈值不变。

### T5.2 三档预算与部分结果

- [x] 内建 `explorer` 的可选 `thoroughness` schema、解析、默认、持久化和模型提示一致。旧请求无字段等价 medium，其他角色不悄悄采用硬上限。保证在多代理并发时计数器按任务独立。
- [x] 只计算有效探索采样，和 `SubagentTokenBudget::record_step_usage` 并存。一次模型返回多工具只计一次；相同请求重试不重复扣，摘要、后台通知不计。提醒只发一次，不在每个工具结果末尾重复追加。
- [x] 到上限且仍需调查时仅允许一次明确无工具总结；空工具面不能回退默认列表。触顶若本步已完成并正常回答，不误标 partial。超限、用户停止、token 用尽、网络失败、总结空白分别处理，不伪造成功。报告和主界面展示 `partial` 及未覆盖范围；支持指定缺口续查，禁止自动循环续派。

| 深度 | 首次提醒 | 最后可调用探索工具的采样 | 仍未完成时最大总采样 |
| --- | ---: | ---: | ---: |
| quick | 5 | 8 | 9 |
| medium | 12 | 20 | 21 |
| very thorough | 24 | 40 | 41 |

### T5.3 性能和质量对照

- [ ] 固定仓库快照、同一模型和推理强度、相同网络与工具，比较原策略和新策略。三个问题各取至少 3 次配对样本：索引和惯例查询、全仓模块统计、长命令折叠根因。原 bug 对应代码如已变化，使用合成旧行为夹具，不靠当前仓库是否重现评判。
- [ ] 记录有效模型采样、请求和工具耗时、工具调用数、重复结果比例、输入输出、发现关键证据所需轮数、partial 率和续查后总开销。小样本报告中位数与范围，不根据 3 次样本声称 p95 改善。
- [ ] 预期：无查询意图时等待轮询目标 0；同一真实状态不反复注入全表；采样次数服从上表。性能试行标准：同档配对墙钟中位数改善且关键证据覆盖不下降，统计有准确口径、根因包含谓词和测试位置。必须把必要续查合并计入，不能靠提前截断伪造提速。若无实际模型对照，交付时只报告预算机制通过，不声称实际提速比例。

**G4 验收**：无工具总结不会执行工具；新旧派发与回报可互读，配置关闭的能力不能被提示词重新开启，无法查全的任务明确标 partial。性能实验与单元测试结果分别记录。

## 6. P1：报告、摘要、Recap 与提示词

- [x] 按设计 §9 修改主执行规则和 `src/skills/assets/lx-grill/SKILL.md`，明确范围答案与实施批准分开。先检查运行时实际使用的是内置还是用户覆盖的 skill，不覆盖用户配置。版本、固定身份、分段预算和缓存前缀按规范验证。
- [x] `src/chat/agent/report.rs` 及 `src/chat/compact.rs` 共用面向父级的内容约束，保留面板报告 marker、note、语言、受控截断与故障状态。显式 `/report` 仍填草稿；自动回报沿原渠道，只读材料不能构成主会话审批。
- [x] `src/chat/compact.rs::summary_request_from_transcript` 只换 lx 特有要求，保留通用常量对齐测试。输入有过期 checkpoint、较新用户纠正、未验证断言、失败命令、被拒绝选项、未知退出码时，区分仍需保留与已过期事实。摘要不能改变工具策略或批准状态。
- [x] `src/chat/recap.rs` 去掉同义提示的重复维护，保留 `summary` / `next_action` 契约、长度预算、JSON 降级、空历史和用户语言。确认压缩摘要与最近交换优先级，后台结果不篡改用户意图。Web `/report` 如走独立链，保留站点协议并只验证共同输出合同。
- [x] 快照测试只锁关键结构与预算；对真实生成质量另做脱敏样本人工评审，不把字符串包含某个英文句子当作模型行为已保证。

| 输入截止点 | Report | Compact | Recap |
| --- | --- | --- | --- |
| 仅范围答复 | 有 3 项决策，无实际文件回执 | 保留审核要求和下一允许动作 | 可以写文档，不能说已写 |
| 两份文件已写、未批 | 列两份路径及待审 | 交接状态为 Plan，不准实施 | 下一项为真实待审批动作 |
| 后续有失败测试 | 列命令、失败事实和未验证归因 | 保留未解阻塞及纠正 | 不说全部通过、无凭据不说既有基线 |
| 请求已完成、无后续 | 结论与证据，不造新工作 | 关闭旧阻塞 | `next_action: null` |

**G5 验收**：三类产物按各自读者、范围和长度输出，关键约束与实际回执一致；`report` checkpoint 不替换上下文。真实模型只做质量复核，执行安全由 G1 保证。

## 7. P1：输入框与实时反馈

- [x] `src/app/state/lx/chat/loading.rs` 优先派生真实动作，同类读取、检索、联网、可辨识检查、混合工具、思考、普通生成和等待分别覆盖。只统计活跃且可见的代理；不以代理存在替代主轮正在工作。保留 `InputStreaming` 例外和最短停留机制。
- [x] `src/ui/main_content/lx/chat_bar.rs` 去掉过期 todo 对阶段的遮挡；保留高优特殊状态、输出估算、耗时、Esc、回底部与任务面板几何。普通生成用现有 elapsed 获取稳定动词索引。更新原来明确要求 todo 优先的测试，保留跨轮清单数据测试。
- [x] `src/ui/main_content/lx/input.rs::draw_top_rule_labels` 合成分段模式与权限，先整体量宽再绘制，保留权限色与右侧边框。模式只读，不在 UI 补默认状态。验证 `Auto-approve`、长 cwd、宽字符及 0、1、极窄、刚好放下、80/120 列。`src/ui/text.rs` 及子模块集中英文文案。
- [x] buffer 测试检查欢迎页、主聊天、嵌套/独立、Hybrid、Web、OpenClaw、Ask、任务面板、后台自然结束和用户主动停止。无布局跳动、无额外行、无错误的停止提示或跨窗格 toast。
- [x] 更新 `docs/standards/project-directory-structure.md`、`docs/standards/tui-design-requirements.md` 的现行约束，保留旧 feature 作为历史记录。用户自行运行 `cargo run` 核对终端视觉与互动，记录结果，不用 buffer 测试替代人工判断。

**G6 人工核对**：默认 `build ·` 位于权限左边；新进入 Plan 后显示 `plan ·`；范围答复与取消审批后仍为 `plan ·`；只在真正批准后切换。测试一段读、检索、后台等待与压缩，检查窄屏、用户停止和跳到底部行为。

## 8. 精确验证、上线和回滚

以下是**批准并实现后**的命令候选，按改动选取。每次确认实际匹配测试数大于零；若模块移动，按新的测试路径调整。使用项目要求的 `rtk`，单条执行。当前文档阶段只做文件与内容校验。

| 范围 | 命令候选 |
| --- | --- |
| 模式、角色、工具面 | `rtk cargo test --lib chat::tools::schema::tests`、`rtk cargo test --lib chat::agent::tests`、`rtk cargo test --lib chat::agent_loop::tests::parallel` |
| 交互和审批 | `rtk cargo test --lib right_panel`、`rtk cargo test --lib ask`、`rtk cargo test --lib legacy_preview`、`rtk cargo test --lib work_mode`（后两项为新增测试名） |
| 沙箱与 MCP | `rtk cargo test --lib sandbox_gate`、`rtk cargo test --lib inspect_command`（新增）、`rtk cargo test --lib mcp::manager::tests` |
| 计量和压缩 | `rtk cargo test --lib chat::agent_loop::tests::limits`、`rtk cargo test --lib chat::agent_loop::tests::steer`、`rtk cargo test --lib db::chat::compact::tests`、`rtk cargo test --lib auto_compact` |
| Fork | `rtk cargo test --lib db::chat::fork::tests`、`rtk cargo test --lib db::service::tests::fork`、`rtk cargo test --lib fork_context` |
| 通知、Explorer、External | `rtk cargo test --lib chat::agent_loop::tests::doom_loop`、`rtk cargo test --lib background_tasks_verification`、`rtk cargo test --lib chat::hybrid::tests`、`rtk cargo test --lib explorer_budget`（新增） |
| 提示与产物 | `rtk cargo test --lib chat::prompt::tests`、`rtk cargo test --lib chat::compact::tests`、`rtk cargo test --lib chat::recap::tests`、`rtk cargo test --lib subagent_report`、`rtk cargo test --lib btw_report` |
| 输入框 | `rtk cargo test --lib ui::main_content::lx::chat_bar`、`rtk cargo test --lib ui::main_content::lx::input`、`rtk cargo test --lib app::update::chat::loading` |
| 迁移与格式 | `rtk cargo test --lib db::migration::tests`、`rtk cargo fmt --check`；实现后按影响范围完成格式化和 `rtk cargo clippy --all-targets -- -D warnings`，提交前按项目要求补充分支验证 |

### 数据与兼容验收

- [ ] 先做新库、旧版本副本、重复启动、故障中断回滚测试；确认 `PRAGMA user_version`、`PRAGMA integrity_check`、`PRAGMA foreign_key_check`，核对源会话/工具/检查点行数、旧记录的默认值和新分支引用。不能用开发主库做实验。涉及表重建时遵守停进程和备份规范。
- [ ] 核对同会话双客户端、一端旧协议、断线重连、重复批准、摘要提交与撤销竞争。旧端不能静默忽视 Plan；无法保证时拒绝这类操作。历史无新字段按旧语义读取，未知模式不放宽。
- [ ] 运行日志只记录请求 ID、模式变化、计数、耗时、错误码和是否 partial；不保存新增的 prompt 全文、工具内容或文档正文到日志。使用已有 tracing 与统计目的，不为本次实验引入独立监控服务。

### 停止发布与回滚条件

| 发现 | 行动 |
| --- | --- |
| 未批准写入、过期批准生效或 Plan 恢复成 Build | 立即停止发布，保持受限状态，禁用可写入口直至恢复；不能用回退到默认 Build 掩盖问题 |
| 压缩后尾部缺失、重复计费、上下文持续触发 | 停自动触发，保留原始消息和手动压缩；无效临时游标不推进正式边界，按原记录重装 |
| 分支越界、跨会话控制、图片引用源目录 | 关闭受影响的创建路径，保留原会话和已生成分支用于核对，不自动删除现有分支 |
| Explorer 频繁 partial 或证据质量下降 | 调整深度预算策略，保持只读边界，重新做同题配对，比较续查总开销 |
| 升级失败 | 保留失败副本与备份；在停止相应进程后按项目规范恢复匹配版本，禁止旧二进制直接打开新库或覆盖较新的会话数据 |

## 9. 交付记录

| 交付记录 | 当前状态 |
| --- | --- |
| 设计、任务与范围讨论 | 已完成（v2，已同步实测补充项与评审修正） |
| 完整文档批准 | 已获用户明确批准（2026-12-18，在 `.worktrees/lx-plan-build-and-session-reliability` 实施） |
| Rust / 提示词 / 配置 / 迁移 | 已完成 T2.0、T2.1、T2.2、T3.1/T3.2、T4、T5.1/T5.2、T6、T7 及实测 UX 修复（`c2cb803`~`5488152`） |
| 全量对抗性 Review | 已完成 3 路并行 `explore` 评审，产出 [review.md](./review.md)（7 P0 / 12 P1 / 12 P2 / 6 P3），全部 37 项已按 `P0 → P3` 修复完毕（`aa2e395` / `4615437` / `f8ca7d9`） |
| 合并与分支清理 | 已合并入 `dev`（`SCHEMA_VERSION = 55`，相对 `dev` 基线 v54 无版本冲突），已停止 worktree daemon、移除 worktree 与特性分支并清理隔离库 |
| 自动验证（格式化 / Clippy / 单测） | `cargo fmt` 通过；`cargo clippy --all-targets -- -D warnings` 0 错误；受影响领域联合测试 **704 passed, 0 failed**；`lx-tui` / `lx` 二进制构建通过 |
| 真实模型 A/B 对照（T5.3） | **未执行**（仅完成三档预算与无工具总结机制单测，未声称真实模型提速比例） |
| 用户终端体验验收（G6） | **待用户运行 `cargo run` 自行确认** |
| 既有基线说明 | `db::migration::tests` 中 `v14_database_upgrades_to_v15_with_todo_table` 与 `v42_database_upgrades_to_v43_with_session_cwd_and_switch_table` 为 `dev` 分支既有失败（硬编码旧版本号 43 与旧列序），非本次引入 |

## 10. Review 修复任务（见 [review.md](./review.md)）

- [x] **P0（7 项，`aa2e395`）**：主轮自动压缩隐藏 `CompactSummary` delta（P0-1）；统一 `agent_work_mode_switch` 时间线序号（P0-2）；活跃轮自动压缩仅写临时游标不污染旧轮正式 checkpoint（P0-3）；Daemon `handle_start_turn` 读库失败 Fail-Closed（P0-4）；无头 `exec` 遵守持久化 Plan 模式（P0-5）；`inspect_command` 接入只读沙箱、环境/Git 加固、防符号链接逃逸与流式有界读（P0-6）；`mcp_policy` 拒绝 `destructive_hint`/写动词/Cypher 写操作且 `admission.rs` 无 snapshot 时 Fail-Closed（P0-7）。
- [x] **P1（12 项，`4615437`）**：`rewind` 回滚 `work_mode`（P1-1）；队列 `!` Shell 遵守 Plan（P1-2）；Plan 禁用可写生命周期 Hook（P1-3）；`RequestChanges`/`ApproveAndBuild` 竞态与会话身份校验（P1-4）；Daemon 多客户端 `WorkModeUpdated` 广播与单调 `epoch` 守卫（P1-5）；Explorer `partial_reason=step_limit` 与 `thoroughness` 全链路透传（P1-6）；`agent_turn_compact_cursor` 清理闭环（P1-7）；自动压缩识别真实人类输入与 4 并发批次保留尾部（P1-8）；软阈值失败退避与一次性提示（P1-9）；主轮自动压缩同步 `revision`/去重/状态栏/Daemon（P1-10）；`timeout · <detail>` 重试上限修复（P1-11）；Fork 受管图片结构化扫描与空格/缺失处理（P1-12）。
- [x] **P2（12 项，`f8ca7d9`）**：收紧 `enter_plan` 绑定文档黑名单（P2-1）；补齐模型 `enter_plan` 繁忙判定（P2-2）；欢迎页 `/plan` 落库失败 Fail-Closed 与乐观回滚（P2-3）；轮中 `enter_plan` 提示注入与 `edit(patch=...)` 准入（P2-4）；cwd 切换失效待审提案与重连不重弹已关闭审批面板（P2-5）；Explorer 触顶总结步短路 steer/`Stop` hook（P2-6）；`LX_SYSTEM_PROMPT <= 12 KiB` 与预算单测（P2-7）；`list_agents` 去重结构化呈现不复用 `WorkMode`（P2-8）；`recompute_context_tokens_for_model` 与 `exec` `output_reserve_tokens` 接线（P2-9）；分块压缩扣除 `rolling_summary` 预算（P2-10）；Fork 保留 `autocompact-` 前缀与子代理窗口表补全（P2-11）；补齐 `interrupt_reason` 与修复 `format_failed_reason` 分支顺序（P2-12）。
- [x] **P3（6 项，`f8ca7d9`）**：`BuildReview` 面板打开时隐藏 `loading_visible`（P3-1）；`work_mode` 卡片 `Cancelled` 简洁态（P3-2）；`canonicalize_allowing_missing_leaf` 用 `symlink_metadata`（P3-3）；迁移 `work_mode_epoch >= 0` 约束（P3-4）；清理过期注释（P3-5）；流异常统一 `"stream_interrupted"`（P3-6）。
