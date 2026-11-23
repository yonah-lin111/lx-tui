# Web 主题与顶栏调整：执行清单

- [x] `Config` 增加 `web_theme`（默认 `default`，校验 `default|glass`），JSON 读写与 `settings.json` 落盘。
- [x] `/api/config` 的 GET/PUT 与 `/api/state` 暴露 `web_theme`；只改主题不覆盖布局字段。
- [x] 页面响应注入 `<html data-theme="...">`，刷新首屏即为持久化主题。
- [x] 顶栏移除 `lx-tui` 文字，只留像素 logo；tab 紧邻 logo。
- [x] 顶栏最右侧新增主题 select（Default / Glass），自绘下拉，固定宽度。
- [x] 主题切换即时生效；保存失败回滚并 toast；迟到初始读取不覆盖手动选择。
- [x] 新增 `assets/theme.css`：iOS 液态玻璃令牌、渐变壁纸、SF Pro、圆角玻璃卡片、胶囊按钮/表格/提示层。
- [x] 动效对齐参考项目：tab 弹簧滑块、视图仅淡入、下拉菜单缩放入场、卡片/按钮 hover 过渡、reduced-motion 降级。
- [x] 顶栏与 range/provider 小 tab 统一胶囊滑块：hover 预览、离场回落选中项、文字颜色仅在选中态变化。
- [x] 设置页左侧竖向 tab 使用同一套滑块：hover 上下预览；按钮宽度扣除左右外边距，消除横向滚动条。
- [x] Select 菜单选项与 Commands/Provider/MCP/Skills/Subagents 列表复用竖向滑块：hover 预览、选中落位，列表重绘后自动重新挂载。
- [x] 顶栏主题 select 下拉与其它 select 完全一致：Default 选项底色规则限定在 `html:not([data-theme="glass"])`，Glass 仅用 `.seg-pill`，选中项不再叠加旧底色。
- [x] 玻璃切换性能：旧视图立即隐藏，新视图仅 opacity 淡入，移除整页 blur/translate 与离场层。
- [x] Default 主题零回归：所有玻璃规则限定在 `html[data-theme="glass"]`。
- [x] 测试：配置 round-trip/非法值、API 持久化与页面注入、资源路由与主题脚本断言。
- [x] 文档：`docs/standards/html-assets.md` 与 `docs/feature/web-theme/design.md`。
- [x] 复审 P1：`PUT /api/config` 服务端互斥；主题保存客户端串行化，失败只回滚到最后一次成功值。
- [x] 复审 P1：`handlers.rs` 拆分 JSON 解析器，生产文件回到 1000 行以内。
- [x] 复审 P1：≤640px 顶栏不再溢出；主题 select 收成箭头按钮。
- [x] 复审 P1：Default 视图切换改为纯透明度淡入；`.action-status` 标准改为宽度跟随文案。
- [x] 复审 P2：Todo 图表/徽标令牌统一；reduced-motion 全局兜底；select Tab/方向键与 Quick Connect 菜单清理。
- [x] `review.md` 记录本轮 P1–P2 与接受风险。
- [x] 2026-11-23 调整：全站 7 类 Glass 水滴控件移除 hover/focus 跟随，仅锁定选中态并保留点击/方向键平滑滑动；文字按三档令牌（`--glass-tab-idle` / `--glass-tab-hover` / `--text`）区分，hover 保持透明底色。
- [x] 2026-11-23 复审修复（P1–P3）：5 处设置列表经 `clearSegmentList` 保留 `.seg-pill`、`createSelect` 展开/关闭/选项缩减时序与 `.selected`/`.active` 对比修复、全站 7 类控件内缩 `:focus-visible` 焦点环、`side-group-toggle.active` 字重、`.nav-item.new` 与次级标签层级修正、升级全量回归测试与文档同步。
- [ ] 用户在真实浏览器确认观感与主题持久化。

> 合并：`ddd4ec6d`（`merge: web todo dashboard and glass theme into dev`）；后续调整随 `c89a5fc4`（`merge: lock glass pill to active item and distinguish tab hover text`）合入 `dev`。
