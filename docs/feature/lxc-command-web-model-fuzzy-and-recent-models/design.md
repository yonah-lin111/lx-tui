# `lxc` 独立启动命令、Web 设置页模型模糊筛选与 `/model` Recent 最近模型设计文档

> 状态：**已完成开发、Code Review（P0–P3 全部修复）并已合入 `dev` 主分支（已清理 worktree 与特性分支）**
> 关联文档：[task.md](task.md) · [review.md](review.md)
> 目标目录：`docs/feature/lxc-command-web-model-fuzzy-and-recent-models/`
> 参考基线：`/Users/yonah/projects/agent/opencode-v2`（`packages/tui/src/component/dialog-model.tsx`、`packages/tui/src/model-preference.ts`、`packages/cli-rs/crates/tui/src/dialogs/model.rs`）

---

## 1. 背景与目标

本次迭代包含三项相互解耦的高频体验升级：

1. **内嵌 `lx` 支持在任意非 `lx` 面板中启动（新增独立命令 `lxc`，内部面板同步切至 `lxc`）**
   - **现状**：`Cargo.toml` 仅有 `lx-tui` 与 `lx` 两个 `[[bin]]`（共享 `src/main.rs`）。在外部终端（Ghostty / iTerm2 / tmux / IDE 终端等未注入 `LX_TUI_PANE=1` 的环境）直接运行 `lx` 会启动完整的多工作区 `lx-tui`，用户只能敲 `lx chat` / `lx agent` 才能打开独立内嵌 `lx` 对话窗；而在 `lx-tui` 内部窗格中，New Agent、重启/恢复、布局持久化和 Web `/report` handoff 则依赖 `lx` + `LX_TUI_PANE=1` 隐式分流或 `<current_exe> chat`。
   - **目标**：新增专职独立命令 **`lxc`**（`[[bin]] name = "lxc"` + `scripts/lxc`），无论处于外部非 `lx` 面板还是 `lx-tui` 内部窗格，直接运行 `lxc`（及 `-C` / `-s` / `--entry` / `--report-file` 等参数）均启动独立内嵌 `lx` 对话窗口；同时 `lx-tui` 内部所有打开/重启/恢复内置 `lx` 的路径统一优先使用 `lxc`（PATH 未安装时自动降级到同目录 `lxc` → `'<host_exe>' chat`），并保留内部终端手敲 `lx` 时的 `LX_TUI_PANE=1` 防套娃兜底。
2. **Web 设置页模型选择器支持输入过滤与模糊匹配（对齐 `lx /model`）**
   - **现状**：`assets/web.html` 的所有下拉均为 `assets/web.js` 自绘 `createSelect()` 控件，不支持搜索过滤。模型列表一多，用户在 Settings > Model（Default / Title / Recap model）与 Settings > Subagents（Role model）中翻找模型效率很低。
   - **目标**：为自绘 `createSelect()` 扩展可选的 `searchable` 模式，1:1 复刻 `lx /model` 的 4 档模糊打分算法（精确 1000 > 前缀 800 > 子串 600 > 有序子序列 400），并接入 Settings 全部 4 个模型下拉框；兼容 Default 与 Glass 双主题（含 `.seg-pill` 滑动胶囊）以及 EN / 中文实时切换。
3. **`lx` `/model` 选择面板新增 `Recent` 最近模型分组（参考 `opencode-v2`，分组头彩色高亮）**
   - **现状**：`lx-tui` 已在 `config/ai.json` 中持久化维护 `recentModels`（上限 10 条、按 `provider + model` 去重并置顶，切换模型 / 发送消息 / `/resume` 时自动更新），但 `/model` 面板只按供应商平铺展示全量模型，没有利用该历史提供快速切换。
   - **目标**：参考 `opencode-v2` 的 `DialogModel`，在本地 `lx` `/model` 第一级无筛选词时顶部展示 **`Recent`**（最多 5 条可用最近模型）与 **`All models`**（自动剔除已在 `Recent` 中的项，彻底去重）两组；两个分组头使用醒目的暖黄色加粗高亮（`Color::Yellow + BOLD`），不可选中且方向键/鼠标点击自动跳过；用户输入任意搜索词后自动隐藏分组头并回落到全量扁平模糊匹配。

---

## 2. 已确认的设计边界（Grill Me 决策记录）

| 序号 | 所属需求 | 决策项 | 已确认结论 | 关键约束与不变量 |
|---|---|---|---|---|
| Q1 | 需求 1（`lxc`） | **新命令形态与名称** | 新增独立 `[[bin]]` **`lxc`** + `scripts/lxc`，内部面板打开内置 `lx` 也统一改用 `lxc` | 独立进程名 `comm = lxc`，`detect::identify_agent` 必须识别为 `AgentKind::Lx` |
| Q2 | 需求 1（`lxc`） | **内部窗格手敲旧 `lx` 的行为** | 保留 `LX_TUI_PANE=1` 防套娃保护（手敲 `lx` 仍打开独立 `lx`，不启动第二层工作区 TUI） | `lx` / `lx-tui` 的全部现有 CLI 子命令与外部 TUI 入口保持 100% 兼容 |
| Q5 | 需求 1（`lxc`） | **`lxc` 命令行参数策略** | `lxc` 专职启动独立内嵌 `lx`，直接接受 `chat` 全部参数（`lxc [-C DIR] [-s ID] [--entry MODE] [--report-file PATH]`），同时兼容 `lxc chat ...` / `lxc agent ...`、`-h/--help`、`-V/--version` | 不把 `lxc` 暴露为 `todo`/`model` 等无头子命令入口；恢复命令直接产出 `lxc --session <id>` |
| Q6 | 需求 1（`lxc`） | **`PATH` 未安装 `lxc` 时的内部兜底** | 三级优先级：`PATH` 中的 `lxc` → 宿主可执行文件同目录的 `lxc`/`lxc.exe`（且 mtime 不旧于宿主 exe）→ `'<host_exe>' chat` | 保证 `cargo run --bin lx-tui` 与无外部 PATH 的测试环境永不失败 |
| Q3 | 需求 2（Web 模糊下拉） | **启用范围** | Settings 全部 **4 个模型下拉框**：`#default-model-host`、`#title-model-host`、`#recap-model-host`、`#subagent-model-host` | Usage 页 `#filter-model` 与其余非模型下拉保持原样，零回归 |
| Q7 | 需求 2（Web 模糊下拉） | **匹配规则、空项与键盘交互** | 完全复刻 `lx /model` 4 档打分，同时匹配 `modelName`、`modelId`、`providerName`、`providerId` 与完整 `label` 取最高分；空查询保原序（含首项空值/继承项）；有查询时全量打分过滤不强行置顶空项；无匹配显示不可点 `No matching models`；展开聚焦搜索框、`↑↓/Enter/Esc/Tab` 完整支持 | 兼容 Default 与 Glass 双主题；搜索框固定顶部不随选项滚动；中英文切换时 placeholder 与空态文案即时刷新 |
| Q4 | 需求 3（`/model` Recent） | **分组结构与去重规则** | 对齐 `opencode-v2`：无筛选词且有可用最近模型时，顶部显示 `Recent` 分组，下方显示 `All models` 分组（去重，不在两组重复出现）；输入筛选词后隐藏分组头、退回全量扁平模糊匹配 | 仅在 `ModelPickerStage::Models` 生效；`Variants` 第二级永不分组、永不过滤 |
| Q8 | 需求 3（`/model` Recent） | **条数上限、分组头高亮配色与范围** | `Recent` 最多展示 **5 条**（`ai.json` 底层仍保留最多 10 条用于供应商被删/禁用时补位）；`Recent` 与 `All models` 分组头使用 **`Color::Yellow + BOLD`** 暖黄高亮；仅本地 `lx` `/model` 启用（`AiWeb` / `OpenClaw` / `for_provider` 不启用） | 分组头不可选中、无 `❯`、点击返回 `None`、方向键平滑跨越；同时修复过滤/重排下进入 `Variants` 时 `current_variant` 判定错位问题 |

