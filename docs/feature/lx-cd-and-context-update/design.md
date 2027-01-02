# `/cd` 目录分组与 Context update 卡片设计

> 2027-01-02 · 第三版（已实施并完成 Review 修复，待用户实机 `cargo run` 验收及合并）  
> 配套：[task.md](./task.md) · [review.md](./review.md) · 行号为调研时的定位提示，实施时以符号为准。

## 1. 用户会看到什么

统一名称：**Context update**（上下文更新卡），标题统一为 `◆ Context update · <Directory|Model|Reasoning>`。折叠态固定 2 行展示标题与单行摘要，点击卡片任意文字行即可展开查看传给模型的 `prompt inject:` 正文（纯渲染层剥离外层协议 XML 标签）。一次变化只出现一张卡。

| 动作 | 立即反馈 | 何时出现卡片 | 模型从哪里得到变化 |
| --- | --- | --- | --- |
| 空消息列表打开 `/cd` | 可浏览、搜索、移动高亮 | 无卡；确认时只弹 Toast，禁止切换 | 无 |
| 有消息后，用户从 `/repo` 切到 `/repo/api` | 成功后路径与 `@` 根同步更新 | 成功回执处立即显示 `Context update · Directory` | 保存本次目录提示，按原轮间顺序进入后续请求 |
| Agent 调用 `change_directory` | 同轮执行根与沙箱更新 | 成功且实际移动时，工具原位变成 `Context update · Directory` | 本次工具结果 |
| 写入前自动切目录 | 自动切换成功后继续父工具 | 原合成步骤就地更新，最终正文以父工具实际反馈为准 | 父写工具反馈中的目录说明 |
| 用户选择新模型或思考等级 | 更新选择或显示流中待生效项 | **仅在用户再次发送提示词，且以新配置提交独立轮次后**，紧跟这条用户消息（`· Model` 或 `· Reasoning`） | 本轮真实 user 内容之后的一条合成更新 |
| 空闲、轮末、自动续跑、压缩、恢复会话、网络重试 | 遵照各自现有状态 | 都不会触发新的模型切换卡 | 不生成新的切换提示 |

### 1.1 已确认的决策

| 编号 | 结论 | 反例或边界 |
| --- | --- | --- |
| D1 | `Project`、`Worktrees`、`External` 三组；来源是行尾标记 | 同一路径只显示一次。最近一次成功切入来自 Agent 则标 `Agent`；用户实际切回后去掉 |
| D2 | 主动列出可用的同仓其他工作树根，包含未访问项 | 普通项目子目录和外部目录只列会话已有路径，不扫描整个磁盘 |
| D3 | 固定项目参照：会话启动目录所在 checkout，非 Git 用启动目录 | 从 A 临时切到外部 B，仍列 A 的工作树；正式 `/move` 后重算 |
| D4 | Agent 显式与写前自动切换，成功后原位替换 | 运行中、拒绝、取消、失败、未移动仍按工具状态展示；不追加第二张卡 |
| D5 | 消息列表为空时禁止执行 `/cd`，允许浏览 | 推翻“欢迎页可先切起点”的旧假设；菜单、别名、输入新路径、鼠标均不得绕过 |
| D6 | 只注入最终净变化；首条用户提示词建立基线 | A/Low -> B/Max -> A/Low：零卡。A/Low -> B/Max -> B/High：一张卡，两行差异 |
| D7 | 方案 A：等用户再次发提示词并以新配置开始独立轮次 | 旧模型收到同轮 Steer 时不注入；仅改状态栏、队列入队、自动任务或结束流都不算用户再次发送 |

下文的样式、兼容方案、存储和接口是**待审核的实现建议**。D7 专指模型与思考等级；不会把 D4 的工具结果拖到下一轮。文中“发送”指**独立用户轮成功提交**，不指按键、入队、发起 HTTP 请求或收到首个 token。“注入”指加入模型输入；卡展示已构造的更新，不证明远端已经接收。

### 1.2 范围

- 主入口：lx 本地 Native / Hybrid 主会话，包括经共享 Daemon 提交的同类请求。保留 `AiWeb`、Automation、Shell 的入口限制；不改网页驱动、远程目录协议或外部 Agent 自身命令。
- 用户 `/cd` 改会话执行路径及 `@` 引用根；Agent 仅改执行路径和相应沙箱。两者都不重绑工作区、不创建或删除 worktree、不执行分支切换。`/move` 继续使用 `Session moved`，在迁移事务里同步项目参照。
- `Context update` 只覆盖目录、模型、思考等级。现有 Preview / Subagent / External 的 `Context injected` 及 `Code review` 有事件去重、显隐和特殊交互，本次只复用其绘制能力。权限、压缩、撤销卡仍各自表达原事件。
- `lx exec` 有独立的“恢复会话并提交用户提示词”入口。共用同一会话历史时须遵守新记录的读写契约；内部任务、子 Agent、自动汇报不冒充用户发言。无头入口不新增 TUI。

## 2. 现状和改动依据

主 checkout 的 Codegraph 与 Codebase Memory 联合检索，三路只读 explore 分别核对候选、目录和模型。主索引使用 `Users-yonah-projects-agent-lx-tui`，不依赖同路径旧索引的缺失结果。

| 位置（仓库相对路径） | 已有行为 | 设计约束 |
| --- | --- | --- |
| `src/app/update/chat/slash_cd.rs:35-50,114-244` | workspace cwd 优先，使用会话当前路径与去重历史；无匹配 Enter 回退手输 | 在构建处增加快照，在提交前拦截空列表；不能只改渲染 |
| `src/app/state/lx/cwd_switch.rs:248-282`、`src/app/state/lx/slash/cd.rs:10-140` | `visited_history_newest_first()` 产出路径，丢掉 `source`；`is_project` 还承担首项排序 | 拆开启动锚点、分组、当前态、来源，不能把所有 Project 路径都置顶 |
| `src/app/state.rs:850-906`、`src/git/mod.rs:12-115` | 存储键、workspace cwd、active cwd、引用根语义不同；Git 有 `query_worktrees` / `checkout` | 不拿共享 `repo_key` 当启动 checkout，不用 `.worktrees/` 字符串猜测 |
| `src/ui/main_content/lx/slash.rs:914-948,1049-1059`、`slash_cd.rs:50-85`（同目录） | 当前项标记、占位不可点击、路径中间省略 | 选择、高亮、滚动、鼠标必须指向同一候选 |
| `src/event/chat/cwd_switch.rs:430-439,519-752`、`src/db/cwd_switch.rs:166-247` | Tool 记录空提示；手动实际移动生成提示；仅对齐 `@` 也可能写空提示；零消息能改 cwd | 增加空列表执行守卫；空提示不冒充注入 |
| `src/chat/agent/cwd_switch.rs:8-50`、`src/chat/tools/output.rs:122-135,1221-1237` | 用户切换有沙箱说明；显式工具输出与结构化结果分开 | 使用真正的模型反馈片段，不在 UI 重建沙箱规则 |
| `src/chat/agent_loop/cwd_switch.rs:128-392,575-598`、`src/chat/agent_loop/tool_batch.rs:303-316` | `auto-cd:` 合成步骤与父写工具分离；目录说明附加到父工具输出 | 共享同一个说明字符串，避免错误展示合成工具的普通成功文案 |
| `src/ui/main_content/lx/history/timeline.rs:109-117,176-201,258-358` | Tool 系统记录被跳过；连续手动切换可合并；用户消息附近已有状态注入事件 | Tool 继续跳过外层记录；模型卡放在真实用户消息后；旧事件顺序不能整体挪动 |
| `src/app/update/chat/slash_model.rs:24-161`、`src/db/service/chat.rs:935-1013` | 选择时生成预览记录、立即入时间线，服务层再刷新指令来源和落库 | 选模型仅保存偏好；提示词只能在用户提交时生成一次 |
| `src/db/chat/mod.rs:433-589`、`src/db/chat/model_switch.rs:95-183` | 开轮同事务写 user=N、assistant=N+1；独立切换写入用 session 当前选择作旧值 | 不能在开轮之后再独立写；选择已经更新，不能拿它作上轮基线 |
| `src/chat/context/mod.rs:486-685`、`src/chat/context/switches.rs:73-170` | 更新默认在对应 user 之前；剩余更新在 draft 前冲刷 | 新模型更新必须有独立的“用户后”插槽，当轮和历史共用 |
| `src/event/daemon.rs:335-401`、`src/daemon/coordinator/engine.rs:664-687` | 客户端转发请求，执行端再次走发送流程 | 只有执行端生成记录；必须传递发送来源 |
| `src/app/update/chat/daemon/projection.rs:206-235` | 通过 `asst_seq.saturating_sub(1)` 推导用户序号 | 不在两条消息之间挤占独立序号，避免跨端错序 |

