# Web Home 仪表盘与 TUI Todo 日/周切换器 — 任务清单

- **分支**：`feature/web-home-dashboard`（已合并至 `dev` `569e4c33`，worktree / 分支 / 隔离库已清理）
- **设计参考**：`docs/feature/web-home-dashboard/design.md`
- **审查记录**：`docs/feature/web-home-dashboard/review.md`

---

## P1：后端 `/api/home` 只读聚合与 DB 查询

- [x] `src/db/usage/queries.rs` + `tests.rs`：新增 `Database::local_day_start_ms` 并补齐本地日期分桶测试
- [x] `src/settings/service/{mcp,skills,sandbox,subagents,page,handlers}.rs`：抽取只读概览快照并注册 `/api/home` 与静态资源路由
- [x] `src/settings/service/home.rs` + `home/tests.rs`：实现 52 周热力图、7d/30d 用量、Todo 摘要/焦点队列与 Settings 脱敏概览

## P2：Editorial 首页与 Default / Glass 主题严格分离

- [x] `assets/web.html`：落地 Editorial `#view-home`（无框 Hero + 4 格 KPI + 全宽 52 周热力图 + 7:5 焦点区），保留大像素 Logo，移除旧 3 张跳转卡
- [x] `assets/home.css`：对齐 `Settings`/`Usage`/`Todo` 默认黑白灰直角风格，严格不含 Glass / `backdrop-filter` 规则
- [x] `assets/theme.css`：收口全部 `html[data-theme="glass"]` Home 覆盖（透明壁纸、20px 磨砂卡、微光徽标、胶囊按钮、圆角热力图）
- [x] `assets/home.js` + `assets/home_charts.js` + `assets/usage.js` + `assets/todo.js`：驱动首页渲染、`Tokens/Requests`、`7d/30d` 与下钻 `#/usage` / `#/todo`
- [x] `docs/standards/html-assets.md` + `src/settings/service/tests.rs`：同步资源清单与防主题混用断言

## P3：TUI 右侧面板 Todo 日/周切换器

- [x] `src/ui/text/todo.rs` + `src/ui/right_panel/todo/schedule.rs`：周感知带 `‹`/`›` 切日（±1 天），分割线右上角 `< DD-DD >` 翻周（±1 周，窄屏退化为 `DD-DD`）
- [x] `src/app/state/todo/schedule.rs` + `src/app/update/todo.rs` + `src/app/update/todo/key.rs` + `src/event/mouse/press.rs`：接通 `shift_todo_day` / `shift_todo_week`、鼠标命中与 `[` / `]` 快捷键
- [x] `src/ui/right_panel/todo/tests/schedule.rs` + `src/app/update/todo/tests/schedule.rs`：补齐渲染、命中、窄屏退化与跨周步进测试

## P4：Code Review 与 P1–P3 修复（对应 `review.md`）

- [x] 全量 Review 后端、前端、TUI 与特性文档，输出 `docs/feature/web-home-dashboard/review.md`，并同步更新 `design.md` 与 `task.md`
- [x] **后端修复（P1-1 ~ P1-4、P2-5 ~ P2-6、P3-1）**：
  - [x] `home.rs` 单次加载 `ai.json`/`connect.json` 并在 `ai.json` 损坏时保留 `connect.json` 与 env 预设；去重 `enabled_providers`；统一 `HOME_TODO_ITEM_LIMIT = 6`；修正 `build_usage` 降级天数与 `compute_streaks` 跨度；用 `BaseRole::ALL.len()`；日志记录 DB 详细错误并脱敏响应；裁剪未消费的 `usage.daily` 与 `todo.priority` 冗余查询
  - [x] `handlers.rs` 将 `home::route` 移入 `tokio::task::spawn_blocking`
  - [x] `skills.rs` 新增只读 `catalog_readonly`（不写系统 skill、单次读 `skills.json` 并透错、测试隔离 `user_agents`）且 `home.rs` 过滤被遮蔽条目
  - [x] `mcp.rs` 上报损坏的已信任项目级 `mcp.json` 错误至 `home.rs` `settings.errors`
  - [x] `sandbox.rs` 消除 `get_sandbox` 二次扫 `rules/`，`home.rs` 将 `sandbox.warning` 归口入 `settings.errors`
  - [x] 按场景拆分 `src/settings/service/tests.rs`（每文件 < 1000 行），并在 `home/tests.rs` 与 `db/usage/tests.rs` 补全缺失边界与脱敏测试
- [x] **前端修复（P1-5 ~ P1-7、P2-1 ~ P2-3、P3-2）**：
  - [x] 首屏失败清除骨架、回退错误占位与 `Unavailable` 状态；`#home-todo-pct` 初始 `--`；标题标明 `Todo Completion (7d)`
  - [x] 移除 `homeToggleSegment` 的 `syncSegmentPills(true)` 恢复 Glass 弹簧滑块动画；`homeRenderHeatmap` 重绘前隐藏 tooltip；`web.js` 补全局 `Escape` 关闭 tooltip
  - [x] `home_charts.js` 按主题动态输出 `<rect>` `rx`/`ry` 并在 `applyWebTheme` 重绘；严格校验日期键、更新注释、消除硬编码色值
  - [x] `home.css` 修正 `--z-tooltip: 200`、令牌化 `--home-starting`、修复 `.home-sys-val` 省略号；`theme.css` 对齐 `.home-kpi-top` 高度
  - [x] `home.js` 补 `MCP` `starting` 文案与错误态清 `title`；`usage.js` / `todo.js` 清理防抖定时器并同步下钻 Tab 状态
- [x] **TUI Todo 修复（P2-4）**：
  - [x] `todo.rs` `write_cell` 先 `cell.reset()` 消除 `<` / `>` 残留 `DIM`；`schedule.rs` 移除 `inner.width < 14` 提前返回
  - [x] `app/tooltip.rs` + `ui/tooltip.rs` + `ui/text/{todo,tooltip}.rs` 为 `<`/`>` 与 `‹`/`›` 接入 hover tooltip
  - [x] `press.rs` + `update/todo.rs` 补全 `todo_input_drag = false` 清理，并补充单元测试

## P5：精确验证与收尾

- [x] `node --check assets/web.js assets/usage.js assets/todo.js assets/home_charts.js assets/home.js`
- [x] `rtk cargo fmt --check`
- [x] `rtk cargo clippy --all-targets -- -D warnings`
- [x] `rtk cargo test --test web_assets`、`rtk cargo test --lib settings::service::`、`rtk cargo test --lib db::usage::`、`rtk cargo test --lib ui::right_panel::todo::`、`rtk cargo test --lib app::update::todo::`、`rtk cargo test --lib app::state::todo::`、`rtk cargo test --lib ui::tooltip`、`rtk cargo test --lib ui::text::`
- [x] 更新 `task.md` 与 `review.md` 修复状态，并经 `--no-ff` 合并至 `dev`（`569e4c33`，零冲突自动合并 `tests/web_assets.rs`，`dev` 侧验证全绿：`web_assets` 4、`settings::service` 83、`db::usage` 5、`ui::right_panel::todo` 41、`app::update::todo` 55、`app::state::todo` 20、`ui::tooltip` 16、`ui::text` 48）
- [x] 清理 `.worktrees/web-home-dashboard`、删除 `feature/web-home-dashboard` 分支及隔离库 `~/.lx-t-dev/db/worktrees/web-home-dashboard-53231c36`