---

## 3. 总体架构、模块拆分与行数红线预算

生产代码严格遵循单文件 ≤ 1000 行规范；针对接近红线的 `src/ui/main_content/lx/slash.rs`（994 行）与 `src/ui/text.rs`（995 行），通过独立子模块与已有子模块分流避免越界：

| 模块/文件 | 性质 | 现有行数 | 预计改动 | 改后行数 | 职责 |
|---|---|---:|---:|---:|---|
| `Cargo.toml` | 修改 | 101 | +5 | ~106 | 新增 `[[bin]] name = "lxc"`（共享 `src/main.rs`） |
| `scripts/lxc` | **新建** | 0 | +52 | ~52 | 开发态 `lxc` 包装脚本（支持 `LX_TUI_PANE=1` 宿主直通与外部自动构建 `lxc`） |
| `src/cli/mod.rs` | 修改 | 237 | +55 | ~292 | `argv[0]` 识别 `lxc`，新增 `parse_lxc_cli`，`parse_chat_with_cmd` 支持动态错误命令名 |
| `src/cli/help.rs` | 修改 | 466 | +28 | ~494 | 新增 `HelpTopic::Lxc`（`LXC_HELP`），更新 `ROOT_HELP` 与 `CHAT_HELP` |
| `src/pty/mod.rs` | 修改 | 542 | +167 | ~709 | 新增 `resolve_host_lxc_exe`、`ensure_pane_lxc_bin_dir`、`write_pane_lxc_shim`（含固化宿主回退）与 `append_dir_to_path_env`，在子 shell `PATH` 末尾注入 `<user_data_root>/bin`（不污染 `target/debug`） |
| `src/detect/mod.rs` | 修改 | 685 | +31 | ~716 | `launch_names(AgentKind::Lx)` 置顶 `"lxc"`；新增 `resolve_builtin_lx_command`（三级解析）；`installed_agents_with_builtin_lx` 统一用 `lxc` |
| `src/agent_session/mod.rs` | 修改 | 336 | +25 | ~361 | `build_resume_command` 识别 `lxc` 二进制直接输出 `lxc --session <id>`，旧 `lx` 带前置 flag 时将 `chat` 插在 `tokens[0]` 后；`strip_resume_args` 兼容 `lxc` |
| `src/app/update/pane/runtime.rs` | 修改 | 435 | -4 | ~431 | `resolve_fallback_agent_command(AgentKind::Lx)` 统一委托 `detect::resolve_builtin_lx_command()` |
| `src/event/chat/web/report.rs` | 修改 | 243 | +14 | ~257 | Web `/report` handoff 改用 `detect::resolve_builtin_lx_command()` 构造 `persisted_cmd` / `launch_cmd` |
| `src/db/service/layout.rs` | 修改 | 324 | +15 | ~339 | 恢复旧库中遗留的裸 `"lx"`/`"lx-tui"`/`"lx chat"`/`"lx agent"` 启动命令时，按 `resolve_builtin_lx_command()` 升级为 `lxc`（保留带自定义路径/参数的命令） |
| `assets/web.js` | 修改 | 766 | +189 | ~955 | 新增 `lxFuzzyScore` / `filterSelectOptions`；扩展 `createSelect` 支持 `searchable`、固定搜索头、IME 组合态与上屏回车防抖、键盘导航、i18n 更新与独立 `.select-options` 胶囊容器（`SELECT_MENU_CONFIG` 排除可搜索菜单） |
| `assets/settings_connect.js` | 修改 | 658 | +8 | ~666 | `defaultModelOptions()` 附带 `searchTerms`（`model.name`/`model.id`/`provider.name`/`provider.id`/`label`） |
| `assets/settings_models.js` | 修改 | 670 | +22 | ~692 | 3 个模型下拉开启 `searchable: true`，并在 `refreshModelI18n()` 更新搜索框/空态文案 |
| `assets/settings_subagents.js` | 修改 | 675 | +18 | ~693 | `subagentModelSelect` 开启 `searchable: true`、填充 `searchTerms` 并在 `onWebLangChange` 刷新文案 |
| `assets/settings.css` | 修改 | 496 | +22 | ~518 | Default 主题 `.select-menu-searchable`、`.select-search-wrap`、`.select-search`、`.select-options`、`.select-empty` |
| `assets/theme.css` | 修改 | 818 | +30 | ~848 | Glass 主题可搜索下拉菜单、搜索框与 `.select-options > .seg-pill` 适配 |
| `assets/i18n_dict.js` | 修改 | 1097 | +4 | ~1101 | 纯翻译字典新增 `Filter models…`、`No matching models`、`Filter…`、`No matches`（字典数据文件，非生产逻辑代码） |
| `src/app/state/lx/slash.rs` | 修改 | 824 | +117 | ~941 | `ModelPicker` 增 `recent: Vec<usize>`、`MODEL_PICKER_RECENT_LIMIT = 5`、`resolve_recent_indices`、`for_local`、`unfiltered_order`、`has_recent_sections`，`sync_models` 同步 `recent` 并按 `(provider, model)` 保持高亮不漂移 |
| `src/app/update/chat/slash.rs` | 修改 | 899 | +16 | ~915 | `open_model_picker` 注入 `recent_models` 并按 `filtered` 定位 `active`；修复 `current_variant` 判定为 `picker.current == picker.active_stage_index()` |
| `src/app/update/pane.rs` | 修改 | 987 | +8 | ~995 | `Variants` 按 `Esc` 返回 `Models` 时按原选模型在 `filtered` 中的位置恢复高亮 |
| `src/ui/style.rs` | 修改 | 463 | +8 | ~471 | 新增 `panel_section_header()`（`Color::Yellow + BOLD`） |
| `src/ui/text/chat.rs` | 修改 | 363 | +6 | ~369 | 新增 `LX_MODEL_SECTION_RECENT = "Recent"` 与 `LX_MODEL_SECTION_ALL = "All models"`（不触碰 995 行的 `text.rs`） |
| `src/ui/widgets/command_panel.rs` | 修改 | 837 | +6 | ~843 | `CommandPanelView` 增 `pub disabled_label_style: Option<Style>`（默认 `None`） |
| `src/ui/widgets/command_panel/items.rs` | 修改 | 485 | +10 | ~495 | `is_disabled` 非空态行在 `disabled_label_style` 为 `Some(s)` 时用 `s` 渲染 `Inline.label` |
| `src/ui/main_content/lx/slash_model.rs` | **新建** | 0 | +292 | ~292 | `/model` 与 `/agent` 共用分组渲染模型 `GroupedPanelModel`（`Recent` + `All models` 分组头、`vis_to_filtered`/`filtered_to_vis`、`viewport_to_vis` 与 `window_anchor` 标题防裁切） |
| `src/ui/main_content/lx/slash.rs` | 修改 | 994 | -101 | ~893 | 将 `SlashPanel::Model` 与 `OpenClawAgent` 渲染/命中逻辑委托给 `slash_model`，补齐 `rendered_labels` 同源测试辅助 |

