# Remote Item SSH 公钥认证实施任务清单

> 关联设计：`docs/feature/remote-ssh-publickey-auth/design.md`
> 状态：已合并至 `dev`（全部阶段、Review 修复与实机公钥联调通过）
> 阶段划分：Phase 1（配置模型）→ Phase 2（SSH 客户端）→ Phase 3（Web 后端 API）→ Phase 4（Web 前端资源）→ Phase 5（TUI 弹窗与文案）→ Phase 6（回归测试与静态检查）

---

## Phase 1：配置模型与校验（`src/config/remote.rs`）

- [x] **T1.1 新增 `RemoteAuthType` 与扩展 `RemoteHostConfig`**
  - 文件：`src/config/remote.rs`
  - 变更点：
    - 新增常量 `REMOTE_PRIVATE_KEY_PATH_MAX_CHARS: usize = 1024`。
    - 新增 `RemoteAuthType` 枚举（`Password`（默认）、`Publickey`），实现 `parse`、`as_str`、`short_label` 及自定义大小写不敏感 `Deserialize`。
    - 为 `RemoteHostConfig` 派生 `Default`，新增 `#[serde(default)] pub auth_type: RemoteAuthType`、`#[serde(default, skip_serializing_if = "String::is_empty")] pub private_key_path: String`、`#[serde(default, skip_serializing_if = "String::is_empty")] pub passphrase: String`；`password` 增加 `#[serde(default, skip_serializing_if = "String::is_empty")]`。
    - 更新 `impl fmt::Debug for RemoteHostConfig`，对 `password` 与 `passphrase` 均输出 `"[REDACTED]"`，正常输出 `auth_type` 与 `private_key_path`。
    - 更新 `RemoteSettings::normalize`：对 `private_key_path` 做 `trim()`，保持 `password` / `passphrase` 原样。

