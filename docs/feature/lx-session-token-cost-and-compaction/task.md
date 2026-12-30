# 执行清单：lx Token 成本复盘与优化验证

**当前状态：五协议修复、V2 流式调度、`update_plan` 优化与开关、以及 [review.md](./review.md) P0–P2 修复已落地，待合并 `dev`。** 先读 [design.md](./design.md) §8–10 与 [review.md](./review.md) 了解完整边界与审查闭环。

## A. 已完成的调查

- [x] 通过 Grill Me 确认允许读取全部相关数据；OpenCode 按全项目近 7 天，不限当前项目。写入范围为本任务的两份 Markdown。
- [x] 使用 codegraph、codebase-memory 检索。主 checkout 有两个索引名，选用源文件元数据匹配的 `Users-yonah-projects-agent-lx-tui`；关键符号以当前源码核对。并行委派 2 个只读 `explore`，分别查压缩链路和用量展示。
- [x] 确认目标为 native 主会话。对账主聊天、标题、摘要、子会话、未定价、中断及重试；末步、整轮、整树各自有明确分母。
- [x] 对齐两次摘要与四次微压缩，分别记录前后输入、重建首步、下一步读缓存、5 步窗口及模型切换。确认 #390 与 #391 的实际先后顺序。
- [x] 以 OpenCode V2 本机只读 API 获取会话树、消息和统计，不按会话更新时间整笔计入费用。分别比较原生记录、仅统一 Astra 价格、仅根聊天同模型同档。
- [x] 按工具记录与响应标识核实 Neon 单步工具数，统计连续读取区间。将可验证的批处理机会与不能直接归因的成本分开。

### A1. 可复现的 lx 查询

使用只读连接 `sqlite3 -readonly ~/.lx-t-dev/db/lx.db`。以下查询只输出统计、标识前缀和时间；以 `agent='lx'` 隔离外部同步。目标不存在时检查来源库和工作树，不对其他库汇总同名 ID。

**A1.1 主会话与子树。** 本样本无 BTW 或 ACP 费用。将主会话与递归子会话去重，BTW 按本样本主会话直接关联加入。若将查询推广至外部运行或其他会话，应以 `src/db/chat/usage_card.rs` 的实际归属规则为准。

```sql
WITH RECURSIVE
root(s) AS (VALUES('sess-18f5b539d662fce0-8542')),
tree(s) AS (
  SELECT s FROM root
  UNION
  SELECT a.child_session_id FROM agent_subagent a
  JOIN tree t ON a.parent_session_id=t.s
),
family(s) AS (
  SELECT s FROM tree
  UNION
  SELECT b.child_session_id FROM agent_btw_thread b
  JOIN root r ON r.s=b.parent_session_id
)
SELECT CASE WHEN session_id=(SELECT s FROM root) THEN 'main' ELSE 'child' END AS scope,
       purpose, provider, model, status,
       COUNT(*) AS requests, COUNT(total_cost_usd) AS priced,
       SUM(input_tokens) AS input_total,
       SUM(MAX(0,input_tokens-cache_read_tokens-cache_write_tokens)) AS fresh,
       SUM(cache_read_tokens) AS cache_read, SUM(cache_write_tokens) AS cache_write,
       SUM(output_tokens) AS output_total,
       SUM(input_cost_usd) AS fresh_usd, SUM(cache_read_cost_usd) AS read_usd,
       SUM(cache_write_cost_usd) AS write_usd, SUM(output_cost_usd) AS output_usd,
       SUM(total_cost_usd) AS usd
FROM usage_log JOIN family ON family.s=usage_log.session_id
WHERE agent='lx'
GROUP BY 1,2,3,4,5 ORDER BY 1,2,3,4,5;
```

验收：7 个分组，666 主记录（含 2 个中断）、260 子记录。子组 `priced=0, usd=NULL`。主费用 $51.1187241。按分项相加少 $0.0071847，应恰为只有总价的 Flash 摘要。核对金额前不要逐步四舍五入。

**A1.2 主聊天阶段。** 复盘固定该次样本的两条摘要时间，以毫秒归段，不要在其他会话沿用这两个常量。两个时间来自 `usage_log.purpose='compaction'`，已与检查点及 `CompactSummary` 日志配对。

```sql
WITH steps AS (
  SELECT ROW_NUMBER() OVER (ORDER BY created_at_ms,id) AS n,
         CASE WHEN created_at_ms<1798544670254 THEN 'A'
              WHEN created_at_ms<1798595467831 THEN 'B' ELSE 'C' END AS phase,
         input_tokens, cache_read_tokens, output_tokens, total_cost_usd
  FROM usage_log
  WHERE session_id='sess-18f5b539d662fce0-8542' AND agent='lx'
    AND purpose='chat' AND status='success'
)
SELECT phase, MIN(n), MAX(n), COUNT(*), SUM(input_tokens),
       ROUND(100.0*SUM(cache_read_tokens)/NULLIF(SUM(input_tokens),0),3) AS hit_pct,
       SUM(output_tokens), SUM(total_cost_usd), AVG(total_cost_usd),
       SUM(CASE WHEN input_tokens>=200000 THEN total_cost_usd ELSE 0 END) AS long_usd
FROM steps GROUP BY phase ORDER BY phase;
```

验收：`A=67, B=402, C=192`；三段费用分别为 `$13.5231576 / $28.3958547 / $8.9010441`。总成功步 661，长输入费用 $33.6021605。另按 `agent_message.created_at_ms`、`completed_at_ms` 将请求匹配到当前轮，歧义时用日志 `turn` 校验，不按用户消息条数均摊。

**A1.3 微压缩锚点。** 把相同清理毫秒的多条工具合为一次事件，取清理时刻之后的第一笔成功聊天流水，再对照 `agent request built/finished` 排除重叠请求。仅按 `created_at_ms` 代表收尾时间，不代表开始。