> 数据库 Schema **零变更**（不涉及 `SCHEMA_VERSION` 递增与迁移）。

---

## 4. 需求一详细设计：独立内嵌 `lx` 命令 `lxc` 与内部面板统一接入

### 4.1 整体调用与分流链路

```
用户 / 内部窗格执行命令
  ├─> [argv[0] 为 lxc] 无论 LX_TUI_PANE 是否设置
  │     ├─> 无参 / -C / -s / --entry / --report-file -> CliAction::Chat(ChatCli) -> run_standalone_lx
  │     ├─> chat / agent [opts...]                   -> CliAction::Chat(ChatCli) -> run_standalone_lx（兼容）
  │     ├─> -h / --help                              -> CliAction::Help(HelpTopic::Lxc)
  │     └─> -V / --version / version                 -> CliAction::Version
  └─> [argv[0] 为 lx 或 lx-tui] 保持原逻辑
        ├─> 无参 + LX_TUI_PANE=1 -> CliAction::Chat(default)（防套娃兜底）
        ├─> 无参 + 外部终端      -> CliAction::Tui（完整工作区 TUI）
        └─> chat / agent / exec / model / ... -> 原有子命令路由
```

### 4.2 `Cargo.toml` 与 `scripts/lxc`

#### 4.2.1 `Cargo.toml`

新增第三个二进制入口 `lxc`，与 `lx-tui` / `lx` 共享 `src/main.rs`（零额外编译逻辑分裂）：

```toml
# 独立内嵌 `lx` 对话专用命令：无论是否在 lx-tui 窗格内，直接启动单窗口 `lx` Agent。
[[bin]]
name = "lxc"
path = "src/main.rs"
```

#### 4.2.2 `scripts/lxc`（关键边界：宿主直通时防止把 `-s` 错传给 `lx-tui`）

开发态用户可将 `scripts/lxc` 软链到 `PATH`（如 `~/.local/bin/lxc`）。在 `lx-tui` 内部窗格运行 `lxc` 时存在一个容易踩坑的边界：

- 当外层通过 `cargo run` 启动 `lx-tui` 且尚未单独构建 `target/debug/lxc` 时，`LX_TUI_HOST_EXE` 指向的是 `target/debug/lx-tui`（或 `target/debug/lx`）。
- 如果此时在内部窗格执行 `lxc --session ses_123`，`scripts/lxc` 若照搬 `scripts/lx` 直接 `exec "$LX_TUI_HOST_EXE" "$@"`，那么实际执行的是 `lx-tui --session ses_123`，会被 `lx-tui` 判为未知参数报错！

因此 `scripts/lxc` 的直通分支必须按以下规则处理：

```sh
#!/bin/sh
set -eu

# 运行在 lx-tui 窗格终端内时，默认直接复用外层同源二进制，避免受其他 worktree 编译态干扰。
# 若需在窗格内按当前 worktree 重编调试，可传 `LX_TUI_REBUILD=1 lxc`。
if [ "${LX_TUI_PANE:-}" != "" ] && [ "${LX_TUI_PANE:-}" != "0" ] \
    && [ "${LX_TUI_REBUILD:-0}" != "1" ] \
    && [ "${LX_TUI_HOST_EXE:-}" != "" ] && [ -x "${LX_TUI_HOST_EXE}" ]; then
    host_dir=$(dirname "$LX_TUI_HOST_EXE")
    host_base=$(basename "$LX_TUI_HOST_EXE")
    if [ "$host_base" = "lxc" ]; then
        exec "$LX_TUI_HOST_EXE" "$@"
    elif [ -x "$host_dir/lxc" ] && [ ! "$host_dir/lxc" -ot "$LX_TUI_HOST_EXE" ]; then
        exec "$host_dir/lxc" "$@"
    else
        # 宿主二进制为 lx / lx-tui（尚未编译同目录 lxc）：无参或直接传 chat 选项时显式补 `chat`，
        # 避免 `lx-tui --session <id>` 被当成未知顶级参数拒绝。
        case "${1:-}" in
        "" | -C | --cd | --cd=* | -s | --session | --session=* | --entry | --entry=* | --report-file | --report-file=*)
            exec "$LX_TUI_HOST_EXE" chat "$@"
            ;;
        chat | agent | -h | --help | -V | --version | version)
            exec "$LX_TUI_HOST_EXE" "$@"
            ;;
        *)
            exec "$LX_TUI_HOST_EXE" chat "$@"
            ;;
        esac
    fi
fi
```

非直通分支（外部终端直接执行 `lxc` 或 `LX_TUI_REBUILD=1`）则剥离宿主环境变量、执行 `(cd "$root" && cargo build --bin lxc --quiet)` 并 `exec "$target_dir/debug/lxc" "$@"`，保证在外部终端里进程 `comm` 恒为 `lxc` 且直接启动独立内嵌 `lx`。

### 4.3 CLI 参数解析（`src/cli/mod.rs` & `src/cli/help.rs`）

#### 4.3.1 `argv[0]` 判定与 `parse_lxc_cli`

在 `src/cli/mod.rs` 新增纯函数 `is_lxc_binary`（便于单元测试直接传 `["lxc", ...]`、`["/usr/local/bin/lxc", ...]`、`["C:\\bin\\lxc.exe", ...]` 覆盖全部平台）：

```rust
/// 判断 `argv[0]` 是否以独立内嵌对话命令 `lxc` 启动（忽略路径前缀、大小写与可执行扩展名）。
pub fn is_lxc_binary(argv0: &std::ffi::OsStr) -> bool {
    let raw = argv0.to_string_lossy();
    let basename = raw
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(&raw)
        .trim()
        .to_ascii_lowercase();
    let stem = basename
        .strip_suffix(".exe")
        .or_else(|| basename.strip_suffix(".cmd"))
        .or_else(|| basename.strip_suffix(".bat"))
        .unwrap_or(&basename);
    stem == "lxc"
}
```

在 `parse_cli_with_nested` 顶部拦截 `lxc`：

```rust
pub fn parse_cli_with_nested<I, T>(args: I, nested_pane: bool) -> Result<CliAction, String>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    if args.first().is_some_and(|argv0| is_lxc_binary(argv0)) {
        return parse_lxc_cli(&args[1..]);
    }
    // 以下是原有 lx / lx-tui 分流逻辑，保持不变
    ...
}

/// 解析独立命令 `lxc`：无参数与所有 chat 选项直接进入 `CliAction::Chat`，
/// 不受 `LX_TUI_PANE` 限制，同时兼容 `lxc chat ...` / `lxc agent ...` 与 `-h`/`-V`。
fn parse_lxc_cli(tail: &[OsString]) -> Result<CliAction, String> {
    let Some(first) = tail.first() else {
        return Ok(CliAction::Chat(ChatCli::default()));
    };
    let head = args::utf8(first)?;
    match head {
        "-h" | "--help" => Ok(CliAction::Help(HelpTopic::Lxc)),
        "help" => {
            if tail.len() > 1 {
                return Err("too many arguments for 'help'".to_string());
            }
            Ok(CliAction::Help(HelpTopic::Lxc))
        }
        "-V" | "--version" | "version" => {
            if let Some(extra) = tail.get(1) {
                return Err(format!(
                    "unexpected argument '{}'; run 'lxc --help' for usage",
                    args::utf8(extra)?
                ));
            }
            Ok(CliAction::Version)
        }
        "chat" | "agent" => parse_chat_with_cmd(&tail[1..], "lxc", HelpTopic::Lxc),
        _ => parse_chat_with_cmd(tail, "lxc", HelpTopic::Lxc),
    }
}
```