- [x] **T1.2 实现私钥路径语法校验、展开函数与分支验证**
  - 文件：`src/config/remote.rs`
  - 变更点：
    - 新增 `pub fn validate_private_key_path_syntax(raw: &str) -> Result<(), String>`：校验非空、长度上限、无控制字符、必须为绝对路径或 `~/`/`~\` 开头。
    - 新增 `pub fn expand_private_key_path(raw: &str) -> Result<PathBuf, String>`：复用 `crate::platform::expand_tilde_path`。
    - 更新 `validate_remote_settings`：按 `host.auth_type` 分支校验 `Password` 必填密码 vs `Publickey` 必填合法私钥路径 + 可选合法 `passphrase`。

- [x] **T1.3 补充配置模块单元测试与适配既有夹具**
  - 文件：`src/config/remote/tests.rs`
  - 新增测试用例：
    - 存量无 `auth_type` JSON 反序列化默认为 `RemoteAuthType::Password`。
    - `publickey` 合法路径（`/abs/key`、`~/.ssh/id_ed25519`、`C:\Users\u\.ssh\id_ed25519`）与非法路径（空串、相对路径 `id_rsa`、单独 `~`、含 `\n`/`\0`、超长路径）校验。
    - `publickey` 可选 `passphrase`（空、非空、含换行符拒收、超长拒收）。
    - `Debug` 输出断言不包含明文 `password` 与 `passphrase`。
  - 验证命令：`cargo test config::remote`

---

## Phase 2：SSH 客户端公钥认证（`src/remote/` & `src/event/remote.rs`）

- [x] **T2.1 抽离 `RemoteAuth` 与细化 `RemoteConnectError`**
  - 文件：`src/remote/mod.rs`
  - 变更点：
    - 新增 `RemoteAuth` 枚举（`Password(String)`、`PublicKey { private_key_path: String, passphrase: Option<String> }`）及脱敏 `Debug`。
    - `RemoteConnectTarget.password` 替换为 `pub auth: RemoteAuth`，更新 `Debug`。
    - `RemoteConnectError` 新增 `PrivateKeyNotFound(String)`、`PrivateKeyPassphraseRequired`、`PrivateKeyInvalid(String)`，更新 `short_reason()`。

- [x] **T2.2 实现 `prepare_auth` 与 `authenticate_with_publickey`**
  - 文件：`src/remote/client.rs`
  - 变更点：
    - 核实 `russh 0.63` 的 `PrivateKeyWithHashAlg` 路径与 RSA 算法判断方式。
    - 新增 `prepare_auth` / `load_private_key_blocking`（在 `tokio::task::spawn_blocking` 中读盘并调用 `russh::keys::decode_secret_key`，精确映射 NotFound / 缺口令或错口令 / 私钥损坏）。
    - 新增 `authenticate_with_publickey`：RSA 密钥调用 `handle.best_supported_rsa_hash().await?.flatten()` 构造 `PrivateKeyWithHashAlg` 后调用 `handle.authenticate_publickey`，失败返回 `RemoteConnectError::AuthFailed`（绝不静默回退密码）。
    - `connect_ssh_inner` 在 TCP 建连前调用 `prepare_auth(&target.auth)`，握手通过后按 `PreparedAuth` 分发认证。

- [x] **T2.3 更新事件层连接目标构造**
  - 文件：`src/event/remote.rs`
  - 变更点：
    - `start_remote_connect`（L333-341）调用 `RemoteAuth::from_host(&host)` 构造认证载荷。

- [x] **T2.4 补充 SSH 客户端单元测试与实机公钥联调测试**
  - 文件：`src/remote/tests.rs`、`tests/remote_windows_live.rs`、`tests/remote_windows_prompt_live.rs`
  - 新增测试用例：
    - `RemoteConnectTarget` 在 `Password` 与 `PublicKey` 两种模式下 `Debug` 均脱敏。
    - `load_private_key_blocking` 测试：缺失文件返回 `PrivateKeyNotFound`、目录/空文件/损坏内容返回 `PrivateKeyInvalid`、加密私钥不传口令/传错口令返回 `PrivateKeyPassphraseRequired`、无口令与正确口令私钥成功解析。
    - `RemoteConnectError::short_reason()` 覆盖全部新增变体。
    - `tests/remote_windows_live.rs` 新增 `windows_remote_publickey_auth_live` 实机联调测试（已通过 `lab-windows` 实测）。
  - 验证命令：`cargo test remote::`

---

## Phase 3：Web 设置页后端 API（`src/settings/service/remote.rs`）

- [x] **T3.1 扩展请求/响应结构与合并矩阵**
  - 文件：`src/settings/service/remote.rs`
  - 变更点：
    - `PutRemoteHostRequest` 新增 `auth_type: Option<String>`、`private_key_path: String`、`passphrase: String`、`clear_passphrase: bool`。
    - `RedactedRemoteHostView` 新增 `auth_type: RemoteAuthType`、`private_key_path: String`（`skip_serializing_if = "String::is_empty"`）、`has_passphrase: bool`。
    - 更新 `merge_put_hosts`：
      - 解析 `auth_type`（缺省按 `Password`，非法返回 `400`）；
      - 按设计文档第 5.2 节状态转换矩阵处理新增、同址更新、改址更新、切认证模式清残留、`clear_passphrase` 与 TOFU 重置；
      - `build_payload_response` 透传 `auth_type`、`private_key_path`、`has_passphrase`。

- [x] **T3.2 补充 API 集成测试**
  - 文件：`src/settings/service/tests/remote.rs`
  - 新增测试用例：
    - 新增 `publickey` 主机（无口令 / 有口令），断言 `GET /api/remote` 不含明文 `passphrase` 且 `has_passphrase` 正确、`remote.json` 落盘正确。
    - 同址编辑 `publickey` 主机：留空继承原 `passphrase`、`clear_passphrase: true` 清空口令、传入新 `passphrase` 覆盖。
    - 切换认证模式：`password -> publickey` 清空 `password`；`publickey -> password` 清空 `private_key_path` 与 `passphrase`（且要求提供非空 `password`）。
    - 修改 `(ip, port)`：`publickey` 保留 `private_key_path` 但清空 `passphrase` 与 TOFU 指纹。
    - 非法 `auth_type`、相对路径/空路径 `private_key_path` 返回 `400` 且不破坏旧配置。
  - 验证命令：`cargo test settings::service::tests::remote`

---

## Phase 4：Web 前端配置页（`assets/web.html`、`assets/settings_remote.js`、`assets/settings.css`、`assets/i18n_dict.js`）

- [x] **T4.1 更新 `assets/web.html` Remote 表单 DOM**
  - 文件：`assets/web.html`（`#view-remote` L562-597）
  - 变更点：
    - 新增 `#remote-host-auth-select`（`Auth Method`）。
    - 将原 Password 容器标为 `#remote-host-password-field`。
    - 新增 `#remote-host-key-path-field`（`#remote-host-key-path`）与 `#remote-host-passphrase-field`（`#remote-host-passphrase`、`#remote-host-passphrase-toggle`、`#remote-clear-passphrase-btn`）。
    - 全部静态英文标注 `data-i18n` / `data-i18n-placeholder` / `data-i18n-aria`。

- [x] **T4.2 更新 `assets/settings_remote.js` 交互与状态管理**
  - 文件：`assets/settings_remote.js`
  - 变更点：
    - 新增 `remoteAuthSelect`、`normalizeRemoteAuthType`、`remoteAuthOptions`、`ensureRemoteAuthSelect`、`refreshRemoteAuthSelect`。
    - 扩展 `cloneRemoteHosts`、`remoteComparableState`、`remoteHostIsDirty`、`addRemoteHost`、`saveRemote`。
    - 新增 passphrase 明文显隐切换（`syncRemotePassphraseRevealUi` / `resetRemotePassphraseReveal` / `toggleRemotePassphraseReveal`）与 `clearRemotePassphrase`。
    - 更新 `updateRemoteEditorFields`：按 `auth_type` 切换密码区与私钥区显隐、动态更新 passphrase placeholder 与 `#remote-clear-passphrase-btn` 显隐/禁用态。
    - 更新 `renderRemoteHostsList`：在列表项追加 `SSH Key` / `Password` tag（使用 `domEl`，严禁 `innerHTML`）。
    - 在 `ensureRemoteEventsBound` 绑定 `#remote-host-key-path`、`#remote-host-passphrase`、`#remote-host-passphrase-toggle`、`#remote-clear-passphrase-btn`。

