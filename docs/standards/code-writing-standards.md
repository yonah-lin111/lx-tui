# 代码编写规范

本文定义 lx-tui 的 Rust 代码、错误处理、并发、依赖与验证规则。

## Rust 与注释

- 代码以 `cargo fmt` 输出为准，不允许未格式化提交。
- **不设单文件行数红线**：项目不限制单文件最大行数（已取消 1000 行等固定行数上限），不因文件行数触发拆分或评审告警；仅当模块职责边界清晰、拆分能实质提升可读性与内聚性时才拆文件。
- Clippy 必须全绿：`cargo clippy --all-targets -- -D warnings`；`#[allow]` 必须附注释说明原因，禁止用整文件 `#![allow]` 压制。
- 命名遵循 Rust 规范：类型与枚举 `UpperCamelCase`，函数、变量与模块 `snake_case`，常量 `SCREAMING_SNAKE_CASE`。
- 标识符、配置键与状态值使用英文稳定值；中文只用于代码注释与日志；TUI 用户可见文案一律英文，浏览器 Web 控制台默认英文且支持 EN / 简体中文切换（详见 `docs/standards/html-assets.md`）；禁止写入 Unicode 替换字符 `U+FFFD`。
- 公共项使用 `///` 文档注释说明职责与错误条件；内部逻辑使用简体中文单行注释，保持简洁。
- 所有用户可见文案集中在 `src/ui/text.rs`，禁止在组件或逻辑中硬编码字符串。
- 居中模态弹窗（`Overlay` 非 `Menu`）触发的 Toast 统一经 `app::update::show_toast_at(state, source_anchor, toast)` 分派：若触发时仍有模态弹窗在屏（含关闭二级弹窗/二级视图后退回一级弹窗），必须走全局 `AppState.toast`（`anchor: None`）；若点击/确认后已关闭全部模态弹窗（`state.overlay == None`），则落回打开该弹窗的源容器（`lx` 窗格落 `pane.lx.toast`、终端窗格落 `Some(pane_id)`、右侧面板落 `Some(state.prompt.id())`、左侧栏维持 `None`）。

## 模型提示词（模型可见文本）

- `lx` 的所有模型可见文本**一律用英文编写**，包括系统提示、工具描述与参数 description、工具错误消息、环境快照、压缩提示与注入的上下文包裹文本。中文只用于代码注释与日志；TUI 用户可见文案同样使用英文，浏览器 Web 控制台默认英文并支持 EN / 简体中文切换。
- 模型可见文本的唯一来源：系统提示在 `src/chat/prompt.rs`，工具规格在 `src/chat/tools/schema.rs`，压缩提示在 `src/chat/compact.rs`。禁止在请求装配处另行拼一段同义指令。
- 不提第三方品牌（`Codex`/`OpenAI`/`Anthropic` 等），不承诺项目没有的能力（沙箱、审批、MCP、图片）。
- **agent 身份名固定为 `lx`，不可变、不可配置**（`chat::prompt::AGENT_NAME` 是唯一来源）；禁止通过环境变量、命令行参数、设置项或模型输出去改名。提示首行必须与 `AGENT_NAME` 一致（有测试锁定）；确实要改名等于换 agent，必须同时递增 `PROMPT_VERSION`、更新提示正文/测试/文档。
- 系统提示的章节结构对齐 codex `base_instructions`（personality / language / AGENTS.md / responsiveness / planning / task execution / validation / ambition vs precision / progress / final message / tools / workspace）；改结构时同步改 `PROMPT_VERSION` 与对应测试。
- **中间正文阶段/发现驱动纪律**：`## Responsiveness` 要求多步任务首轮工具调用前最多 1 句简短方向说明（简单查询跳过），严禁播报常规 `read`/`search`/查图/`edit`/验证命令，推理留在 thinking 通道；仅在开启新主要阶段、具体发现、权衡/阻塞或计划变更时发 1 句更新。`## Presenting your work and final message` 要求最终回答必须完全自包含（不依赖先前进度播报）。
- 默认回复语言跟随用户当前输入的语言：提示中写明“不自作主张切换语言，只有用户明确要求才改用指定语言”，不得把某一种语言钉死为默认值。
- 提示是每次请求的固定开销：系统提示预算 12 KiB、含环境快照的完整提示 16 KiB，超限由测试拦截。
- **单条 system 消息不得超过 2000 长度单位，单位是 UTF-16 码元**（不是 Unicode 字符：代理跑在 JS 里，emoji 计 2）。实测 9router 的 CodeBuddy CN 执行器（`cbcn/*` 模型）会把超长 system 消息**整条替换**成中性提示，模型随即自称「混元 / AI 助手」，lx 的身份与全部规则失效。
- 发送侧统一走 `chat::transport::SystemPromptParts::split`：**首段**进各 transport 的原生 system 槽，**其余规则合并成一条** `user` 消息前置，用 `<system-instructions>` 包裹（形状对齐 opencode 的 `SystemPart` + `joinText` + `wrapSystemUpdate`）。不能都发 system——只有 OpenAI Chat 的多条 `messages` 会被逐条判定，Anthropic 的多 `text` block 与 Responses 的多 system 项都会被代理拼回一条再判长度；也不能拆成多条 user——扁平化后三种 transport 的 token 数完全一致，历史里只多一条消息。
- 包裹内部必须做 XML 元字符转义（`&`/`<`/`>`）：否则规则里出现 `</system-instructions>` 会提前闭合包裹，后续规则被降级成用户自由输入。
- 首段必须逐轮稳定（环境快照固定在 `tail`），否则每轮前缀都不同，上游 prompt cache 全部失效。