同时重构 `parse_chat` 为 `parse_chat_with_cmd(tail, cmd_name, help_topic)`：
- `lx chat` / `lx agent` 传入 `("lx chat", HelpTopic::Chat)`；
- `lxc` 传入 `("lxc", HelpTopic::Lxc)`；
- `src/cli/help.rs` 新增 `HelpTopic::Lxc` 与 `LXC_HELP` 英文帮助文案，并在 `ROOT_HELP` / `CHAT_HELP` 的 Notes 中说明可用 `lxc` 在任意外部或内部终端直接启动独立 `lx` 窗口。
- `src/main.rs` 报错前缀：按 `is_lxc_binary` 输出 `lxc: {err}` 或 `lx-tui: {err}`，避免用户在外部跑 `lxc --bad` 时看到令人困惑的 `lx-tui:` 前缀。

### 4.4 内部面板统一使用 `lxc` 启动与进程识别

#### 4.4.1 `src/detect/mod.rs`：区分「进程识别名」与「内置 `lx` 启动命令」

```rust
/// 启动与识别命令候选名（按优先级）：
/// `AgentKind::Lx` 以 `lxc` 为首选启动名，同时保留 `lx` / `lx-tui` 用于进程识别与旧会话兼容。
pub const fn launch_names(kind: AgentKind) -> &'static [&'static str] {
    match kind {
        AgentKind::Lx => &["lxc", "lx", "lx-tui"],
        AgentKind::OpenCode => &["opencode", "opencode2", "open-code"],
        AgentKind::Codex => &["codex"],
        AgentKind::Claude => &["claude", "claude-code"],
        AgentKind::Antigravity => &["agy", "antigravity", "antigravity-cli"],
    }
}

/// 推导内部面板打开内置 `lx` 的统一命令（三级回退，绝不返回裸 `"lx"`）：
/// 1. PATH 存在 `lxc` -> `"lxc"`；
/// 2. 宿主可执行文件同目录存在有效 `lxc`（且不旧于宿主 exe）-> 引号包裹的该 `lxc` 路径；
/// 3. 兜底 -> `'<host_exe>' chat`（保证单运行 `cargo run --bin lx-tui` 不失败）。
pub fn resolve_builtin_lx_command() -> Option<String> {
    resolve_builtin_lx_command_with(
        crate::platform::find_executable,
        std::env::current_exe().ok(),
    )
}

pub(crate) fn resolve_builtin_lx_command_with(
    mut find: impl FnMut(&[&str]) -> Option<(String, std::path::PathBuf)>,
    current_exe: Option<std::path::PathBuf>,
) -> Option<String> {
    if let Some((cmd, _)) = find(&["lxc"]) {
        return Some(cmd);
    }
    if let Some(lxc_exe) = crate::pty::resolve_host_lxc_exe(current_exe.clone()) {
        return Some(crate::platform::shell_quote_path(&lxc_exe));
    }
    let host_exe = crate::pty::resolve_host_lx_exe(current_exe)?;
    Some(format!("{} chat", crate::platform::shell_quote_path(&host_exe)))
}
```

**关键点：防止 `installed_agents_with_builtin_lx()` 命中 PATH 里的旧 `lx`！**
- 现状问题：若用户 PATH 同时有 `lx`（无 `lxc`），旧代码 `installed_agents_with` 会拿 `launch_names(AgentKind::Lx)` 匹配到 `"lx"`，随后 `with_builtin_lx` 看到 `AgentKind::Lx` 已存在就直接返回 `"lx"`，导致内部面板仍然用 `lx` 启动！
- 修正方案：
  1. `installed_agents_with` 在探测 `AgentKind::Lx` 时，**只探测 `["lxc"]`**（外部 4 个 Agent 仍查各自 `launch_names`），保证「PATH 仅装了 `lx`、没装 `lxc`」不会误产 `"lx"` 作为启动命令。
  2. `installed_agents_with_builtin_lx()` 调用 `with_builtin_lx_cmd(installed_agents(), resolve_builtin_lx_command())`：当 `AgentKind::Lx` 不在 `installed_agents()`（即 PATH 没有 `lxc`）时，在首位插入 `InstalledAgent { kind: AgentKind::Lx, command }`（可能是同目录 `lxc` 或 `'<host_exe>' chat`）。
  3. `identify_agent(process_name)` 仍遍历 `launch_names(kind)`，因此 `lxc`、`lx`、`lx-tui` 三种前台进程均被准确识别为 `AgentKind::Lx`。

#### 4.4.2 `src/pty/mod.rs`：新增 `resolve_host_lxc_exe`

```rust
/// 推导宿主同目录下的 `lxc`（Windows 为 `lxc.exe`）可执行文件；
/// 要求文件可执行且修改时间不早于 `current_exe`，避免命中陈旧构建产物。
pub fn resolve_host_lxc_exe(current_exe: Option<PathBuf>) -> Option<PathBuf> {
    let exe = current_exe?;
    let sibling_name = if cfg!(windows) { "lxc.exe" } else { "lxc" };
    let dir = exe.parent()?;
    let sibling = dir.join(sibling_name);
    (is_executable_file(&sibling) && !is_older_than(&sibling, &exe)).then_some(sibling)
}
```

#### 4.4.3 `src/agent_session/mod.rs`：恢复命令智能省略 `chat`

```rust
/// 判断首 token 是否是专职独立对话二进制 `lxc`（无需再拼 `chat` 子命令）。
fn command_is_lxc_binary(tokens: &[String]) -> bool {
    tokens.first().is_some_and(|raw| {
        let base = raw
            .rsplit(['/', '\\'])
            .find(|part| !part.is_empty())
            .unwrap_or(raw)
            .trim()
            .to_ascii_lowercase();
        let stem = base
            .strip_suffix(".exe")
            .or_else(|| base.strip_suffix(".cmd"))
            .or_else(|| base.strip_suffix(".bat"))
            .unwrap_or(&base);
        stem == "lxc"
    })
}

// build_resume_command 中 AgentKind::Lx 分支：
AgentKind::Lx => {
    let tokens = split_command_tokens(&base);
    if command_is_lxc_binary(&tokens) || command_has_lx_chat_subcommand(&tokens) {
        format!("{base} --session {quoted}")
    } else {
        format!("{base} chat --session {quoted}")
    }
}
```

效果对比：
- `build_resume_command(AgentKind::Lx, "lxc", Some("ses_1"))` → `"lxc --session ses_1"`
- `build_resume_command(AgentKind::Lx, "'/path/to/lxc'", Some("ses_1"))` → `"'/path/to/lxc' --session ses_1"`
- `build_resume_command(AgentKind::Lx, "'/path/to/lx-tui' chat", Some("ses_1"))` → `"'/path/to/lx-tui' chat --session ses_1"`
- `build_resume_command(AgentKind::Lx, "lx", Some("ses_1"))` → `"lx chat --session ses_1"`（旧命令完全兼容）

#### 4.4.4 其余内部入口收口

1. **`src/app/update/pane/runtime.rs`**：`resolve_fallback_agent_command(state, AgentKind::Lx)` 直接改为：
   ```rust
   if kind == AgentKind::Lx {
       return crate::detect::resolve_builtin_lx_command()
           .unwrap_or_else(|| "lxc".to_string());
   }
   ```