### 2.1 冲突复审：按哪条规则实施

以下是原稿或现行行为与本方案的差异。D1–D7 为已确认的产品边界；表内修订是落实这些边界的技术方案。旧规范在实施获批后同步修改，不能把尚未上线的行为写成已实现。

| 优先级 | 原稿 / 现行行为 | 修订后 | 失败信号 |
| --- | --- | --- | --- |
| P0 | D3 要固定项目，面板却优先取当前窗格 cwd；同仓共用存储键 | §3.2.1 单独保留会话的项目起点；`/move` 用 `new_cwd` 而非 `repo_key` | 从另一个 checkout 恢复后 Project 与 Worktrees 对调 |
| P0 | 事务内需要冻结身份和指令来源，现有 `start_stream` 却在提交后再次解析模型与 cwd | §5.3.1 发送前准备一份快照，权威提交端和流启动共用 | 卡写 B，实际请求却用 C 或另一目录的指令 |
| P0 | 模型记录在助手物理序号之后；裁剪、撤销、旧 `rfind` 按物理位置找最近记录 | §5.4.1 先分离宿主记录；时间线、回放、边界查询分别按契约取值 | 用户下方一张，下一轮前又出现一次，或只撤掉卡 |
| P0 | `auto-cd:` 步骤先结束，父写工具输出后形成；只复制预期 note 无法证明最终反馈含它 | §4.3 区分已切换、反馈已保存；无可靠正文不显示虚构 Prompt | 取消后展开看到从未进入工具反馈的提示 |
| P1 | `is_current` 等于执行根，不等于 `@` 根；“只改执行路径”与实际用户命令矛盾 | §3.3 明确双根、只对齐与来源的关系 | 点当前项无法恢复 `@`，或出现空卡 |
| P1 | 模糊筛选、启动项置顶、精确命中和延迟发现都可能改动 Enter 目标 | §3.1.1 明确比较顺序、稳定选择和手敲兜底 | 新结果到达后回车切到另一条路径 |
| P1 | `SystemCard` 现有构造器要么预览正文、要么整卡开合，不等于仅点击 `Prompt` | §4.1.1 共用树布局，单独计算标签文本命中 | 一行提示不能展开，或点击路径也会切换 |
| P1 | 按入口猜真人消息，排队和合成轮都可能误判；缺字段默认普通请求也不安全 | §5.2、§5.5 明确来源传递、协议和重连行为 | 结束流、后台回报或恢复后提前消费变更 |
| P2 | 原示例标题为 `Directories`，而 `LX_CD_PANEL_TITLE` 为 `/cd`；现行规范仍要求旧卡名称、合并与预览 | 样例使用真实标题；§6 列出规范变更点和旧记录例外 | 实现、规范、截图和测试四种口径 |

## 3. `/cd` 面板

### 3.1 布局与操作

沿用无边框二级面板，与 `/model` 面板对齐使用 `GroupedPanelModel`：**`Project`、`Worktrees`、`External` 作为独立禁用分组头**（`style::panel_section_header()`、`disabled: true`、`pin_first_header: true`），空组自动隐藏，键盘与鼠标导航自动跳过分组头。`❯` 表示正在使用的目录，键盘高亮沿用原选中样式，两者可以不同行。

示例：启动于 `~/code/lx`，当前在 `~/code/lx-fix/src`，最后由 Agent 切入。假设高亮仍在第一项。

```text
──/cd────────────────────────────────────────────────────────────
Project
  ~/code/lx                                                Start
  ~/code/lx/docs
Worktrees
  ~/code/lx-fix                                        fix/login
❯ ~/code/lx-fix/src                                        Agent
  ~/code/lx/.worktrees/docs                                 docs
External
  ~/notes                                                  Agent
  ~/sandbox
[select ↑↓] [switch ↵] [close esc]
> /cd ▏
```

- `Start` 只标启动位置；它与 `Agent` 可共存。普通用户切入无需重复显示 `User`。分支名是可选次要信息，仅在有空间时展示，来源优先。展示 `~`，提交始终用候选原始完整路径。
- 示例只展示内容与列关系，实际保留现有面板标题、footer 及快捷键资源。颜色走现有 `style` 语义；不靠颜色单独区分来源，不加动画。
- 宽度不足时依次隐藏分支、缩短 `Start`、去掉 `Start` 保留 `Agent`、路径中间省略保留尾段、`Agent` 最后退为 `A`。先为滚动条、当前态和可辨识的末段留列；极窄时不得溢出或切半个宽字符。空组自然消失。
- 无查询：启动目录固定第一，随后各组内按最近到访倒序，未访问的树根按显示路径稳定排序。启动目录在仓库子目录时，启动项仍是原路径，不强制改成仓库顶层。已在 linked checkout 启动时，主 checkout 是 `Worktrees` 候选。
- 有查询：沿用 `fuzzy_score` 对原路径与缩写取较高分；**列表顺序与默认选中分开**。仍按组，组内启动项优先，再按分数、最近访问与原序。完整路径精确命中决定默认选中，不改变分组顺序。分支和标签不参与路径匹配，避免劫持手输新路径。
- 保留 `/cd`、`/dir`、`/cwd`、无匹配 Enter 手动提交、无匹配 Tab 无动作、Esc 关闭并保留草稿。占位文字建议 `No match · press Enter to use the typed path`。当前项和选中项按路径分别恢复，不保留旧数组下标。

### 3.1.1 选择优先级与异步回执

面板同时有三个不同的值：`current` 表示实际 cwd，`selected` 表示本次 Enter 目标，`query` 是输入框保留的原始参数。移动高亮不改变 cwd；从 `selected` 取 `path`，禁止按屏幕文本反推。空查询默认选 `Start`，即便 `❯` 位于另一棵树也一样。

| 触发 | 选中规则 | Enter / 点击 |
| --- | --- | --- |
| 用户修改查询 | 原路径或 `~` 展示路径完整匹配优先；否则首个可选匹配；空集无选中 | 提交可见选中项；无匹配按原始参数走手输解析 |
| 用户按上下键或点击 | 以显式指向的候选为准，精确查询也不能强行抢回选择 | 鼠标按本次布局对应的路径提交，键盘确认用当下高亮 |
| 后台新增候选或重排 | 若原候选仍在，按规范路径保留；原为空且出现候选时按当前 query 初始化 | 只更新视图，不能代用户提交 |
| 后台确认原高亮已失效 | 清除原选择，若存在其他匹配则要求重新选中；无匹配则按原手输规则 | 不把原下标映射成另一条路径；占位行不响应点击 |
| 命中当前目录 | 由执行根和引用根共同决定是否需要对齐 | 先做空列表校验，再走 §3.3，不凭 `❯` 直接返回 |