```sql
WITH marks AS (
  SELECT context_cleared_at_ms AS ms, COUNT(*) AS cleared
  FROM agent_tool_call
  WHERE session_id='sess-18f5b539d662fce0-8542' AND context_cleared_at_ms IS NOT NULL
  GROUP BY context_cleared_at_ms
), steps AS (
  SELECT ROW_NUMBER() OVER (ORDER BY created_at_ms,id) AS n,
         created_at_ms, input_tokens, cache_read_tokens, total_cost_usd
  FROM usage_log
  WHERE session_id='sess-18f5b539d662fce0-8542' AND agent='lx'
    AND purpose='chat' AND status='success'
)
SELECT m.ms,m.cleared,p.n,p.created_at_ms,s.n,s.created_at_ms,
       s.input_tokens,s.cache_read_tokens,s.total_cost_usd,b.cache_read_tokens AS next_read
FROM marks m JOIN steps s ON s.n=(SELECT MIN(n) FROM steps WHERE created_at_ms>m.ms)
LEFT JOIN steps p ON p.n=s.n-1 LEFT JOIN steps b ON b.n=s.n+1
ORDER BY m.ms;
```

验收：清理 `124+31+30+34=219` 条，首步 `#391/#533/#573/#646`。`1798551451553 < 1798551451561 < 1798551490694`，对应 #390 完成、标记、#391 完成。若日志中请求开始早于清理标记，该步不能归到清理后窗口。

**A1.4 工具统计规则。**

1. 以同一 `session_id` 排序取全部聊天结束时间，包括中断。把 `agent_tool_call.started_at_ms` 匹配到最近的先前结束时间；两次中断均无匹配工具。以 `message_id` 和模型核对轮次；遇到并发时间重叠、无前驱或无法唯一匹配时保留未知。
2. Neon 使用 `src/chat/transport/google/mod.rs:501` 的 `gemini-{response_seq}-{candidate}-{part}-{name}` 交叉核验。本样本 567 条均有 567 个不同响应序号。不能推广到使用上游原始 call ID 的其他提供方。
3. 同一 assistant 内，遇到非 read、无工具、多个工具或轮次切换立即结束连续段。长度 `k≥2` 的纯 read 段按 `k−ceil(k/4)` 计算乐观可合并位置；不能跨写入、权限、模型、工作目录或用户边界。
4. 每组最多 4 个只是假设候选上限。是否可提前知道路径、行号和查询条件必须另验；同结果不代表当时可以复用，特别是版本变化后。

### A2. 可复现的 OpenCode 对照

