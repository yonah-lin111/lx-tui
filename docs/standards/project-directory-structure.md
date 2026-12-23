# 项目目录结构

本文定义 lx-tui 的目录划分、模块职责与依赖方向。结构参照 herdr 的 TUI 架构做简化（不引入 server/client、插件、网站等额外层），交互层参考 codex（style / keymap / 纯数据终端模拟）。

## 总体目录

```text
lx-tui/
  Cargo.toml                    包与依赖声明
  Cargo.lock                    版本锁定，提交入库
  rust-toolchain.toml           固定 Rust 工具链版本
  clippy.toml                   Clippy 配置
  justfile                      统一命令入口（fmt / lint / test / run）
  AGENTS.md                     Agent 执行规则
  README.md                     项目说明
  docs/
    standards/                  项目规范（本文件所在）
    web/                        Web 驱动流程与适配规范（`web-deepseek.md`、`web-gemini.md`、`web-grok.md`）
    feature/                    功能设计与任务文档，按需创建
  src/
    main.rs                     启动编排：日志、终端初始化与恢复
    lib.rs                      crate 根；main.rs 保持薄入口，逻辑放模块
    cli/                        全功能无头 CLI（`lx-tui <command>`）：顶层路由（mod.rs）、
                                通用参数扫描与多行长文本输入（args.rs，含 `--` 终止符与带值选项保护）、
                                工作区/checkout 定位、统一信任门控与跨进程会话锁（context.rs）、
                                双模式人类可读/JSON 输出器（output.rs）、全局帮助手册（help.rs）
      session/                  参数解析（mod.rs）、子命令执行与输出（views.rs）、rewind/compact（ops.rs）
      workspace/                参数解析（workspace.rs）、执行（exec.rs）、树形历史列表（exec/list.rs）
      prompt/                   参数解析（prompt.rs）、条目/文件夹/分页/引用目录执行与归属校验（exec.rs）
      todo/                     参数解析（todo.rs）、执行（exec.rs）
      model/                    参数解析（model.rs）、执行（exec.rs）、远端发现与全局配置（exec/remote.rs）
      mcp/                      参数解析（mcp.rs）、执行与探测/授权（exec.rs）、增量保存（exec/add.rs）
      skill/                    参数解析（skill.rs）、执行与技能目录读写（exec.rs）
      command/                  参数解析（command.rs）、执行与命令文件读写（exec.rs）
      subagent/                 参数解析（subagent.rs）、执行与角色配置读写（exec.rs）
      settings.rs               通用设置与浏览器设置服务
      tests/                    按领域拆分的 CLI 测试（args/session/prompt/config_domains/config_regressions）
    tiling.rs                   BSP 平铺模型（含折叠窄条）与几何计算，纯函数、不渲染
    logging/                    日志：按天滚动初始化（mod.rs）、热更新与 request id、URL/header/正文脱敏（redact.rs）、
                                payload JSONL 捕获与体积上限（payload.rs）
    app/                        应用状态与更新逻辑，纯数据、无 IO、可测试
      mod.rs
      state.rs                  唯一应用状态定义（含窗格种类与终端仿真状态）
      overlay/                  浮层模型（mod.rs：右键菜单、重命名输入与关闭确认；new_agent.rs：NewAgentDialog 模糊匹配单选模态；new_workspace.rs：双 Tab `Local | Remote` 新建工作区模态；bind_session.rs：BindSessionDialog；move_todo.rs：MoveTodoDialog；text_input.rs；openclaw_notice/tasks）
      selection.rs              选区模型（终端窗格内文本选择）
      actions.rs                行为枚举
      state/lx/                 lx 页状态：编辑器、只读状态与 `agent_state()`（status.rs）、聊天会话（chat.rs 会话/请求状态机）、
                                聊天步骤时间线（chat/steps.rs：part/工具/status/摘要/类型化详情）、
                                进程/计划卡片视图（chat/tool_view.rs：CommandView /
                                ProcessInteractionView / PlanSnapshotView）、
                                文件差异详情（chat/file_diff.rs：从落库 result_json 解码的
                                类型化 FileDiffDetailView，坏文件局部降级）、
                                可点击卡片目标与折叠分区（chat/cards.rs：CardTarget /
                                CardSection / 本地命令槽位常量，chat.rs 重导出）、
                                流事件→步骤状态转换（chat/stream.rs）、`/` 命令面板（slash.rs）、
                                `/connect` 预设供应商面板状态机（connect.rs）、
                                输入模式判定（shell.rs：仅首个非空白 `!`/`！` 进入 shell）、
                                AI Web 三站点配置与 `Lx::web_only()`（web.rs）、
                                本地命令卡片与队列视图（chat/shell.rs）
      state/todo/               右侧 Todo 面板状态：列表/编辑/视口（todo.rs）、聚合组角色与不变量归一（group.rs）、
                                跨日顺延与周带投影（schedule.rs）
      prompt/                   Prompt 纯状态与纯几何：编辑器/页/树/视口、`geometry.rs`（app 使用的 gutter、
                                列表头高度、`PromptBodySplit` 与 `prompt_body_split`；UI 从 app 重导出）
      docs/                     全局 Docs 笔记管理器纯状态：3 层文件夹树（tree.rs）、视图/防抖/暂存（panel.rs）、
                                持久化效应（effects.rs）
      update/                   行为到状态的转换（含 update/pane/popups.rs：lx 输入框浮层更新；
                                update/pane/task_page.rs：后台任务页按键与关闭；
                                update/todo/：右侧 Todo 焦点/点击/编辑/菜单（todo.rs）、聚合/拆分与状态联动（group.rs）、
                                鼠标拖拽合并状态机（drag.rs）、列表与编辑态按键分派（key.rs）；
                                update/chat：发送/流事件/终态（web.rs：AI Web 发送与流式回执；web_report.rs：AI Web `/report` 状态机）；
                                update/chat/session.rs：会话生命周期与 `/` 命令；
                                update/chat/connect/：`/connect` 模态按键/鼠标导航与异步回投；
                                update/chat/view.rs：DB 记录→步骤时间线投影；
                                update/chat/process.rs：卡片点击展开、进程事件更新、
                                计划提交与重载恢复；
                                update/chat/user_actions.rs：用户消息操作（芯片解码 Copy / 单步可撤销 Edit in input / Fork from here 与按视图能力裁剪菜单）；
                                update/chat/user_shell.rs：本地命令提交/回执/FIFO 队列
                                与停止（不占用模型 RequestState）；
                                update/chat/sticky.rs：四视图置顶用户消息跳回与置顶大折叠锚定收起
                                update/chat/viewport.rs：滚动/视口记忆/卡片折叠
                                （toggle_lx_card；无 hover 态）；
                                update/prompt/：Prompt 树/编辑/页列表（mod.rs）、保存（save.rs）、
                                条目/临时提示词生命周期（items.rs）、右键菜单/重命名（menu.rs）；
                                update/docs/：全局 Docs 树/编辑切换与重构（mod.rs / tree_view.rs）、CRUD/右键（items.rs / menu.rs）、
                                拖拽归类（drag.rs）、自动保存（save.rs）、编辑器命令与面板路由（editor.rs）；
                                update/new_workspace.rs：双 Tab 新建工作区状态更新；
                                update/remote_workspace.rs：远程工作区创建/历史重开/配置热同步；
                                update/quit.rs：退出请求/二次确认（首次显示全局 toast，
                                确认窗口内再次请求才退出；测试在 quit/tests.rs））
    ui/                         渲染层，只读状态
      mod.rs
      left_panel/               左侧栏渲染：Workspaces 列表（mod.rs）、Agents 分区与配对同步按钮（agents.rs）、历史列表（history.rs）
      layout.rs                 屏幕区域划分（left_panel/标签栏/main_content/right_panel）
      style.rs                  语义化样式 Token（codex 风格 ANSI 配色；子模块 style/lx.rs 含 lx_input_rule、步骤色与胶囊配色，style/todo.rs 含 Todo 语义配色）
      text.rs                   全部用户可见文案
      markdown.rs               编辑器 markdown 高亮（保留标记上色）
      markdown_render.rs        面向阅读的 markdown 渲染器（折叠标记、助手正文顶层块/列表间距与超链接列区间；UI 页 agent 回答与 lx 聊天共用）
      markdown_render/inline.rs CommonMark 行内 markdown 渲染（递归嵌套强调、多反引号代码、词内下划线保护与网页超链接 `[文字](url)` 隐藏 URL 尾巴）
      markdown_render/table.rs  markdown 表格渲染（列宽收缩、单元格行内渲染、超链接热区映射与 `<br>` 换行）
      main_content/             主内容渲染：工作区窗格恒为终端网格（mod.rs / panes.rs）；lx 页代码由独立窗口复用（lx/）
      standalone.rs             独立 lx 单窗口全屏渲染（无侧栏/标签栏/Prompt 外框）
      main_content/lx/          lx 页渲染：欢迎页（brand.rs 品牌区）、网格（grid.rs）、输入框关联几何与浮层面板（panels.rs）、命令面板（slash.rs）、历史（history.rs（置顶用户消息行在 history/sticky.rs；本轮统计行在 history/stats.rs；卡片命中类型 CardKind/CardHit 在 history/cards.rs）；history/tool.rs 是工具步骤分派与共用行能力，标题与分段折行原语在 history/tool/header.rs：方块/动词/路径/行范围/增删计数与状态，样式 token 与文案均取自 style / text::agent；history/tool/file_summary.rs 是普通工具的第二行摘要组装；history/tool/file_diff.rs 是 edit/write 的文件差异卡片——每文件 3 行预览与完整展开、增删行底色与轻量语法高亮，rows/draw 共用同一布局；history/tool/group.rs 是连续同名工具的组头/分组键与 headerless 调用体分派；history/snapshot/steps.rs 是消息步骤时间线与合并组扫描；history/tool_summary.rs 是过程步骤的单行折叠摘要组（可折叠步骤扫描、英文摘要构造、单行裁切绘制与文字列命中）；history/paint/legacy.rs 是 Legacy 块的绘制分派）；history/user_shell.rs 是本地命令卡片：与工具步骤共用直角树体（`│`/`└─`），标题 `■ Running` / `■ You run command · exit 0 · 1.2s` 不带连接符；参数区与输出区各自独立折叠（参数恒为浅黄、不响应 hover（`… N more lines` 同色）；输出折叠 dim、悬停或展开为默认前景（只有真的能展开才响应 hover），不铺灰底；`└─` 只收口参数区），运行中只给 `open task panel · live output` 一行引导，rows/draw/regions 共用同一布局）、聊天历史命中与视口入口（history_hit.rs：置顶行/回到底部、工具卡片点击面与折叠内容 hover 区（`CardHit { card, fold }`）、滚动条与行数口径）、消息底部通知（notice.rs）、状态（status.rs，绘制在输入框下方、窗格底边框上方）、聊天栏（chat_bar.rs，真实动作优先派生 `Reading...` / `Searching...` / `Running checks...` / `Running tools...` / `Thinking...` / `Waiting for agents...`，仅普通生成按 6 秒桶轮换中性动词；统计优先布局、极窄降级 + Esc 待命提示 + 回到底部；提示类反馈已改走 main content 的 toast；组件测试在 chat_bar/tests.rs 及 tests/{label,layout,animation,stop_and_lifecycle,task_panel}.rs）、提及面板（mention.rs）；页面级单测拆分为 tests.rs 及 tests/{bottom_bar,chat_bar_and_history,fork_panels,mention_and_slash,open_entry,selection_copy,slash_panels}.rs
      right_panel/              右侧统一容器：外框 + `Prompt`/`Docs`/`Todo`/`Web` tab（mod.rs）、
                                全局 Web 面板体（web.rs，复用 `ui::main_content::lx`）、
                                右栏通用几何（geometry.rs：border/header/toolbar/divider/body rect）
      right_panel/docs/         全局 Docs 面板渲染：工具栏/标题/主渲染（mod.rs）、几何（geometry.rs）、
                                3 层树视图（tree.rs）、命中与滚动条导出（frame.rs）
      right_panel/todo/         右侧 Todo 面板渲染：面板布局与几何命中（todo.rs）、单条与聚合组树形连接符渲染（item.rs）、
                                7 日周感知带与顺延横幅（schedule.rs）
      right_panel/prompt/       Prompt 编辑器渲染：mod.rs、frame.rs（几何/命中 helper）、geometry.rs（prompt 专属几何，
                                并重导出 app::prompt::geometry）、header.rs / pages.rs / panels.rs / recent.rs / todo_bar.rs / tree.rs
      controls/                 界面控制按钮与装饰：mod.rs（声明与重导出）、panels.rs（折叠/Pin/窄条与
                                PANEL_BUTTON_* 常量）、exit.rs、swap.rs、resize.rs、footer.rs（设置/用量）
      widgets/                  无业务语义的可复用组件（border_text.rs 边框/分割线内嵌文字统一绘制、菜单、模态容器、命令面板、滚动条等），按需创建
    input/                      键盘路由与编码
      mod.rs                    键盘路由（Ctrl+Q 请求退出二次确认，其余进焦点窗格）
      encode.rs                 按键到终端字节序列
    event/                      唯一事件循环：tokio select、PTY 消息与渲染调度
      agent_session.rs          侧栏 Agents 历史会话异步列表与运行中切会话后台同步
      overlay/                  浮层点击路由与鼠标命中（mod.rs / new_workspace.rs / bind_session.rs / bind_worktree.rs / remote_connect.rs）
      standalone.rs             独立 lx 单窗口事件循环：聊天泵复用、OSC 0 标题、/exit 与空闲退出
      standalone_osc.rs         嵌套 lx 与外层终端的 OSC 777 带外通道（`lx-rc` / `lx-session` / `lx-cwd` / `lx-state` 序列生成、去重同步与退出清理）
      config_reload/            跨进程磁盘配置重读（mod.rs + tests.rs）：`/new` 全量重读与聚焦/面板键/轮次边界纯本地 `mtime+len` 增量同步
      chat/mod.rs               聊天轮次编排：取走网络效应、装配上下文、启动 agent turn、
                                工具调用 BeginTool/FinishTool 的 DB→状态→回执握手与按 key 过滤
      chat/connect.rs           `/connect` 预设连接、OAuth 启动/轮询、模型目录同步与回投事件
      chat/hooks.rs             事件层 Hook 运行时编排（按仓库根缓存 `HooksEngine`、同步/异步完成回投、写库与退出清理）
      chat/host.rs              agent loop ↔ 事件层的请求枚举与 `AgentHost` 生产实现
      chat/tool_calls.rs        BeginTool/FinishTool 握手：pending/running/结果落库门槛与结算
      chat/timeline.rs          步骤 position、parts 快照、checkpoint 与草稿提取
      chat/process_events.rs    进程事件 → UI 更新 + 受控输出快照落库（每秒合并、终态立即）
      chat/user_shell.rs        本地命令编排：DB 预登记 → spawn → 输出/终态落库 →
                                队列分派、停止与下一次采样前的增量注入握手
      chat/process/rtk/         rtk 集成：外部二进制检测/命令包装（mod.rs）与
                                内置输出过滤（builtin.rs）；agent 与本地命令共用
      mouse/                    鼠标事件路由：按下分派（press.rs、press/lx.rs、press/docs.rs、press/todo.rs、press/right_click.rs、press/overlay_scrollbar.rs）、
                                Docs 拖拽/滚轮/悬停/右键（docs.rs）、拖拽与释放（drag.rs）、悬停与指针样式（hover.rs）、滚轮（wheel.rs）、几何命中辅助（hit.rs）
    terminal/                   终端仿真：alacritty_terminal 封装，纯内存、无 IO（含 OSC 777 `lx-rc` / `lx-session` / `lx-cwd` / `lx-state` 与 OSC 7 / 9;9 旁观解析）
    pty/                        PTY 会话：spawn / 读写 / 尺寸 / 终止（注入 `LX_TUI_PANE` / `LX_TUI_HOST_EXE` / `LX_TUI_HOST_DB`）
    agent_session/              Agent 会话命令拼装、本地只读会话发现（lx/opencode/codex/claude/agy）与动态切会话匹配器（不依赖 app/ui/event）
    git/                        git 查询：worktree 列表的执行与解析（唯一执行 git 命令的模块；含编译期 `CARGO_MANIFEST_DIR` 优先的开发库隔离根解析）
    db/                         SQLite 持久层：工作区信任、提示词/文件夹、聊天会话 CRUD（唯一使用 rusqlite 的模块）
      paths.rs                  数据库目录/路径解析、linked worktree 隔离与同源宿主 `LX_TUI_HOST_DB` 继承
      migration.rs              Schema 迁移（v4~v48，含 v48 全局 Docs 建表）：建表、表重建、数据回填与 `user_version` 推进
      docs.rs                   全局 Docs 文件夹与单正文文档条目 CRUD（3 层文件夹约束与级联删除）
      external_agents.rs        外部 Agent 本地 SQLite 会话库的非阻塞只读查询（opencode / agy / lx）
      chat.rs                   聊天会话/消息/内容块读写与按序加载
      chat/attachment.rs        消息附件（文件/文件夹/图片引用元数据与会话归档图片路径）读写与按需加载
      chat/tools.rs             工具调用 CRUD、时间线位置分配、按会话加载与启动恢复
      chat/hooks.rs             Runtime Hook 事件（`agent_hook_event`）CRUD、联合 `sequence` 取号与 `/rewind` 清理
      chat/process.rs           会话进程元数据（agent_process）：登记、输出快照合并、
                                终态提交（revision 单调）、按会话批量加载与启动恢复
      usage/                    模型调用统计流水表（usage_log）：写入、供应商名称与历史成本同步（mod.rs）、
                                按时间/模型/供应商/会话聚合与分页查询（queries.rs）
      todo.rs                   全局 Todo 面板持久化：按日读取、UPSERT、重排、跨日顺延与聚合组清理
      todo/query.rs             Web 控制台 Todo 看板只读查询：筛选、分页、汇总、优先级分布、按日聚合与聚合组统计
      service.rs                同步持久化服务入口与连接管理（聊天会话落库见 service/chat.rs，
                                工作区/提示词/引用文件夹/Todo 效应执行见 service/workspace.rs，
                                全局 Docs 惰性加载/CRUD/保存回执见 service/docs.rs）
    tui/                        终端生命周期：原始模式、备用屏幕、恢复
    config/                     配置模型、默认值与校验
      web.rs                    AI Web 三站点（DeepSeek / Gemini / Grok）提示词注入配置与原子保存（`config/web.json`）
      hooks/                    三层 Runtime Hook 配置（`hooks.json` / `hooks/projects/<scope>.json` / `.lx/hooks.json`）、
                                `hooks_state.json` 启停与仓库内容 SHA-256 哈希信任发现与校验
      ai/                       模型与预设供应商配置：ai.json（mod.rs）、单价与供应商名称解析（pricing.rs）、
                                预设目录与云端缓存合并（presets.rs）、快捷连接 connect.json 与运行时合并（connect.rs）、
                                models.dev 同步（catalog_refresh.rs）、远端 /models 发现（verify.rs）、
                                OAuth Device Code 与 PKCE 授权及刷新（oauth/）
    chat/                       流式聊天协议适配：统一事件、SSE 帧解析、thinking 标签、五种 transport、请求执行与上下文装配；
                                lx agent 身份提示（prompt.rs：唯一稳定系统指令文本）；
                                transport/tools/：七工具 wire 形状（Chat/Responses/Anthropic/Google）、
                                历史 call/result 归并与跨帧工具参数缓冲；
                                文件工具执行层（chat/tools/：read/search/edit/write 与 Codex 风格补丁引擎；
                                进程/计划工具的参数规范化与结果 JSON）；
                                会话进程管理器（chat/process/：pipe 与 PTY spawn、双流 drain、
                                有界输出缓冲与安全文本化、stdin、等待窗口、停止与 reap；
                                manager/：types/handle/lifecycle/spawn，ProcessManager、ProcessHandle、
                                StopReason/stop_handle/resolve_cwd 与启动路径）；
                                计划契约（chat/plan.rs：全量替换、最多一个 in_progress、快照 JSON）
      events.rs                 统一纯数据事件（ChatDelta/PartKind/StopReason/ModelImage/ModelItem）
      usage_recorder.rs         流式请求收尾处提取 Usage、计算模型单价成本并异步写入 usage_log
      prepare.rs                用户消息发送前准备：引用解析（@[refer-*]/@path/@ref/）、本地图片校验/去重与限额
      sse.rs                    可增量喂入的 SSE 帧解析器
      thinking.rs               <think>/<thinking> 跨 chunk 标签状态机
      transport.rs              按 transport 构造请求与解码器（openai/openai-responses/anthropic/google）
      client.rs                 reqwest 流式执行、超时与取消
      context/                  上下文装配（完整轮次分组、text/工具步骤合并为有序 items、整轮预算裁剪、
                                单条结果 64 KiB 回放上限；turns 与 items 两视图同源）
      tools/mod.rs              文件工具执行入口：参数校验分发、上限常量、结构化结果
      tools/types.rs            工具上下文/结果/变更/错误码/ToolSpec 契约
      tools/schema.rs           七工具稳定英文名、描述与严格 JSON Schema（additionalProperties=false）
      tools/args.rs             参数白名单校验（不信任模型遵守 schema）
      tools/path.rs             路径解析（相对路径以冻结 cwd 为基准）与 IO 错误归一化
      tools/text.rs             文本编解码：BOM/换行保留、行切分与行 diff 计数
      tools/diff.rs             结构化行差异：hunks/真实行号/精确增删计数、上下文半径 1、
                                超限输入的线性简化脚本与生成预算（纯计算，不读写文件）
      tools/read.rs             read：带行号内容、目录列表、本地图片读取（按模型模态门控）、截断与 next_offset
      tools/search.rs           search：ignore 遍历、正则/字面量、include glob、上限与超时
      tools/patch.rs            Codex 风格补丁纯解析模型（Add/Update/Delete/Move）
      tools/edit.rs             edit：补丁规划（路径校验）与逐个提交，多文件部分成功如实报告
      tools/write.rs            write：创建或完整覆盖、父目录创建、原子替换
      tools/lock.rs             按规范化路径的短时写锁（不做全局串行）
      tools/output.rs           format_for_model / to_summary / to_result_json 三合一呈现
      tools/output/file.rs      edit/write/失败结果的 JSON 形状、file_totals 与差异正文预算裁切
                                （512 KiB / 10,000 行，超限先裁正文再省略文件摘要）
      agent_loop/mod.rs         agent loop 纯编排：多步采样、ordinal 串行工具调度、取消与限额
      agent_loop/hooks.rs       `agent_loop` 内的 Hook 插桩辅助（PreToolUse/PostToolUse/Stop/PreModelRequest/PostModelRequest/Interrupt）
      hooks/                    Agent 运行时 Hook 引擎（14 事件、matcher/别名、protocol/output_parser/output_spill、
                                `command`/`mcp_tool`/`prompt`/`agent` 执行器与并发/异步调度池）
      agent_loop/executor.rs    生产执行器 `AgentTools`：文件走 spawn_blocking、进程走会话
                                ProcessManager、计划走校验 + 修订号；本轮停止集合
                                （不依赖 app/ui/event，文件 IO 经注入的 ToolExecutor）
      agent/mod.rs              agent 角色（Explorer/Executor）、工具面（Main/ExecMain/Explorer/Executor）与子 agent 控制契约
      agent/exec/               无头 CLI 执行模式（`lx-tui exec`）：零依赖参数解析与 stdin 合成（cli.rs）、
                                强类型 JSONL 事件与工具摘要映射（events.rs）、人类可读 stderr+stdout 分流与
                                JSONL 输出处理器（processor.rs）、无头宿主运行器与主轮事件循环（runner.rs）、
                                文件变更持久化桥（mutation.rs）、子 agent 池状态与控制入口及子轮装配/结算
                                （subagent/{mod,turn,settle}.rs）；单元测试按被测模块拆在
                                tests/{cli,processor,events,runner,subagent}_tests.rs
      web/                      AI Web 三站点（DeepSeek / Gemini / Grok）驱动：行协议解析与脚本组装（mod.rs）、
                                共享 DOM → Markdown 序列化器（dom_markdown.js）及各站点嵌入式脚本
                                （详见 `docs/web/web-deepseek.md`、`docs/web/web-gemini.md`、`docs/web/web-grok.md`）
    settings/                   设置与命令文件持久化，及本地回环设置 Web 服务
      commands.rs               自定义命令 Markdown 文件的读写
      docs_commands.rs          全局 Docs `/` 自定义纯 Markdown 命令存储（`command/docsMD`）
      service.rs                回环 HTTP 服务：静态设置页、JSON API 与事件投递（路由 async，禁止在运行时内再建运行时）
      service/docs_commands.rs  Docs `/` 自定义纯 Markdown 命令 HTTP API（`/api/docs-commands*`）
      service/models/           模型设置与 Quick Connect API：GET/PUT `/api/models/settings`、POST `/api/models/fetch`（mod.rs）、
                                `/api/models/connect/*` 预设保存/断开与 OAuth 授权流（connect.rs）
      service/usage.rs          模型用量统计看板 API：GET `/api/usage/overview` 与 GET `/api/usage/logs`
      service/hooks.rs          Runtime Hooks 设置 API：`/api/hooks*`（三层视图、用户/项目写入、启停、信任审批与校验，仓库只读）
      service/ai_web.rs         AI Web 提示词注入配置 API：`GET/PUT /api/ai-web`（三站点开关与提示词校验/落盘）
      service/todo.rs           Todo 看板 API：GET `/api/todo/overview`（含优先级分布）、GET `/api/todo/items` 与 GET `/api/todo/home`（Home 摘要）
    platform/                   OS 专属实现（剪贴板、会话图片归档与 30 天 GC、日志目录推导 log.rs、鼠标捕获与指针形状、默认 shell、进程目录/argv 探测 process.rs、打开浏览器、文件/目录权限、随机数填充、原子文件替换）
  tests/                        集成测试（web_assets.rs：脚本语法、加载顺序与 DOM id 契约）
  scripts/                      开发与维护脚本，按需创建
  assets/                       浏览器前端资源（HTML/CSS/JS），经 include_str! 嵌入二进制
    web.html                    统一 Web 控制台结构（Home / Settings / Usage / Todo 单文档）
    web.css                     全局外壳、Home、共享 toast、统一滚动条、全局 hidden、加载遮罩与骨架原语
    web.js                      共享核心（token/DOM/toast/select）、hash 路由、主题切换、懒初始化与全局加载编排
    theme.css                   可选 Glass 主题：令牌、壁纸与 `html[data-theme="glass"]` 覆盖
    home.js                     Home Todo 摘要卡：读取 `/api/todo/home`、渲染计数与条目、转交 Todo 搜索
    settings.css                Settings 视图样式（按 media 挂起）
    settings.js                 设置页骨架、侧栏分组、操作条与 General 业务
    settings_commands.js        设置页 Right Panel -> Prompt 自定义斜杠命令视图脚本
    settings_docs.js            设置页 Right Panel -> Docs 全局纯 Markdown `/` 模板视图脚本
    settings_models_card.js     设置页模型卡片、单价、模态与思考等级编辑组件
    settings_models.js          设置页 Models 视图脚本
    settings_connect.js         设置页 Quick Connect 视图脚本
    settings_mcp.js             设置页 MCP 视图脚本
    settings_skills.js          设置页 Skills 视图脚本
    settings_subagents.js       设置页 Subagents 视图脚本
    settings_hooks.js           设置页 Hooks 视图脚本
    settings_ai_web.js          设置页 AI Web 视图脚本（DeepSeek / Gemini / Grok 提示词注入）
    usage.css                   模型用量统计看板样式（按 media 挂起）
    usage_charts.js             模型用量统计看板原生 SVG 图表渲染与格式化工具
    usage.js                    模型用量统计看板状态、筛选、汇总卡、表格与分页脚本
    todo.css                    Todo 看板样式（按 media 挂起，刻意与 usage.css 重复以保持视图隔离）
    todo_charts.js              Todo 看板原生 SVG 图表（日趋势、状态环图、优先级横条、分桶与 tooltip）
    todo.js                     Todo 看板状态、筛选、汇总卡、图表调用、表格与分页脚本
    oauth_callback.html         OAuth 浏览器回调结果页模板
```

以上为目标结构。未实现的能力不提前创建目录或空文件，`按需创建` 的目录同理。

## 模块职责

1. `app/`：唯一状态来源；`state.rs`/`state/` 只放数据结构（含窗格终端仿真状态与 lx 聊天会话状态），`update/` 只做状态转换；不得执行 IO、渲染或线程操作。`update/chat/` 实现 lx 聊天状态机（发送/流事件/终态/`/` 命令），只产生 `Effect` 与纯状态更新；展示历史唯一顺序来源是 `ChatMessageView::steps`（part 与工具步骤共用同一 `position`），由 `update/chat/view.rs` 从 DB 的 parts 与 tools 按 position 合并。
2. `tiling.rs`（根级）：BSP 平铺模型与几何计算，`pane_rects` / `pane_inner_size` / 方向导航等均为纯函数，可直接用 `Rect` 单元测试。
3. `ui/`：接收 `&AppState`（及其只读派生）绘制；`layout.rs` 负责屏幕区域划分，`left_panel/`、`right_panel/` 与 `main_content/`（终端网格在 `main_content/panes.rs`）按容器职责分派并写入 `Buffer`，均为纯渲染；lx 页的聊天历史（`main_content/lx/history.rs`，工具步骤行在 `main_content/lx/history/tool.rs`，单行摘要、样式 token 取自 `ui::style`）、消息底部通知（`main_content/lx/notice.rs`）、状态（`main_content/lx/status.rs`，绘制在输入框下方、窗格底边框上方）按职责拆分，命中几何与绘制共享纯布局函数（工具卡片行数由同一 `tool::rows` 单一口径给出：普通文件工具 2 行、进程卡片存活 3 行/终态 2 行、带差异正文的文件卡片按预览/展开可变）。聊天历史的命中函数集中在 `main_content/lx/history_hit.rs`（置顶跳转、回到底部、工具卡片点击面 `card_target_at` 与折叠内容 hover 区 `fold_target_at`、滚动条与行数），`lx.rs` 只保留页面布局与绘制。
4. `event/`：唯一事件循环；tokio `select!` 收敛键盘、PTY 输出与定时事件为 `app` 行为调用与窗格写入，并做帧节流。`event/chat/` 是 lx agent 轮次的唯一编排者：启动 agent turn、按 `RequestKey` 过滤过期事件、并处理工具调用的 BeginTool/FinishTool 握手（DB pending/running/结果落库 → 状态 → 回执）；可见窗格的 pending 只在该帧绘制完成后才推进 running 并回执 ticket。
5. `input/`：终端事件到应用行为的映射与按键编码；`encode.rs` 为纯函数，按键判断不得散落在 `ui/` 组件中。
6. `terminal/`：终端仿真状态机（alacritty_terminal 封装）；字节进、画面出，不触碰 IO、不依赖其他模块状态。
7. `pty/`：真实进程会话；唯一允许持有 `portable-pty` 句柄与读线程的模块；窗格 shell 按所属工作区 cwd 启动。
8. `git/`：唯一执行 git 命令的模块（`git worktree list --porcelain` 的查询与解析）；由事件层在后台线程调用，app 只接收转换后的纯数据。
9. `db/`：唯一使用 rusqlite 的模块：SQLite 初始化与 `PRAGMA user_version` 迁移（`migration.rs`，含 v4~v42：涵盖早期结构演进、v35 工作区布局表、v41 消息附件表扩展与 v42 `workspace_agent` 终端会话绑定列）；路径解析（`paths.rs`）生产 `~/.lx-t/db/lx.db`、开发 `~/.lx-t-dev/db/lx.db`，开发环境在 linked worktree 内隔离为 `db/worktrees/<目录名>-<路径哈希>/lx.db`（worktree 根由入口结合 `CARGO_MANIFEST_DIR` 解析，db 层不依赖 git；同源嵌套窗格继承 `LX_TUI_HOST_DB`）；工作区信任读写、提示词与文件夹 CRUD（含 2 层嵌套约束与级联删除）、聊天会话/消息/内容块 CRUD 与按序加载（`chat/mod.rs`）、工具调用状态机与时间线位置分配（`chat/tools.rs`）、会话进程元数据（`chat/process.rs`，工具结果体保持不可变）、本地命令消息事务与 revision 单调校验（`chat/user_shell.rs`）以及外部 Agent 本地 SQLite 只读查询（`external_agents.rs`）；`service.rs` 是事件循环持有的同步受控服务，执行 app 层 `Effect` 出箱并惰性载入提示词树，启动恢复由事件层按 session guard 执行；app 层保持纯内存，禁止直接触碰 rusqlite。
10. `tui/`：终端生命周期（原始模式、备用屏幕、括号粘贴、恢复与 panic 保护）与光标去重后端（`QuietCursor`：按物理状态去重下发 Hide/Show/MoveTo）；退出、panic 与终止信号时必须恢复终端状态。
11. `config/`：配置结构、默认值与校验；`ai.rs` 承载模型配置（`config/ai.json`）的类型、校验与原子保存；配置只读写本项目数据根（`~/.lx-t[-dev]/config/ai.json`），不读取 lx-agent 的 `~/.lx`；配置变更不直接改运行时状态，交由 `app` 行为处理。
12. `settings/`：设置与命令文件持久化（`settings.json`、自定义命令 Markdown 文件）及本地回环设置 Web 服务；`service.rs` 只监听 `127.0.0.1` 并带每次运行随机 token，静态资源（`page.rs` 以 `include_str!` 加载 `assets/`，经独立路由提供）与 JSON API 共用一套存储函数；`service/models.rs` 提供模型设置的脱敏 GET、原子 PUT 与远端发现 POST，状态变更经事件投递回 `event` 循环。
13. `chat/`：流式聊天协议适配，唯一使用 `reqwest` 的模块：统一纯数据事件（`events.rs`）、可增量 SSE 帧解析（`sse.rs`）、thinking 标签状态机（`thinking.rs`）、`lx` 身份提示（`prompt.rs`）、五种 transport 的请求/解码（`transport/`，其中 `transport/tools/` 统一七工具 wire 形状、历史 call/result 归并与跨帧参数缓冲）、请求执行与取消（`client.rs`，含“已产生工具输入即不重试”的重试闸门）与上下文装配（`context/`：完整轮次分组、`parts`/`tools` 按 position 合并为有序 `ModelItem`、整轮预算裁剪与单条结果 64 KiB 回放上限，`turns` 与 `items` 两视图同源）；`chat/agent_loop/` 是 agent loop 纯编排（多步采样、按 ordinal 串行调度工具、取消与步骤/调用上限），只依赖纯数据事件与 `db::chat` 记录类型，持久化与状态经注入的 `AgentHost` 由事件层回复；`chat/tools/` 是文件工具执行层（`read`/`search`/`edit`/`write` 与 Codex 风格补丁引擎）：相对路径以调用方冻结的 `ToolContext::cwd` 为基准、同步阻塞（由调用方 `spawn_blocking`）、只返回结构化结果，`format_for_model`/`to_summary`/`to_result_json` 是唯一三种呈现口径；工具层不触碰 Git 索引/分支/暂存区/提交，写文件经 `platform::write_file_atomic` 原子替换并按规范化路径加短时写锁。不依赖 `app`/`ui`/`event`。
14. `platform/`：OS 专属代码唯一落点，按 `#[cfg(...)]` 门控（含文件/目录权限收紧、原子文件替换 `write_file_atomic`/`rename_over`）；核心模块不得出现裸 OS 分支。
15. `tests/`：跨模块集成测试；单元测试体严格镜像生产模块结构，下沉到对应子模块的 `tests.rs` 或子场景测试模块中，由主文件的 `#[cfg(test)] mod tests;` 引入，不集中堆积在父模块根部。
16. `assets/`：浏览器前端资源，HTML/CSS/JS 分文件维护，经 `include_str!` 编译进二进制并按独立路由提供，遵循 `html-assets.md`。
17. `cli/`：全功能无头 CLI 入口与领域子命令编排（`session`、`prompt`、`todo`、`workspace`、`model`、`mcp`、`skill`、`command`、`subagent`、`settings`，以及委托 `chat::agent::exec` 的 `exec`）；每个领域按“参数解析模块 + 执行子模块”（`exec.rs`、`session/{views,ops}.rs`）拆分，`context.rs` 的 `WorkspaceContext` 统一提供 `cwd`/`workspace`/`checkout_path` 解析、数据库打开、`is_trusted` 信任门控与跨进程会话锁；复用 `db`、`config`、`settings`、`mcp`、`skills`、`git` 与 `platform` 的持久层能力，不初始化备用屏或原始模式。

## 依赖方向

```text
main -> 所有模块（只装配，不写业务）
cli -> app, chat, config, db, event, git, tiling, mcp, platform, settings, skills
       （event 仅复用 event::chat::rewind 的纯同步回滚入口）
event -> input, app, ui, tui, pty, terminal, git, db, settings, chat, agent_session
ui -> app（只读状态）, tiling（窗格几何）, terminal（只读网格）, agent_session（仅摘要只读类型）
input -> app（行为定义）, tiling（方向导航）
app -> tiling（平铺模型）, terminal（仿真状态）, config, db（仅记录类型转换，无 IO）, chat（事件类型）, agent_session（纯命令拼接/摘要类型，无 IO）
agent_session -> detect（AgentKind）, tiling（PaneId）, db::external_agents（只读 SQLite 查询）与标准库/serde_json/shlex（不依赖 app/ui/event）
pty -> tiling（PaneId）
git -> 仅标准库
db -> 仅 rusqlite、git（仅 paths::active_or_default_db_path 兜底）与标准库
chat -> db（仅记录类型转换）, config（模型快照）, platform（原子写）, serde/reqwest 与标准库
settings -> config, commands 存储与标准库 / tokio（不含 app、ui、event 实现）
terminal -> 仅 alacritty_terminal / vte 与标准库（纯，无 IO）
tui -> 仅 crossterm / ratatui
tiling -> 仅 ratatui 几何类型与标准库
config -> 仅标准库（serde/serde_json）, platform（原子保存权限）
platform -> 仅标准库与 OS 依赖
```

> `app` 不得引用 `ui` 的渲染几何；app 实际使用的 prompt/列表纯几何放在 `app/prompt/geometry.rs`，UI 从 app 重导出。既有 `app -> ui::text` 等只读常量引用属于历史债，新增代码不得继续扩大。

- `app/` 不得导入 `ui`、`input`、`event`、`pty`、`tui`、`git`。
- `ui/` 不得修改状态、不得执行 IO、不得依赖 `pty`、`tui`、`event`。
- `terminal/` 保持纯内存：不得使用 `std::io`、线程或 `pty`。
- `input/` 不得依赖具体终端实例；按键编码只依赖传入的 `TermMode`。
- 禁止跨模块深层导入实现文件；模块对外只暴露 `mod.rs` 中 `pub use` 的公开能力。
- 禁止因“可能复用”创建空的模块、目录或抽象层。