相对参数 `../api` 保留原有执行根解析语义；过滤过程不做磁盘解析。无匹配的 `Enter` 必须保留原文包括内部空格，`Tab` 不派发。不要扩展成文件浏览器。工作树结果按打开代次合并，**查询文字变化不作废同一打开代次的结果**；只重算过滤。选择已派发则冻结目标路径，后续回执不得改写。

### 3.2 目录分类与来源

候选集合 = 启动目录 + 当前有效目录 + 会话已访问路径 + `mention_cwd` 兜底 + 同仓可用的其他 checkout 根。保留历史中已有的旧草稿路径读取兼容，不再产生新的空消息 `/cd` 记录。

| 输入 | 分类 | 说明 |
| --- | --- | --- |
| `/r` 是启动 checkout，`/r/docs` 曾访问 | Project | 启动目录即使是 `/r/src`，`/r/docs` 仍属于该 checkout |
| `/r/.worktrees/fix` 是 Git 返回的其他树 | Worktrees | 优先命中最长真实 checkout 根，而非简单以 `/r` 开头 |
| `/other/fix/src` 在同仓其他树内且曾访问 | Worktrees | 保留子目录和自动发现的树根，二者是不同落点 |
| `/r2`、独立 clone、其他仓库、已识别嵌套独立仓库 | External | 不按目录名前缀、分支名或 remote URL 判同仓 |
| 非 Git 启动 `/work` | Project 或 External | `/work` 及普通后代属于 Project；其余归 External；无工作树发现 |
| Git 查询失败 | 已知快照或保守降级 | 只复用同启动根上一次有效快照；无快照按启动目录边界暂分，隐藏未经验证的自动候选，下次打开重查 |

`src/git/mod.rs` 已区分 `Repository`、`NotRepository` 与 `Failed`。事件层在打开面板时异步查询一次，过滤 bare、失效路径和启动 checkout 自身；不排除可用的 detached checkout。对已有历史路径按规范化后的路径组件匹配，必要时在后台核实更近的独立 `.git` 边界，避免把嵌套仓库当普通子目录。已访问但已删除的路径保留为历史，最终解析失败走原错误提示、保留输入；它不能仅凭过期快照自动成为可切换的工作树根。

建议数据形状（以下 Rust 均为设计伪代码，标明意图，不是已落地接口）：

```rust
enum CdGroup { Project, Worktrees, External }

struct CdCandidate {
    path: PathBuf,             // 原始切换目标
    display: String,
    group: CdGroup,
    is_start: bool,            // 仅用于回到启动目录
    is_current: bool,          // 取 active_cwd
    last_source: Option<CwdSwitchSource>,
    branch: Option<String>,
}
```

来源与去重是**两次独立判断**：

1. 先从有序 `switches` 逆序提取实际切入：`from` 与 `to` 规范路径不同才算，只把 `source` 赋给 `to`，每个目标第一次命中即停止覆盖。`Tool` 包含显式和自动；`Move` 有单独来源，不标 Agent。
2. 再按现有访问顺序汇总路径、去重并关联来源。不能先让 `active_cwd` 占坑，再因 `seen` 把它的 Tool 来源丢了。`from_cwd`、启动项、单纯发现的树根和 `mention_cwd` 不凭空获得来源。
3. 用户只把 `@` 根对齐到 Agent 当前目录，实际路径没变，既不覆盖 Agent 标签也不出目录更新卡。用户先离开再手动切回才消除该标签。

```rust
for change in switches.iter().rev() {
    let from = keys.of(&change.from_cwd);
    let to = keys.of(&change.to_cwd);
    if from != to {
        arrivals.entry(to).or_insert(change.source);
    }
}
// 先关联 arrivals，再按候选键去重和排序；不在 render / filter 内 canonicalize。
```

`keys` 代表后台已解析的规范路径映射。状态层只接收路径、分支和归属等纯数据，不导入 `git`。面板初开即能用已有候选；异步回执核验 `(pane, session_id, 启动根, 打开代次)`，关闭、重开、`/new`、`/resume`、`/move` 后的旧结果丢弃。只在回执到达时用**最新**历史与查询重建；保留已选路径和滚动锚点，绝不异步提交。仅改变查询、上下移动、逐帧渲染不触发 Git 或文件 IO。

### 3.2.1 项目起点的权威来源

`src/app/update/chat/slash_move.rs:350-397` 中，独立运行会更新 workspace 的 cwd，多窗格只设置 `session_workspace_override`，随后应用 `new_cwd`。这个 override 是存储键，主仓与 linked checkout 可以相同。`src/db/service/chat_load.rs:323-351` 恢复的是当前执行位置，`startup_cwd` 取自**正在恢复的窗格**。两者都不能可靠还原“原会话从哪棵树启动”。

建议把精确起点保存为 `agent_session.cd_project_cwd`，是**用于 `/cd` 的会话属性**。只保存一条绝对路径，不保存 Git 列表。数据库变更与 §5.3 两个模型字段合并为一次增量迁移。当前面板无需 session 时直接使用工作区启动路径预览，不因打开面板而创建会话。

| 场景 | 读取 / 写入规则 |
| --- | --- |
| 首次建会话 | 取真正的启动路径，包含从 checkout 子目录启动的情况；`BeginChatTurn` 与首条本地 Shell 创建 session 两个入口都要带上。不能使用 `chat_session_key_for_pane` 或已切换的 active 代替 |
| `/cd`、Agent 显式或自动切换 | 只更新既有执行状态及历史，绝不重写起点；其他窗格同步同一个起点 |
| `/move` | `src/db/session_move.rs::move_session_workspace` 同一事务写目标 `target_cwd`；不以“是否插入 Move 记录”作唯一条件。同仓迁移也要变更。失败、拒绝、取消仍是原起点 |
| `/resume`、多窗格重连 | 从 session 读取起点，即使当前窗格在另一棵树也不重算。查询工作树时用起点，显示 `❯` 时用有效执行根 |
| 旧库无起点 | 优先最近有效 `Move.to_cwd`，其次可证实的首次切换 `from_cwd`，最后用恢复窗格启动路径。只作为兼容估计，在下一次有效写事务中首次补齐；不得从最后一次 `Tool.to_cwd` 猜起点 |
| `/fork`、`/rewind` | 分叉继承创建时所属项目参照；只回滚对话/文件不等于正式迁移，不靠被删除的 Move 行重算起点。`/new` 清除绑定，重新使用新窗格起点 |
| 原项目路径消失 | 不静默改成当前外部仓库；停止自动发现，旧起点仍可识别，选择它时走路径失效提示。新 `/move` 成功后替换 |

`Start` 首项、用户空参数回到起点和已切离判定应复用同一个 `cd_project_cwd`。仅用于目录面板、回到起点和分组；不会扩大 Agent 可写根、改变 workspace 信任、AGENTS.md 读取范围或 `@` 的既有回退。旧会话没有完整证据时不能承诺精确恢复原 checkout，见 C10。

### 3.3 空列表只读与执行守卫

判据按用户原话采用 `pane.lx.chat.messages.is_empty()`，不是 `session_id.is_none()`，也不是“历史区刚好没有可见像素”。单有系统通知或已分配空 session 仍不可执行；仅有已存消息（包括本地命令消息）按非空处理。这是目录执行判据，**不同于模型更新的真人提示词判据**。

| 输入 | 空列表行为 |
| --- | --- |
| 采纳 `/cd`、输入 `/dir `、搜索、上下键、滚轮 | 正常浏览，无 Toast |
| Enter / 有效 Tab / 点击可选目录 / 直接提交路径 | 消费动作；本窗格一次 `Send a message before using /cd.`；保留面板、高亮、草稿 |
| 无匹配 Tab、点占位、Esc | 延续原行为，不产生切换提示 |
| 已派发后回执到达，期间会话已切换或历史被清空 | 先丢弃不匹配回执；同一会话已空也不得落库或改路径 |