2. **`src/event/chat/web/report.rs`**：Web `/report` handoff 打开新标签时改为：
   ```rust
   let persisted_cmd = crate::detect::resolve_builtin_lx_command()
       .unwrap_or_else(|| "lxc".to_string());
   let launch_cmd = format!(
       "{persisted_cmd} --entry {} --report-file {}",
       target_entry.cli_name(),
       crate::platform::shell_quote_path(&handoff_path)
   );
   ```
   （无论是 `"lxc"`、`"'/path/to/lxc'"` 还是 `"'/path/to/lx-tui' chat"`，追加 `--entry ... --report-file ...` 全部天然合法！）
3. **`src/db/service/layout.rs`**：恢复旧数据库记录的 `PersistedAgentSlot::Terminal` 时，若 `kind == AgentKind::Lx` 且 `base_command` 属于裸 `"lx" | "lx-tui" | "lx chat" | "lx-tui chat" | "lx agent" | "lx-tui agent"`，自动升级为 `crate::detect::resolve_builtin_lx_command().unwrap_or_else(|| "lxc".to_string())`（保留自定义路径或额外参数命令），使老工作区重启后自动迁移到 `lxc`。
4. **内部 PTY 自动兜底 `lxc` shim（`src/pty/mod.rs`）**：`PtySession::spawn_with_host` 通过 `ensure_pane_lxc_bin_dir` 始终将 `<user_data_root>/bin`（仅含原子写入的 `lxc` / `lxc.cmd` shim，绝不暴露 `target/debug` 整目录）追加到子 shell `PATH` 末尾；shim 优先复用 `LX_TUI_HOST_EXE`（及其同目录新鲜 `lxc`），缺失时回退到固化宿主路径，确保任意新建工作区或内部终端在未手动安装 `lxc` 到系统 PATH 时输入 `lxc` 立即可用。
5. **`src/app/state/workspace_layout.rs` & `src/event/session.rs`**：因 `launch_names(AgentKind::Lx)[0]` 已是 `"lxc"`，所有缺省回退自动切换为 `"lxc"`。

---

## 5. 需求二详细设计：Web 设置页模型下拉输入过滤与模糊匹配

### 5.1 布局与交互草图（Default / Glass 双主题兼容）

```
┌Google / Gemini 4 Neon ──────────── [v]┐
└───────────────────────────────────────┘
┌───────────────────────────────────────┐  <- .select-menu.select-menu-searchable
│ [ Filter models...                  ] │  <- .select-search-wrap > input.select-search (固定顶部)
├───────────────────────────────────────┤
│ > Google / Gemini 4 Neon              │  <- .select-options (独立滚动区 + .seg-pill 宿主)
│   Anthropic / Claude Sonnet 4         │
│   OpenAI / GPT-5                      │
└───────────────────────────────────────┘
```

### 5.2 模糊匹配算法（1:1 对齐 `lx /model`）

在 `assets/web.js` 中实现与 `src/app/state/lx/slash/parse.rs::command_score` 及 `ModelPicker::refilter` 完全一致的纯函数：

```javascript
// 1:1 复刻 lx `/model` 模糊打分：精确(1000) > 前缀(800) > 子串(600) > 有序子序列(400)。
function lxFuzzyScore(rawTarget, rawQuery) {
  const query = String(rawQuery || '').trim().toLowerCase();
  if (!query) { return 100; }
  const name = String(rawTarget || '').toLowerCase();
  if (!name) { return null; }
  if (name === query) { return 1000; }
  if (name.startsWith(query)) { return 800; }
  if (name.includes(query)) { return 600; }
  // 按 Unicode 码点迭代，避免代理对被拆断。
  const targetChars = Array.from(name);
  const queryChars = Array.from(query);
  let pos = 0;
  for (let i = 0; i < queryChars.length; i++) {
    const needle = queryChars[i];
    let found = false;
    while (pos < targetChars.length) {
      if (targetChars[pos++] === needle) {
        found = true;
        break;
      }
    }
    if (!found) { return null; }
  }
  return 400;
}

// 对选项的多个可搜字段取最高分，按分数降序、同分保持原序。
function filterSelectOptions(options, rawQuery) {
  const query = String(rawQuery || '').trim().toLowerCase();
  if (!query) { return options.slice(); }
  const scored = [];
  for (let i = 0; i < options.length; i++) {
    const opt = options[i];
    const terms = Array.isArray(opt.searchTerms) && opt.searchTerms.length
      ? opt.searchTerms
      : [opt.label];
    let best = null;
    for (let j = 0; j < terms.length; j++) {
      const score = lxFuzzyScore(terms[j], query);
      if (score !== null && (best === null || score > best)) {
        best = score;
      }
    }
    if (best !== null) {
      scored.push({score: best, index: i, opt: opt});
    }
  }
  scored.sort((a, b) => (b.score - a.score) || (a.index - b.index));
  return scored.map((entry) => entry.opt);
}
```

### 5.3 `createSelect()` 可搜索模式架构细节（关键：避免 Glass `.seg-pill` 错位）

`createSelect(host, config)` 新增 3 个可选配置：
- `searchable: boolean`（默认 `false`，非模型下拉 DOM 与行为 100% 不变）
- `searchPlaceholder: string`（默认 `webTranslate('Filter…')`）
- `emptyText: string`（默认 `webTranslate('No matches')`）

**关键结构设计（避免 `.seg-pill` 错位与滚动覆盖搜索框）**：
1. **非 searchable 下拉**：保持原有扁平结构 `.select-menu` 直接包含 `.seg-pill` + `.select-option`，由 `SELECT_MENU_CONFIG`（`selector: '.select-menu:not(.select-menu-searchable)'`）管理，避免全局刷新时向可搜索下拉重复注入第二枚 `.seg-pill`。
2. **searchable 下拉**：
   - `.select-menu` 追加 `.select-menu-searchable` 类（`display: flex; flex-direction: column; overflow: hidden;`）。
   - 内部两段：
     - `.select-search-wrap`（`flex: 0 0 auto`）：包含 `<input type="text" class="select-search" autocomplete="off" spellcheck="false">`。
     - `.select-options`（`flex: 1 1 auto; min-height: 0; overflow-y: auto; position: relative;`）：承载全部 `.select-option` 与空态 `.select-empty`。
   - `bindSegmentGroup(optionsBox, SELECT_OPTIONS_CONFIG)` 挂载在 `.select-options`（而非外层 `.select-menu`），其中 `SELECT_OPTIONS_CONFIG = {selector: '.select-options', item: '.select-option', active: '.select-option.active', vertical: true, fallback: false}`。
   - **为什么必须 `fallback: false`**：当用户输入的过滤词无任何命中时，列表只有 `.select-empty`，没有 `.select-option.active`，`fallback: false` 会让 `syncSegmentPill` 干净地将 `.seg-pill` 隐藏（`opacity: 0`），不会出现残留胶囊悬空。
3. **关键状态变量**：
   - `options`：全量选项（由 `setOptions` 写入；`current` 的合法性检查与按钮显示文本 `renderLabel()` 始终以全量 `options` 为准，绝不会因为搜索过滤掉当前值而误清空 `current`！）。
   - `query`：当前搜索词字符串（仅在菜单打开期间生效，`close()` 时自动清空）。
   - `visibleOptions`：经 `filterSelectOptions(options, query)` 计算出的当前可见选项。
   - `active`：在 `visibleOptions` 中的高亮下标（输入变化时重置为 `0`；打开时若 `current` 在 `visibleOptions` 中则定位到该下标，否则 `0`）。
