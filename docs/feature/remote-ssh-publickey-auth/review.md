# Remote Item SSH 公钥认证 Code Review 报告

> 审查对象：分支 `feat/remote-ssh-publickey-auth`（相对 `dev`）
> 审查日期：2026-12-15
> 审查方式：3 路并行只读 `explore` subagent（后端/SSH/API、Web 前端状态机与样式、TUI 弹窗与文档一致性）
> 状态：全部 P1（8/8）与可修复 P2（4/4）已完成修复、回归验证通过并已合并至 `dev`

---

## 问题分级总览

| 级别 | 数量 | 结论 |
|---|---|---|
| **P0（崩溃 / 安全 / 功能失效）** | 0 | 核心脱敏、TOFU 防护、生产零 `unwrap/expect`、SSH 公钥实机握手均达标 |
| **P1（边界缺陷 / 逻辑错误 / UI 遮挡 / 文档失同步）** | 8 | 全部纳入本次修复 |
| **P2（健壮性 / 规范 / 测试覆盖）** | 5 | 4 项本次修复，1 项记录为既有服务模式 |

---

## P0（崩溃 / 安全 / 功能失效）

无 P0 级问题。

已核验通过的关键安全与质量不变量：
- `RemoteHostConfig`、`RemoteAuth`、`RemoteConnectTarget` 的 `Debug` 实现严格脱敏 `password` 与 `passphrase`。
- `GET/PUT /api/remote` 仅返回 `RedactedRemoteHostView`（`has_password` / `has_passphrase`），严禁透出明文。
- `merge_put_hosts` 切换认证方式清空残留凭据、改 `(ip, port)` 清空 TOFU 指纹与旧密码/旧口令。
- `assets/settings_remote.js` 零 `innerHTML`、零外链、无全局命名冲突、保留 `clearSegmentList`（Glass 主题兼容）。
- 生产代码零 `unwrap()` / `expect()`。

---

## P1（边界缺陷 / 逻辑错误 / UI 遮挡 / 文档失同步）

### P1-1：Web 左侧主机列表多枚 `.tag` 在 CSS Grid 同一格重叠遮挡
- **位置**：`assets/settings.css:67-74`、`assets/settings_remote.js:437-449`
- **错误原因**：`.nav-item .tag` 写死了 `grid-column: 2; grid-row: 2; justify-self: start;`。本次在 `renderRemoteHostsList` 新增 `SSH Key` / `Password` 标签后，OS、`SSH Key`/`Password`、`Host key trusted` 最多 3 枚 `.tag` 同为 `.nav-item` 直接子元素，全部堆叠在 `(col 2, row 2)` 互相遮挡。
- **修复方案**：在 `renderRemoteHostsList` 中将多枚 `.tag` 放入 `<span class="nav-tags">` 容器，并在 `assets/settings.css` 新增 `.nav-item .nav-tags` flex 换行样式（同时重置内部 `.tag` 的 `grid-column` / `grid-row`）。

### P1-2：Web 表单切换 `auth_type` 后切回原模式时，残留输入误报脏态且 `clear_passphrase` 未复位
- **位置**：`assets/settings_remote.js:88-95, 132-146, 389-403`
- **错误原因**：
  1. `remoteComparableState` 与 `remoteHostIsDirty` 无条件比较全部凭据字段（未按当前 `auth_type` 隔离），导致切换认证方式输入内容后切回原方式，虽已隐藏无关输入框却持续误报 dirty；
  2. `ensureRemoteAuthSelect` `onChange` 切换 `auth_type` 时未复位 `host.clear_passphrase = false`，导致在 `publickey` 下点 `Clear Passphrase` 后切走再切回仍保持禁用与待清除状态。
- **修复方案**：`remoteComparableState` 与 `remoteHostIsDirty` 按 `auth_type` 隔离比较有效字段；切换 `auth_type` 时复位 `host.clear_passphrase = false`。

### P1-3：Web 表单标记 `clear_passphrase` 后修改 IP，placeholder 与清除按钮状态矛盾
- **位置**：`assets/settings_remote.js:358-372`
- **错误原因**：`updateRemoteEditorFields` 中 `if (host.clear_passphrase)` 未判断 `!ipChanged`，而 `#remote-clear-passphrase-btn` 在 `ipChanged` 时已隐藏，导致改 IP 后按钮消失但 placeholder 仍显示 `Saved passphrase will be cleared on Save`。
- **修复方案**：改为 `if (host.clear_passphrase && !ipChanged)`，改 IP 时统一提示 `Leave empty if key has no passphrase`。

### P1-4：`load_private_key_blocking` 未校验文件类型与大小上限，存在 OOM 与阻塞线程泄漏风险
- **位置**：`src/remote/client.rs:544-562`
- **错误原因**：直接 `std::fs::read_to_string(&expanded)` 无上限读取。若路径指向大文件会引发 OOM；若指向 FIFO/字符设备（如 `/dev/zero`）会导致 `spawn_blocking` 线程永久挂起且无法被外层 10s 超时中止。
- **修复方案**：读取前调用 `std::fs::metadata(&expanded)` 区分 `NotFound`、`is_dir()`、`!is_file()` 与超过 `1 MiB` 上限的文件，并通过 `Read::take(MAX_PRIVATE_KEY_BYTES + 1)` 限流读取；空文件给出明确的 `private key file is empty` 错误。