入口：`apply_cd_panel_enter` 在无匹配 Enter 关闭面板**之前**判定；`try_submit_cd_command` 在识别为执行请求后、同目录短路和派发前复用同一守卫；`finish_manual_cd` 在既有绑定/代次检查后、写入前兜底。走 `show_lx_toast` 与 `src/ui/text/sandbox.rs`，不能落全局 Toast。拒绝时不修改 active、mention、授权列表、沙箱、Plan 状态、访问历史或 DB。

**边界顺序**：识别本地 `/cd` 执行动作后，先处理会话加载/陈旧回执，再判空列表，再检查会话忙碌、路径和当前项。首次采纳命令只是打开面板；`Esc` 后直接提交已输入的路径才是执行。裸命令用于回到起点时也受守卫约束。面板提交和手输 fallback 不能各弹一次。

| 已有有效消息时 | active | mention | 卡片与来源 |
| --- | --- | --- | --- |
| 目标与两者相同 | 保持 | 保持 | 已在目标提示；不写新历史 |
| 用户选中 Agent 已到达的目录，`@` 仍在原处 | 保持 | 对齐到目标 | 可写空提示 User 记录用于恢复；不改变最近真实来源，不出卡 |
| 用户去另一个目录 | 改为目标 | 同步为目标 | 成功后立刻一张 User 卡；真实切入覆盖 Agent 标签 |
| Agent 去另一个目录 | 改为目标 | 保持 | 成功原位一张 Agent 卡，不替用户切换引用根 |
| 解析失败、拒绝或回执失效 | 保持 | 保持 | 不修改成功历史；失败工具仍保留失败详情 |

## 4. Context update 的结构与行为

### 4.1 卡片样例

用户手动切换成功，默认 2 行折叠态（超宽单行摘要末尾用 `…` 截断，文字与 `->` 统一压暗 `style::muted()`）：

```text
◆ Context update · Directory
  └─ ~/code/lx -> ~/code/lx/docs
```

Agent 写前自动切换，展开后示意（正文取实际反馈并剥离外层协议 XML 标签，压暗 Markdown 渲染）：

```text
◆ Context update · Directory
  ├─ /repo -> /work/fix
  └─ prompt inject:
     [Working directory automatically switched from "/repo" to "/work/fix" before write.]
     [Note: subsequent relative paths now resolve against "/work/fix".]

■ Write
```

模型与思考等级同时变化（折叠态合并为单行，标题归为 `· Model`；仅思考等级变化时标题为 `· Reasoning`，摘要为 `<from> -> <to>`）：

```text
You
Continue with the failing test.

◆ Context update · Model
  └─ Claude Sonnet 4 (low) -> GPT-5 (high)

● I found the failing assertion.
```

- 标题后缀采用首字母大写名词：`Directory`（手动 `/cd`、Agent `change_directory`、`auto-cd:`）、`Model`（仅切模型或模型+思考等级同变）、`Reasoning`（仅切思考等级）。展示名相同而 provider 不同时补 provider 消歧；缺省等级显示 `Default`。
- 采用系统事件的菱形、`style::chat_system_event()`（标题）与 `style::muted()`（`· <Type>` 及摘要/正文）和已有 `SystemCard` 树体。每张卡独立，当存在非空正文或折叠摘要被截断时，**整卡文字行（含标题行与树体行）均可点击切换展开/收起**；无正文且摘要未截断时（如 `auto-cd:` 阶段一短路径）不可点击。展开正文经 `strip_protocol_xml_tags` 纯渲染层剥离独立协议 XML 标签（保留代码围栏与单行正文，模型实际请求原文不受影响）。
- `history/cache/block_signature.rs` 与 `cache/signature.rs` 覆盖 ID、锚点、来源模型/等级、摘要、正文和展开状态。折叠不改真实 user 文本、复制按钮内容、历史召回、token 估算或请求。
- 连续两次实际手动切换各保留一张，不能把 A -> B -> C 画成一条虚构的 A -> C 提示。切模型时连续试选没有提示，提交时才会形成一张净变化卡。`/move` 和**无用户锚点的旧模型记录**保留旧名称、原先的位置和合并规则；已有非空 User 目录记录按单条展示新卡，无需改写旧提示。
- 附带统一消息卡状态后缀大小写：`You run command · running`、`proc_exit_label`（`exit 0` / `exited` / 小写状态）、`External tool · running`（`in_progress` 映射为 `running`）。

### 4.1.1 卡片点击与布局契约

1. 折叠态固定 2 行：`◆ Context update · <Type>` + `└─ <单行摘要>`（单行超宽截断为 `…`）；展开态为 `◆ Context update · <Type>` + `├─ <完整折行摘要>` + `└─ prompt inject:` 与剥离协议 XML 外壳后的压暗 Markdown 正文。
2. 当存在非空注入正文或折叠摘要发生截断时，`context_update_card` 通过 `SystemCard::clickable_rows()` 绑定整卡所有文字行为点击热区；无正文且未截断时 `click_span()` 为 `None`。`Context injected` 卡片同步复用 `strip_protocol_xml_tags` 清洗协议 XML 外壳并修复折叠态单行热区。
3. `history/snapshot/switches.rs` 的模型与目录分支通过各自 `CardTarget` 定位；`history/snapshot/steps.rs` 中成功 Agent 卡仍来自工具步骤，按原工具身份 `(message_id, call_id)` 在当前消息内定位。
4. 切换展开状态只使目标块布局及其后偏移失效。实时流、父写工具结算、窗口缩放、重新附着都应以最新快照重算热区。

### 4.2 共用绘制，按实际载体取数据

在 `src/ui/main_content/lx/history/system_event.rs` 提供纯构建函数 `context_update_card`，返回现有 `SystemCard`。上游三种适配各自提供类型后缀、摘要文本、已冻结正文和展开态，不构建第二套事件表。

```rust
pub(super) fn context_update_card(
    width: u16,
    kind: &str,
    summary: &str,
    prompt: &str,
    expanded: bool,
) -> SystemCard;
```

| 适配入口 | 用来展开的内容 | 定位与去重 |
| --- | --- | --- |
| 手动 `/cd` | `render_cwd_switch_update` 生成并保存的 `injected_prompt`；按现有 `wrap_system_update` 得到请求片段 | `CwdSwitchNoticeView.id`。仅 `User`、实际移动、非空；`Move` 独立；`Tool` 继续从外层时间线排除 |
| Agent 显式切换 | `format_for_model(ChangeDirectory { changed: true, .. })` 的目录反馈段，排除其他 hook 文本 | 原 assistant 消息 ID + 工具调用 ID；工具原位置变化，保留审计与步骤顺序 |
| Agent 写前自动切换 | `auto_switch_model_note(from, to, parent_tool_name)` 的实际片段 | `auto-cd:<call_id>` 对应合成步骤；父工具仍是独立写卡，不再单独生成系统提示 |
| 模型或等级 | 发送事务冻结的一份 `injected_prompt`，显示和请求使用同一包装函数 | `ModelSwitchRecord.id` 与关联用户消息；旧记录继续按旧顺序显示 |

现有 `CwdToolDetailView` 只有 `from/to/changed/reason`。保留 `reason` 作工具审计信息，不拼进模型未收到的提示。`context_update_text` 是适配器提供的可选片段，不能在合成步骤结束时就把计划附加的 note 视为最终反馈。显式工具和父写工具分别在自己的结果中保留可信片段；UI 不把普通工具输出中长得像目录说明的字符串当成系统事件。

`src/chat/context/replay.rs:655-660` 继续跳过合成工具对；禁止把 `Tool` 目录记录再次送进轮间 `<system-update>`。旧工具结果若可取可靠的显式反馈则复用，无法还原自动说明时保留旧工具摘要，不能用当前沙箱或现在的格式化规则改写历史。