4. **焦点与键盘流转**：
   - 点击按钮展开 `open()`：清空 `query` 与 `searchInput.value` → 重算 `visibleOptions` → `reposition()`（将 `maxHeight` 提升至 `Math.min(300, ...)` 给搜索框留出充裕的选项高度）→ `renderMenu(true)` → `searchInput.focus({preventScroll: true})`。
   - 按钮上按 `ArrowDown` / `ArrowUp` / `Enter` / `Space`：若未打开则 `open()` 并聚焦搜索框。
   - **IME 组合态保护（拼音/中文输入法）**：在 `createSelect` 闭包顶层维护 `searchComposing` 与 `searchCompositionEndedAt`；监听 `compositionstart` / `compositionend` / `blur`，并在 `close()` 与 `open()` 中重置状态避免中途关闭下拉导致卡死；`input` 在组合态期间跳过预编辑文本过滤；`keydown` 跳过 `searchComposing || evt.isComposing || evt.keyCode === 229`，并对 `compositionend` 后 80ms 内 macOS WebKit 补发的上屏 `Enter` 做防抖忽略，防止输入英文按回车上屏时误选模型。
   - `searchInput` 的 `keydown`：
     - `ArrowDown` / `ArrowUp`：`preventDefault()`，在 `visibleOptions` 范围内循环移动 `active`，调用 `renderMenu(false)` 触发平滑胶囊滑动与可视区滚动。
     - `Enter`：`preventDefault()`，若 `visibleOptions[active]` 存在则 `choose(visibleOptions[active].value, true)` 并把焦点还给 `button`。
     - `Escape`：`preventDefault()`，`close()` 并将焦点还给 `button.focus()`（同时 `stopPropagation()` 避免触发全局 Esc 误关其他浮层）。
     - `Tab`：`close()`，让浏览器自然移动焦点。
   - 鼠标移动/悬停：保持与现有 `.select-option` 一致（点击直接 `choose(opt.value, true)`）。
   - 外部 `document` 点击监听：`inst.menu.contains(evt.target)` 天然包含 `.select-search`，因此点击搜索框不会误关下拉。
5. **实例新增 i18n 更新方法**：
   - `setSearchPlaceholder(text)`：更新 `searchInput.placeholder` 与 `aria-label`。
   - `setEmptyText(text)`：更新 `emptyText`，若当前展开且无匹配则立即重绘空态行。

### 5.4 4 个 Settings 模型下拉接入清单

| 位置 | Host ID | 选项数据源 | `searchTerms` 内容 |
|---|---|---|---|
| Settings > Model > Default Model | `#default-model-host` | `defaultModelOptions()` (`assets/settings_connect.js`) | `[model.name, model.id, provider.name, provider.id, label]`；空项 `[{value: '', label: t('(none)')}]` |
| Settings > Model > Title Model | `#title-model-host` | 同上 | 同上 |
| Settings > Model > Recap Model | `#recap-model-host` | 同上 | 同上 |
| Settings > Subagents > Role Model | `#subagent-model-host` | `rebuildModelOptions()` (`assets/settings_subagents.js`) | `[m.label, m.model, m.provider, m.provider + ' / ' + m.model]`；继承项 `[{value: '', label: t('Inherit parent model')}]` |

### 5.5 样式与多语言契约

- **`assets/settings.css`**（仅 Default 主题，严格引用 CSS 变量，无硬编码色值）：
  - `.select-menu-searchable { display: flex; flex-direction: column; overflow: hidden; padding: 0; }`
  - `.select-search-wrap { flex: 0 0 auto; padding: 6px; border-bottom: 1px solid var(--border); background: var(--overlay); }`
  - `.select-search { width: 100%; padding: 5px 8px; border: 1px solid var(--border-strong); background: var(--field); color: var(--text); font: inherit; font-size: 12px; }`
  - `.select-search:focus { outline: none; border-color: var(--accent); }`
  - `.select-options { position: relative; flex: 1 1 auto; min-height: 0; overflow-y: auto; padding: 4px; }`
  - `.select-empty { padding: 8px 10px; color: var(--muted); font-size: 12px; text-align: center; user-select: none; }`
- **`assets/theme.css`**（所有 Glass 规则限定 `html[data-theme="glass"]`）：
  - `html[data-theme="glass"] .select-menu-searchable { padding: 0; }`
  - `html[data-theme="glass"] .select-search-wrap { padding: 6px 6px 5px; background: transparent; border-bottom: 1px solid var(--border); }`
  - `html[data-theme="glass"] .select-search { border-radius: 9px; background: rgba(255, 255, 255, .06); }`
  - `html[data-theme="glass"] .select-options { padding: 5px; }`
  - `html[data-theme="glass"] .select-options .seg-pill { top: 0; bottom: auto; left: 5px; right: 5px; width: auto; height: 0; border-radius: 9px; transition: transform .34s var(--spring-ease), height .34s var(--spring-ease), opacity .18s ease; will-change: transform, height; }`
- **`assets/i18n_dict.js`**：
  - `'Filter models…': '筛选模型…'`
  - `'No matching models': '无匹配模型'`
  - `'Filter…': '筛选…'`
  - `'No matches': '无匹配项'`

---

## 6. 需求三详细设计：`/model` Recent 最近模型分组（参考 `opencode-v2`）

### 6.1 视觉布局草图

无过滤词且存在可用最近模型时（顶部 `Recent` 最多 5 条 + 下方 `All models` 去重，两个分组头暖黄色加粗高亮）：

```
─────────────────────────────────────────────────────────────
 Model
  Recent                               (Color::Yellow + BOLD，不可选)
❯ Gemini 4 Neon      Google            (当前模型：蓝色 ❯ + 蓝色字)
  Claude Sonnet 4    Anthropic
  All models                           (Color::Yellow + BOLD，不可选)
  GPT-5              OpenAI
  DeepSeek R1        DeepSeek

↑↓ navigate · ↵ select · esc close
```

用户输入任意过滤词（如 `gem`）后，自动隐藏两个分组头，全量候选扁平模糊匹配：

```
─────────────────────────────────────────────────────────────
 Model
❯ Gemini 4 Neon      Google
  Gemini 2.5 Flash   Google

↑↓ navigate · ↵ select · esc close
```

特殊边界场景：
1. **无可用最近模型**（全新配置，或 `recentModels` 里的供应商全被禁用/删除）：不显示 `Recent` 与 `All models` 分组头，直接扁平展示全量模型（与现有体验一致，不出现空分组）。
2. **全部可用模型都在 `Recent` 中**（例如用户一共只配了 3 个模型且都用过，都在 `Recent` 里）：只显示 `Recent` 分组头 + 这 3 个模型，**不显示空的 `All models` 分组头**！
3. **非本地 `/model` 面板**（`AiWeb`、`OpenClaw`、`for_provider` 连接后单供应商选择）：`picker.recent` 为空，保持原扁平展示。

### 6.2 数据源与状态模型（`src/app/state/lx/slash.rs`）

复用已有的 `AiSettings.recent_models`（`ai.json` 的 `recentModels`，已由 `persist_default_model` / `remember_model_used` 自动更新，上限 `MODEL_RECENT_LIMIT = 10`）。

