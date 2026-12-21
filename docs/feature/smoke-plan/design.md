# 最小示例计划 — 新建 `smoke_check.txt`

## 目标

验证计划文档到实现审批的最小闭环：新增一个仅含注释的占位文件，不触碰任何代码。

## 变更内容

- 新建仓库根目录下 `smoke_check.txt`，内容仅一行注释：`# smoke check`。
- 不创建目录结构、不修改源码、配置、依赖或既有文档。

## 验证

- `cat smoke_check.txt` 输出 `# smoke check`。
- 不涉及 Rust 代码，无需运行 `cargo fmt` / `cargo clippy` / `cargo test`。

## 风险

- 无运行时影响；仅新增一个未跟踪的占位文件，后续可随时删除。