### 4.3 自动切换的两次结算

`src/chat/agent_loop/cwd_switch.rs:269-307` 在切换成功后先执行 `finish_tool(cd_ticket, ..., None)`，然后更新当前上下文、重定位写参数。`src/chat/agent_loop/tool_batch.rs:303-369` 稍后才把 note 加到父结果，并经过落盘预览、`truncate_result_for_replay` 和 `finish_tool`。**目录移动成功和目录反馈可展开是两个时刻**。示例：已切到 `/w/fix`，随后的 `write` 路径重定位失败，目录实际上仍在 `/w/fix`。

| 到达的事实 | 原合成工具位置 | 父工具位置 | 可展开正文 |
| --- | --- | --- | --- |
| 正在执行、审批等待 | `Change directory` | 保持原运行态 | 无 |
| 拒绝、取消切换、未移动、切换失败 | 原工具终态 | 按工具实际结果 | 无 |
| 确认真实移动，父反馈尚未结算 | `Context update` + `Directory · Agent`，不另插卡 | 原位置继续执行 | 暂无 `Prompt` |
| 父工具成功或失败，结果保存且含目录说明 | 同一张卡增加 `Prompt` | 写入成功或具体错误 | 只取父结果里的目录片段 |
| 已移动后父工具取消、宿主崩溃或结果未保存 | 保留已证实的变更摘要 | 展示真实父工具状态 | 无；不能临时拼出本应发送的文字 |

**数据关联建议**：在已知自动切换的执行路径携带结构化 `(合成调用 ID, 父调用 ID, note)`，关联范围限定在同一 session 和 assistant 消息。父工具结算时以最终 `model_output` 为准，仅把确认保留下来的目录片段与合成调用 ID 写到父工具结构化结果的可选展示字段；已有写入结果的 `diff`、错误和普通工具状态必须保留。不要把 note 写到 `auto-cd:` 的 `model_output`，也不要修改父调用参数。首选复用现有工具结果持久化与广播，不新建关联表。

```rust
// 伪代码：发给模型的正文仍然只有父工具的这一份。
let output = finalize_with_note_budget(result, note, hook_feedback);
let fragment = output.retained_cwd_fragment();  // 构建时记录的边界，不扫描任意输出
persist_tool_result(ticket, &output.model_output, fragment)?;
```

大输出先为 note 留出空间，再裁剪普通内容，计入换行、截断标记与 UTF-8 边界，最终仍受 `src/chat/context/limits.rs:16-28` 的总预算约束。重定位失败但目录已移动且能提交父错误结果时，同样把 note 随该错误返回，不能在 `Reject` 分支丢失。若没有完整片段则仅留摘要。实时、Daemon 快照、`/resume` 从同一已保存结果投影；父结果先到时暂不生成独立卡，等合成步骤存在再关联。缓存签名需覆盖“摘要变成可展开”这一变化。

## 5. 模型与思考等级：只有用户再次发提示词才触发

### 5.1 三个状态不要混用

| 状态 | 示例 | 生命周期 |
| --- | --- | --- |
| 正在执行的冻结模型 | A / Low | 当前流和同轮追加始终使用这份快照 |
| 已选配置 | B / High | 空闲选择立即生效并持久化；流中按现有 `PendingTurnAction::Model` 到安全点生效，可撤回 |
| 上次独立用户轮配置 | A / Low | 仅提交真正的用户轮时前进。即使中间有自动轮，也不被它覆盖 |

只有最后两行的**稳定身份**产生净差异才需要提示。比较 `(provider, model, variant)`，以发送时规范化后实际用于请求的 `ModelSnapshot` 为准，不比较展示名。首个符合条件的用户轮只建立基线。选 B 后退出再 `/resume`，选择仍是 B、基线仍是 A，恢复瞬间无卡；下次用户发提示词才生成 A -> B。

### 5.2 谁能触发

| 动作 | 能否生成新模型卡 | 处理方式 |
| --- | --- | --- |
| 用户直接发送文本或带附件的真实消息 | 是 | 提交成功且净变化时一张；图片型 user 内容整体之后 |
| 用户排队的消息，或未送达而晋升为独立轮的用户 Steer | 出队提交时才可以 | 入队、撤回、同轮已送达都不能触发；合并批次最多一张 |
| 正在回答时的同轮 Steer | 否 | 使用旧冻结模型，不能提前宣告新模型 |
| 用户 `/plan` 附实际任务文本 | 按独立提示词处理 | 只切模式、批准 Build、自动计划续跑不是用户再次发提示词 |
| 自动唤醒、报告、后台完成、自动继续、压缩、工具、Shell、单独命令 | 否 | 不生成、不消费基线，即使自动轮使用已选的新模型 |
| 提交前校验失败、空输入、取消预提交 | 否 | 保留选择，下一次有效用户发送再比较 |
| 提交后网络失败、同一请求重试、断线重连、重复广播 | 不新增 | 已提交消息与卡一起保留；同一用户消息 ID 最多一份 |

`src/app/update/chat/mod.rs:247-315` 已有 `SendOrigin`。`Queued` 传 `user_initiated=false`，所以不能仅用该布尔值；`record_history` 是输入历史策略，也不应承担此职责。把“是否独立用户提示词”随 `Effect::BeginChatTurn` 传到真正提交端。`steer.rs:349-356` 有独立构造点；`src/event/chat/steer.rs` 的同轮追加专门路径明确为否。`DaemonPrebuilt` 表示附件已准备好，不能替代原始来源。

```rust
// 概念：只在确认要提交时比较。上一轮不是 session 当前选择。
let update = match (origin.is_user_prompt(), previous_prompt_model) {
    (true, Some(before)) if before != frozen => {
        Some(build_model_update(before, &frozen, &trusted_sources))
    }
    _ => None,
};
```

`build_model_update` 复用 `src/chat/agent/model_switch.rs:64-125` 的 `compute_updated_sources`、`render_model_switch_update`、`wrap_system_update`。同模型只改等级时建议明确使用 `Reasoning effort changed from Low to High.`，不误称整个模型换了；两者一起变时只产生一个完整更新。旧提示中 “Earlier assistant turns ... were generated by ...” 在多次切换时不准确，限定为上一独立用户轮。模型可见文案为英文，沿用转义和 `# Your Model` 身份来源。

### 5.3 持久化建议：保留消息序号，更新锚定到 user

**设计选择：新更新绑定用户消息，复用 `agent_model_switch`，不改 user=N、assistant=N+1 的契约。** 新记录有自己的唯一物理序号 `N+2`，只用于共享取号、持久化与增量扫描；展示、回放、轮边界以显式锚点为准。旧记录无锚点，继续按物理序号走原轮间逻辑。单独在开轮之后再调用 `record_model_switch` 既不原子也会拿错 from 值。

拟对现有表做**一次增量迁移，三列共用同一版本**（调研时 `src/db/mod.rs:48` 为 60；实施前重新确认下一空闲版本）：

| 表 / 新列 | 值 | 目的 |
| --- | --- | --- |
| `agent_session.cd_project_cwd`，可空文本 | 精确项目起点；旧库 `NULL` 按 §3.2.1 兼容 | 跨窗格、重启、`/move` 仍按同一 checkout 分类，不能与执行 cwd 混用 |
| `agent_message.is_prompt_turn`，可空整数 | 新 user 行：真实独立提示词 `1`，自动/同轮追加 `0`；旧数据 `NULL` | 能跨进程恢复基线。不能简单找最新 assistant，后台自动轮可能已用 B |
| `agent_model_switch.after_user_sequence`，可空整数 | 新用户轮变更写本轮 user 的 `sequence`；旧记录 `NULL` | 关联同 session 内稳定用户序号，兼容分叉复制时 ID 重生 |

