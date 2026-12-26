# lx 降本设计：稳定请求前缀、按需加载证据、减少模型往返

> 设计 v3 · 2026-12-26 · lx 基线 `9357dabb` · **W0–W6、W6+ 工程优化及评审修复均已落地（分支 `feat/lx-session-cost-and-shell-report-audit`）**
>
> [现场数据](analysis.md) · [实施与回退计划](plan.md) · [开发清单](task.md) · [评审报告](review.md) · [外部依据](#sources)

**要优化的是完成同一项工作的整树费用。** lx 每次请求通常比对照样本短，但每拿到一个文件、改完一处代码，都可能再次携带十几万 token 的历史。此前设计遗漏了一个关键约束：**清掉的内容必须在之后每条重建路径中保持清理状态；决定清理之前，还要算改写历史会损失多少缓存。**

本版把 Claude Code 和 Codex 的方法落实到四个具体决策：哪些内容放进每次请求、何时把工具结果交给模型、哪些动作可以同一次提出、什么时候值得改写历史。不同供应商各自负责协议与计量，公共层只做能由本地证据支持的决策。

| 阅读入口 | 要解决的问题 |
| --- | --- |
| [1. 目标与架构](#architecture) | 差额从哪里来，两个参照产品的机制如何分配给 lx 模块 |
| [2. 历史回放与空闲时钟](#replay) | 为什么已经清理的输出会再次出现，为什么长任务容易误触发清理 |
| [3. 前缀、工具发现、Skill](#prefix) | 怎样稳定真实发出的请求，同时保证工具可发现、权限及时生效 |
| [4. 工具、批次与子代理](#tools) | 怎样用一次采样拿到足够证据，同时避免一次性塞入更多内容 |
| [5. 清理和摘要](#compaction) | 怎样评估清理回本、处理硬上限、保证摘要不漏信息 |
| [6. 三端协议、计价和诊断](#providers) | Google、OpenAI、Anthropic 具体如何发送、解析、统计、降级 |
| [7. 实验与来源](#sources) | 如何证明有效，哪些是官方事实，哪些是 lx 的候选策略 |

<a id="architecture"></a>

## 1. 目标与架构：按实际消耗做决策

### 1.1 从实现段反推优先级

审计对象为 lx `sess-18f4302f4e999250-17` 与 OpenCode `Agent task execution and session analysis`。二者工作范围不同，以下只用于找到值得修的环节。真正的 A/B 使用 lx 自身版本、同一任务和同一验收集。

| 首轮实现（主会话） | lx | OpenCode | lx 多花 | 设计含义 |
| --- | ---: | ---: | ---: | --- |
| 未缓存输入 F | 2,910,269 | 1,080,509 | $5.489280 | 先定位旧前缀为何变成新输入 |
| 缓存读取 R | 64,813,970 | 38,759,279 | $3.908204 | 即使命中，也要减少重复携带的请求数 |
| 计费输出 O | 111,206 | 85,037 | $0.392535 | 不用压短必要分析和测试来换低价 |
| 总费用 | $20.1210 | $10.3310 | $9.7900 | 差额 95.99% 来自输入端 |
| 模型请求 / 工具调用 | 374 / 364 | 121 / 297 | 253 次请求 | 多数额外往返在纯读与纯写批次 |

**第一批交付**：恢复清理标记、纠正跨轮空闲时钟、建立批次和缓存诊断、验证多调用能否完整交付。**第二批交付**：首次结果预算、检索与编辑组织、可选清理成本判断、压缩覆盖检查。**第三批交付**：三端回归、整树计价和同任务实验。每项可独立停用，详见 [plan.md](plan.md)。

### 1.2 借鉴机制和 lx 的具体取舍

下表的 `C`、`K`、`P` 编号对应[第 7 节](#sources)。外部产品提供设计依据；阈值、分组、收益门槛和测试用例是 lx 的设计选择。

| 机制 | Claude Code | Codex | lx 采用的行为 | 验证信号 |
| --- | --- | --- | --- | --- |
| 稳定前缀 | C1：稳定内容在前，Plan、Skill 增量尽量追加 | K1：旧请求构成新请求的精确前缀，工具顺序稳定 | 保留当前 Plan/Build 工具集合；历史项只能追加或有原因地重写；增加配置层和实际序列化层诊断 | 首个差异段、首个变化历史项、缓存读回落量 |
| 工具发现 | C2：工具名与服务说明先到，schema 按需出现 | K2：延迟工具命名空间摘要先保留名字，描述使用剩余预算 | 复用 `mcp_search/mcp_call`；目录先保证名称覆盖，再给简述，搜到的 schema 进历史，不临时插回 `tools` | 常驻 schema 字节、发现轮数、重复发现率 |
| 结果控制 | C2：过大的合格结果持久化；C3：减少无用测试输出 | K3：限制模型所见输出，保留错误状态、必要元数据和可识别预览 | 原结果与模型文本分离；先抽诊断再截断；按真实可访问范围提供补读 | 首次进入历史的字节、补读次数、错误诊断完整性 |
| 工具调度 | C3：每次携带工具结果继续请求都有成本 | K4：允许并行的调用共享访问，其余排他 | 一次响应表达已知独立动作；只读可并发，写入仍串行；分别统计模型批次和本地并发 | 完成同任务所需采样数、调用结算数 |
| 长上下文 | C1/C3：压缩和清工具会重建缓存，单独记账 | K5/K6：区分保留历史、模型投影与检查点；已有用量上增量估算 | 已清理正文不可复活；新增量与结构重写分开；软清理算回本，硬保护无条件保留 | 重复清理、重建费用、峰值、摘要覆盖 |
| 检索委派 | C4：子上下文消化大结果，主线程接收摘要 | K7：子代理另耗模型与工具预算 | 明确各自证据范围，只补未覆盖项；按整树而非父账评价收益 | 部分报告率、父线程补查、整树费用 |

### 1.3 代码边界和数据所有权

| 对象 | 唯一可信来源 | 谁可以修改 | 必须保持的性质 |
| --- | --- | --- | --- |
| 工具真实结果 | 工具执行结果、现有受限 DB 结果体、确实保存成功的落盘文件 | 执行与持久化层 | 不能为了降本覆盖真实输出或声称截断前全文一定存在 |
| 首次模型文本 `model_output` | `src/chat/agent_loop/tool_batch.rs:268–329` 的 `commit_result_with_notes` | 结算时生成并持久化 | 同轮下一次采样与正常历史回放读取同一文本；不在 UI 二次拼装 |
| 清理标记 `context_cleared_at_ms` | `src/db/chat/tools.rs:413–450` 的首次持久化记录 | 现有 host 写入成功后更新当前轮 | 正文仍可展示；后续模型投影改为占位符；旧标记不可因视图转换丢失 |
| 请求内容 | `ModelContext::next_request` 与各 transport 构造后的实际请求 | 装配层、适配层 | 缓存诊断只能观察，不能为制造命中而删除必需内容 |
| 工具权限 | 当次模式、角色、工具快照和运行时准入 | 现有权限及调度路径 | 声明稳定不代表可执行；权限撤销不等待缓存过期 |
| 用量和金额 | 当次服务端 usage、上游实报或本地费率 | transport 归一化、计价层一次入账 | 上下文估计、缓存指纹、UI 投影都不能生成第二笔消费 |
| 临时策略状态 | 当前模型上下文、同一会话内最近成功观测 | `chat/agent_loop` 与诊断模块 | 切换模型、回退、重启或无法辨认前缀时重置置信度，不把猜测写进账本 |

最小修改原则：用现有 `ToolCallRecord`、`ModelItem`、`PromptCacheOptions`、`Usage`、`usage_log` 和 `SessionUsageSnapshot`。下面的“事件字段”“状态”“比较键”是逻辑契约，不要求每项都创建新模块或数据库列。先做测试宿主和只读诊断，有明确缺口再扩充现有类型。

<a id="replay"></a>

## 2. W1：修复历史回放与空闲时钟

### 2.1 已证实的缺陷：TUI 回填只恢复签名，不恢复清理标记

`src/db/chat/view_map.rs:42–70` 从 UI 步骤还原工具记录时先写入以下字段。这一中间态可以接受，前提是请求装配再补齐可信状态。

```rust
model_output: call.model_output.clone(),
provider_metadata_json: None,
context_cleared_at_ms: None,
```

`src/event/chat/stream_start.rs:275–318` 已经通过 `load_chat_session` 拿到 DB 消息并按 `external_id` 匹配，但工具层查找受 `provider_metadata_json.is_none()` 控制，且只赋值签名。`src/chat/context/replay.rs:544` 依赖 `context_cleared_at_ms.is_some()` 选择占位符。结果是新轮次看见旧正文，重新消耗上下文，也可能再次成为清理候选。

**候选修复**：保留现有消息匹配，在同一消息内按 `call_id` 查一次，签名与清理状态独立恢复。主路径不新增查询。

```rust
if let Some(stored_tool) = row.tools.iter().find(|t| t.call_id == tool.call_id) {
    if tool.provider_metadata_json.is_none() {
        tool.provider_metadata_json = stored_tool.provider_metadata_json.clone();
    }
    tool.context_cleared_at_ms = stored_tool.context_cleared_at_ms;
}
```

适用前提是该视图转换当前确实将清理时间置空。未匹配的正在执行工具保留内存结果。若后续改为在视图中也保留标记，旧快照不得清除更新状态。**禁止用 DB 整条消息覆盖视图**，否则可能丢失刚到达的用户追问、未结算票据或后台事件。

### 2.2 一条工具结果的四个阶段

| 阶段 | 示例：一条搜索输出 | 模型看到什么 | 失败处理 |
| --- | --- | --- | --- |
| 结果到达 | 输出 32 KiB，带路径、命中行与错误状态 | 尚未进入下一次采样 | 工具错误保留真实类型，不据文本推断状态 |
| 首次结算 | 符合落盘条件，保存成功后写 `model_output` | 有界预览、定位信息和真实可用的补读路径 | 保存失败不能写假路径；`finish_tool` 失败时停止追加，不能重新执行写操作 |
| 标记清理 | 老结果成为候选，DB 首次标记成功 | 调用仍在，结果变成已有格式的占位符，旧图片移除 | 写标记失败不在内存单方面替换；下一轮仍按已持久化状态处理 |
| 下一轮或恢复 | 同一条记录带有首次标记时间 | 占位符与清理当次逐字节等价 | DB 状态未知时不伪造清理成功，记录 `replay_state_unknown` 诊断 |

统一投影要点：`src/chat/agent_loop/micro_compact.rs:132–177` 会移除缺图提示后计算占位长度，复用 `format_cleared_tool_placeholder` 并保留落盘路径。`src/chat/context/replay.rs` 先对原模型文本执行回放上限再取得字节长度。两个路径比较的是**同一份已截断模型正文**，不是完整文件大小、字符数或 UI 展开文本。原始输出有图片、落盘提示、Hook 反馈、非 ASCII 字符时必须分别验证。

### 2.3 第二条回放路径：手动压缩不能把已清理正文重新喂给摘要模型

`src/chat/compact.rs:267–275,313–338` 的 `render_tool` 在转写时优先读取 `model_output`，否则回退 `result_json`，然后再套 64 KiB 上限。该函数自身没有按清理时间选占位符。**这是另一条需要用入口测试确认的路径**；本次样本没有完整摘要请求，不能拿它解释本次花费。

设计：正常回放和手动摘要分别保留各自格式，只共用“工具是否已清理、哪个模型文本可用、占位符如何生成”的纯判断。优先用两个入口测试确认是否存在真实旁路。若复现，避免 `render_tool` 对已清理项再次读取原结果正文，仍保留工具名称、状态、必要错误诊断和可用引用。若错误正文和 `error_text` 重复，仅输出一次。显式用户补读按一次新的工具操作处理，不悄悄复原所有旧结果。

**必须覆盖**：正常续轮、Shell report 自动唤醒、`/resume`、daemon 续轮、子会话、`exec`、手动摘要。`src/daemon/coordinator/engine.rs:564–653` 会先装载历史并泵送聊天流，验证共享修复是否生效；`src/event/chat/subagent/context.rs:489` 有直接读取子会话的路径，需独立验证，不机械复制主路径补丁。

### 2.4 新发现：把上一轮的运行时间算入了空闲时间

**代码事实**：`src/app/update/chat/mod.rs:640–644` 在创建消息时把 `committed.created_at_ms` 写入时间表，`src/app/update/chat/session.rs:545–548` 重载时同样使用 `created_at_ms`。`src/event/chat/stream_start.rs:466–483` 从最近非流式 assistant 取 `message_time` 并传给 `with_previous_turn_finished_at_ms`。`src/chat/agent_loop/mod.rs:704–720` 首步用当前时间减此值；轮内则使用最近响应的单调时钟。

| 例子：L0 第 71 步之前 | 时间 | 按旧时间计算 | 按结束时间计算 |
| --- | --- | ---: | ---: |
| 上轮创建 / 完成 | 20:55:44 / 21:37:46 | 起点 20:55:44 | 起点 21:37:46 |
| 再次开始 | 21:41:27 | 45 分 43 秒 | 3 分 41 秒 |
| 本地 Google 空闲判断线 | 10 分钟 | 达到空闲条件 | 未达到空闲条件 |

该步日志为 `idle_expired=true, under_pressure=false`，当步缓存读 0、费用约 $0.231。时间错误与日志一致；即使纠正，也不能保证服务端仍有缓存。这里的 10 分钟是 lx 的本地启发值，**不是 Google 的服务承诺**。

**候选修复**：保持 `message_time` 作为 UI 创建时间。重用 `start_stream` 已加载的同一会话历史，定位当前可见历史中最近已经结束的 assistant，再按相同消息 ID 从 `src/db/chat/mod.rs:120–141` 的 `completed_at_ms` 取值。轮内继续以最近响应的单调时钟为准。后续如有可靠的最后一次模型完成时刻，优先使用该值；不能把长时间运行的本地命令误算成服务端一直活跃。

| 条件 | 行为 |
| --- | --- |
| 经确认的同一历史分支、终态且有可信完成时间 | 仅计算 `now − finished`；真实本地时间单位为毫秒 |
| 历史没有完成时间、刚创建新会话、记录已回退、时间来自未来 | 空闲时长未知，不回退使用创建时间，不仅因空闲触发清理；压力保护继续生效 |
| 最新终态为取消/失败且没有有效模型响应 | 不据此证明冷或热；不把更早一条无关历史的时间移植过来 |
| 只有系统消息、报告或排队输入发生变化 | 不将它当成模型读取前缀的时刻 |
| 同一轮多个工具间隔过长 | 沿用最近响应时刻与实际间隔，不把每个工具完成时间当作刷新缓存 |

**验收夹具**：长运行 42 分钟、完成后等 221 秒；短运行、完成后等 601 秒；阈值前 1 ms、恰好达到、未来时间、空值、重启与回退。短间隔不应仅因空闲触发；长间隔仍须满足候选与最小回收量。两种场景都必须验证硬保护依然有效。

### 2.5 最小复现与失败定位

1. 用临时数据库写入一个足够大的旧工具、十个新工具和一个带签名的工具。把同一调用的原始正文、已保存 `model_output`、占位符分别留作断言。
2. 触发一次真实清理，再转换为 UI 视图，通过真实历史回填路径准备后续请求。逐项比对前缀，记录第一个不一致的工具 ID、状态与长度，不把用户正文写日志。
3. 模拟后台完成、用户续问、恢复会话三次重建。若没有新增候选，旧候选计数必须为 0；新增 1 项不足阈值时允许“候选 1、执行 0”。
4. 在 DB 读失败、写失败、模型切换、图片丢失、输出已截断、跨会话同名调用下重复。已有清理状态不能靠输出文字碰巧相同来验证，必须检查首次时间和真实候选集合。

<a id="prefix"></a>

## 3. W0/W2：稳定请求前缀，控制工具和指令的常驻成本

### 3.1 将“稳定”定义在实际发送的请求上

Claude Code 的层次化前缀和 Codex 的追加历史都依赖同一条原则：**少改正在复用的早期内容**。lx 不能只检查 `system_prompt` 字符串，还要检查模型配置、工具顺序、适配后的 schema、历史投影和图片/签名。以下是比较维度，并不要求所有供应商使用相同 JSON 排序。

| 比较段 | 应稳定的内容 | 允许变化的条件 | lx 处理方式 |
| --- | --- | --- | --- |
| 路由与模型配置 | provider、transport、模型、推理档位、影响协议的设置 | 用户切模型、切档、切入口 | 创建新的比较基线，保留费用，不将前后两次差异误判为工具清理 |
| 工具声明 | 同角色与同一有效工具集合的名称、描述、参数、顺序 | 明确变更服务、权限收紧、角色切换、工具版本改变 | 固定内置工具顺序；MCP 同一集合使用稳定顺序；不要按近期使用频率重排 |
| 静态指令 | 身份、稳定规则、当前有效的项目说明和技能目录 | 规则文件、受信工作区、目录内容或版本实际改变 | `src/chat/prompt.rs` 为唯一系统提示来源；保持 `SystemPromptParts::split` 的分段、转义和位置 |
| 历史项 | 已发送的调用、结果、文本、媒体投影和签名 | 标记清理、摘要提交、有效回退、模型兼容性变化 | 对主动改写登记原因，保留原始展示证据 |
| 当前增量 | 用户输入、最新工具结果、后台报告、当轮工作模式说明 | 每步允许追加 | 沿用现有 `turn_context` 和报告通路，不把时间戳或运行计数写回系统头部 |

`src/event/chat/stream_start.rs:383–398` 已保持 Plan/Build 的工具声明不变，并以实时准入约束写操作。这一能力要保留。新设计先测**跨轮相同工具是否真的稳定**，不重新增加 Plan 专属 schema。权限撤销、工具禁用必须立即生效，不能用旧声明继续执行；必要的前缀重建记录为配置变化。

### 3.2 缓存诊断必须能区分“主动改写”和“未知回落”

`src/chat/cache_diag.rs:126–188` 当前对 `declared_tools`、system head、tail 和历史项计算指纹。比较范围是 `min(prev_len, cur_len.saturating_sub(1))`。正常尾部追加能被识别，但等长替换最后一项、整体变短，可能不在逐项比较范围内。该指纹还不是 transport 最终发送内容的证明。

**第一步，保留原有诊断并补测试**：比较“旧列表恰为新列表前缀”“新列表仅少了末项”“长度不变但最后一项换了”“最后一项为合法流式补全”“逻辑内容不变但 transport 过滤 schema 后不同”。先识别历史边界，再决定如何比较；不能简单把所有末项变化都作为告警。

**第二步，给每次受控重写记录原因**。用现有请求 ID、会话、轮次及本地改写序号关联，不往 prompt 添加诊断标签。一次请求可有多项事实，但用于费用汇总时只选一个互斥主类别：

| 主类别（依次判定） | 必要证据 | 报告含义 |
| --- | --- | --- |
| `unknown_usage` | 当前或上一条比较所需的用量缺失 | 不给出定量缓存损失，单列覆盖缺口 |
| `new_baseline` | 新会话、无法衔接的恢复、模型或配置基线改变 | 不与旧模型强行比较 |
| `expected_rebuild` | 有明确的微清理、摘要提交或回退记录，且关联到实际改变的前缀 | 预期重建也要计成本；只改写未回落时记录事件而非虚构 miss |
| `prefix_change` | 未登记主动重写，但静态段或既有历史有可见差异 | 记录首次变化段及位置，供回放排错 |
| `unexplained_drop` | 可比请求仅追加或指纹无变化，缓存读却下降 | 记录下降值与间隔；不能直接归咎于厂商 TTL |
| `reuse_or_append` | 可比、有用量，且无上述异常 | 用于普通请求的成本基线 |

同时记录 `ΔR = R_now − R_prev`、本次 F、真实金额、候选数、新增标记数、首次修改位置与后续恢复步数。`max(0, −ΔR)` 只是读缓存回落量，**不是重算费**。第 366 步应落在无清理证据的待解释样本中，第 419 步应能关联到主动清理。日志只输出计数、类型、长度和内部 ID；不记录文本、路径、凭据、思考、完整签名。生产诊断优先复用现有哈希，不再为每步复制、序列化整棵历史。

### 3.3 MCP：先保留可发现性，再花预算加载完整 schema

**当前能力**：`src/mcp/manager/snapshot.rs:55–84` 排除 `always_load` 后按工具数量判断是否延迟，`src/config/mcp.rs:23` 默认阈值 8，比较条件为严格大于。`src/chat/tools/schema.rs:448–524` 生成 `mcp_search`、`mcp_call` 及常驻工具。`src/chat/agent_loop/context.rs:460–556` 在替换冷启动快照时也会更新工具和 MCP 指令段。已有能力与 Claude Code 的发现机制一致，缺口是**数量无法代表 schema 体积**，以及已有冷启动合并可能改写前缀。

**增量设计**：

1. 首次构造或快照实际变化时记录候选数、常驻数、常驻 schema 字节、可延迟 schema 字节、目录字节。以适配器最终声明为验证准绳；不要在每次采样重新计算同一快照。
2. 保持显式配置和 `always_load` 优先。默认数量阈值继续生效。只在实验中额外比较“非固定工具数量未过线，但完整声明过大”时的延迟策略。以小集合大 schema、大集合小 schema 两类夹具选预算，不把第三方字符阈值当成 lx 新默认。
3. 借鉴 K2，**先给所有允许的服务分配名称，再分配描述空间**。完整名称放不下时按稳定顺序保留完整条目和 `N more` 提示，提供搜索入口；不截断工具名、不展示已禁用项。相同快照、相同角色重复渲染须一致。服务说明中的强制规则不能当作普通介绍静默删除。
4. 命中后按查询返回精确限定名、必要参数和完整可执行 schema；预算不足减少候选条数，不能给模型一份残缺 JSON 让它猜。发现结果作为工具结果进入历史，不能把每次命中工具插回前缀。若 schema 已在当前可见历史且版本未变，直接复用；内容已清理或版本变化才补查。
5. 冷启动首次发包前允许合并有效快照。已发包后，优先通过已有代理工具发现新增项；当前无代理入口时在下一次安全装配点更新并登记重建。禁用、撤权及只读约束立即检查。要改冷启动时序前先确认实际调用点，不延长启动等待来追求缓存。
6. `src/chat/events.rs:333–370` 在声明数组为空时可能回退内置工具集。`CompactSummary`、`Report`、`SubagentFinalSummary` 必须保持无工具；显式禁用、Explorer/BTW 只读过滤和 `mcp_call` 实参准入不能被快照替换绕过。

验收组合：8/9 个非固定工具、阈值 0、同一快照不同连接顺序、只变描述、只变参数、某服务重连、禁用、权限升级/降级、同名工具来自不同服务、指令超预算。对照常驻字节、实际 `mcp_search` 次数、错误重试和总价。**若一次额外高上下文发现请求比节省的 schema 还贵，保留现有策略。**

### 3.4 Skill、项目指令与动态内容

`src/skills/render.rs:11–78` 已按可用性和遮蔽关系过滤，目录展示名称、截断描述与路径，超出预算整行省略；`src/chat/agent/instructions.rs:104–164` 负责全局与受信项目指令。借鉴 C1/C5 的是按需加载和追加方式：

- 目录渲染只携带发现所需信息。先给名称和可定位路径留空间，再分配描述；同名覆盖规则、禁用开关和省略提示不得退化。不要把所有 `SKILL.md` 正文放进稳定系统区。
- 仅当前任务命中的 Skill 读取完整要求，按需读取其附件；同轮已有同版本、完整可见且无新要求时避免额外重复加载。跨轮继续遵守现行触发规则，不把技能变成永久指令。
- 项目约束、身份、权限和工具前置条件不能通过缩短预算删除。目录变化先判断来源与作用域；真正生效的指令变更应立即反映，明确承认必要的缓存重建。
- 记录 `system_head_bytes`、`instruction_bytes`、`skill_catalog_bytes`、`mcp_catalog_bytes`、`turn_delta_bytes` 的分项。样本 32,166 字节来自最终系统区观测，不能直接与某个固定提示词单项的测试上限比较。

<a id="tools"></a>

## 4. W2/W4/W6：让每次采样做更多有效工作

### 4.1 同一次提出，按依赖执行

实现段中，lx 为 194 次纯检索用了 194 次采样，为 120 次纯编辑写入用了 120 次；OpenCode 分别为 58 次采样承载 114 个检索、15 次承载 113 个写入。lx 的 `edit` 本身可带多个替换，所以此处比较的是**往返模式**，不是改动量等价。把执行线程数翻倍无法合并已经发送的模型请求。

先在 Google 的合成响应中逐层记账。以一个含三条 `functionCall` 的响应为例：

| 观测点 | 既有入口 | 正常结果 | 不一致时应查哪里 |
| --- | --- | --- | --- |
| 原始可见调用 | `src/chat/transport/google/mod.rs:473–518,588` | 三个逻辑调用，流帧重发不重复计数 | 区分累计快照、参数增量和不同调用；历史无原帧时未知 |
| 解码后调用 | Google decoder 与 `src/chat/agent_loop/ready_calls.rs` | 三个独立 ID，顺序可复原 | 丢项、ID 碰撞、坏参数干扰相邻项 |
| 准入与分组 | `src/chat/agent_loop/mod.rs:584–634,965` | 三次合法读取形成一批；拒绝项独立说明 | 先看角色、模式、只读声明与实参，不扩大权限 |
| 执行与结算 | `src/chat/agent_loop/tool_batch.rs:21,36–193` | 有限并发，按原顺序结算，完成和取消都有归属 | 票据、Hook、中断、持久化故障；不要重发已完成项 |
| 下一请求 | `src/chat/agent_loop/context.rs:337–367,577–590` | 一次采样看到所有有效结果，调用和结果正确配对 | 检查提前采样、额外唤醒、回放重复或孤立结果 |

`src/chat/tools/types.rs:41–53` 已定义安全只读工具集合，`MAX_PARALLEL_TOOL_CALLS=4`。借鉴 Codex 的可并行/排他区分，沿用 lx 的 ordinal、票据和相邻批次语义。写操作即使由模型在同一响应提出也必须按既有串行与权限规则处理；读写混排不能把后面的读提前到写之前。

**提示词干预只在协议夹具通过后启用**。将下列候选规则合并到 `src/chat/prompt.rs` 的现有工具段，`src/chat/agent/prompts.rs:198–235` 的 explorer 只采用只读部分。遵守提示词版本、英文、长度和系统切段规范。不要在每个工具结果后重复注入同一段规则。

```text
Request independent reads and searches together when their targets are known.
Wait when one result determines the next target, edit, or validation step.
Group known, non-overlapping replacements in one edit. Keep dependent writes ordered.
Reuse evidence already in context. After a partial failure, retry only the unresolved work.
```

**实例**：已知接口定义、调用处和夹具路径时同一响应读三处；若接口路径未知，先检索，再依据结果批量读。取得结构定义后一次补齐配置夹具的必需字段，最后才发验证命令。多处修改依赖同一原文时使用现有 `edits[]`，保留 `src/chat/tools/edit/replace.rs:44` 的 64 项上限。不要把 `edit` 和假设它一定成功的测试绑定在同一步。

### 4.2 首次进入历史前分配输出预算

Codex 的输出截断与 Claude Code 的持久化共同解决“模型只需关键证据，但以后还可能需要全文”。lx 已有三个不同边界，必须分别看待：

| 现有边界 | 实际含义 | 新设计如何复用 |
| --- | --- | --- |
| `src/chat/tools/spill.rs:10–32,107–175`：20 KiB，头尾各 2 KiB | 非豁免的大输出可写文件并返回预览；`read` 和若干控制工具豁免 | 先保留落盘定位及关键诊断，避免错误位于中段而被纯头尾预览丢弃 |
| `src/chat/context/limits.rs:7–28`：64 KiB | 单条回放字节上限，按 UTF-8 边界截断并加标记 | 作为最后防线，不能代替首轮内容选择；已有完整引用时明确如何继续读取 |
| `src/db/chat/tools.rs:18`：1 MiB | 数据库结果体边界 | 不当作模型上下文预算；不因可展示 1 MiB 就反复发送 1 MiB |

**唯一结算点**：`commit_result_with_notes` 当前先 `format_for_model`，加目录变化提示、Hook 反馈和媒体提示，再处理落盘、回放截断、`finish_tool`、`push_tool_result`。要调整内容选择，放在首次持久化 `model_output` **之前**。正常回放不重新按今天的参数生成预览，否则同一历史在每轮会变化。

| 结果类型 | 必须保留 | 优先缩减 | 补读规则 |
| --- | --- | --- | --- |
| `read` | 文件定位、真实范围、可见行号、是否到尾 | 从请求范围入手，优先读符号附近；不把精确指定的正文改写成摘要 | 仍缺上下文才用下一范围；用户要求全文、完整 Skill 和验证性复读允许分页 |
| `search/glob` | 路径、命中位置、结果是否完整、下一页线索 | 重复上下文与同文件连续冗余片段 | 未列全时不得给“没有匹配”的结论 |
| MCP | 工具限定名、真实错误状态、必要结构字段、完整可用的下一步参数 | 长描述、重复包装、可定位的大结果 | 不把截断 JSON 当完整 schema；完整结果不可恢复时明确截断 |
| Shell | 进程身份、是否终态、退出码、首个可操作错误、失败测试与统计 | 重复构建进度、堆栈噪声和相同告警 | 复用已保存的原始文件；保留截断和偏移，禁止用截断后的预览覆盖原件 |
| `edit/write` | 是否真正写入、涉及路径、失败替换索引、部分成功状态 | UI 专用 diff 和重复原文 | 按失败位置补读，不整批重做已成功写入 |
| 交互与控制 | 用户回答、任务约束、审批状态、计划、委派 ID 和终止原因 | 仅删除可证明重复的包装 | 不因预算丢失权限边界或将旧授权扩展到新操作 |

**批次总量实验**：先记录同响应的 `raw_bytes / model_bytes / image_count / spill_count / reread_count`，区别字节与服务端 token。只读批次包含多个大结果时，优先在模型发出请求前建议精确范围。若仍有集中膨胀，再离线比较无新增限制、32 KiB 与 64 KiB 的可缩减正文预算。它们是实验点，非全局硬上限。已有每项语义、错误、补读定位、控制结果和用户指定范围优先；预算不够时允许超出并记录原因，不能静默吞掉某一项。

建议分配方式：按已知批次数量和原 ordinal 预留每项最小证据；剩余正文预算按已结算项实际用量滚动分配。不要为了精确均分而延后所有结果落库、等待额外模型调用或重写已经结算的结果。比较后续 1/5/20 步和整段费用；若增量补读抵消收益，撤销该预算，保留诊断。

### 4.3 判断一次复读是否真的可省

现场 185 次成功读取没有完全相同的参数，182 次带区间读取中 31 次与较早区间重叠。重叠不能直接当作浪费。首版只做测试统计和提示，不用隐藏缓存替换真实文件读取。

| 条件 | 如何处理 |
| --- | --- |
| 同一工作区、文件版本可证相同、所需行全在当前可见历史中 | 提示复用已有证据；对于已明确发出的工具仍按真实工具语义结算 |
| 区间部分重叠，或上次被截断、清理、只剩摘要 | 只补缺失的必要范围；不能据旧占位符声称知道正文 |
| 发生编辑、脚本可能改写、工作树切换、文件版本未知 | 允许重新读取，不据路径相同判定重复 |
| 验证最终状态或用户明确要求再读 | 保留验证，单独统计为必要读取 |

以“完成同一任务总请求数和费用”检查效果，不把减少 `read` 次数本身写成硬门槛。

### 4.4 Shell report：给一次能修对的证据

`src/chat/process/mod.rs:225–242` 区分进程管理失败与命令正常退出；`src/event/chat/process_events.rs:171–192` 对 `Exited` 保留 `completed` 和独立退出码；`src/event/chat/background_reports.rs:172–214` 对非零退出显示失败；`src/chat/agent/report.rs:124–144` 用 `sh_{process_id}` 复用报告视图。**不能为消除红色把 101 改为成功，也不能把已启动的进程误报成工具启动失败。**

同一进程的前台调用、后台状态、通知与报告共用 `session + runtime_epoch + process_id + origin_call_id` 关联。前台 `src/chat/tools/output.rs:151–308` 与后台报告分开验证；只在两处确实需要相同诊断时提取纯格式化函数。可见文本与模型文本独立生成，状态和统计来源一致。

| 现场 | 模型应尽快获得的证据 | 下一步约束 |
| --- | --- | --- |
| `sh_12` 收藏测试夹具缺字段 | `exit 101`、失败测试、配置解析错误和位置 | 先查已通过的样例与必需字段，一次修正；不要连续猜 `baseURL`、`id`、`type` |
| P9/P17 `exit 0` 但运行 0 项 | `No tests matched`，原过滤器及目标 | 不能宣称验证通过；先核对用例名和目标 |
| `sh_32` 全组两项失败，后续只跑子组 | 两个原失败名、各自断言差异、后续验证范围 | 只关闭确实复验过的失败，子组通过不能替代原组全部通过 |
| `sh_34/35` 同一测试不同断言 | 区分第一次结果为空与后续未自动重开 | 根据规范判断实现与断言偏差，不能用删断言换成功 |
| 输出截断、复合脚本、未知运行器 | 已知状态、可靠片段、缺失范围 | 不从 `error` 字符串猜退出码，不把套件内 0 项当作全部 0 项 |

针对同一已投递报告，正文只使用现有对应的终态报告项。只有确认历史中同一进程、同一版本和同一内容已经完整可见，才可以在后续摘要中缩短重复片段；不能删除新输出、吞掉首次唤醒或改变独立进程的结果。四个纠错窗口共 $1.359918，与清理窗口重叠，不得作为第二笔节省额相加。

### 4.5 explorer：减少主线程补查，而不是单纯提高步数上限

`src/chat/agent/budget.rs` 保留 8/20/40 步和 5/12/24 步的首次收敛提醒。模型一步可以提出多项工具，步数与工具数分别统计。`src/chat/agent/report.rs:310–343` 的部分结果、`src/event/chat/subagent/settle.rs` 的投递、最终无工具总结路径需要一起验证。

| 时机 | 传给子任务或主线程的最少信息 | 验收 |
| --- | --- | --- |
| 分派前 | 唯一问题、允许的目录、已知事实、明确排除项、需要的证据、停止条件 | 相邻子任务不重复做整仓调查；保持用户指定角色与并行上限 |
| 调查中 | 已知独立位置批量读，跨边界只查必要调用点 | 按已解问题推进，不为用满预算多查 |
| 收敛时 | 先记已证实项及文件锚点，剩余步数只补会影响结论的缺口 | 触顶后不恢复工具，不因重新装配而追加一次调查 |
| 交付时 | `Findings / Evidence / Open questions / Stop reason` | 明确 `step_limit`，区分生命周期完成和证据完整 |
| 主线程收到后 | 已覆盖项与未解项分开；只在证据缺失、版本变化或需实际修改时补读 | 父级消耗、子级消耗、重复范围与整树金额一起判断 |

先不更换模型或自动追加代理。若一个额外代理减少主线程 40k 读缓存，却消耗 100k 新输入，父级更短也可能整树更贵。真实验证固定角色、模型和分工，避免把换价误判成工具组织收益。

<a id="compaction"></a>

## 5. W3：什么时候不应该清理，什么时候必须压缩

### 5.1 先保证容量，再比较费用

`src/chat/agent_loop/auto_compact.rs:47–75` 有上次真实用量锚点时仅估算尚未覆盖的尾项。`src/chat/agent_loop/micro_compact.rs:176` 用估计节省字节除以 4 向上取整，含图片等价估算；这是容量预测，不是计费。`src/chat/agent_loop/mod.rs:704–720` 常规检查后再调用 `maybe_auto_compact`，后者在需要时强制检查并重新估计。

| 决策顺序 | 条件 | 行为 |
| --- | --- | --- |
| 1. 保留已有约束 | 已取消、不适用的摘要/报告用途、不可更改的项目 | 按当前取消与豁免规则处理，不追加额外请求 |
| 2. 容量保护 | `predicted ≥ min(window × 90%, 360k)` 或 `predicted + reserve ≥ window`，或已有强制处理路径 | 禁止费用策略阻挡；复用强制 Micro-Compact、重新估计、必要时 Auto-Compact 和既有失败降级 |
| 3. 估算候选 | 早于最近 10 个结果，非占位、非豁免，正文至少 1,024 字节或带图 | 计算最早改写位置、保留尾部、候选数量和预计释放量。候选为空则停止 |
| 4. 空闲判断 | 有可信时间且已过本地阈值，估计回收达到 20k | 允许原空闲策略；空闲与压力同时满足时保留现行压力优先及 10k 门槛 |
| 5. 可选压力 | `predicted ≥ min(window × 65%, 200k)`，估计回收至少 10k | 有可信观测才进入有限延迟试验；否则用原决策 |
| 6. 成功提交 | 数据库标记写入成功 | 更新内存投影和锚点；在下一次有效 usage 到达后以实报校准 |

不重新定义 `reserve`，保留 `output_reserve_tokens.min(window / 2)` 与已有模型上限处理。阈值来自当前代码，不是 Claude Code、Codex 或 Google 的统一默认。软策略仅能回答“这一次常规压力清理是否稍后做”，不能跳过强制路径、复写失败重试限制或关闭摘要。

### 5.2 计算一笔清理的收益上界与风险

设 `S` 是清掉后每次少携带的**已缓存**输入，`D` 是仍保留、但可能因为改写而失去缓存的旧输入，`H` 是预计还要携带这些内容的后续请求数。`pF/pR/pW` 是每百万对应费率。对没有单独写缓存费用的情形：

```text
可能的重建溢价 ≈ D × (pF − pR) / 1,000,000
后续 H 次节省 ≈ H × S × pR / 1,000,000
简单回本次数 ≈ D × (pF − pR) / (S × pR)
```

有独立写价时，按受影响的互斥分项计算：重新写入部分用 `pW−pR`，变成普通输入部分用 `pF−pR`；同一 token 不同时算普通输入和写入。存在模型档位切换、额外存储费或无价时，不用上述简式自动决定。`S=0`、`pR=0`、未知币种、未知缓存语义都不能直接相除。

**算例**：若 `S=10,000`、`D=100,000`，按样本 F=$3、R=$0.15，每次重建可能多 $0.285，每次后续请求少 $0.0015，需要约 190 次才抵消。若只剩 10 次，约节省 $0.015。第 419 步确实只估计释放 11,052 token，R 却从 224,936 降至 18,984，这说明必须检查收益；不说明该步的真实 `D` 就等于下降量。

**落地算法分两版**：

1. **仅观测**。记录首次改写项之前的可复用前缀估计 `P`、上次读缓存 `Rprev`、预计释放 `S`、真实下一步 F/R。估计风险范围从 0 到此前缓存与被改写后缀的可能交集。如果只有字节估计或无法确认缓存覆盖的起点，保留“未知”，不能把 `Rprev − P` 当真实损失。把新用户内容、正常新工具结果和模型输出单列。
2. **有限延迟候选**。仅在历史可比、最近有真实命中、价格可核实、没有窗口风险、且高风险回写有实证的普通压力路径上比较立即清理、延后 1 步和最多延后 3 步。每步重估；到期限回到原规则，不额外发请求。新指令、模型变化、摘要、回退或上下文风险立即终止等待。不得让每批新候选重置最早等待时刻。
3. **如何选**。同一历史样本比较清理后 1/5/20 步累计费用、重建次数、低水位和峰值；任务结束即停。多个观察窗口重叠只用来定位事件，费用按请求唯一计数。若只改善命中率而累计费用上升，保留观测、撤销策略。没有稳定证据时维持当前策略。

### 5.3 让自动摘要可验证地覆盖历史

Claude Code 的压缩请求可重用历史和工具前缀；Codex 的检查点替换和历史投影强调保留恢复所需状态。lx 有一个重要差别：`src/chat/compact.rs:375–431` 使用独立系统提示、单条转写和空工具列表。**首版不为了缓存命中把工具重新开放给摘要模型。** 摘要请求与正常执行分开计量，比较“生成摘要 + 重建 + 后续请求”的整体价格。

已有代码：`compact_transcript_chunks` 使用 120,000 **字符**预算预分块；`src/chat/agent_loop/auto_compact.rs:353–403` 再把上一块摘要放到当前块之前，并根据剩余字符预算裁掉尾部。若分块已经接近上限，追加前序摘要会挤掉原块末尾。`apply_auto_compact` 保留最新真实用户段和符合条件的完整工具尾组，并清除实测锚点。这里需要验证的是**转写被截掉的尾部能否仍被错误计入覆盖**，不是已确认的本次会话故障。

建议的验证和修复契约：

- 将输入按“可完整交付的历史单元”规划。真实用户约束、助手调用及其对应结果、报告 ID 与终态保持关联。工具组跨块时不能只保留调用或孤立结果。
- 每次先扣除历史摘要、标题、分隔符和标记的真实字符数，再装填本次可完整转写的单元。预算用字符，输出预览用 UTF-8 字节，服务端账目用 token，三者不能混成一个整数。
- 旧摘要挤占空间时，把放不下的完整单元留给下一块。单项本身超限时只允许显式有界投影，附可恢复的引用和省略说明；用户关键约束无可用保真投影时走现有失败保护，不能静默声称覆盖。
- 新覆盖游标只跟随实际成功处理的范围。取消、空摘要、长度校验失败、持久化失败时，不得提交一个领先于成功范围的检查点。重试不可造成重复用户消息或重复工具执行。
- 摘要保留目标、硬约束、已完成工作、关键文件与结论、未解决失败、已验证范围、下一步。背景结果与摘要本身不能产生新授权。最后一组工具保留在原始尾部时，摘要只记结论，不重复复制同一批长结果。

**回归示例**：先前摘要占 8k 字符，下一块原本 118k，末尾附唯一的未解决测试名。必须证明该测试名进入后续有效输入、可恢复的明确省略项或仍保留的尾部，不能在检查点前移后消失。再测超大单项、含多字节文字、同批 4 个调用与结果、摘要中途取消、手动压缩和恢复。该项作为单独正确性工作包，不混进 W1 的节省估算。

<a id="providers"></a>

## 6. W0/W5：Google、OpenAI、Anthropic 的协议与费用契约

### 6.1 先统一语义，再选择缓存能力

lx 内部继续使用 `Usage.input` 表示**含缓存的总输入 I**。计费时将 I 划为互不重叠的 F、R、W。`O` 为计费输出，`reasoning` 是输出的分项或诊断，是否已经包含由各 adapter 决定。按每次请求处理，不能先跨模型加总再扣缓存。

```text
I = F + R + W
单步同价金额 = (F×pF + R×pR + Σ(W档×pW档) + O×pO) / 1,000,000
整树同价金额 = 主会话独立账目 + 去重后的子会话及可归属旁支独立账目
```

| 项目 | Google GenerateContent | OpenAI Chat / Responses | Anthropic Messages |
| --- | --- | --- | --- |
| 总输入 I | `promptTokenCount` | Chat 的 `prompt_tokens`；Responses 的 `input_tokens` | `input_tokens + cache_read_input_tokens + cache_creation_input_tokens` |
| 缓存读取 R | `cachedContentTokenCount`，保留既有兼容回退 | `prompt_tokens_details.cached_tokens` 或 `input_tokens_details.cached_tokens` | `cache_read_input_tokens` |
| 缓存写入 W | 当前 lx 适配器未单独返回；按端点实际支持判定 | Chat 保留兼容字段；Responses 支持时读取 `input_tokens_details.cache_write_tokens` 及分档 | `cache_creation_input_tokens`；有分档时只按互斥分项计一次 |
| 计费输出 O | `candidatesTokenCount + thoughtsTokenCount` | 使用返回的总输出，`reasoning_tokens` 不重复加 | 使用返回 `output_tokens`，思考明细不重复计入 |
| 缓存控制 | 首先验证自然的前缀复用 | 按既有策略选择会话亲和键；不能强制兼容端点支持 | 按策略决定是否添加显式断点，尊重已有标记和预算 |

**缺值规则**：已知协议明确该类不单独收费，才可按该协议计零；未上报、网关未知、实报为零要分开。保持现有账本可读，不能把历史 `0` 反推为供应商曾明确返回 0。遇到 `R + W > I`，保留现有饱和减法以重建显示，但标记 `inconsistent_usage`，不把该行当作完备同价样本。流中重复累计帧以字段最后有效值为准；若不同帧表达增量，先由该协议合并完整快照。

### 6.2 Google：先验证本次问题真正发生的链路

**为什么优先**：L0 是 Google `gemini-4-neon` medium，不能拿其他供应商的缓存控制字段解释它。P1 资料描述 Gemini 4 的串行化层次：模型配置与服务端内建工具、函数声明、系统指令、对话内容。实际代理、模型别名或兼容网关可能改变行为，以出站结构和返回 usage 为准。

1. 请求侧在 `src/chat/transport/google/mod.rs` 的实际输出上对比推理选项、工具声明的名称与顺序、`systemInstruction`、`contents` 旧项的内容与分组。签名存在时必须按现有协议保留，不能为追求文本相同删除 `thoughtSignature`。
2. `src/event/chat/stream_start.rs:387–398` 使用已有策略。Google 常规路径不发送其他供应商的 `cache_control` 或 `prompt_cache_key`。首版不创建显式 `cachedContent` 资源；显式缓存涉及资源生命周期、失效与费用，需要独立证据和预算。
3. `src/chat/transport/google/mod.rs:553–587` 已按 `usageMetadata` 读取总输入、缓存读和两种输出，`cache_write: None`。如果端点未来明确提供写入分类，按版本样本补解析与价格，不能把 `promptTokenCount − cachedContentTokenCount` 全部当作已写缓存。
4. 历史样本的可验证价格是 F=$3、R=$0.15、O=$15 / 百万。仅用于原样本与注明的同价复算。后续真实实验必须重新确认费率、缓存写入和最高可计费上界；不能将本地空闲阈值当成隐式缓存保证。
5. Google 首轮合格条件：恢复前后旧 `contents` 等价，独立多调用可完整结算；第 71 步类型的空闲误判被消除；普通追加、热清理、模型变化和未知回落能区分。只有满足这些条件后才比较 F/R 与金额。

### 6.3 OpenAI：区分 Chat、Responses 和兼容端点

`src/chat/events.rs:314–330` 基于 `lx:{session_id}` 生成受限长度的键。`src/chat/transport/openai/mod.rs:102–107` 检查 `compatible`，`src/chat/transport/responses/mod.rs:80–85` 检查 `chatgpt_backend`，二者均尊重已有字段和策略开关。两个条件不是同一个能力探测；不得合并成“名字像 OpenAI 就总发送”。亲和键不是缓存命中的证明。

- **Chat**：`src/chat/transport/mod.rs:332–370` 保留 `prompt_tokens_details.cached_tokens` 和兼容回退；已知 `cache_created_input_tokens`、`cache_creation_input_tokens` 的语义以具体端点为准。网关把净输入当总输入时不得利用字段名猜测，需有该网关的可复现样本。
- **Responses**：`src/chat/transport/responses/mod.rs:377–408` 在 `response.completed` 中读取 `input_tokens_details.cached_tokens`，当前 `cache_write: None`。对 P2 所述实际提供写入用量的响应，建议在同一解析分支读取 `cache_write_tokens`，使“只有写入字段”的事件也不被过滤。无字段保持 `None`，不主动开启付费写入策略。
- **分档**：若返回 `cache_write_tokens_details`，校验子项之和与总数一致；有总数、无档价时，已知总量可展示，精确价格标不完整。分档和总数不能加两遍。不要在仅能表达单个写价时擅自选择最便宜档。外部实报金额可用于实际账目，同价分析单列费率缺口。
- **回退**：保留现有 `send_openai_cache_key`、`force_openai_cache_key` 和显式覆盖。未知端点不增长参数面，不用一次失败后盲目重发已经产生工具调用的请求。缓存键不携带提示词、工具实参或原文。

### 6.4 Anthropic：把断点放在稳定边界，避免误算读写

`src/chat/transport/anthropic/mod.rs:171–203` 先统计现有断点，上限 4；有余量时依次考虑最后一个工具、系统提示或承载后半规则的第一条消息、最近有效消息块。这里的“第一条消息”可能是 `SystemPromptParts::split` 生成的 `<system-instructions>`，不能改成无条件给任意第一条用户消息打标记。

| 情况 | 处理与验收 |
| --- | --- |
| 断点策略关闭或端点未确认支持 | 不额外注入；已有用户指定字段按当前配置优先级处理 |
| 已有 3 或 4 个合法断点 | 先扣除现有数，最多再补 1 或 0 个；无重复、无越界 |
| 空内容、思考块、无工具摘要 | 不给不合法块加断点，摘要与最终交付不恢复工具 |
| 声明了长 TTL 的端点 | 核对实际发送的 TTL、响应与价表是否一致。本地 6/65 分钟为启发值；`stream_start.rs:459–465` 目前传入 `false`，不能仅凭可选分支断言已启用 1h |
| 服务返回读写量与净输入 | `src/chat/transport/anthropic/mod.rs:562–595` 已把三者合成总输入；计价层只扣一次，分帧 `output_tokens` 不覆盖已有输入 |

长 TTL 是否值得，应比较新增写入与后续读取的真实收益。没有任务间隔分布、分档费率或实报时，保留当前策略，不新增长 TTL 默认值。Claude Code 的产品策略和 Claude API 的字段约定不同，不能把前者的命中率作为后者的承诺。

### 6.5 四个协议夹具：用相同算术检查金额与语义

下列为合成数据，不是历史会话。统一假设 `pF=3, pR=0.15, pW=4, pO=15`，单位 USD / 百万，仅用于离线单元测试。

| 夹具 | 原始输入摘要 | 预期内部 I / F / R / W / O | 预期同价 |
| --- | --- | --- | ---: |
| G：Google | `prompt=12000, cached=10000, candidates=300, thoughts=100`，夹具约定无单独写价 | 12000 / 2000 / 10000 / 0 / 400 | $0.013500 |
| O1：Chat | `prompt=12000, cached=10000, completion=400, reasoning=100`，夹具约定无单独写价 | 12000 / 2000 / 10000 / 0 / 400 | $0.013500 |
| O2：Responses | `input=12000, cached=10000, cache_write=500, output=400` | 12000 / 1500 / 10000 / 500 / 400 | $0.014000 |
| A：Anthropic | `input=1500, cache_read=10000, cache_creation=500, output=400` | 12000 / 1500 / 10000 / 500 / 400 | $0.014000 |

每组再做缺失字段、明确零、分帧重复、只有上游金额、读写矛盾、价格跨档、取消和仅有部分用量。O2 是待补齐的协议覆盖，不能把表格预期写成已经通过的结果。测试只使用本地响应夹具；Google 之外不占用本轮真实对照预算。

### 6.6 费用覆盖：整树只算一次，零价和未知分开

`src/chat/usage_recorder.rs:243–308` 在生产路径异步落账，`src/chat/client/mod.rs:392–401` 仅对正且有限的金额发送 `StepCost`。`src/db/chat/usage_card.rs:220–248` 的重载路径对去重后的 ID 汇总 `total_cost_usd`，`SUM` 不计 NULL。样本里 460 行有价、63 行无价。底栏 `$23.29` 不能说明子线程免费。

**第一版（无需新表）**：复用 `aggregate_in_conn` 的请求数和 `priced_requests`，对同一会话集合生成已知金额、总账目数、已定价数与缺价数。根、子、BTW、外部运行分别核对归属；独立 fork 和复制的历史不重复入账。没有独立用量的外部任务标为“金额未知”，不能凭空为它虚构一笔请求。`src/ui/text/chat.rs:250–259` 继续负责金额格式化，底栏和 `/usage` 在同一快照下使用同一覆盖状态。

| 样本 | 金额状态 | 推荐 UI 示意（英文） |
| --- | --- | --- |
| 无计费记录 | 无数据 | 保留空态 |
| 全部费用未知 | 未定价 | `Unpriced` |
| 有记录且每笔已知为 0 | 已确认零 | 明细 `$0.00`，底栏按当前隐藏规则 |
| 当前样本重载 | 部分已知 | `$23.29 (partial)`；明细 `460/523 priced` |
| 已有增量但 DB 覆盖未确认 | 暂估 | 不以旧快照覆盖较新增量，不宣称完整覆盖 |

**第二版（仅在延迟落库夹具复现后）**：实时变更携带稳定账目 ID 和是否有价。确认快照与未确认增量按 ID 互斥合并。重复事件不增加金额，乱序快照不能清空未确认项，写失败保留未对账状态，恢复会话以已知历史重新建立基线。不能从 `StepCost` 数量、最后消息 usage 或单步上下文推算整树费用。`report` 和 `compact` 在现有用途层可能共用一类，判断是否另发模型请求需要请求级证据。

<a id="sources"></a>

## 7. 实施决策、验收与外部依据

### 7.1 按收益和确定性拆开评审

| 决策编号 | 最小改动 | 哪个结果支持保留 | 何时回退或暂缓 |
| --- | --- | --- | --- |
| D1 / W1 | 补清理标记；修跨轮结束时钟；核对手动摘要旁路 | 旧正文不复活、长运行短空闲不误清、原始证据仍可用 | 跨会话串用、恢复内容丢失、时间不可信时误触发 |
| D2 / W0 | 前缀分类、批次层级和缓存回报关联 | 能分别解释配置变化、清理、摘要和未知回落 | 需要上传正文、引入高频整包复制、重复计价 |
| D3 / W2 | 先验证多调用，再调整英文规则与首次结果预算 | 相同任务少往返，工具结算完整，补读成本未抵消收益 | 解析或调度尚未证明正常，或多工具增加返工 |
| D4 / W2 | MCP/Skill 名称优先、按需加载与稳定快照试验 | 目录覆盖不退化，含发现费用的整树成本下降 | 只减少声明字节却增加高价检索，或导致权限过期 |
| D5 / W3 | 清理成本只观察；可选延迟试验；摘要分块覆盖测试 | 累计费用与容量均有证据，摘要无缺口 | 上下文溢出、检查点越界、累计成本增加 |
| D6 / W4、W6 | 结构化验证反馈与有界任务委派 | 相同失败范围更少往返，父子证据无遗漏 | 错误状态被吞、低价来自漏验、成本转移到子树 |
| D7 / W5 | 先做协议用量归一与历史覆盖，再做实时一致性 | 合成账目精确闭合、零与未知可区分、重载无跳变 | 无法确定写价或快照覆盖时显式保留未知 |

### 7.2 离线验收表

| 场景 | 固定输入与断言 | 对应代码或测试入口 |
| --- | --- | --- |
| 历史与时钟 | 清理后续轮三次、旧标记不重写；221 秒与 601 秒、未来时间、重启 | `src/chat/context/tests/cache_stability.rs`、`src/event/chat/background_reports/tests.rs`、`src/chat/agent_loop/micro_compact/tests.rs` |
| 前缀真实性 | 只追加、末项替换、历史缩短、工具乱序、切模型、切 Plan、晚到服务 | `src/chat/cache_diag/tests.rs`、`src/chat/agent_loop/tests/context.rs`；各 transport 的构造请求夹具 |
| 批量执行 | 3 读、5 读、读写读、坏参数混排、取消与 Hook 停止 | `src/chat/transport/google/tests.rs`、`src/chat/agent_loop/tests/parallel.rs` |
| 输出和验证 | 20 KiB 与 64 KiB 临界点、中间错误、UTF-8、原件落盘失败、0 项、子组通过 | `src/chat/tools/spill/tests.rs`、`src/event/chat/tests/process_tools.rs`、后台报告测试 |
| 摘要与硬保护 | 回本高低、延迟上限、强制重估、跨块末尾唯一事实、摘要失败 | `src/chat/agent_loop/tests/auto_compact.rs`、`src/chat/compact.rs` 的外部测试 |
| 模型与费用 | G/O1/O2/A 四种消息夹具、分帧、部分计价、快照乱序 | Google、OpenAI、Responses、Anthropic 各自外部测试；`src/db/chat/usage_card/tests.rs`、`src/db/usage/tests.rs` |

### 7.3 同任务费用验收

遵循 [plan.md 的 W7](plan.md)：9 对固定任务，Q 组检索、E 组编辑、H 组恢复与限额委派各 3 对。先跑离线夹具，真实 LLM 实验**由用户自行运行**（Agent 不自动发起）。真实实验统一锁定 **`opencode-go/deepseek-v4.1-flash`**（`DeepSeek V4.1 Flash 1214`，默认 `high` 档位，基价 `$0.15 / $0.003 / $0.60` 每百万 token），A/B 两组、所有子代理、重试、预热、摘要和失败费用合计硬上限 **$2**。其余适配层仅做离线契约验证，不把该实验结果推广到其他供应商。

1. 先比交付、测试覆盖、证据完整和错误处理。任何一项后退，都不能靠低价获得通过。
2. 每对 `sᵢ = 1 − Bᵢ / Aᵢ`，`Aᵢ > 0`。整树同价费用降幅中位数目标 **≥20%**。同时列总额、最差一对、分组中位数、F/R/W/O、模型请求数、工具批次、子任务费用与实付上界。
3. 不能验证费率或最高支出、账目不闭合、预算不足、样本不足、预热失衡时，明确“证据不足”。不能用不同任务的 1.95 倍、“清理后首步金额”或历史 $5.1875 代替实验成绩。
4. W1 属于正确性修复，允许靠确定性回归独立验收。延迟清理、目录预算和提示词属于降本策略，只有测出实际收益才推广。不能把组合试验的降幅分别归给每一项。

### 7.4 官方资料与源码索引

核对日期：2026-12-25。Claude Code 依据产品文档；Codex 同时核对官方说明与 `openai/codex` 的公开源码快照 `1c48bf80c58773e3fd012667fa450b66cd5092c0`（2026-12-24 UTC）。源码快照用于定位机制，不表示每个已发行客户端都使用相同默认值。供应商 API 文档描述接口语义，不代表每个兼容网关都已支持。

| 编号 | 来源 | 对应的 lx 设计判断 |
| --- | --- | --- |
| C1 | [Claude Code：Prompt caching](https://code.claude.com/docs/en/prompt-caching) | 稳定段在前、增量追加、压缩后重建；区分产品做法与 lx 的无工具摘要 |
| C2 | [Claude Code：MCP tool search 与大结果管理](https://code.claude.com/docs/en/mcp) | 先发现再加载，结果可补读，遵守角色权限 |
| C3 | [Claude Code：Manage costs effectively](https://code.claude.com/docs/en/costs) | 区分 miss 与 expected rebuild，按真实消费和工具结果归因 |
| C4 | [Claude Code：Explore the context window](https://code.claude.com/docs/en/context-window) | 研究输出留在子上下文，主线程接收摘要，明确压缩后需恢复的内容 |
| C5 | [Claude Code：Skills](https://code.claude.com/docs/en/skills) | 目录描述和完整指令分离，按需加载 |
| K1 | [OpenAI：Unrolling the Codex agent loop](https://openai.com/index/unrolling-the-codex-agent-loop/) | 精确前缀、稳定工具顺序、配置变化优先追加 |
| K2 | [Codex：工具命名空间摘要](https://github.com/openai/codex/blob/1c48bf80c58773e3fd012667fa450b66cd5092c0/codex-rs/core/src/context/world_state/tools.rs#L1-L6)、[共享目录预算](https://github.com/openai/codex/blob/1c48bf80c58773e3fd012667fa450b66cd5092c0/codex-rs/core/src/context/world_state/tools_budget.rs#L1-L12) | 名称优先、同一集合稳定输出、描述按剩余空间分配 |
| K3 | [Codex：模型可见输出截断](https://github.com/openai/codex/blob/1c48bf80c58773e3fd012667fa450b66cd5092c0/codex-rs/utils/output-truncation/src/lib.rs#L99-L120) | 对过大 MCP 输出提供预览，同时保留错误状态和必要元数据 |
| K4 | [Codex：并行与排他调度](https://github.com/openai/codex/blob/1c48bf80c58773e3fd012667fa450b66cd5092c0/codex-rs/core/src/tools/parallel.rs#L347-L358) | 能同一响应表达的工具，不一定可以同时执行 |
| K5 | [Codex：历史与实测用量锚点](https://github.com/openai/codex/blob/1c48bf80c58773e3fd012667fa450b66cd5092c0/codex-rs/core/src/context_manager/history.rs#L145-L163)、[历史输出投影](https://github.com/openai/codex/blob/1c48bf80c58773e3fd012667fa450b66cd5092c0/codex-rs/core/src/context_manager/history.rs#L807) | 区分原始记录和模型投影，已有实报上只估计未覆盖内容 |
| K6 | [Codex：压缩检查点与替换历史](https://github.com/openai/codex/blob/1c48bf80c58773e3fd012667fa450b66cd5092c0/codex-rs/core/src/compact.rs#L73-L137) | 成功覆盖与替换范围对应，保护近期任务和恢复信息 |
| K7 | [OpenAI：Subagents](https://learn.chatgpt.com/docs/agent-configuration/subagents.md?surface=cli) | 子代理的时间收益与额外 token 分开核算 |
| P1 | [Google：GenerateContent caching](https://ai.google.dev/gemini-api/docs/generate-content/caching) | 配置与工具在历史前、隐式缓存与实际读量、模型特有条件 |
| P2 | [OpenAI API：Prompt caching](https://developers.openai.com/api/docs/guides/prompt-caching) | 亲和键适用范围、缓存读取、写入与分档，不能重复计费 |
| P3 | [Anthropic API：Prompt caching](https://platform.claude.com/docs/en/build-with-claude/prompt-caching) | 显式断点、TTL、净输入及缓存读写的计量关系 |

---

<a id="post-w6"></a>

## 8. W6 后实测驱动增量设计与评审修复（v3 补录）

在完成 W0–W6 基础改造后，结合三轮超长从零开发基准（`mini_taskq`，~3,200 行 Rust，`opencode-go/deepseek-v4.1-flash` `high` 档位）与三路只读评审（见 [review.md](review.md)），补齐了以下高 ROI 工程设计与边界修复：

### 8.1 OpenCode Go 计费对齐与自定义回填护栏
- **内置预设云端/内置目录热覆盖**（`src/config/ai/connect.rs`、`presets_catalog.json`）：物化 `opencode-go` 等内置预设时以最新目录为权威覆盖旧 `connect.json` 快照，同步 `deepseek-v4.1-flash`（`DeepSeek V4.1 Flash 1214`，`$0.15 / $0.003 / $0.60`）与 `deepseek-v4.1-flash-fast`（`$0.30 / $0.006 / $1.20`），同时保留用户额外发现的模型。
- **自定义供应商缺失计费回填护栏**（`src/config/ai/catalog_refresh.rs`）：后台全量刷新仅对非本地、非 `lmstudio`、非 OAuth（含 `lxAuthSource == "oauth"` 与 ChatGPT OAuth）的 `ai.json` 自定义供应商补齐缺失的有效定价（含 `pricing: {}` 空对象），绝不破坏本地推理与 OAuth `$0` 护栏，也不覆盖用户手工定价。
- **`opencode.allowance` 优先与精确目录回退**（`src/chat/transport/mod.rs`、`src/chat/usage_recorder.rs`）：在 `usage.cost == 0` 或缺失时依次提取 `usage.opencode.allowance`、`root.opencode.allowance` 与 Responses 帧 `root.response.opencode.allowance`（区分合法 `0.0` 与非法负值）；仅对 `opencode-go` 或指向 `opencode.ai/zen/go` 且具备**精确**目录/配置正数单价的模型在 `cost: 0` 无 allowance 时回退目录估算，跨供应商兜底价保留 `$0`。
- **底栏定价覆盖率全链路接线**（`src/app/state/lx/chat.rs`、`usage.rs`、`src/db/service/chat_load.rs`、`rewind.rs`、`inventory.rs`、`src/ui/main_content/lx/status.rs`）：`ChatStatus` 携带 `session_cost_total_requests` / `session_cost_priced_requests`，加载/回退/刷新路径统一查询 `session_family_cost_coverage`，底栏经 `session_cost_coverage_label` 区分 `Unpriced`、`$x.xx (partial · p/t priced)` 与全量定价。

### 8.2 高上下文微循环、静态前缀与工具错误诊断
- **高上下文（`≥50k`）单探针效率软提醒**（`src/chat/agent_loop/doom_loop.rs`）：上下文达到 `50k` token 后，连续 6 步单发 `exec_command` / `read` / `search` / `glob` 时注入一次性 `<system-update>` 软提醒（不熔断、不与死循环告警同歩双发，并按 `context.is_subagent()` 区分只读与常规仓库无关文案）。
- **静态前缀精简与边界保留**（`src/chat/tools/schema.rs`、`src/chat/tools/subagent.rs`）：压缩内置与 7 个常驻子代理工具冗余说明（首步前缀实测从 `17,234` 降至 `15,412` tok，**-10.6%**），同时完整保留 `write` 覆盖非空文件先读、`send_input` `trigger_turn=false` 与 `delivery="steer"` 互斥、`spawn_agent` 报告不是用户批准等关键约束。
- **`edit` 诊断纠偏**（`src/chat/tools/edit/diagnostics.rs`、`replace.rs`）：`format_closest_mismatch` 分别标出真实 TAB（`\t`）与 CR（`\r`）行，并在 `replace.rs` 检测原始文件孤立 `\r`；空 `old_string` 引导提供 2–3 行锚点（同时保留空/新文件使用 `write` 出口）；批量 `edits[]` 失配时仅针对原始文件 `lf_original` 检测是否已生效并提示整批回滚策略（实测超长任务 `edit` 失败从 R1 的 4 次降至 R3 的 **0 次**）。
- **Shell 验证摘要与中段诊断分级**（`src/chat/tools/output.rs`、`background_reports.rs`、`spill.rs`）：`summarize_shell_verification` 引入 `truncated` 感知、严禁 `exit 0` 含 `FAILED` 套件谎报 `0 failed`、`failed_tests` 排在泛化 `error:`（排除 `error: test failed`）之前、补全 `stopped`/`cancelled`/`error` 与普通非零退出摘要；`spill.rs` 优先保留高信号错误/失败行避免被大量 `test result: ok.` 饿死。

### 8.3 缓存诊断与压缩原子性闭环
- **`cache_diag` 生产全链路接线**（`src/chat/cache_diag.rs`、`client/mod.rs`、`micro_compact.rs`、`auto_compact.rs`、`context.rs`、`rewind.rs`）：4 处受控前缀改写点均登记 `record_expected_rebuild`，响应结束后调用 `observe_response_usage` 结合真实 `cache_read` 运行 `classify_observation`（缺 `cache_read` 统一归入 `UnknownUsage`）。
- **自动压缩工具对原子分块与精准范围**（`src/chat/agent_loop/auto_compact.rs`）：`pack_next_compact_chunk` 将连续 `AssistantToolCall` 及紧随匹配的 `ToolResult` 打包为原子单元禁止跨块拆断，超限单项采用严格不超 `budget` 的头+尾有界投影并标明省略字符数，多块请求传递真实块序号与 `omitted_turns = 0`。
- **手动压缩与回放正文统一**（`src/chat/context/replay.rs`、`src/chat/compact.rs`）：共享 `select_tool_replay_body` 对齐无 `model_output` 失败工具的 `failure_content` 回退与占位符字节数，并去除非清理态重复 `error:` 行。

### 8.4 超长任务三轮实测演进摘要（R1 → R2 → R3）
在相同 3,200+ 行从零开发任务（`mini_taskq`，`opencode-go/deepseek-v4.1-flash` `high` 档位，用户实跑，详见 `/Users/yonah/Desktop/lx-vs-opencode-ultralong-bench/comparison-report-round3.md`）上，质量等价（38 passed / clippy 0 errors / 0 `unwrap`）条件下：
- 首步前缀 `17,234 → 15,412` tok（**-10.6%**）、请求数 `86 → 45`（**-47.7%**）、工具数 `104 → 55`（**-47.1%**）、`edit` 失败 `4 → 0`（**-100%**）；
- 峰值上下文 `107.4k → 71.8k`（低于 OpenCode R3 的 `102.2k` 29.7%）、总输入 `6.37M → 2.36M`（**-63.0%**，低于 OpenCode R3 的 `2.52M` 6.4%）；
- 输入端同价费用 `$0.0357 → $0.0186`（**-47.8%**），排除思考后总费用 `$0.0670 → $0.0423`（**-36.9%**，与 OpenCode R3 `$0.0320` 仅差 `$0.0102`）。