## 错误处理与日志

- 生产代码禁止 `unwrap()` / `expect()`；测试代码允许。
- 错误使用 `Result` 与 `?` 向上传播；`main.rs` 顶层统一记录并退出。
- 禁止吞错误；有意忽略错误时必须显式写出并附注释说明原因。
- 日志统一使用 `tracing`；禁止 `println!` / `eprintln!` 输出调试信息，禁止任何绕过 ratatui 直接写 stdout 的行为。
- 高频路径（输入、渲染、PTY 读取）禁止日志刷屏。
- 日志落盘：`~/.lx-t[-dev]/logs/lx-tui.log.YYYY-MM-DD`，按天轮转、保留 7 天；`LX_TUI_LOG_DIR` 可覆盖目录。所有入口（TUI / CLI 子命令）共用同一份日志，每行带 `role` 与 `pid`。
- 设置页的日志等级只作用于 `lx` / `lx_tui` target，第三方依赖固定 `warn`；`LX_TUI_LOG` 可写完整 `EnvFilter` 临时覆盖。保存设置后热更新，无需重启。
- 默认只记录请求元数据；prompt 正文、文件内容、工具参数与结果不得进入日志。原始请求/响应仅在设置页或 `LX_TUI_LOG_PAYLOAD=1` 显式开启时写入 `payload-YYYY-MM-DD.jsonl`，且必须脱敏 URL query、认证 header 与内联图片。
- `panic` 必须先写日志（message + `file:line:column`）再恢复终端；恢复顺序不得改变。

## 并发与事件

- 状态变更只在事件循环内发生；后台任务通过 channel 发送消息，禁止多线程直接修改 `AppState`。
- 渲染是纯函数：只接收 `&AppState`，禁止在渲染路径中修改状态、执行 IO 或阻塞。
- 文件、进程、网络等阻塞操作必须放入后台任务，不得阻塞事件循环。
- 持锁范围最小化；禁止跨 `.await` 持有同步锁。

## 依赖与平台

- 新增依赖必须有明确理由，先确认标准库与现有依赖无法覆盖；禁止为小功能引入重依赖。
- OS API 与平台行为必须在 `src/platform/` 内按 `#[cfg(...)]` 门控，核心模块不得出现 `cfg(target_os)` 分支。

## 测试与验证

- **测试必须写在外部文件，禁止内联测试体**：主文件只保留 `#[cfg(test)] mod tests;` 声明（测试辅助模块如 `test_hooks` / `test_support` 除外，可内联或外部声明但不得包含任何 `#[test]` 函数），测试体一律放同层 `tests.rs`（`mod.rs` 模块）或同名子目录 `tests.rs`（普通模块，如 `src/app/state.rs` → `src/app/state/tests.rs`）；同一模块的多个测试子场景放 `tests/` 子目录并由 `tests.rs` / `tests/mod.rs` 的 `mod <name>;` 引入。禁止在任何主文件中编写 `#[cfg(test)] mod tests { ... }` 内联测试块或内联 `#[test]` 函数；新增或迁移的测试模块不要使用 `#[path = "..."]` 或 `*_tests.rs` 非标准命名，统一按 `tests.rs` / `tests/<topic>.rs` 组织。集成测试放仓库根 `tests/`。
- `app/` 状态必须能在无终端、无 PTY 环境下构造并测试；`tiling.rs` 与 `ui/layout.rs` 等纯函数直接覆盖边界尺寸。
- 修复 bug 必须先补复现测试，再改代码。
- 修改完成后按影响范围执行：

```bash
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
```

受影响范围优先，提交前全量。TUI 交互与外观由用户运行 `cargo run` 自行确认。