对 `(session_id, after_user_sequence)` 的非空组合加唯一约束。`is_prompt_turn` 只允许 `NULL/0/1`，新主会话里的 user 行必须显式分类，非 user 行保持 `NULL`。锚点允许 `0`，不允许负数。唯一索引只防止**同一宿主写两次**，不能防止重复开两轮；请求是否重发由 §5.5 约束。只增列与索引，不重建表、不批量搬旧消息。没有新偏好表、独立待注入队列或长期悬挂的内存标志。

**为什么要记录来源**：上一条真实提示词用 A，用户选 B，后台自动报告先使用 B，然后用户再发消息。如果只取最后一条 assistant，会错误判断 B -> B 而漏卡。为新轮显式记录来源解决这个问题。旧数据没有来源时，回退到最近可识别的本地主会话普通 user/assistant 对（排除 shell、报告、已知合成项）；若其后存在老版已经记录的独立切换，取最新旧记录目标，避免升级后重复提示。找不到可靠旧值则建立基线，不捏造旧模型。

**开轮写入顺序**（同一提交事务，以下为伪代码）：

```rust
let baseline = last_prompt_model_in_session(&tx, session_id)?;
let n = next_session_sequence(&tx, session_id)?;
insert_user(&tx, n, is_prompt_turn, draft, attachments)?;
insert_assistant(&tx, n + 1, &frozen)?;
let switch = if is_prompt_turn && baseline.as_ref().is_some_and(|old| old != &frozen) {
    Some(insert_model_update(&tx, n + 2, n, baseline, &frozen, sources)?)
} else {
    None
};
tx.commit()?;
// 成功回执同时带 user / assistant 与可选的唯一记录。
```

- `slash_model.rs` 移除模型选择分支的即时 `render`、取号调用和预插卡；**保留** `next_pane_sequence` 函数，`src/app/update/chat/permission_switch.rs:233` 还用于权限卡取号。`SetChatSessionModel` 只更新会话选择，原默认模型和工作区记忆照常维护。`pending_actions` 的合并、撤回、轮末 flush 保留；`event/chat/compact.rs:829-881` 的直接持久化旁路也只改选择。
- 事务外完成解析、模型冻结、有效 cwd 校验与可信指令来源加载；事务内只比稳定值、格式化、写入。`from_*` 显式取基线，不能从已选 B 回推 A。实际落库前核验 session 和工作区；提交失败整轮回滚并恢复可重发草稿，不吞错误。
- 通过 `TurnCommitted` 或其同一提交回执携带可选记录，在 `on_turn_committed` 启动流之前更新本窗格和同会话投影；`stream_start.rs:402-408` 从窗格收集切换，首个请求就要能拿到。网络失败不等于事务回滚，卡片表达“本轮构造的上下文”，不表示供应商已响应。
- `src/chat/agent/exec/mod.rs:175-187,229,651-695` 目前在 begin 前记录并提前加载列表。共享会话的真实用户入口应合并到相同提交逻辑，取得本轮记录后再装配，禁止旧、新路径各写一次。

### 5.3.1 快照何时冻结、由谁持有

现状存在时序差：`src/db/service/chat.rs:695` 已经调用开轮事务，`src/event/chat/stream_start.rs:121-144` 才校验目录并解析 `FrozenModel`，`:330-401` 再决定信任、模型身份和指令文件。不能在向 DB 写更新后，再用另一个窗格的新选择重新算实际请求。推荐把**同一轮必须一致的部分**前移，其余工具发现与流启动保留原职责。

| 阶段 | 执行者 | 有效输入与产出 | 失败处理 |
| --- | --- | --- | --- |
| 接受发送 | `try_send_internal` 或真实晋升入口 | 冻结草稿、附件、来源、选择与 generation，进入现有 `Committing` | 输入校验失败不入队，不生成更新 |
| 取得会话执行权 | 权威执行进程 `guard_begin_turns` | 续轮先取原 session / compact guard；未提交时不能让另一轮抢写同一会话 | 忙碌按现有失败路径返回，不写更新 |
| 准备快照 | 事件层，文件工作放后台 | 对同一轮解析可用模型、有效 cwd、workspace/config 根与信任，调用 `load_instructions` 一次，保留 `source_labels()` 和真实请求所需正文 | 旧代次丢弃；目录消失走原回退后重新准备；不允许沿用失效目录的指令 |
| 原子提交 | DB 服务与事务 | 消费同一份身份、`ModelSnapshot`、可信来源标签和真人标记；读取存活基线，按需写一次更新 | 失败回滚用户、助手、附件、更新；清理待开轮快照和 guard |
| 回执和首请求 | `on_turn_committed` 与 `start_stream` | 先发布用户及对应记录，使用已冻结配置与同一指令集合，不再读取当前 UI 选择 | 已提交但无法开流，按该轮失败收尾，不补发另一次开轮 |
| 当前回答期间再次选模型 | `pending_actions` | 新选择只影响下一次允许的轮次；不改当前卡、请求和历史文本 | Esc 撤销待选不会撤销已经提交的记录 |

可以按 `(pane, generation)` 沿用 `ChatStreams` 的待提交 guard 生命周期暂存准备结果。新增异步阶段时，等待准备期间必须保留 guard 所有权，不能被 `prune_pending_guards` 当作没有对应 Effect 的废弃请求释放。准备回执核验 pane、session、generation、执行根和信任仍匹配；提交前已失效则丢弃重备或取消，提交后禁止换身份继续发送。`/new`、关闭窗格、提交失败、取消四条路径都要释放资源。

**字段边界**：`src/app/state/lx/chat.rs::FrozenModel` 含连接凭据，只能在执行进程内使用。DB/Daemon 更新 DTO 仅传稳定 ID、显示名、等级、更新来源标签和本条提示，不把完整冻结配置、密钥、AGENTS.md 正文或请求全文塞进更新记录。`resolve_frozen_system_tail` 继续按模型与 checkpoint 管理系统尾段；模型身份系统段、环境增量和本功能的一条变更说明各有职责，不能把整段系统提示再复制到用户后。

### 5.3.2 基线判定与异常样本

比较依据是**已提交的上一独立用户轮所绑定的助手模型快照**，不是最后一次成功出 token，也不是最后一条消息。只查同一 `session_id`、`turn_index` 配对；无模型字段的 Shell 不参与。基线随事务推进，选择和基线从不互相代写。

| 先后发生的操作 | 发送前基线 | 本次绑定 | 新记录 |
| --- | --- | --- | --- |
| 空会话选 B，第一轮直接用 B | 无 | B | 无，建立 B 基线 |
| 上轮 A，选 B 再回 A | A | A | 无 |
| 选 B 后切目录，再改 High，重新打开会话后发送 | A/Low | B/High | 一条，来源取本轮有效目录与信任 |
| 选 B 后后台轮先用 B，再发送真人提示 | A | B | 一条，自动轮不能把基线改成 B |
| 选 B，发送前 B 被禁用，实际回退为 A | A | A | 无；展示名或失效选择不计差异 |
| 上一独立轮已绑定 B，但网络在首 token 前失败；新轮仍用 B | B | B | 无；旧卡仍属于失败的原轮 |
| 仅有旧独立 A -> B 切换，升级后首次真人使用 B | 旧记录目标 B | B | 不再生成第二份；原独立更新仍按旧位置回放 |

旧数据的 `NULL` 只作为**没有新格式真人轮**时的兼容输入。新记录中的 `0` 是明确排除，永远不能因为查不到 `1` 而被重新推断为真人轮。若最后可用记录是残缺轮且无法判断模型，保守地从下次真实提交重建基线，不按 UI 默认值伪造变化。

### 5.4 同一条记录在 UI 与请求中的位置