只读接口见 [OpenCode V2 API](https://opencode.ai/docs/build/api)。窗口、统计样本与调查排除条件需固定，否则当前滚动 7 天会得到不同排名。

| 读取 | 参数及判定 |
|---|---|
| `GET /api/session` | `limit=500`，不传项目和归档筛选；本次最早更新时间已早于窗口起点。若没覆盖起点继续游标翻页，缺失父节点按 ID 补查。 |
| `GET /api/session/{sessionID}/message` | `type=assistant` 和 `type=compaction` 分别读，每页最多 200，下一页保留 type、传 `cursor.next`。以 `(sessionID,messageID)` 去重，按完成时间、缺失时创建时间筛选。 |
| `GET /api/experimental/session/stats` | `from=1798006692000&to=1798611492000&tools=none`，聚合校验用。它不按指定根排除调查本身，不与逐消息求和叠加。 |
| lx 外部镜像 `usage_log` | 相同时间段，限定 `agent='opencode'`，以 `session_id` 映射根，按 provider/model 对比行数和 token；仅使用已对齐的 Astra 估价作为独立情景。 |

复算规则（伪代码，不是待添加的生产模块）：

```text
root = follow_parent_until_root(session)  # 检查父链缺失和循环
skip if root == 本次调查根 or timestamp not in [from, to)
skip duplicate (session_id, message_id) or message without usage
fresh = tokens.input
read, write = tokens.cache.read, tokens.cache.write
input_total = fresh + read + write
output_total = tokens.output + tokens.reasoning
tree_native[root] += message.cost                 # 原生记录保留 0
if session == root and type == assistant and input_total > 0
   and provider == google and model == gemini-4-neon and variant == medium:
    accumulate per-root input, read, output, cost, steps
    tool_count = count(content where type == tool)
```

要求：顺序为先按根求 `sum(cost)/steps`、`sum(read)/sum(input_total)`，再分别求中位数；合并列用各项汇总重算。普通响应和摘要原生费用独立校验。对照集原生 $0 不作为免费证据；Astra 价格情景的 355 条全部对齐后只补一次，不能把镜像整表和原生合计相加。

验收：同档 20 个有正输入的根，3,164 步，$244.5582786；高费用前五同档 1,414 步，1,224 步含工具，561 步多工具。原生消息金额含摘要 $339.386168025，统一 Astra 后 $377.306741625。若出现差异，先列出时间筛选、删除/回退、价格、未同步或未结束消息差异；不得靠调整边界凑数。

## 审核点

**统一交付范围：B1.3–B1.4、B5.2 和 B6。** 五种格式逐项验收，P0–P2 仅决定顺序。B2–B4 仍为独立降本候选。已有真实模型授权已用完，后续按本地合成帧、模拟执行器和隔离库验证。

| 已确认的决策 | 落地约束 |
|---|---|
| 对齐 OpenCode V2 流式执行 | 不再把等待整个 `StreamOutcome` 返回作为所有协议统一的启动条件；以各自的调用确认时机为准 |
| 写文件、Shell 也允许流式启动 | 先登记票据，通过权限、审批和 Hook；保持写入串行与读写屏障，不能绕过工具可用性限制 |
| 晚到冲突 | 停止新派发，撤销未运行项，处理在途回执；已完成结果不丢失、不重跑，不承诺自动回滚外部副作用 |
| 协议异常与普通坏 JSON 分离 | 无法确定身份则停止派发；身份明确的单项参数错误仅该项零 IO 失败，保留模型自纠 |

## B. 验证记录与待批准的实现

### B1.1 已完成的离线验证

- [x] **确定四个独立计数点。** 上游一次响应内完整 `functionCall` 数；解码后成对 `Started/Ended` 数；`src/chat/agent_loop/mod.rs:990–1021` 中可分批的调用数；`src/chat/agent_loop/tool_batch.rs:36–199` 按 ordinal 结算的结果数。只检查最后一项无法判定是模型还是解码器少发了工具。
- [x] **运行已有定向回归。** 两批共 13 项全部通过。测试入口是 `--lib`；`--bin lx` 的零测试输出不计验证。命令中的多个过滤词放在 `--` 后传入测试程序。

```sh
rtk proxy cargo test --lib -- \
  multiple_independent_function_calls_decode_with_unique_ids_and_order \
  two_function_calls_in_one_frame_keep_part_order \
  contents_of_replays_thought_signatures_and_parallel_call_fallback_parity \
  parallel_reads_overlap_and_keep_ordinal_order \
  mutating_call_splits_batches parallel_batch_is_capped_at_four

rtk proxy cargo test --lib -- \
  cumulative_snapshot_still_dedupes_within_one_response \
  repeated_cumulative_snapshot_is_deduped \
  multiple_calls_in_one_response_get_distinct_ids \
  call_ids_are_unique_across_model_responses \
  tool_calls_and_results_are_paired_in_next_request \
  executes_tool_calls_in_ordinal_order_not_arrival_order \
  multiple_tools_replay_in_position_order
```

- [x] **新增边界探测，不改仓库测试。** 在临时目录构建独立探针，链接当前 `lx_tui` 库；模拟六种数据帧布局，结果见 design §6.2。逐帧调用同一个实例；若每帧都创建新 decoder，会绕过本次复现的冲突。最小失败输入如下，每行是剥离 `data:` 后的一帧。

```jsonl
{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"name":"read","args":{"path":"a"}}}]}}]}
{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"name":"read","args":{"path":"b"}}}]},"finishReason":"STOP"}]}
```

- [x] **核对历史范围。** 限定 A2 的原始时间窗，以 `call_id LIKE 'gemini-%'` 提取本地响应序号，联结 `agent_message` 取模型档位。保留 `session_id,message_id` 防止不同会话序号碰撞。目标 567 个、全库 4,540 个含工具响应，落库调用数都为 1。此处不把未知原始调用数填成 1。

### B1.2 已完成的真实模型对照

- [x] **预算关账。** 通过 Google `streamGenerateContent` 调用 `gemini-4-neon`，`medium`、`includeThoughts=true`、`maxOutputTokens=768`，42 次请求全部完成，估算 $0.100539。按请求前预留、响应后 `usageMetadata` 核算，未使用自动重试。请求数上限已到，以下配方仅供核对，后续默认使用离线帧。
- [x] **控制变量。** 相同合成输入、单一工具 `read(path,offset?,limit?)`、相同生成配置。描述和参数参考 `src/chat/tools/schema.rs:27–32,701–723`，不发真实目录、项目规则、私有消息或真实工具结果。它验证的是现行批量规则和候选规则的差异，不是历史请求逐字重演。
- [x] **闭环对照 32 次。** 依 I1、I2、I3、I4、I5、D1、D2 排序，组内顺序交替 AB、BA。将 SSE 帧内各调用按出现顺序完整交给模拟结果生成器，在同一条 user 消息依序放入匹配的 `functionResponse`。A、B 各 7/7 正确，各 16 次采样，没有无效路径。A $0.035559，B $0.038958。B 未减少步数，不纳入产品改动。
- [x] **真实 SSE 复核 10 次。** 对 I1–I5 各重发两个首请求，顺序与首轮相反。每次响应将所有 SSE 的 JSON 数据逐帧输入同一 lx 解码器，避免把多个帧先拼成 `parts` 数组。上游正确路径集合 10/10；28 个调用都有 ID，首个带签名、其余无签名；lx 返回 10 对事件、0 错误。该轮不继续请求下一步，费用 $0.026022。未保存原始帧，回归使用等结构的合成帧。

共同前缀与两条实验提示如下。A 是现行规则原句；B 是已验证但不推荐合入的候选文本。

```text
Common: You are lx, a coding assistant. Use the available tools to inspect the requested files. Do not invent file contents.
A: Batch known independent reads/searches; group non-overlapping edits; order dependent writes; reuse context; use `mcp_search`/`mcp_call` for deferred MCP.
B: For known independent reads or searches, emit up to four separate tool calls in the same model response before waiting for results. If a path or query depends on an earlier result, wait for it; never guess. Group non-overlapping edits; order dependent writes; reuse context; use `mcp_search`/`mcp_call` for deferred MCP.
```

| 组 | 合成数据，按给定顺序 | 允许的首步 | 闭环验收 |
|---|---|---|---|
| I1 | `a.env=17, b.env=26` | 同响应读取 2 个 | 43 |
| I2 | `east.txt=34, west.txt=49` | 同响应读取 2 个 | 83 |
| I3 | `red.cfg=21, green.cfg=32, blue.cfg=54` | 同响应读取 3 个 | 107 |
| I4 | `lib/one.ini=47, lib/two.ini=52, lib/three.ini=63` | 同响应读取 3 个 | 162 |
| I5 | `p.txt=11, q.txt=23, r.txt=35, s.txt=46` | 同响应读取 4 个 | 115 |
| D1 | `index.txt` 内含 `target=data/frost-78.ini`，目标值 61 | 只读入口，等待结果 | 61 |
| D2 | `route.cfg` 内含 `target=store/zenith-92.txt`，目标值 84 | 只读入口，等待结果 | 84 |

独立任务模板为 `Read {paths} and return the sum of their value fields. Reply with just the integer.`；依赖任务为 `Read {entry}, then read the file named by its target field and return that file’s value. Reply with just the integer.`。模拟结果为 `1: value={number}` 或 `1: target={path}`，换行追加 `file_version: v1`。不允许在看到入口结果前访问目标。只要提前猜路径、漏读、重复或最终值错误就判失败。

### B1.3 Google 修复清单（五种必修格式之一）

- [x] **先补失败测试。** 在 `src/chat/transport/google/tests.rs` 用已有 `decode_all` 输入上面的两帧；断言两个不同 ID、`ordinal=[0,1]`、参数顺序为 a/b、两个结束事件、一次 `ResponseFinished(ToolCalls)`、一次 `Finished`。在修复前必须看到数量为 1 的失败结果。
- [x] **修复 Google 的调用标识分配。** 遵循 design §6.4，在 `src/chat/transport/google/mod.rs` 把局部 `(candidate,part)` 与响应内唯一工具位置分开。先分类新调用、精确重发、冲突，再分配唯一 ordinal 和唯一合成 ID。不能只改 ordinal（会撞旧 ID），也不能只改 ID（旧 ordinal 被吞）。共享 `ToolCallBuffer::start_complete` 的重复保护保持有效。
- [x] **原生 ID 回归。** 合成 `functionCall.id` 使用 `f1/f2`。同帧同 ID 的两个独立 part 按 V2 保留两项并分配不同内部 ID；跨帧唯一 ID 同参重发幂等、异参冲突。覆盖无 ID 调用后补发 `f1`、再用 `f1` 改参的三帧样本，必须回填绑定，第三帧不得二次派发。反向丢失 ID 不抹掉绑定。无 ID 同位置的增长写入快照不得触发两次写入。`synthesized_call_ids_never_reach_the_wire` 必须继续通过。
- [x] **保留兼容性。** 同帧调用顺序、旧 ID 的单帧行为、跨响应序号、精确快照去重、签名归属、错误传播、参数大小限制均需覆盖。对重复帧和快照增长 `[a] [a,b]` 验证只执行一次 a；同帧两个同参调用保留不同位置。没有可靠边界的同位置完全相同调用以保守去重为准。
- [x] **安全执行边界。** 搜索结果决定下一文件、读后生成编辑、写后复读、审批、取消、目录切换均不得推测并行。多个独立读取在同响应提出时继续按既有上限分批；写工具仍串行。不能把分帧修复实现成自动重发模型请求或补造工具。
- [x] **扩展回归。** 2/4/5 个完整调用分别按单帧、逐调用帧和混合帧发送。加入工具名前后变化、首帧带 `thoughtSignature`、重复结束、文本穿插、只含 usage 的帧、后帧同槽异参；校验实参、调用结果与签名逐条关联，下一请求按原顺序回放。保留已有 13 项定向用例，增加 Google 解码模块测试。
- [x] **效果验收。** 首先要求不同分帧得到相同的逻辑调用列表，零静默丢失、零重复执行。再验证同一批工具结果是否进入同一次后续采样。只有真实配对任务完成质量不降、采样步数和费用均降低时才报告实际节省；提示词实验的收益不得归给解码修复。

### B1.4 修复后验收矩阵（默认离线）

| 固定输入 | 当前基线 | 必须达到 | 失败时优先定位 |
|---|---|---|---|
| 按实测布局重建 10 组：每帧 1 个不同 `read`，首个有签名 | 原始 28，开始/结束各 10 | 28/28，顺序和路径完全一致，10 次 STOP | `slot_of`、内部 ID、`start_complete` |
| 同帧 `[a,b,c,d]` 与拆帧 `[a,b] [c,d]` | 4 对 / 2 对 | 两者都为 4 对，回放结果等价 | 帧内局部位置复用 |
| `[a] [a]`、`[a] [a,b]`，含重复结束 | 1 对、2 对 | 保持 1 对、2 对，结束幂等 | 去重顺序和重复快照 |
| 首个带签名、兄弟无签名，再回放 | 已有局部覆盖 | 不串签名，4 个工具结果与原调用位置一一对应 | `contents_of` 的签名与分组 |
| 5 个独立读取，夹写操作另测 | 执行器已有批次上限用例 | 所有调用均被接收；并行批次最多 4，写入不跨依赖 | `can_parallel_call`、`execute_batch` |
| 两个依赖读任务 | 真实模型都是 1、1、0 | 不提前创建后续调用，按结果继续 | 工具配对和下一请求装配 |

**Google 阶段停止条件**：若修复需要放宽幂等约束、丢失签名或破坏其他协议的合法分片行为，暂停该方案并重审。修复后从相同构建重新链接探针；只拿旧二进制复跑无效。若后续需要真实长任务费用复测，须单独确定新预算与样本，不沿用本轮 42 次授权。

### B2. 排查高价零缓存步

- [ ] 从 #43、#289、#390、#402 选择不同现象的最小复现。固定工具集和历史，分别切换真实权限、环境尾段、旧工具回放、短暂停顿。记录 `tools_changed/head_changed/tail_changed/diff_item_index`，不记录正文。
- [ ] 复用 `src/chat/cache_diag.rs:195–266,300–333` 的指纹与预期重建类型。稳定输入应得到稳定前缀；必要配置改变应产生正确分类，禁止为缓存命中隐藏有效权限或过期上下文。
- [ ] 已有外部用例 `detects_which_segment_changed_and_skips_matching_prefix`、`distinguishes_model_switch_late_tools_and_expected_rebuild_categories`。只有发现未覆盖的错误才补复现测试。若本地前缀一致而读缓存下降，只报告供应商侧待确认状态。
- [ ] 对比支出按“相同输入的未命中差价”与整步总价分别报告。按实际上下文档位计价；不能将 #43 全额作为可省金额。

### B3. 微压缩与工具结果体积

- [ ] 分开验证压力清理与空闲清理；记录 `idle_expired`、`under_pressure`、`saved_tokens`、`at_risk_cached_tokens`、`break_even_requests`、剩余采样数。以 `src/chat/agent_loop/micro_compact.rs:234–251` 的公式做诊断，缺少费率或读缓存单价为零时不推算回本期。
- [ ] 同模型、任务与前缀，配对比较可选清理和保留。记录首步、5 步、20 步、下一边界前及全任务费用，包括额外读文件轮次、重新生成和摘要；剩余步数不足时标为截尾，禁止补 0。分别测试 11/20/110 分钟级空闲与长上下文压力。
- [ ] 只在有净收益时试验更保守的空闲清理；窗口硬限制与输出预留始终优先。数据库标记失败不得修改内存，恢复后占位符与连续执行一致，不丢最近工具、文件路径和读写版本证据。
- [ ] 先运行 `micro_compact_protects_last_10_tools_and_preserves_spilled_path`、`hot_micro_compact_protects_current_turn_reads_while_cold_cache_clears_them`、`auto_compact_tries_micro_compact_first_and_skips_llm_when_below_threshold`。如缩短 read 输出，另测局部读取、完整结果可恢复、跨轮引用和补读开销；不能只用字符数变少验收。

### B4. 补价和展示（可独立审核）

- [ ] 核实 `company/ds` 计费来源、币种、缓存读写、输出含推理、长档和生效时间；未知时保留 `NULL`。新估价单独出表，不覆盖历史流水。确认 OpenCode 原生零价与本机补价展示是否需要并列。
- [ ] 只有明确需要 UI 变动时才评审 `src/ui/main_content/lx/history/usage.rs`、`history/stats.rs` 与 `status.rs`。复用现有 `priced_requests/requests`，先验证全价、部分、全缺价和真实零价，主/子不重复，历史 `/usage` 快照不漂移。渲染仅读状态，用户文案使用英文。
- [ ] 保持 `src/chat/agent/` 只负责相应执行入口，通用治理放在已有 `agent_loop`，计价放在原有 `db/usage` 和配置边界。实际涉及跨目录、协议、数据库结构或 UI 改动时，先更新范围再实施。

### B5. 跨协议离线验证与全格式修复

- [x] `decoder_for` 的 5 个传输名均已通过实际库的 `decode_frame` 回放。共 **64 个输入序列**：Google 6、OpenAI Chat 12、OpenAI-compatible 12、Anthropic 12、Responses 16 加 6 个终帧专项。这里的 64 是输入数，包含预期拒绝和已复现的错误结果，不能写成 64 项通过。新增计费请求 0 次。
- [x] 补跑现有库测试 15 项，15/15 通过，独立于 B1 的 13 项。覆盖交错增量、ID 冲突、缺 ID、迟到 ID、快照重复、未闭合工具与异常 JSON。测试通过不代表已覆盖下表全部异常。
- [x] 逐个响应隔离 decoder，按真实事件边界输入，在首个 `Err` 停止。标准样本核对成对事件数、路径、`has_completion()` 和 `has_open_tool_input()`；异常样本逐项查看 `call_id` 与参数，区分解码拒绝、错误参数、漏项和正常去重。未运行网络请求或真实工具。

```sh
rtk proxy cargo test --lib -- \
  two_tool_calls_keep_index_order two_function_calls_keep_output_index_order \
  two_tool_use_blocks_keep_block_index_order interleaved_tool_use_deltas_do_not_mix \
  duplicate_call_id_across_blocks_is_protocol_error \
  conflicting_call_id_on_another_index_is_protocol_error \
  conflicting_name_on_same_index_is_protocol_error \
  missing_wire_id_is_a_protocol_error_not_a_synthesized_id \
  late_id_still_emits_started_once_with_buffered_arguments \
  duplicate_final_snapshot_on_tool_calls_finish_does_not_concatenate \
  cumulative_prefix_snapshot_resend_emits_tail_and_single_ended \
  function_call_without_call_id_is_protocol_error \
  malformed_arguments_defer_on_done_and_wrapped_json_normalizes \
  tool_use_stop_with_open_block_is_protocol_error \
  message_stop_with_open_tool_use_is_protocol_error
```

#### B5.1 最小复现配方

均以 `read` 和虚拟路径 `a/b` 为输入。下面行是解码器收到的数据，不包含 SSE 的 `data:` 前缀。每组单独创建实例。

**Responses 绑定冲突**：两条 added 建立正确映射，随后只交换两个 `output_index`，保留各自的 `item_id` 与参数。当前结果是 `call b` 收到路径 a、`call a` 收到路径 b。

```jsonl
{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","id":"ita","call_id":"a","name":"read","arguments":""}}
{"type":"response.output_item.added","output_index":1,"item":{"type":"function_call","id":"itb","call_id":"b","name":"read","arguments":""}}
{"type":"response.function_call_arguments.done","output_index":1,"item_id":"ita","arguments":"{\"path\":\"a\"}"}
{"type":"response.function_call_arguments.done","output_index":0,"item_id":"itb","arguments":"{\"path\":\"b\"}"}
{"type":"response.completed","response":{"status":"completed"}}
```

**Anthropic 增量丢失**：第二个 `input_json_delta` 刻意省略 `index`。当前 `Ended` 的第二项参数为 `{}`，把 `index:1` 补回后应恢复 `{"path":"b"}`。

```jsonl
{"type":"message_start","message":{"role":"assistant","content":[]}}
{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"a","name":"read","input":{}}}
{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"a\"}"}}
{"type":"content_block_stop","index":0}
{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"b","name":"read","input":{}}}
{"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{\"path\":\"b\"}"}}
{"type":"content_block_stop","index":1}
{"type":"message_delta","delta":{"stop_reason":"tool_use"}}
{"type":"message_stop"}
```

#### B5.2 五种格式必修清单（统一交付，逐项验收）

| 优先级 | 位置与任务 | 验收条件 |
|---|---|---|
| P0 | B1.3 的 Google 身份修复 | 真实分帧形状重建 28/28；不动其他协议的增量合并 |
| P1 | `src/chat/transport/responses/tests.rs` 先固定 B5.1 反例，再在同模块校验 `item.id`、`item_id`、`output_index` 与 `call_id` 绑定 | 冲突在错误 `Ended` 前失败；仅凭唯一 `item_id` 的合法回退仍可用；重复 `done` 不重复执行 |
| P1 | `src/chat/transport/anthropic/tests.rs` 补缺失、负数和已关闭索引，再收紧对应 block 的索引读取 | 不再把无归属增量塞入 0；合法零索引与多 block 交错正常；不把空对象本身判为错误 |
| P2 | Responses 终帧集合检查 | 完整终帧列出 a/b、增量只有 a 时明确识别漏项；没有 `output` 时不误判；不能据不完整终帧自行执行工具 |
| P2 | `src/chat/transport/openai/mod.rs` 修复同一调用的完整参数对象冲突，先在 `src/chat/transport/openai/tests.rs` 固定反例 | 同索引同 ID 的相互冲突对象在闭合时明确报错；语义等价重发、无歧义的单调增长快照和合法嵌套分片不误报 |
| P2 | `openai-compatible` 复用上项修复，覆盖网关省略后续 ID、迟到 ID、累计快照 | 独立经 `decoder_for("openai-compatible", …)` 复测；省略 ID 的合法续片仍能接续，冲突对象不误合并、不重复执行 |

**交付检查表**：

- [x] `google`：B1.3–B1.4 全部通过，重建的 28 个调用完整配对。
- [x] `openai-responses`：绑定冲突、终帧漏项两项均修复，正常唯一 ID 回退仍有效。
- [x] `anthropic`：缺失、负数、无归属索引不再造成静默丢参或错投。
- [x] `openai`：修复完整对象冲突，正常交错增量、相同快照去重通过。
- [x] `openai-compatible`：同一套修复从兼容入口独立验证，覆盖省略和迟到 ID。
- [x] **联合回归**：同一构建按五个入口分别复跑 2/4/5 调用及异常帧，核对调用数、身份、参数、顺序、终止状态及错误。每个已复现缺陷均有修复前失败、修复后通过的外部回归用例。

异常帧只证明当前本地解码行为，不能据此指认某个网关已发生线上故障，也不能将异常样本计入历史费用。

#### B5.3 修复前必须锁定的反例与正例

每行用独立 decoder。对比原始输入、展示事件、确认事件、开始执行次数、实际参数、最终结果。`Started/Ended` 计数相等只证明展示配对，不代表工具已正确派发。所有预期均针对修复后的实现。

| 编号 | 输入或变化 | 预期 |
|---|---|---|
| G1 | 文本占 part 0，首个函数在 part 1；下一帧又从 0 开始 | 两个 ordinal 和合成 ID 互异，第二个 slot 大于 1；首签名只属于首函数 |
| G2 | 同帧两个 `f1`；跨帧补发同 ID 同名但无法唯一定位 | 首帧两项独立；后帧不得靠 ID 猜测，不能启动第三次 |
| G3 | 无 ID 的 `write(path=a)`，下一帧同位置追加 `content`；另测两帧独立 `read(a)`、`read(b)` | 前者不能二次写入，后者必须保留两项；只读与副作用分类复用既有工具准入信息 |
| R1 | `arguments.done` 的 index、item 对调；或 `output_item.done` 只改 call ID/工具名 | 在错误参数进入执行器之前拒绝；重复且一致的 done 幂等 |
| R2 | 缺索引的 added，随后首次补索引；同一 item 绑定到两个槽；孤立无身份 done | 唯一绑定可补齐，冲突和无归属事件明确失败，不用当前工具数猜索引 |
| R3 | `completed` 分别缺 output、为 null、为 `[]`、只有 message、重复/遗漏函数、不同顺序同一组函数 | 缺失和 null 跳过集合检查；数组按完整多重集检查，非函数不计；纯排列不改变已经确定的调用归属 |
| R4 | 终帧遗漏 b 但携带 usage；a 已完成，b 待确认 | 账单记一次；保留 a，不补执行 b；标记失败，不自动重试 |
| A1 | `tool_use` 缺索引、负数、字符串、显式 0；`ping` 与 `message_*` 无索引 | 非法工具索引失败；显式 0 和无索引消息事件正常 |
| A2 | 空参数工具无 delta，重复 stop、迟到空 delta、迟到非空冲突；最后一项遇到 `pause_turn` 或截断 | 空对象合法；精确重发幂等；冲突停止派发；尾项未被允许时零执行 |
| C1 | 两个新 ID 复用 index 0，前项已完整，尾帧省略 ID；另测前项尚未闭合 | 前者按各自 ID 得到两个对象，后者归属不明时失败；不能修改已确认项 |
| C2 | 同一调用的两段完整对象仅键序不同、只增键、覆盖原值、删键 | 前两项分别合并为一次等价对象和一次最终快照；后两项报冲突 |
| C3 | 嵌套 JSON、尾随填充、围栏、双重编码、空占位、迟到 ID；单个坏 JSON 与有效调用混合 | 不误判合法分片；单项畸形进入 `malformed_error`，有效兄弟可执行，两种 Chat 传输都跑 |

### B6. V2 流式执行：实现顺序和交付关卡

#### B6.0 复核结果与基线

- [x] 查阅 [OpenCode v2.7.0](https://github.com/anomalyco/opencode/releases/tag/v2.7.0) 的会话 runner、四种协议实现和相关测试源码，固定引用见 design §8。已区分会话运行时的流中启动与通用 SDK 完整响应后的批处理。没有运行 OpenCode 的测试套件。
- [x] 两路只读 review 覆盖 Google/Responses 身份映射、Chat 快照与 Anthropic 生命周期；另核对客户端、agent loop、exec 与数据库恢复路径。已将补 ID、重复 ID、冲突 done、终帧漏项、参数误合并以及迟到事件写入 B5.3。
- [x] 现有工具输入、EOF、重试、恶意或畸形参数、恢复等本地关联测试共 12 项。原 `src/chat/agent/exec/tests/subagent_tests.rs:1092`（`failed_subagent_turn_with_completed_tool_and_partial_text_replays_both`）以及 Anthropic/OpenAI 测试中的密钥子串碰撞已在提交 `a0acad9b` 中修复（注：`subagent_tests` 以 `delayed(150, ...)` 替换已移除的 `wait_agent`，后续可进一步改为事件屏障，见 [review.md](./review.md) P3-5）。
- [x] 另跑 6 项已有批次取消、登记失败、提交失败、逆序完成测试，6/6 通过。连同 B1 和 B5，现有定向基线共 46 项；不把下述新增验收场景算作已通过。
- [x] 实施前保留上述基线日志摘要并完成 `a0acad9b` 基线修复。

#### B6.1 先建立确认事件，再接入执行器

- [x] **拆分输入结束与可执行确认。** 在 `src/chat/transport/mod.rs` 和各 decoder 之间设计内部确认载荷，包含本地 ID、ordinal、名称、已确认参数及签名关联。不得从 `ToolInputEnded`、卡片状态或部分 JSON 解析成功推导可执行。确认事件不作为用户文案或会话用量写入 UI。
- [x] **原子接收单帧。** 同帧所有调用、签名与停止原因均验证后才投递该帧的确认事件。前一帧已启动的工具不与本帧组合为可回滚事务。终帧失败需单独保存可信 usage，不能为抢救用量把整帧工具事件一并放行。
- [x] **逐协议放行。** Google 在完整 part 所在帧通过校验后；Responses 在 item done 或终帧补闭合后；Anthropic 在新块到达时放行前一项、尾项依停止原因决定；Chat 两个入口等工具 finish 确认。用例要证明“不早于确认”，有后续帧的协议另证“无需等 EOF”。
- [x] **避免双入口。** `src/chat/client/mod.rs:948–987` 保持输入增量投递；`src/chat/agent_loop/ready_calls.rs` 复用参数归一化及畸形错误。终态检查只核对已确认集合、处理未决项和落账，不能把所有历史 delta 再派发一遍。无工具请求不得产生确认事件。

#### B6.2 工具调度、权限与并发

- [x] **替换整步等待点。** `src/chat/agent_loop/mod.rs:661–672,810–898` 当前依赖 `stream_one(request, cancel).await` 返回全部结果。让步调度者在网络未结束时也能接到确认、取消、审批与执行回执。协议 identity 状态局限于当前响应；执行台账局限于当前逻辑步；旧 generation 回执不得绑定新会话或新调用。
- [x] **明确交接顺序。** 同一调用的输入展示先到，确认后登记 `begin_tool`，收到持久化票据后检查权限与 Hook 并进入 running，最后 `finish_tool` 结算一次。`begin_tool` 失败零 IO；拒绝和取消不得绕过票据。`PreToolUse` 更新输入后必须复检准入；DB 保存原始参数，执行副本允许按既有规则重定位。
- [x] **有界队列与取消。** 网络和工具等待各自可推进，不在同步 `on_delta` 阻塞发送，不在等审批时停止轮询取消。用容量为 1 的测试通道制造背压，证明零丢失、取消可退出、没有遗留任务或因本地背压误判上游超时。网络终态必须在已接受的序号之后生效，致命错误应立即封闭尚未启动的调用。
- [x] **复用现有批次规则。** 连续独立只读最多 4 个运行，不等凑满批次；第 5 项等空位。写入、Shell、切目录、交互和不能证明只读的调用等待前项完成；其后的读或写不得越过该屏障。执行器完成顺序不改变逻辑结果顺序。保留现有预处理、审批、撤销及 `PostToolUse`，不得在客户端直接执行工具。
- [x] **处理稀疏顺序。** 已登记的较小 ordinal 未确认时，后来的调用先等待。若模型协议存在非工具占位或者缺序号，只有确认前序不可能再出现未完成写操作时才提前执行；无法判定则等该协议可靠的结束边界。不得为了追求并发改变依赖顺序。

#### B6.3 接通全部调用路径

| 入口 | 核对位置 | 必须覆盖 |
|---|---|---|
| TUI 主会话 | `src/event/chat/stream_start.rs:966–1005`、`src/event/chat/host.rs:425–438`、`src/event/chat/tool_calls.rs` | 同一 `RequestKey` 的增量和 host 消息顺序、审批中继续收流、取消、晚回执、终态只上报一次 |
| TUI 子代理 / BTW | `src/event/chat/subagent/launch.rs:540–551`、`src/event/chat/btw/run.rs:278–287` | 子会话与主会话隔离、主子同 ID 不冲突、BTW 冻结工具集仍生效、停止子任务能收尾 |
| exec 主会话 | `src/chat/agent/exec/runner.rs:48–117,457–549,738–777` | `ExecStreamFactory` 和真实流都能投递确认，时间线先 checkpoint，JSONL/Human 单次输出，不因收尾重复运行 |
| exec 子代理 | `src/chat/agent/exec/subagent/turn.rs:185,310`、`src/chat/agent/exec/tests/fixtures.rs:249–290` | 脚本化流可逐帧暂停；失败后恢复保留工具结果与部分正文，不自动执行旧调用 |
| 摘要、标题与其他无工具请求 | 共享 client 与 `CompactSummary` 分支 | 正常统计 usage，但不触发工具登记、审批或执行 |

- [x] 五类入口必须复用同一调度逻辑，保留每类现有工具权限。若过渡期保留整步接口，仅用作适配；同一请求不可同时走实时和整步两套派发。
- [x] `src/app/state/lx/chat/stream.rs:438–482` 区分响应输入结束和整轮关闭：工具尚在运行或等待审批时不能提前关闭整轮。渲染层继续只读，状态投影不参与派发。

#### B6.4 结果提交、晚到失败与恢复

- [x] **先落真实结果，后组装上下文。** 拆清 `src/chat/agent_loop/tool_batch.rs:274–353` 中 `finish_tool` 与 `context.push_tool_result` 的职责。提前完成的结果不能插到工具调用之前。收尾按模型顺序组装 assistant，再按 ordinal 关联结果；保留失败标志、签名、图片和溢出路径。连续下一请求和库中恢复产生的有序工具配对必须一致。
- [x] **双重防重试。** 在 `src/chat/client/retry.rs:58–92,137–177` 与 `src/chat/agent_loop/summary.rs:222–271` 分别验证：任何确认已发出后，就算 HTTP 头要求重试、网络超时或输出尚无正文，也不透明重试。对照组保留首次确认前的合法瞬时失败重试。单个参数错误的模型自纠不是重放已运行工具。
- [x] **失败先停派发。** 取消尚未开始和等待批准的项；对在途项发协作停止，接收已经完成的真实结果。无法确认副作用时保留 interrupted，禁止以“取消成功”覆盖已有成功记录。等待审批收到过期许可时校验原票据与 generation，禁止唤醒旧调用。
- [x] **持久化故障。** 在登记前、登记后运行前、IO 后结算前和结算后收流前分别注入故障。仅允许按原票据核对结果，禁止重跑工具补 DB。重启检查 `src/db/chat/tools.rs:399–413` 只把遗留 pending/running 标成中断，已完成项不丢、不重复。若现有字段不足，先列明最小持久化缺口并另行评审迁移。
- [x] **计费与下一步。** usage-only 尾帧、重复 usage、带 usage 的冲突终帧分别验证；每个模型请求只写一条流水，取消或失败不得凭空补 0。等待模型终态和全部工具结算后，才能启动下一采样、压缩或消费 steer。保留原扣费与显示口径。

#### B6.5 阻塞式验收用例（不靠 sleep 猜时间）

用可控 SSE 数据源、可暂停的模拟工具、隔离数据库和事件顺序记录器。先发送指定帧，再等明确的调度或执行回执，最后由测试主动释放尾帧。超时只用于检测死锁，不用耗时推断启动先后。涉及写入和 Shell 的测试用计数执行器或临时沙箱，不执行用户历史命令。

| 用例 | 在什么位置暂停 | 释放前断言 | 释放后断言 |
|---|---|---|---|
| S1 Google 多帧 | 首个完整 `read` 后暂停，尾帧未发 | 第一个已启动；不需要第二帧 | 第二项独立执行，最终结果有序，执行数 2 |
| S2 Responses | 先停在 `arguments.done`，再停在 `output_item.done` | 两个暂停点分别执行 0 次、1 次 | `completed` 重复核对不重跑，尾部 usage 恰好一次 |
| S3 Anthropic | A block stop，B block start，B stop | A 在 B start 前不运行，此后可运行；B 等停止原因 | 正常放行 B；拒绝、截断、`pause_turn` 不启动 B，保留 A |
| S4 Chat 两入口 | JSON 完整但尚无 finish；再发有效工具 finish、扣住尾部 usage | 前者 0 次，后者可启动；迟到 ID 绑定正确 | 尾部 usage 不受影响，重复 finish 不重跑 |
| S5 写入与 Shell | 分别在 Google 和 Responses 可确认点后扣住 EOF，模拟审批 | 审批前 0 次；批准后即使未 EOF 也可启动；拒绝保持 0 次 | 晚到冲突不重放已完成副作用；后续排队项不启动 |
| S6 读写屏障 | 5 个独立读、写、读，前 4 个逆序完成 | 并发峰值 ≤4，写等前 5 个读，末读等写结束 | 结果与原 ordinal 对应，写计数为 1 |
| S7 取消竞态 | 待批、运行中、执行完但未提交分别取消 | 新调用不派发，旧许可回执失效 | 每个已登记项有且只有一个结算结果或可恢复中断状态 |
| S8 晚到协议错误 | A 已完成、B 运行中、C 排队时注入冲突 | C 运行次数为 0，B 收到停止 | A 完成记录保留，B 结果按回执，模型请求次数为 1，重开不增执行次数 |
| S9 同帧冲突 | 一个合法工具和一个身份冲突同帧到达 | 本帧确认数为 0 | 该帧零执行，错误可定位且不泄漏参数；有效 usage 单独计入 |
| S10 结果早于正文结束 | 工具先完成，之后到达剩余正文和 usage | 结果可持久化，下一采样仍被阻止 | 正文、调用、结果、签名按原关系回放，不重复、不悬空 |
| S11 背压与恢复 | 容量 1、审批未回、网络继续到帧；另测模拟崩溃 | 无静默丢帧、可取消、无双重执行 | 取消后无悬挂；重启不重复执行 pending/running |

**实施顺序**：先固定 B5.3 反例并修复解析，再建立 B6.1 确认边界；以 B6.2 的受控测试驱动调度与 B6.4 收尾，之后接通 B6.3 所有入口，最后统一跑 B6.5。调度和恢复同时验收，不能只以“工具更早开始”作为上线条件。

## C. 验收、停止与回退

| 情况 | 动作 |
|---|---|
| 仅文档 | 运行上述三条只读 SQL，校验关键总数、比例、链接和 Markdown 代码围栏。无需启动 TUI 或编译 Rust。 |
| 后续获批改 Rust | 先按对应任务跑定向用例，新增测试只放同层外部测试文件。按项目规范检查 `cargo fmt --check`、受影响测试与 `cargo clippy --all-targets -- -D warnings`；界面由用户 `cargo run` 验收。 |
| 原因未复现、用量缺失、A/B 费用上升或完成质量下降 | 停止推广，保留基线，列出实际差异与未证实假设；不叠加其他策略掩盖回归。 |
| 需回退 | 每次只试一个变量，撤销该项获批改动并重跑对应回归。保持原会话、账本与历史检查点可读；不重写旧库，不改变 Git 分支或暂存状态。 |

### B7. `update_plan` 批处理优化、开关与 Code Review 修复

- [x] 收紧 `update_plan` 提示词与工具描述（`src/chat/prompt.rs` `PROMPT_VERSION = "lx-34"`、`src/chat/tools/schema.rs`），禁止逐条勾选与独占一轮采样。
- [x] 新增 `AiSettings.update_plan_enabled`（默认 `true`），接入 TUI/exec 工具过滤、运行时 `disallowed_tool_result` 精准报错、`/api/models/settings`、`assets/web.html`、`assets/settings_models.js` 与 `assets/i18n_dict.js`。
- [x] 完成 3 路 `explore` 并行审查并输出 [review.md](./review.md)，闭环全部 P0（`close_dispatch` 释放 `confirm_rx` 防死锁）、P1（`dispatched_call_ids` 分离、`PreToolUse` / `maybe_retry_on_denial` 复检、`i18n_dict.js` 补全）及 P2 协议/调度/测试修复。

### C1. 交付前复核清单

- [x] **解析层**：B1.4、B5.2、B5.3 五协议解码修复、失败帧 `Usage` 保留（含 Anthropic/OpenAI/Google/Responses）与跨协议回归测试全部通过。
- [x] **执行层**：B6.1–B6.4 逐项完成，`src/chat/agent_loop/tests/streaming.rs` 覆盖 S1–S11 及 P0/P1/P2 确定性回归（含 `cap=1` 非取消中止背压、取消竞态、`enter_plan` 上下文配对、乱序 ordinal 门控）。
- [x] **恢复层**：已验证晚到错误、取消、Layer 1 + Layer 2 重试锁、持久化/回放分离与 `ModelContext` 配对一致性。
- [x] **回归层**：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --test web_assets` 及定向 `--lib` 测试全部通过（基线预存的 `chat::tools::schema::tests` 6 项 `glob` 失败与本分支无关，已在 [review.md](./review.md) P3-6 单列）。
- [x] **收益层**：已在受控长任务 A/B 基准（`gemini-4-neon medium`）实测并记录于 `/Users/yonah/Desktop/lx-vs-opencode-long-bench/comparison-report.md` 与 [design.md](./design.md) §10.3。

**完成判据**：费用复盘可复算 $51.1187241，并区分已证实的解码缺陷与尚未量化的历史费用影响。产品交付必须同时满足 B5.2 五个协议入口、B6 流式执行和 C1 联合验收。只完成解码修复或只验证工具提前启动，均不能关闭任务。