在 `src/app/state/lx/slash.rs` 中扩展 `ModelPicker`：

```rust
/// `/model` 面板 `Recent` 分组展示条数上限（`ai.json` 底层仍保留 10 条用于供应商移除/禁用时补位）。
pub const MODEL_PICKER_RECENT_LIMIT: usize = 5;

#[derive(Debug, Clone, PartialEq)]
pub struct ModelPicker {
    pub stage: ModelPickerStage,
    /// 第一级候选：启用的 provider × 其模型（含展示名）。
    pub candidates: Vec<ModelCandidate>,
    /// 最近使用且仍存在于 `candidates` 中的索引（按最近使用倒序去重，最多 `MODEL_PICKER_RECENT_LIMIT` 条）。
    /// 非本地面板（`AiWeb` / `OpenClaw` / `for_provider`）保持为空，不渲染 `Recent` 分组。
    pub recent: Vec<usize>,
    /// 当前生效的模型在 `candidates` 中的索引。
    pub current: Option<usize>,
    /// 当前生效的 variant 在第二级候选中的索引。
    pub current_variant: Option<usize>,
    /// 窗口状态（高亮/锚点/显式视口；索引空间为 `filtered` 可选条目下标，不含分组头）。
    pub window: PanelWindow,
    /// 过滤词（输入框全文快照）；空表示不过滤。
    pub filter: String,
    /// 过滤后的候选索引视图：
    /// - `Models` 无过滤词时：先 `recent`（最多 5 条），后其余未在 `recent` 中的候选（去重保原序）；
    /// - `Models` 有过滤词时：全量 `candidates` 按模糊分降序排列；
    /// - `Variants` 阶段：恒为 `0..variants.len()`。
    pub filtered: Vec<usize>,
}
```

核心方法设计：

```rust
impl ModelPicker {
    /// 从 `settings.recent_models` 解析当前可用且去重的最近模型索引（最多 5 条）。
    pub fn resolve_recent_indices(
        candidates: &[ModelCandidate],
        settings: &AiSettings,
    ) -> Vec<usize> {
        let mut out = Vec::with_capacity(MODEL_PICKER_RECENT_LIMIT);
        for item in &settings.recent_models {
            if out.len() >= MODEL_PICKER_RECENT_LIMIT {
                break;
            }
            if let Some(idx) = candidates.iter().position(|candidate| {
                candidate.selection.provider == item.provider
                    && candidate.selection.model == item.model
            }) && !out.contains(&idx)
            {
                out.push(idx);
            }
        }
        out
    }

    /// 构造本地全量 `/model` 面板：含 `Recent` 分组与去重后的 `All models` 顺序，
    /// 并把高亮初始定位到当前生效模型在 `filtered` 中的位置。
    pub fn for_local(settings: &AiSettings, current: Option<&ModelSelection>) -> Option<Self> {
        let candidates = Self::candidates(settings);
        if candidates.is_empty() {
            return None;
        }
        let recent = Self::resolve_recent_indices(&candidates, settings);
        let current_index = current.and_then(|selection| {
            candidates.iter().position(|candidate| {
                candidate.selection.provider == selection.provider
                    && candidate.selection.model == selection.model
            })
        });
        let mut picker = Self {
            stage: ModelPickerStage::Models,
            candidates,
            recent,
            current: current_index,
            current_variant: None,
            window: PanelWindow::default(),
            filter: String::new(),
            filtered: Vec::new(),
        };
        picker.filtered = picker.unfiltered_order();
        let active = current_index
            .and_then(|real| picker.filtered.iter().position(|idx| *idx == real))
            .unwrap_or(0);
        picker.window = PanelWindow::new(active);
        Some(picker)
    }

    /// 当前是否处于「展示 `Recent` 分组头」的无过滤态。
    pub fn has_recent_sections(&self) -> bool {
        matches!(self.stage, ModelPickerStage::Models)
            && self.filter.trim().is_empty()
            && !self.recent.is_empty()
    }

    /// 无过滤词时的完整候选视图顺序：`Recent` 置顶，下方 `All models` 自动剔除 `Recent` 项。
    pub fn unfiltered_order(&self) -> Vec<usize> {
        match &self.stage {
            ModelPickerStage::Variants { variants, .. } => (0..variants.len()).collect(),
            ModelPickerStage::Models => {
                if self.recent.is_empty() {
                    return (0..self.candidates.len()).collect();
                }
                let mut out = Vec::with_capacity(self.candidates.len());
                out.extend(self.recent.iter().copied());
                for idx in 0..self.candidates.len() {
                    if !self.recent.contains(&idx) {
                        out.push(idx);
                    }
                }
                out
            }
        }
    }
}
```

### 6.3 关键边界修正（`refilter` / `sync_models` / `Variants` 切换与 `Esc` 退回）

1. **`refilter(&mut self, query: &str)`**：
   - `Variants` 阶段保持原逻辑（清空 `filter`，`filtered = 0..len`）。
   - `query.trim().is_empty()` 时，改为 `self.filtered = self.unfiltered_order()`（恢复 `Recent` 置顶 + `All models` 去重），`self.clamp_window()`。
   - `query` 非空时，对全量 `self.candidates` 执行 `best_score(&[&candidate.model_name, &candidate.provider_name], &query)`，按 `(score desc, index asc)` 排序（自动退出分组态）。
2. **`sync_models(&mut self, settings, current_selection)`**：
   - 同步计算 `next_candidates`、`next_recent = Self::resolve_recent_indices(&next_candidates, settings)`、`next_current`。
   - 仅当 `self.candidates == next_candidates && self.recent == next_recent && self.current == next_current` 时返回 `false`；否则更新三者并按现有 `filter` 重算 `filtered`。
3. **修复 `current_variant` 判定 Bug（`src/app/update/chat/slash.rs:175`）**：
   - 原代码：`let current_variant = (picker.current == Some(picker.window.active))`（拿 `candidates` 原始下标对比 `filtered` 视图下标——此前搜索过滤后就存在隐患，引入 `Recent` 重排后必然错位）。
   - 修正为：`let current_variant = (picker.current.is_some() && picker.current == picker.active_stage_index())`。
4. **`Variants` 按 `Esc` 退回 `Models` 阶段（`src/app/update/pane.rs:408-417`）**：
   - 切回 `Models` 前记录刚才选中的 `model`（`ModelSelection`），调用 `picker.refilter(&query)` 恢复 `Recent` + `All models` 顺序后，通过 `picker.filtered.iter().position(|&idx| ...)` 精准定位回刚才点进来的那个模型（而不是盲用 `Variants` 阶段的 `window.active` 去索引模型列表！）。

### 6.4 渲染层与分组头颜色高亮设计

#### 6.4.1 `src/ui/style.rs` & `src/ui/text/chat.rs`

```rust
// src/ui/style.rs
/// 命令面板分组标题（如 `/model` 的 `Recent` / `All models`）：暖黄色加粗高亮，
/// 与 `accent()` 蓝色当前生效项、`text()` 白色普通项、`muted()` 暗灰次要信息形成清晰层次。
pub fn panel_section_header() -> Style {
    Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD)
}

// src/ui/text/chat.rs
/// `/model` 面板分组标题：最近使用与全部模型。
pub const LX_MODEL_SECTION_RECENT: &str = "Recent";
pub const LX_MODEL_SECTION_ALL: &str = "All models";
```

#### 6.4.2 `CommandPanelView` 扩展（`src/ui/widgets/command_panel.rs` & `items.rs`）