例：历史最后一条序号 41，手动切目录为 42，用户发送任务为 43，助手占位为 44，模型更新物理序号 45、锚点 43。

| 观察点 | 顺序 |
| --- | --- |
| 历史列表 | 目录卡 42、用户 43、模型卡 45（锚定 43）、助手 44 |
| 请求 items | 目录 `<system-update>`、`<turn_context>`（若有）、真实用户内容、模型 `<system-update>`、当轮 skill 正文（若有）、助手内容 |
| 下一轮回放 | 该模型更新仍在用户 43 后、该轮助手内容前；不能落到下一个用户之前 |
| 用户消息复制与输入历史 | 只得到用户 43 的原文；无 XML、无摘要、无模型文本 |

实现要点：

1. `ModelSwitchRecord`、`ModelSwitchNoticeView`、读写映射、Daemon 传输保留 `after_user_sequence`。在 `history/timeline.rs` 合并前分离新锚定记录和旧独立记录。发出 `Message(user)` 后紧接对应的 `ModelSwitch`，外层游标不得再次消费它。现有用户前状态卡维持原位；不可把更新放在用户正文、附件或复制区域内。
2. `collect_retained_updates` 的轮间候选只接收旧独立模型记录及原权限、目录、hook。新记录按 session 内 `after_user_sequence` 映射，当前草稿显式传 `current_user_sequence`，不能把“数组最后一条”当作当前轮。历史从 `PlannedTurn.user_sequence` 精确匹配；缺锚点消息时不猜下一条，也不能落入最终 flush。
3. 当前轮在 `src/chat/context/mod.rs:664-682` 的 `UserText` / `UserContent` 后、`skill_blocks` 前插入。历史在同文件 `:582-615` 构建完普通 user 内容后、`turn.items` 前插入。两处共用函数，空文本跳过，`synthetic_user_indices` 在 push 前登记准确索引，图片绑定留在原始 user item 上。`turns` 旧纯文本视图继续只表达真人内容。

```rust
fn push_after_user(out: &mut AssemblyItems, record: Option<&ModelSwitchRecord>) {
    let Some(sw) = record.filter(|s| !s.injected_prompt.trim().is_empty()) else { return };
    out.synthetic_user_indices.insert(out.items.len());
    out.items.push(ModelItem::UserText(wrap_system_update(&sw.injected_prompt)));
}
```

4. 同一份包裹后的正文只计费一次。当前更新进入 `current_turn_tokens` 与 `draft_exceeds`；旧轮更新并入该 `PlannedTurn` 预算，整轮保留或丢弃，不套用旧“补一条先前切换”的策略。`ContextGroup.item_end` 要覆盖本轮合成项；裁剪或 compact 后不要把失去宿主的卡补给别的消息。当前模型身份仍由请求本身提供。
5. 所有**按时间线边界解释**的读取统一用逻辑归属 `after_user_sequence.unwrap_or(sequence)`，而 `next_session_sequence` 仍读物理序号。重点核对 compact `end_sequence`、fork 半开区间、`/rewind`、旧 `revert_model_switch`、Shell 撤销校验。锚定更新从属于该轮，不作为独立可撤销操作；旧记录仍可独立撤销。重放使用已存文本，不重新发现 AGENTS.md 后改写旧提示。

### 5.4.1 物理序号和宿主序号的使用清单

| 操作 | 使用什么键 | 必须满足 |
| --- | --- | --- |
| `next_session_sequence`、DB 原始读取、增量水位 | 物理 `sequence` | 示例下一个可写序号是 46；不得使用 43 回退物理水位 |
| UI 与模型输入 | `(session_id, after_user_sequence)` 精确查宿主 | 43 后出现一次，44 前；禁止依靠相同时间戳、最后一条 user 或最后一条 switch |
| 旧轮间排序与裁剪时的 prior 兜底 | 仅 `after_user_sequence IS NULL` | 旧切换、权限、目录和 hook 原顺序不变。不得把 45 当作下一轮前的迟到更新 |
| 历史裁剪、`plan_completed_prefix`、checkpoint | 宿主组 `user_sequence..end_sequence` | 覆盖至 44 即已覆盖 45 这条更新；不要把它计入 `max_pre_update_sequence`，也不能在压缩后再补一次 |
| `/fork` 的半开窗口、切点前模型、删除计数 | 归属序号 `after_user_sequence.unwrap_or(sequence)` | `[43,45)` 包含整轮和卡；从 45 开始不复制上一轮的卡。宿主未复制时不插卡 |
| `/rewind` 面板和独立撤销 | 仅旧独立记录可独立撤销 | 43 轮撤销时删除该轮更新，保留先前目录事件 42；仅文件回退不动历史 |

读取时提前分流，不能等到最终绘制或 flush 才过滤。旧记录保持有序；新记录按宿主建只读索引，一次遍历即可。`TimelineEntry::ModelSwitch { first, last, count }` 存全量数组的连续下标区间，分流后仍保留真实下标；新记录构造 `first = last = 原索引`、`count = 1`，遇到锚定记录立即断开旧组。`history/anchor.rs` 的滚动定位及 `history/paint.rs` 的撤销高亮都要按该身份核对。锚点 `Some(0)` 有效，`None` 才走旧路径。无法找到宿主的已加载记录不自动改成旧记录，先判断是否只是分段加载，完整回读仍缺失时记录不含提示正文的诊断。

**撤销的两次选择**：`src/app/update/chat/rewind.rs:249` 判断“最新操作”，`src/app/update/chat/rewind_system.rs:29` 又用 `.last()` 创建撤销目标。两者必须复用同一个独立旧记录候选，并在执行前按 ID、revision 和宿主类型复核。即便收到旧客户端的撤销请求，DB `revert_model_switch` 也要拒绝单独删除锚定更新。选中了新用户轮时整轮回退；仅在旧独立切换确实是最新可撤销动作时，才显示旧卡的独立撤销入口。

**预算验收**：用相同正文的两轮样本，一份含已锚定更新、一份不含；只允许增加一次 `estimate_tokens(wrap_system_update(...))` 的费用。为更新刚好放得下、差一个 token、前一轮被裁、历史全被裁、已被 checkpoint 覆盖各写一个边界用例。当前轮超限走既有错误，不截短用户输入，也不为通过预算偷偷移除已展示的更新。

### 5.5 Daemon、恢复与并发

- 客户端把“真人独立提示词”来源透传给 `StartTurnRequest`，执行端结合请求种类判断；带有 `subagent_report_json` 等已知合成请求强制为否。客户端只表达发送意图；有执行权的一端才比较基线、创建记录，禁止双端各自算 diff。
- `src/daemon/protocol.rs:216-265,319-340,430-478` 的 HTTP 回执、`SessionExecutionStarted`、重新附着的 `LiveTurnSnapshot` 提供同一份可选更新投影。`app/update/chat/daemon.rs` 以 session、generation、锚点和 ID 幂等合并，收到顺序不影响结果。用户消息未到时不单独画卡；已 `/new` 的窗格拒绝旧响应。轮末重新加载不能丢失或跳序。
- `/resume` 载入已选配置、已存卡与来源。发前退出后再恢复不补卡；下一条真人提示词重新比较。`/rewind` 删除该轮时一并删其卡，模型回退按存活轮次，用户重新选择后再发只生成新的一张。仅回滚文件不改卡。`/fork` 只复制宿主在窗口内的更新；复用保留的 sequence，若分叉路径重排则同步映射锚点；新会话重新生成记录 ID。
- 目录记录继续保留原 `User/Tool/Move`、审批、Plan 失效和沙箱刷新。`/rewind` 后以存活记录重建目录来源；`/move` 成功后重取新启动参照，旧目录按新边界分类。切换失败、审批拒绝、同路径、重复消息均不产生伪更新。

#### 5.5.1 协议与重连