- [x] **T4.3 样式与中文翻译词条**
  - 文件：`assets/settings.css`、`assets/i18n_dict.js`
  - 变更点：
    - `assets/settings.css` 新增 `.remote-passphrase-bar` 布局样式。
    - `assets/i18n_dict.js` 在 `Settings -> Remote` 区块补齐 11 条英文键中文译文。
  - 验证命令：`cargo test --test web_assets && cargo test settings::service::tests::page`

---

## Phase 5：TUI 弹窗展示与文案（`src/app/overlay/`、`src/ui/overlay/`、`src/ui/text/remote.rs`）

- [x] **T5.1 扩展弹窗行模型与搜索过滤**
  - 文件：`src/app/overlay/remote_connect.rs`、`src/app/overlay/new_workspace.rs`
  - 变更点：
    - `RemoteHostRow` 与 `NewWorkspaceRemoteRow` 新增 `pub auth_type: RemoteAuthType`。
    - `build_rows` / `build_remote_rows` 透传 `host.auth_type`。
    - `filtered_indices` / `filtered_remote_indices` 支持按 `auth_type`（`key` / `publickey` / `password`）过滤。

- [x] **T5.2 统一弹窗次行文案并更新渲染**
  - 文件：`src/ui/text/remote.rs`、`src/ui/overlay/remote_connect.rs`、`src/ui/overlay/new_workspace.rs`
  - 变更点：
    - `src/ui/text/remote.rs` 新增 `pub fn remote_host_subtitle(os: Option<RemoteOs>, auth_type: RemoteAuthType, port: u16) -> String`（输出 `<OS> · SSH · key · port <port>` 或 `SSH · password · port <port>`）。
    - `render_host_row` 与 `render_remote_row` 改为调用 `text::remote_host_subtitle`。
    - 确认 `src/ui/main_content/panes.rs` 顶栏维持 `SSH <display_target>` 不变。

- [x] **T5.3 更新弹窗与全局测试夹具**
  - 文件：
    - `src/ui/overlay/remote_connect/tests.rs`、`src/ui/overlay/new_workspace/tests.rs`、`src/app/overlay/new_workspace/tests.rs`（验证次行展示 `key` / `password` 及按 `key` 过滤）
    - 适配全仓构造 `RemoteHostConfig` 的既有测试文件（`src/event/remote/tests.rs`、`src/event/inventory/tests.rs`、`src/event/config_reload/tests_remote.rs`、`src/event/tests/overlay.rs`、`src/event/remote_mention/tests.rs`、`src/db/service/active_workspaces/tests.rs`、`src/db/service/tests/prompt_todo.rs`、`src/app/update/workspace_history/tests.rs`、`src/app/update/workspace_history/delete/tests.rs`、`src/app/update/remote_mention/tests.rs`、`src/app/state/tests.rs`、`src/app/update/todo/scope/tests.rs`、`src/app/update/remote_connect/tests.rs`、`src/app/update/new_workspace/tests.rs`）
  - 验证命令：`cargo test ui::overlay::remote_connect && cargo test ui::overlay::new_workspace && cargo test app::overlay::new_workspace`

---

## Phase 6：精确验证与代码质量门禁

- [x] **T6.1 格式与静态检查**
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
- [x] **T6.2 受影响模块回归测试**
  - `cargo test --test web_assets`
  - `cargo test --lib config::remote`
  - `cargo test --lib remote::`
  - `cargo test --lib settings::service::tests::remote`
  - `cargo test --lib settings::service::tests::page`
  - `cargo test --lib overlay::remote_connect`
  - `cargo test --lib overlay::new_workspace`
  - `cargo test --lib event::remote`
  - `cargo test --test remote_windows_live windows_remote_publickey_auth_live -- --ignored --nocapture`
- [x] **T6.4 Review 问题修复与回归验证**（见 `docs/feature/remote-ssh-publickey-auth/review.md`，全部 P1 8 项与 P2 4 项已修复）
- [ ] **T6.3 人工端到端验收（由用户运行 `cargo run` 确认）**
  - Web 设置页新增无口令 / 带口令 SSH Key 主机并保存，验证列表标签、切换认证方式、清除口令与改 IP 行为。
  - TUI 中通过 `Remote terminal` / `New workspace -> Remote` 确认次行 `key` 标注，实际连接一台开启公钥认证的远端主机验证连接与错误 Toast。