在 `CommandPanelView` 新增一个带默认 `None` 的字段，完全兼容所有 40+ 调用方：

```rust
/// 禁用行（如分组标题）的自定义主文案样式；`None` 时沿用默认 `style::muted()` 置灰。
pub disabled_label_style: Option<Style>,
```

在 `src/ui/widgets/command_panel/items.rs` 的 `render_items` 与 `render_item` 中：
- 区分整板空态占位（`view.hide_active_marker`，恒为 `style::muted()`）与单行禁用（`is_disabled`）：
  ```rust
  let disabled_style = if is_disabled && !view.hide_active_marker {
      view.disabled_label_style
  } else {
      None
  };
  ```
- 在 `CommandItem::Inline` 渲染 `label` 时：
  ```rust
  let item_label_style = if current {
      style::accent()
  } else if let Some(custom) = disabled_style {
      custom
  } else if placeholder {
      style::muted()
  } else {
      style::text()
  };
  ```
- 因为分组头 `is_disabled == true`，它仍满足：
  - 不绘制左侧 `❯`（`show_active` 为 `false`，`current` 为 `false`）；
  - 文本采用 `style::panel_section_header()`（`Color::Yellow + BOLD`）清晰高亮；
  - 其余面板（`/mcp` 禁用行、`/stop` 不可用动作、`/agent` 分组头）未传 `disabled_label_style`，完全维持原样。

#### 6.4.3 `src/ui/main_content/lx/slash_model.rs`（新建，解耦 994 行的 `slash.rs`）

参考 `OpenClawAgent` 的 `AgentPanelModel`，抽取通用的可见行映射结构（`GroupedPanelModel`）供 `OpenClawAgent` 和 `Model` 共用，或在 `slash_model.rs` 提供 `ModelPanelModel`：

```rust
pub(super) struct ModelPanelModel {
    pub labels: Vec<String>,
    pub previews: Vec<String>,
    pub disabled: Vec<bool>,
    /// 可见行下标 -> `picker.filtered` 下标（分组头为 `None`，点击/悬停返回 `None`）。
    pub vis_to_filtered: Vec<Option<usize>>,
    /// `picker.filtered` 下标 -> 可见行下标（供 `active` / `current` / `window` 换算）。
    pub filtered_to_vis: Vec<usize>,
}
```

构造规则（仅当 `picker.has_recent_sections()` 为真时构建 `Some(ModelPanelModel)`）：
1. 插入第 0 行：`label = text::chat::LX_MODEL_SECTION_RECENT`、`preview = ""`、`disabled = true`、`vis_to_filtered.push(None)`。
2. 遍历前 `recent_count = picker.recent.len()` 条 `picker.filtered`：逐条推入模型行（`disabled = false`），记录双向映射。
3. 若 `picker.filtered.len() > recent_count`（即还有不在 `Recent` 中的其余模型）：
   - 插入分组头行：`label = text::chat::LX_MODEL_SECTION_ALL`、`preview = ""`、`disabled = true`、`vis_to_filtered.push(None)`。
   - 遍历剩余 `picker.filtered[recent_count..]`：逐条推入模型行（`disabled = false`），记录双向映射。
4. **顶部标题防滚出细节（关键体验保障）**：
   - 当 `picker.window.viewport.is_none()` 且 `picker.window.active == 0`（高亮在 `Recent` 第一条，即 `vis_idx = 1`）时，`window_anchor` 设为 `Some(0)`（而不是 `Some(1)`），确保向上滚动回到首项时，顶部的 `Recent` 黄色分组头始终可见，不会被滚出视口上方！
   - 同理，当 `picker.window.viewport == Some(0)` 时，`window_start` 映射为 `Some(0)`（显示第 0 行 `Recent` 头）。
   - `SlashPanel::Model` 在 `slash.rs` 的 `layout` / `item_at` / `render_with_openclaw` 均走同一套 `ModelPanelModel` 映射，保证渲染、鼠标点击命中与滚轮视口 100% 一致。

---

## 7. 验证与风险清单

### 7.1 风险点与防范措施

| 风险点 | 触发场景 | 防范措施 |
|---|---|---|
| `scripts/lxc` 在窗格内直通 `lx-tui` 带 `--session` 报错 | `cargo run` 仅编了 `lx-tui` 未编 `lxc`，内部执行 `lxc --session s1` | `scripts/lxc` 检查宿主 basename 非 `lxc` 且无同目录 `lxc` 时自动前置 `chat` |
| `installed_agents_with_builtin_lx()` 仍返回 `"lx"` | 用户 PATH 已装 `lx` 但尚未装 `lxc` | `installed_agents_with` 查 `AgentKind::Lx` 仅查 `["lxc"]`，未命中则由 `resolve_builtin_lx_command` 回退同目录 `lxc` 或 `'<host_exe>' chat` |
| Glass 主题可搜索下拉 `.seg-pill` 错位或盖住搜索框 | 在搜索框输入筛选或滚动选项列表 | `.select-search-wrap` 与 `.select-options` 分离，`.seg-pill` 仅挂载在 `.select-options` 内，且 `fallback: false` |
| 搜索过滤掉当前选中项时误清空表单值 | 打开下拉输入无关字符再按 `Esc` 或外部 `setOptions` | `current` 合法性与按钮 label 始终校验全量 `options`，不校验 `visibleOptions` |
| `/model` 分组后进入 `Variants` 阶段高亮/当前项错位 | 从 `Recent` 组选中当前生效模型进入思考等级选择 | 修复 `slash.rs` 为 `picker.current == picker.active_stage_index()`；`Esc` 返回按选中模型重查 `filtered` 下标 |
| 单文件超过 1000 行规范红线 | `slash.rs`(994)、`text.rs`(995)、`pane.rs`(987) | 新建 `slash_model.rs`，常量放 `text/chat.rs`，控制每个受改生产文件 ≤ 1000 行 |

### 7.2 自动化验证命令

实施后按从窄到宽顺序执行：

1. **需求 1 专项测试**：`cargo test --lib -- cli:: detect:: agent_session:: pty:: app::update::pane::runtime`
2. **需求 2 专项测试**：`cargo test --lib -- settings::service::tests::page` + 若本机存在 `node`，执行 `web.js` 语法校验与 `lxFuzzyScore` / `filterSelectOptions` Node 单测
3. **需求 3 专项测试**：`cargo test --lib -- app::state::lx::slash app::update::chat::tests ui::main_content::lx ui::widgets::command_panel`
4. **全量编译（含 `lxc` 二进制）与规范校验**：
   ```bash
   cargo build --bins
   cargo fmt --check
   cargo clippy --all-targets -- -D warnings
   cargo test
   ```
5. **交互与外观人工确认**（由用户运行验证）：
   - 外部终端执行 `target/debug/lxc` 或 `./scripts/lxc`，验证无 `LX_TUI_PANE` 时直接启动独立 `lx` 对话窗；
   - `cargo run` 启动 `lx-tui`，在内部 New Agent / 重启 / 恢复验证打开内置 `lx` 使用 `lxc`（或兜底）；
   - 打开浏览器设置页（Default & Glass 主题、EN & 中文），验证 4 个模型下拉模糊过滤与键盘导航；
   - 在 `lx` 窗格输入 `/model`，验证 `Recent`（最多 5 条）与 `All models` 黄色加粗分组头、去重、方向键/鼠标跳过及模糊搜索退回扁平列表。