`StartTurnRequest` 的 `env.workspace` 和 `env.cwd` 分别服务于会话所属与执行位置，不保证能恢复 linked checkout 起点。新建会话由发起端传可选的 `cd_project_cwd`，已有会话优先取 DB；不允许客户端随每次开轮更换项目参照。来源字段须能明确区分真人与合成，不能把“附件非空”“未填报告 JSON”单独作为真人证据。

这次改变了请求语义，建议在实施时递增 `DAEMON_PROTOCOL_VERSION`（调研值 3，届时复核）。`src/daemon/discovery.rs:349-399` 已有版本匹配策略：不兼容且忙碌时返回现有错误，空闲时走已有优雅替换逻辑。不要给缺失来源的旧请求填 `true`，也不要把旧历史行缺字段与协议请求缺字段混为一谈。新协议非法缺来源在开轮之前拒绝。协议版本与数据库版本分别检查。

生产者 `src/daemon/coordinator.rs:347-447` 将同一份持久化结果填入 `StartTurnResponse`、首次执行广播和 `src/daemon/live_state.rs::LiveTurnBuffer`。`to_snapshot` 输出该投影；切到同轮 Steer 新段时清理上一段绑定，不把旧卡挪到新 user。前一段已提交的卡仍归原始 user，完整历史从 DB 恢复。

| 交付情形 | 处理 | 禁止行为 |
| --- | --- | --- |
| HTTP 回执与 SSE 先后互换 | 先保证 user/assistant 存在，再按 ID 合并记录；保留已展开状态 | 两个来源分别 append 一张卡 |
| 请求已送达但客户端丢失回执 | 先核对同会话快照和权威已提交历史，确定是否已开轮；状态不明时不自动重提 | 把 HTTP 重提等同于已装配的模型请求重试 |
| 流中重连且已进入 Steer 新段 | 拉取已提交前段，再叠加当前 live 段。当前段无更新不代表全部历史无更新 | 用空快照覆盖全部旧卡 |
| 模型请求层自动重试 | 复用冻结请求和原 user 锚点 | 再次调开轮事务或生成提示 |
| 另一窗格选 C，当前 B 已提交 | B 轮始终用 B；后续真人轮取实际绑定模型再比较 | 通过实时选择回写正在运行的卡片 |

#### 5.5.2 故障恢复与升级验证

- 升级前在临时库或旧库副本构造：旧无锚点切换、仅 Shell 会话、用户与 Tool 混合切目录、同仓 `/move`、已 compact 的历史。记录版本、相关表行数和既有提示文本。升级后逐行检查旧内容不变，新列可空，新索引不影响多个旧 `NULL`。新建库与升级库必须得到相同的约束。
- 主会话和分叉写入明确保留 `is_prompt_turn`；同轮追加、后台汇报和 shell 消息不能落成 `NULL` 误入旧数据推断。验证异常时整笔迁移或开轮回滚，不能仅提升版本号。老二进制需要回退到升级前副本，不能靠下调 `user_version` 伪造兼容。
- 读取失败不等于没有历史。`src/db/service/chat_load.rs:128` 现有 `model_switches(...).unwrap_or_default()` 对新锚点会把查询错误伪装成空列表。关键记录读取失败应中断此次恢复或开轮，保留原窗格和选择，显示可定位的英文错误；禁止在不知道旧基线时覆盖历史。**成功读取但旧快照本身缺字段**才走 §5.3.2 的兼容策略。

## 6. 评审前后与验收

### 6.1 需要同步的规范（实施阶段）

| 规范位置 | 现行规则 | 新卡的明确例外 |
| --- | --- | --- |
| `docs/standards/tui-design-requirements.md:57,123-124` | 旧 `Model switched`、系统正文两行预览、点击正文 | 新 `Context update` 固定摘要，只点击 Prompt；未锚定的老模型记录仍用旧卡；保留统一字形、颜色、空行 |
| 同文档 `:142-146,166` | `Change directory` 始终是工具；手动目录连续合并；模型面板写入选择 | 只替换成功移动；真实手动事件逐条展示；保留模型选择记忆，注入只由真人独立提交触发 |
| `docs/standards/lx-message-block-display.md:175,545,597-598,714-735` | 工具列表、系统卡名称和旧合并示意 | 补上原位替换条件、`Prompt` 命中、示例以及老会话兼容说明 |

### 6.2 一次完整会话的验收脚本

在同一会话同时触发目录和模型变化，比单独测试每张卡更容易发现错序。下表只数本次操作**新增**的 `Context update`，不把旧卡、工具失败卡、待生效提示或状态栏计入。

| 步骤 | 操作 | 当前执行根 / 引用根 | 上一真人轮 / 已选配置 | 新增卡 |
| --- | --- | --- | --- | --- |
| 1 | 从 `/r` 打开欢迎页，浏览 `/cd`，点击未访问工作树 `/w` | `/r` / `/r` | 无 / A Low | 0；一次 Toast，仍可浏览 |
| 2 | 发出第一句 `Inspect the project.`，回答结束 | `/r` / `/r` | A Low / A Low | 0；起点固定为 `/r` |
| 3 | 选 B Max，再选 B High | `/r` / `/r` | A Low / B High | 0；没有模型更新记录 |
| 4 | 手动 `/cd /w`，该路径属于同仓另一棵树 | `/w` / `/w` | A Low / B High | 1；仅 Directory · User |
| 5 | 退出并恢复，再打开 `/cd` | `/w` / `/w` | A Low / B High | 0；`/r` 在 Project 首位，`/w` 为当前 Worktrees |
| 6 | 发出 `Fix the parser.` | `/w` / `/w` | B High / B High | 1；在这句下面列出 Model 和 Reasoning，正文指令来源按 `/w` 的有效信任范围计算 |
| 7 | Agent 同轮成功切到 `/w/src` | `/w/src` / `/w` | B High / B High | 1；原工具位置是 Directory · Agent。`/cd` 当前行带 Agent |
| 8 | 轮末用户点 `/cd` 当前项对齐 `@` | `/w/src` / `/w/src` | B High / B High | 0；目录没变，Agent 来源仍在 |
| 9 | 再发送 `Run the test.`，重连后查看完整历史 | `/w/src` / `/w/src` | B High / B High | 0；步骤 6 的提示仍只属于 `Fix the parser.` |

预期结果：共 **3 张新卡**。请求中的载体也有三种：手动目录提示在后续请求的用户消息之前；模型更新在步骤 6 的真实 user 之后；Agent 目录更新是步骤 7 的工具反馈，不得在步骤 9 作为独立系统更新再次出现。恢复历史时允许回放已有工具结果及当前环境增量，这不算新增目录提示。

### 6.3 可判定的完成条件

| 重点 | 可判定的验收结果 |
| --- | --- |
| 分组与来源 | 项目内嵌套工作树正确归组；未访问工作树可直切；同路径唯一，Agent 标签不因 `from` 或 `@` 对齐误变 |
| 空列表 | 欢迎页可浏览；所有真实确认只给一次窗格 Toast，关掉面板后再手输也不能绕过，无路径/授权/数据库副作用 |
| 用户与 Agent 目录 | 一次真实移动只有一张卡。显式及自动切换的展开文字能在对应工具模型反馈中逐字找到，下一轮无重复目录注入 |
| 模型与等级 | 选模型、结束流、自动轮、恢复、撤销排队均无新卡；真正发送后位于 user 下方，合并最终差异，切回原值无卡 |
| 顺序与可恢复性 | 同一事件的当前请求、下一轮回放、恢复、Daemon 重连顺序一致。失败不半写，重试不重复，fork/rewind/compact 不出现孤儿卡 |

实施建议及验证矩阵见 [task.md](./task.md)。文档审核通过前，代码改动、数据库迁移、协议变更和运行态验证均处于待执行状态。