### P1-5：`map_key_decode_error` 对 PKCS#5 错口令漏判且可能将损坏私钥误判为口令错误
- **位置**：`src/remote/client.rs:564-581`
- **错误原因**：
  1. 依赖 `lower.contains("cryptographic")` 子串启发式匹配，会把携带口令但实际密钥体损坏的 `ssh_key::Error::Crypto` 误报为口令错误；
  2. PKCS#5 传统 PEM 加密私钥传错口令时 `russh` 返回 `russh::keys::Error::Unpad(_)`，未命中现有关键字而被误报为 `PrivateKeyInvalid`。
- **修复方案**：当 `decode_secret_key(&content, Some(pass))` 失败时，若错误不是 `KeyIsEncrypted`，再用 `decode_secret_key(&content, None)` 探测文件本身是否加密：若探测返回 `Err(russh::keys::Error::KeyIsEncrypted)` 则 100% 为口令错误（覆盖 OpenSSH/PKCS#5/PKCS#8），否则按 `PrivateKeyInvalid` 返回真实错误。

### P1-6：`validate_private_key_path_syntax` 放行目录/尾随斜杠/`~/..`，且 Unix 下 `~\` 校验与展开不一致
- **位置**：`src/config/remote.rs:381-428`
- **错误原因**：
  1. 允许 `"/"`、`"C:\\"`、`"~/.ssh/"`、`"~/.."`、`"~/  key"`、孤立 `"\\\\"` 等非文件路径；
  2. `validate_private_key_path_syntax` 在所有平台放行 `~\`，但 `crate::platform::expand_tilde_path` 仅在 `#[cfg(windows)]` 展开 `~\`，导致 Unix 上保存成功但建连必报 `PrivateKeyNotFound`。
- **修复方案**：
  1. 拒绝以 `/` 或 `\` 结尾的路径、`~/`/`~\` 后带前导空白、末段为 `.` 或 `..` 的路径，以及不完整 UNC 路径（要求 `\\host\share\...`）；
  2. `expand_private_key_path` 对 `~\` 统一跨平台展开（非 Windows 下将 `~\` 后的 `\` 规范化后拼到 `home_dir()`）。

### P1-7：`validate_remote_settings` 未校验手工编辑 `remote.json` 时的互斥字段残留
- **位置**：`src/config/remote.rs:481-521`
- **错误原因**：手工编辑 `remote.json` 若在 `publickey` 主机残留 `password`（或在 `password` 主机残留 `private_key_path`/`passphrase`），`validate_remote_settings` 未拒绝，导致 `GET /api/remote` 返回矛盾状态且废弃凭据滞留磁盘。
- **修复方案**：在 `validate_remote_settings` 中增加互斥校验：`Password` 模式要求 `private_key_path.is_empty() && passphrase.is_empty()`，`Publickey` 模式要求 `password.is_empty()`。

### P1-8：`design.md` 与 `task.md` 部分函数签名、变更清单与实机验证命令滞后于实际实现
- **位置**：`docs/feature/remote-ssh-publickey-auth/design.md`、`docs/feature/remote-ssh-publickey-auth/task.md`
- **错误原因**：文档未同步已落地的 `RemoteAuth::from_host`、`map_key_decode_error` 探测逻辑、`matches!(key.algorithm(), Algorithm::Rsa { .. })`、`tests/remote_windows_live.rs` 实机公钥测试与 `tests/web_assets/remote.rs` 变更，且保留了编码前待核实备注。
- **修复方案**：同步更新 `design.md` 与 `task.md` 至与代码 100% 一致。

---

## P2（健壮性 / 规范 / 测试覆盖）

### P2-1：`src/ui/text/remote.rs` 中 `use` 语句位于常量定义中间
- **位置**：`src/ui/text/remote.rs:32`
- **修复方案**：将 `use crate::config::remote::{RemoteAuthType, RemoteOs};` 移至文件顶部。

### P2-2：弹窗搜索过滤函数注释未同步“认证方式”
- **位置**：`src/app/overlay/remote_connect.rs:125`、`src/app/overlay/new_workspace.rs:155`
- **修复方案**：补全文档注释，说明支持按 `key`/`publickey`/`password` 过滤。

### P2-3：`tests/web_assets/remote.rs` 测试函数名过时且缺少若干交互边界断言
- **位置**：`tests/web_assets/remote.rs:8, 344-369`
- **修复方案**：重命名测试函数并补充 `.nav-tags` 容器、`auth_type` 切换往返脏态、`clear_passphrase` 切走复位与改 IP 联动、`toggleRemotePassphraseReveal` 断言。

### P2-4：`NotFound` 错误未 trim 路径 & RSA hash 协商阶段断连误归为 `AuthFailed`
- **位置**：`src/remote/client.rs:548-554, 589-597`
- **修复方案**：`PrivateKeyNotFound` 使用 `raw_path.trim()`；`best_supported_rsa_hash` 失败改用 `classify_connect_error`。

### P2-5（记录不改）：`settings/service/remote.rs` 异步路由中同步读写配置文件
- **位置**：`src/settings/service/remote.rs:78-131`
- **说明**：全项目 `settings/service` 所有配置端点统一采用此模式（本地单用户低频写），不在本特性范围内做跨模块异步 IO 重构。
