# Remote Item SSH 公钥认证（Public Key Auth）设计方案

> 状态：已合并至 `dev`（Phase 1–6 实现、Review P1/P2 修复与实机公钥联调均已完成）
> 日期：2026-12-15
> 任务目录：`docs/feature/remote-ssh-publickey-auth/`
> 数据库变更：无（远程主机配置全部存储在 `~/.lx-t[-dev]/config/remote.json`，SQLite 仅保存 `remote://<host_id>` 工作区映射，不涉及 `SCHEMA_VERSION` 变更）
> 相关规范：`docs/standards/project-directory-structure.md`、`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`、`docs/standards/html-assets.md`

---

## 0. 现状核实与设计基线

通过 `codegraph`、`codebase-memory-mcp`、`Context7`（`russh 0.63`）及源码核查，确认以下基线事实：

| 事实 | 代码位置 | 对本设计的影响 |
|---|---|---|
| 远程主机配置保存在私有 `0600` JSON 文件 `~/.lx-t[-dev]/config/remote.json`，不在 SQLite 中 | `src/config/remote.rs:128-197, 406-447` | 新增字段通过 `#[serde(default)]` 实现向后兼容，存量 `remote.json` 无需迁移 |
| `RemoteHostConfig` 仅含 `id/name/os/ip/username/password/host_key_fingerprint`，`password` 强制非空 | `src/config/remote.rs:128-150, 361-379` | 需新增 `auth_type`、`private_key_path`、`passphrase`，按 `auth_type` 分支校验 |
| SSH 客户端基于纯 Rust `russh = "0.63"`（已启用 `ring`、`flate2`、`rsa` 特性），无外部 `ssh` CLI 依赖 | `Cargo.toml:53`、`src/remote/client.rs:346-460` | 零新增 crate 依赖；直接使用 `russh::keys::load_secret_key`、`handle.best_supported_rsa_hash()` 与 `handle.authenticate_publickey` |
| 当前认证仅调用 `authenticate_with_password_fallback`（`password` + PAM `keyboard-interactive` 回退） | `src/remote/client.rs:393-402, 509-547` | 抽离 `RemoteAuth` 枚举并按枚举分发 `authenticate_with_password_fallback` / `authenticate_with_publickey`，不静默回退 |
| 已有跨平台 `~` 展开工具 `crate::platform::expand_tilde_path`（支持 `~`、`~/`、`~\`） | `src/platform/paste_path.rs:47-60`、`src/platform/mod.rs:130` | 复用既有工具解析 `private_key_path`，不重复造轮子 |
| Web 设置页通过 `GET /api/remote`（脱敏）与 `PUT /api/remote`（全量主机数组原子替换）维护配置 | `src/settings/service/remote.rs:20-260` | 复用同套脱敏与合并模型：扩展 `auth_type`、`private_key_path`、`has_passphrase`、`clear_passphrase` |
| Web 前端位于 `assets/web.html`（`#view-remote`）与 `assets/settings_remote.js`，遵守零构建、禁止 `innerHTML`、静态 ID 门禁 | `assets/web.html:526-602`、`assets/settings_remote.js:1-582`、`tests/web_assets.rs` | 新增 `Auth method` 自绘下拉（`createSelect`）、SSH Key 区域与 `Clear passphrase` 按钮；全部文案同步到 `assets/i18n_dict.js` |
| TUI 侧主窗格顶栏在 `src/ui/main_content/panes.rs` 渲染 `SSH <display_target>`；主机选择弹窗在 `remote_connect.rs` 与 `new_workspace.rs` | `src/ui/main_content/panes.rs:57-100, 227-265`、`src/ui/overlay/remote_connect.rs:297-366`、`src/ui/overlay/new_workspace.rs:463-540` | `panes.rs` 保持简洁顶栏不变；在两个选择弹窗的列表次行补充 `key` / `password` 认证标注，并细化连接失败 Toast |

---

## 1. 已确认决策汇总（Grill Me 收口）

| 编号 | 决策项 | 已确认方案 | 关键取舍 |
|---|---|---|---|
| **D1** | 认证模型与私钥来源 | 新增 `auth_type: password \| publickey`（默认 `password` 兼容存量）；`publickey` 模式仅通过**本机私钥文件路径**（支持 `~/` 与 `~\` 展开）在连接时从磁盘读取，不把私钥正文复制到 `remote.json` | 最小凭据泄露面，不维护两套私钥存储形态 |
| **D2** | 加密私钥 Passphrase 处理 | 支持在 `web.html` 可选填写 `passphrase` 并持久化到 `0600` 权限的 `remote.json`；复用 `password` 同等脱敏语义（`GET /api/remote` 仅返回 `has_passphrase: bool`，编辑留空保留原值），并提供 `Clear passphrase` 按钮 | `russh::keys::load_secret_key` 原生支持，无需在 TUI 额外引入异步连接中途的交互式口令弹窗 |
| **D3** | 私钥路径校验时机 | `auth_type = publickey` 时 `private_key_path` 必填；`PUT /api/remote` 保存时**仅校验路径格式**（非空、长度上限、禁控制字符/`\0`、必须为绝对路径或 `~/`/`~\` 开头），不读盘阻塞整表提交；连接时读盘解密并返回精确错误 | 避免因单台旧主机密钥文件临时移除导致整个 `PUT /api/remote` 批量保存失败 |
| **D4** | 凭据互斥与改址清理 | 1. 连接时严格按 `auth_type` 认证，绝不静默回退；<br>2. 保存时清空未启用模式的残留凭据（`publickey` 清空 `password`；`password` 清空 `private_key_path` 与 `passphrase`）；<br>3. 修改已有主机 `(ip, port)` 时清空 TOFU 指纹；`publickey` 模式**保留 `private_key_path`**，但**清空已保存的 `passphrase`**（若私钥加密需显式重填），`password` 模式维持强制重填 `password` | 保持最小凭据面与防凭据误发安全基线，同时不强迫改 IP 时重输同一私钥路径 |
| **D5** | TUI 展示范围 | `src/ui/main_content/panes.rs` 顶栏维持 `SSH <display_target>` 不变；`Remote terminal` 与 `New workspace -> Remote` 弹窗次行追加认证标注（`Linux · SSH · key · port 22` / `Linux · SSH · password · port 22`）；细化 `RemoteConnectError` Toast 文案 | 窄窗格顶栏不挤占空间，选主机时一眼辨认认证方式，排障错误信息准确 |
| **D6** | Web 配置页表单范围 | 极简表单：新增 `Auth method` 自绘下拉（`Password` / `SSH Key`），按选项动态显隐 Password 区或 SSH Key 区（`Private key path` + 可选 `Passphrase` + 明文切换 + `Clear passphrase` 按钮），列表项追加 `SSH key` / `Password` tag；不新增 `~/.ssh/` 磁盘扫描接口 | 符合最小修改原则，避免文件系统启发式过滤复杂度 |

### 明确非目标（Out of Scope）
- 不支持在 Web 表单粘贴私钥原文或上传私钥文件。
- 不接入 `ssh-agent` / 硬件密钥（FIDO2/PKCS#11）。
- 不新增 `GET /api/remote/ssh-keys` 扫描接口或“Test Connection”独立 API。
- 不修改 `src/ui/main_content/panes.rs` 的窗格顶栏格式。

---

## 2. 变更文件清单与模块边界

| 文件路径 | 变更类型 | 核心职责与红线 |
|---|---|---|
| `src/config/remote.rs` | 修改 | 新增 `RemoteAuthType`、扩展 `RemoteHostConfig`（含 `Default`、`Debug` 脱敏、`normalize`、`validate_remote_settings`、路径格式校验与 `expand_private_key_path`） |
| `src/config/remote/tests.rs` | 修改 | 补齐向后兼容反序列化、`publickey` 校验（路径格式/口令边界/互斥清理）、`Debug` 脱敏（`password` 与 `passphrase` 均脱敏）单测 |
| `src/remote/mod.rs` | 修改 | 新增 `RemoteAuth` 枚举替换 `RemoteConnectTarget.password`，`Debug` 同时脱敏 `password`/`passphrase`；扩展 `RemoteConnectError` 私钥错误变体与 `short_reason()` |
| `src/remote/client.rs` | 修改 | 新增 `authenticate_with_publickey`（`spawn_blocking` 读盘解码 + `best_supported_rsa_hash` + `PrivateKeyWithHashAlg` + 精确错误映射），在 `connect_ssh_inner` 按 `target.auth` 分发 |
| `src/remote/tests.rs` | 修改 | 覆盖 `RemoteConnectTarget` 脱敏测试、私钥加载/错误分类（不存在/格式损坏/缺口令/错口令）与本地 mock/纯函数测试 |
| `src/event/remote.rs` | 修改 | `start_remote_connect` 按 `host.auth_type` 构造 `RemoteConnectTarget.auth` |
| `src/settings/service/remote.rs` | 修改 | 扩展 `PutRemoteHostRequest`、`RedactedRemoteHostView`、`merge_put_hosts`（完整状态转换矩阵）与 `build_payload_response` |
| `src/settings/service/tests/remote.rs` | 修改 | 覆盖 `publickey` 增改查、脱敏不泄漏 `passphrase`、留空继承、`clear_passphrase`、切模式清残留、改 IP 保留路径但清 `passphrase` 与 TOFU、非法路径/非法 `auth_type` 返回 400 |
| `assets/web.html` | 修改 | `#remote-host-editor` 增加 `Auth method` 下拉、Password 条件块、SSH Key 条件块（`Private key path`、`Passphrase` + 显隐按钮 + `Clear passphrase` 按钮） |
| `assets/settings_remote.js` | 修改 | 接入 `remoteAuthSelect`、条件显隐、Passphrase 明文切换与清除、脏检测、列表认证 tag、`saveRemote` 载荷构造 |
| `assets/settings.css` | 修改 | 新增 `.nav-item .nav-tags` 多标签换行布局与 `.remote-passphrase-bar` 样式（严格复用 `:root` 变量） |
| `assets/i18n_dict.js` | 修改 | 补充 Remote 新增英文文案的简体中文映射 |
| `tests/web_assets/remote.rs` | 修改 | 更新 6 输入框与新增 DOM ID 断言，新增 `publickey`、`.nav-tags`、切换脏态与 `clear_passphrase` 边界 Node.js 往返测试 |
| `tests/remote_windows_live.rs` | 修改 | 适配 `RemoteAuth::from_host` 并新增 `windows_remote_publickey_auth_live` 实机公钥认证 + TOFU + `scan_remote_dir` 联调测试 |
| `src/app/overlay/remote_connect.rs` | 修改 | `RemoteHostRow` 增加 `auth_type: RemoteAuthType`，`filtered_indices` 支持按 `key` / `publickey` / `password` 过滤 |
| `src/app/overlay/new_workspace.rs` | 修改 | `NewWorkspaceRemoteRow` 增加 `auth_type: RemoteAuthType`，`filtered_remote_indices` 同步支持认证关键字过滤 |
| `src/ui/text/remote.rs` | 修改 | 新增 `remote_host_subtitle(os, auth_type, port)` 统一拼装两处弹窗次行文案 |
| `src/ui/overlay/remote_connect.rs` | 修改 | `render_host_row` 调用 `text::remote_host_subtitle` 渲染次行 |
| `src/ui/overlay/new_workspace.rs` | 修改 | `render_remote_row` 调用 `text::remote_host_subtitle` 渲染次行 |
| 既有测试夹具（构造 `RemoteHostConfig` / `RemoteConnectTarget`） | 修改 | 适配新增字段（通过 `..Default::default()` 或显式字段更新，确保全仓 `cargo test` 零编译错误） |

---

## 3. 配置模型与校验设计（`src/config/remote.rs`）

### 3.1 新增常量与 `RemoteAuthType` 枚举

```rust
/// 私钥路径最大字符数。
pub const REMOTE_PRIVATE_KEY_PATH_MAX_CHARS: usize = 1024;

/// 远程主机 SSH 认证方式（默认 `Password`，兼容存量配置）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteAuthType {
    #[default]
    Password,
    Publickey,
}

impl RemoteAuthType {
    /// 大小写不敏感解析认证方式（支持 `password` / `publickey` / `key`）。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "password" => Some(Self::Password),
            "publickey" | "key" => Some(Self::Publickey),
            _ => None,
        }
    }

    /// 序列化与 API 使用的标准小写值。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Publickey => "publickey",
        }
    }

    /// TUI 弹窗次行展示标签。
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Publickey => "key",
        }
    }
}
```

- 自定义 `Deserialize` 实现：大小写不敏感调用 `RemoteAuthType::parse`，遇到非法值返回明确错误 `unsupported auth_type {raw:?} (expected password or publickey)`。

### 3.2 `RemoteHostConfig` 结构扩展与向后兼容

```rust
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteHostConfig {
    /// 稳定唯一标识（内部引用键，如 `remote-1`）。
    pub id: String,
    /// 用户自定义显示名称（可选，未设置时回退 `user@ip[:port]`）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// 远程主机操作系统（可选）。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_remote_os",
        skip_serializing_if = "Option::is_none"
    )]
    pub os: Option<RemoteOs>,
    /// 用户配置的 IP 或 `IP:port`（支持 IPv4 / IPv6 / `[IPv6]:port`）。
    pub ip: String,
    /// SSH 登录用户名。
    pub username: String,
    /// SSH 认证方式（缺省按 `password` 兼容旧版配置）。
    #[serde(default)]
    pub auth_type: RemoteAuthType,
    /// SSH 登录密码（`password` 模式必填，`publickey` 模式为空；0600 落盘，Debug 与 GET API 严禁透出）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
    /// 本机 SSH 私钥文件路径（`publickey` 模式必填，支持 `~/` 与 `~\` 展开；`password` 模式为空）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub private_key_path: String,
    /// 加密私钥的可选口令（`publickey` 模式可选，`password` 模式为空；0600 落盘，Debug 与 GET API 严禁透出）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub passphrase: String,
    /// TOFU 首次连接自动保存的 SSH 服务器公钥 SHA-256 指纹（`SHA256:...`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_key_fingerprint: Option<String>,
}
```

**关键安全不变量**：
1. `impl fmt::Debug for RemoteHostConfig`：
   - `password`：若非空输出 `"[REDACTED]"`，空输出 `""`（或统一输出 `"[REDACTED]"`，保持与现有单测一致；建议保持 `password` 恒为 `"[REDACTED]"`，`passphrase` 在非空时输出 `"[REDACTED]"`、空时输出 `""` 或同样 `"[REDACTED]"`——为避免信息泄露，两者统一输出 `"[REDACTED]"`）。
   - `private_key_path` 不是秘密，正常输出路径以便日志排障。
2. `RemoteSettings::normalize(&mut self)`：
   - `host.private_key_path = host.private_key_path.trim().to_string();`
   - 保留 `host.password` 与 `host.passphrase` 原样（不 `trim`，避免误裁口令首尾空格）。
   - 不在 `normalize` 中自动清除未启用字段，而是由 `merge_put_hosts`（写入路径）清理、由 `validate_remote_settings` 校验（手工编辑 JSON 时若 `auth_type` 与凭据不匹配也能被清晰拦截或容错）。

### 3.3 路径格式校验与 `~` 展开

```rust
/// 校验私钥路径语法（不访问磁盘）：
/// - 非空、字符数 <= REMOTE_PRIVATE_KEY_PATH_MAX_CHARS
/// - 禁止控制字符（含 `\0`、`\r`、`\n`）
/// - 必须为绝对路径，或以 `~/` / `~\` 开头（拒绝单独 `~` 或相对路径 `id_ed25519`）
pub fn validate_private_key_path_syntax(raw: &str) -> Result<(), String> {
    if raw.chars().any(char::is_control) {
        return Err("private_key_path must not contain control characters".into());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("private_key_path is required for publickey auth".into());
    }
    if trimmed.chars().count() > REMOTE_PRIVATE_KEY_PATH_MAX_CHARS {
        return Err(format!(
            "private_key_path exceeds {REMOTE_PRIVATE_KEY_PATH_MAX_CHARS} characters"
        ));
    }
    let has_tilde_prefix = trimmed.starts_with("~/") || trimmed.starts_with("~\\");
    let rest_after_tilde = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"));
    if has_tilde_prefix {
        if rest_after_tilde.is_none_or(|rest| rest.trim().is_empty()) {
            return Err("private_key_path must point to a key file".into());
        }
        return Ok(());
    }
    if is_absolute_key_path(trimmed) {
        return Ok(());
    }
    Err("private_key_path must be an absolute path or start with ~/" .into())
}

/// 跨平台判断绝对路径（Unix `/...` 或 Windows `C:\...` / `C:/...` / `\\server\share`）。
fn is_absolute_key_path(path: &str) -> bool {
    if Path::new(path).is_absolute() {
        return true;
    }
    // 允许在非 Windows 宿主机校验 Windows 风格盘符路径，反之亦然（保持测试跨平台一致）。
    let bytes = path.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/'))
        || path.starts_with("\\\\")
}

/// 将配置中的 `private_key_path` 展开为实际文件系统路径（复用 `crate::platform::expand_tilde_path`）。
pub fn expand_private_key_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    match crate::platform::expand_tilde_path(trimmed) {
        Some(Ok(path)) => Ok(path),
        Some(Err(())) => Err("cannot resolve home directory for private key path".into()),
        None => Ok(PathBuf::from(trimmed)),
    }
}
```

### 3.4 `validate_remote_settings` 分支校验规则

在 `src/config/remote.rs` 的 `validate_remote_settings` 中替换原 L361-379 密码校验块：

```rust
match host.auth_type {
    RemoteAuthType::Password => {
        if host.password.is_empty() {
            return Err(ConfigError::Invalid(format!(
                "{label}: password is required"
            )));
        }
        if host.password.chars().count() > REMOTE_PASSWORD_MAX_CHARS {
            return Err(ConfigError::Invalid(format!(
                "{label}: password exceeds {REMOTE_PASSWORD_MAX_CHARS} characters"
            )));
        }
        if host.password.chars().any(|ch| matches!(ch, '\0' | '\r' | '\n')) {
            return Err(ConfigError::Invalid(format!(
                "{label}: password must not contain null or newline characters"
            )));
        }
    }
    RemoteAuthType::Publickey => {
        validate_private_key_path_syntax(&host.private_key_path)
            .map_err(|reason| ConfigError::Invalid(format!("{label}: {reason}")))?;
        if host.passphrase.chars().count() > REMOTE_PASSWORD_MAX_CHARS {
            return Err(ConfigError::Invalid(format!(
                "{label}: passphrase exceeds {REMOTE_PASSWORD_MAX_CHARS} characters"
            )));
        }
        if host.passphrase.chars().any(|ch| matches!(ch, '\0' | '\r' | '\n')) {
            return Err(ConfigError::Invalid(format!(
                "{label}: passphrase must not contain null or newline characters"
            )));
        }
    }
}
```

---

## 4. SSH 客户端公钥认证设计（`src/remote/` & `src/event/remote.rs`）

### 4.1 `RemoteAuth` 与 `RemoteConnectTarget`（`src/remote/mod.rs`）

```rust
/// SSH 连接认证载荷（Debug 严格脱敏密码与口令）。
#[derive(Clone, PartialEq, Eq)]
pub enum RemoteAuth {
    Password(String),
    PublicKey {
        private_key_path: String,
        passphrase: Option<String>,
    },
}

impl RemoteAuth {
    /// 由持久化的主机配置构造运行时认证载荷。
    pub fn from_host(host: &crate::config::remote::RemoteHostConfig) -> Self {
        match host.auth_type {
            crate::config::remote::RemoteAuthType::Password => {
                Self::Password(host.password.clone())
            }
            crate::config::remote::RemoteAuthType::Publickey => Self::PublicKey {
                private_key_path: host.private_key_path.clone(),
                passphrase: (!host.passphrase.is_empty()).then(|| host.passphrase.clone()),
            },
        }
    }
}

impl fmt::Debug for RemoteAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Password(_) => f.debug_tuple("Password").field(&"[REDACTED]").finish(),
            Self::PublicKey {
                private_key_path,
                passphrase,
            } => f
                .debug_struct("PublicKey")
                .field("private_key_path", private_key_path)
                .field(
                    "passphrase",
                    &passphrase.as_ref().map(|_| "[REDACTED]"),
                )
                .finish(),
        }
    }
}
```

`RemoteConnectTarget` 将原 `pub password: String` 替换为 `pub auth: RemoteAuth`，并在 `impl fmt::Debug for RemoteConnectTarget` 中直接委托 `.field("auth", &self.auth)`，确保任何日志/断言绝不泄露明文密码或口令。

### 4.2 `RemoteConnectError` 细化错误变体（`src/remote/mod.rs`）

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteConnectError {
    Timeout,
    Unreachable(String),
    HostKeyMismatch { expected: String, observed: String },
    /// 密码认证失败或远端拒绝所提供的公钥。
    AuthFailed,
    /// 公钥认证失败：私钥文件不存在。
    PrivateKeyNotFound(String),
    /// 公钥认证失败：私钥需要口令或口令错误。
    PrivateKeyPassphraseRequired,
    /// 公钥认证失败：私钥文件不可读、权限异常或格式损坏/算法不支持。
    PrivateKeyInvalid(String),
    Protocol(String),
}

impl RemoteConnectError {
    pub fn short_reason(&self) -> String {
        match self {
            Self::Timeout => "connection timed out".into(),
            Self::Unreachable(detail) => format!("unreachable ({detail})"),
            Self::HostKeyMismatch { .. } => "host key changed; reset it in Web Settings".into(),
            Self::AuthFailed => "authentication failed".into(),
            Self::PrivateKeyNotFound(path) => format!("private key not found: {path}"),
            Self::PrivateKeyPassphraseRequired => {
                "private key passphrase required or incorrect".into()
            }
            Self::PrivateKeyInvalid(detail) => format!("invalid private key ({detail})"),
            Self::Protocol(detail) => format!("ssh error ({detail})"),
        }
    }
}
```

### 4.3 `authenticate_with_publickey` 实现（`src/remote/client.rs`）

核心要点（已通过 Context7 核实 `russh 0.63` API）：
1. **在 TCP 建连前还是握手后加载私钥？**
   - 建议在 `connect_ssh_inner` 中、**TOFU 主机公钥校验通过之后**（或紧接 `connect_stream` 之后）调用 `authenticate_target(&mut handle, &target.username, &target.auth)`；
   - **更好体验**：若先读盘解码私钥（在 `TcpStream::connect` 之前或 `authenticate_with_publickey` 内用 `tokio::task::spawn_blocking` 加载）：
     - 若放在 `TcpStream::connect` 之前预加载 `PreparedAuth`，则私钥不存在/口令错误时能**零网络延迟立刻失败**（不浪费 10s 超时等待不可达主机，也不会误触 TOFU）；
     - 且 `spawn_blocking` 避免同步磁盘 IO / bcrypt KDF（OpenSSH 加密私钥解密可能耗时 100–300ms）阻塞 Tokio worker 线程。
   - **采用预加载 `PreparedAuth` 模式**（最干净、最安全）：
     1. `prepare_auth(auth: &RemoteAuth)`（`async`）：
        - `RemoteAuth::Password(pw)` → `PreparedAuth::Password(pw.clone())`
        - `RemoteAuth::PublicKey { private_key_path, passphrase }` →
          1. 调用 `crate::config::remote::expand_private_key_path(private_key_path)` 展开 `~/` 与 `~\`；
          2. 在 `tokio::task::spawn_blocking` 中先做 `metadata` 校验（普通文件 + 1 MiB 上限），通过 `File::open` + `Read::take` 读取后调用 `russh::keys::decode_secret_key(&content, passphrase.as_deref())`；
          3. 精确映射错误（见下方 `load_private_key_blocking` / `map_key_decode_error`）。
     2. 建立 TCP + `connect_stream` + TOFU 校验。
     3. 认证阶段分发：
        - `PreparedAuth::Password(pw)` → `authenticate_with_password_fallback(&mut handle, &target.username, &pw).await`
        - `PreparedAuth::PublicKey(key)` → `authenticate_with_publickey(&mut handle, &target.username, key).await`

```rust
enum PreparedAuth {
    Password(String),
    PublicKey(Arc<russh::keys::PrivateKey>),
}

fn load_private_key_blocking(
    raw_path: &str,
    passphrase: Option<&str>,
) -> Result<Arc<russh::keys::PrivateKey>, RemoteConnectError> {
    let expanded = crate::config::remote::expand_private_key_path(raw_path)
        .map_err(RemoteConnectError::PrivateKeyInvalid)?;
    // 先尝试读取文件，精确区分 NotFound / 权限错误 与 密钥解析错误。
    let content = match std::fs::read_to_string(&expanded) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(RemoteConnectError::PrivateKeyNotFound(raw_path.to_string()));
        }
        Err(error) => {
            return Err(RemoteConnectError::PrivateKeyInvalid(error.to_string()));
        }
    };
    let secret = russh::keys::decode_secret_key(&content, passphrase).map_err(map_key_decode_error)?;
    Ok(Arc::new(secret))
}

fn map_key_decode_error(
    content: &str,
    error: russh::keys::Error,
    had_passphrase: bool,
) -> RemoteConnectError {
    if matches!(error, russh::keys::Error::KeyIsEncrypted) {
        return RemoteConnectError::PrivateKeyPassphraseRequired;
    }
    if had_passphrase
        && matches!(
            russh::keys::decode_secret_key(content, None),
            Err(russh::keys::Error::KeyIsEncrypted)
        )
    {
        return RemoteConnectError::PrivateKeyPassphraseRequired;
    }
    RemoteConnectError::PrivateKeyInvalid(error.to_string())
}

async fn authenticate_with_publickey(
    handle: &mut client::Handle<SshClientHandler>,
    username: &str,
    key: Arc<russh::keys::PrivateKey>,
) -> Result<(), RemoteConnectError> {
    let hash_alg = if matches!(key.algorithm(), russh::keys::Algorithm::Rsa { .. }) {
        handle
            .best_supported_rsa_hash()
            .await
            .map_err(classify_connect_error)?
            .flatten()
    } else {
        None
    };
    let key_with_hash = russh::keys::PrivateKeyWithHashAlg::new(key, hash_alg);
    let result = handle
        .authenticate_publickey(username, key_with_hash)
        .await
        .map_err(map_auth_error)?;
    if result.success() {
        Ok(())
    } else {
        Err(RemoteConnectError::AuthFailed)
    }
}
```

### 4.4 `start_remote_connect` 构造目标（`src/event/remote.rs:333-341`）

```rust
let target = RemoteConnectTarget {
    addr,
    username: host.username.clone(),
    auth: crate::remote::RemoteAuth::from_host(&host),
    expected_fingerprint: host.host_key_fingerprint.clone(),
    os: host.os,
    cols,
    rows,
};
```

---

## 5. Web 设置页后端 API 设计（`src/settings/service/remote.rs`）

### 5.1 请求与响应 JSON 契约

**`GET /api/remote` 响应**（`RedactedRemoteHostView`）：
```json
{
  "hosts": [
    {
      "id": "remote-1",
      "name": "prod-key",
      "os": "linux",
      "ip": "192.168.1.20",
      "port": 22,
      "username": "ubuntu",
      "auth_type": "publickey",
      "has_password": false,
      "private_key_path": "~/.ssh/id_ed25519",
      "has_passphrase": true,
      "host_key_fingerprint": "SHA256:..."
    }
  ],
  "path": "/Users/.../.lx-t-dev/config/remote.json"
}
```
- **安全红线**：严禁返回 `password` 或 `passphrase` 明文，仅返回 `has_password: bool` 与 `has_passphrase: bool`。

**`PUT /api/remote` 请求**（`PutRemoteHostRequest`）：
```rust
#[derive(Deserialize)]
struct PutRemoteHostRequest {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    os: Option<String>,
    #[serde(default)]
    ip: String,
    #[serde(default)]
    username: String,
    /// 可选，缺省为 `"password"`（兼容旧客户端载荷）。
    #[serde(default)]
    auth_type: Option<String>,
    #[serde(default)]
    password: String,
    #[serde(default)]
    private_key_path: String,
    #[serde(default)]
    passphrase: String,
    /// 显式清空已保存的私钥口令（仅 `publickey` 模式生效）。
    #[serde(default)]
    clear_passphrase: bool,
    #[serde(default)]
    reset_host_key: bool,
}
```

### 5.2 `merge_put_hosts` 完整状态转换矩阵

| 场景 | 目标 `auth_type` | `password` 结果 | `private_key_path` 结果 | `passphrase` 结果 | `host_key_fingerprint` 结果 |
|---|---|---|---|---|---|
| **新增主机** | `password` | 必填（空则 400） | `""` | `""` | `None` |
| **新增主机** | `publickey` | `""` | 必填（格式校验） | `item.passphrase`（可空） | `None` |
| **更新主机 · 同 `(ip, port)`** | `password`（原 `password`） | 空则继承 `prev.password`，否则用新值 | `""` | `""` | `reset_host_key ? None : prev.fp` |
| **更新主机 · 同 `(ip, port)`** | `password`（原 `publickey`） | 必填（空则 400，因 `prev.password` 为空） | `""`（清空旧路径） | `""`（清空旧口令） | `reset_host_key ? None : prev.fp` |
| **更新主机 · 同 `(ip, port)`** | `publickey`（原 `publickey`） | `""` | `item.private_key_path.trim()` | `clear_passphrase` → `""`；否则非空用新值，空继承 `prev.passphrase` | `reset_host_key ? None : prev.fp` |
| **更新主机 · 同 `(ip, port)`** | `publickey`（原 `password`） | `""`（清空旧密码） | `item.private_key_path.trim()` | `clear_passphrase ? "" : item.passphrase` | `reset_host_key ? None : prev.fp` |
| **更新主机 · 改 `(ip, port)`** | `password` | 必填（严禁继承旧密码，空则 400） | `""` | `""` | `None`（强制清空） |
| **更新主机 · 改 `(ip, port)`** | `publickey` | `""` | `item.private_key_path.trim()`（保留/使用提交的路径） | `clear_passphrase ? "" : item.passphrase`（**严禁继承 `prev.passphrase`**） | `None`（强制清空） |

> 边界细节：若 `clear_passphrase == true` 且同时提交了非空 `passphrase`，以后输入的非空 `passphrase` 为准（或前端在用户输入新口令时自动将 `clear_passphrase` 复位为 `false`）；后端按 `if !item.passphrase.is_empty() { item.passphrase } else if item.clear_passphrase { String::new() } else if same_addr && prev.auth_type == Publickey { prev.passphrase.clone() } else { String::new() }` 处理，逻辑无歧义。

---

## 6. Web 前端 UI 与交互设计（`assets/web.html` & `assets/settings_remote.js`）

### 6.1 DOM 结构设计（`assets/web.html`）

在 `#remote-host-editor .field-grid` 中，`#remote-host-username` 之后替换为：

```html
<div class="field-wide">
  <label data-i18n>Auth Method</label>
  <div id="remote-host-auth-select" class="select-host"></div>
</div>
<div id="remote-host-password-field" class="field-wide">
  <label for="remote-host-password" data-i18n>Password</label>
  <div class="input-with-action">
    <input id="remote-host-password" type="password" autocomplete="new-password" placeholder="Enter password" data-i18n-placeholder>
    <button id="remote-host-password-toggle" type="button" class="input-action" aria-label="Show password" aria-pressed="false" data-i18n-aria>
      <svg viewBox="0 0 16 16" aria-hidden="true" focusable="false"><path d="M8 3.2C4.7 3.2 2.2 5.7 1.3 8c.9 2.3 3.4 4.8 6.7 4.8s5.8-2.5 6.7-4.8C13.8 5.7 11.3 3.2 8 3.2Z"/><circle cx="8" cy="8" r="2.1"/></svg>
    </button>
  </div>
</div>
<div id="remote-host-key-path-field" class="field-wide hidden">
  <label for="remote-host-key-path" data-i18n>Private Key Path</label>
  <input id="remote-host-key-path" type="text" autocomplete="off" spellcheck="false" placeholder="~/.ssh/id_ed25519" data-i18n-placeholder>
</div>
<div id="remote-host-passphrase-field" class="field-wide hidden">
  <label for="remote-host-passphrase" data-i18n>Key Passphrase (optional)</label>
  <div class="remote-passphrase-bar">
    <div class="input-with-action">
      <input id="remote-host-passphrase" type="password" autocomplete="new-password" placeholder="Leave empty if key has no passphrase" data-i18n-placeholder>
      <button id="remote-host-passphrase-toggle" type="button" class="input-action" aria-label="Show passphrase" aria-pressed="false" data-i18n-aria>
        <svg viewBox="0 0 16 16" aria-hidden="true" focusable="false"><path d="M8 3.2C4.7 3.2 2.2 5.7 1.3 8c.9 2.3 3.4 4.8 6.7 4.8s5.8-2.5 6.7-4.8C13.8 5.7 11.3 3.2 8 3.2Z"/><circle cx="8" cy="8" r="2.1"/></svg>
      </button>
    </div>
    <button id="remote-clear-passphrase-btn" type="button" class="ghost hidden" data-i18n>Clear Passphrase</button>
  </div>
</div>
```

### 6.2 JS 状态与交互逻辑（`assets/settings_remote.js`）

1. **新增全局句柄**：`let remoteAuthSelect = null;`（确保不与其他 `assets/*.js` 冲突）。
2. **归一化与下拉选项**：
   - `normalizeRemoteAuthType(raw)`：`'publickey'` / `'key'` → `'publickey'`，其余 → `'password'`。
   - `remoteAuthOptions()`：`[{ value: 'password', label: t('Password') }, { value: 'publickey', label: t('SSH Key') }]`。
   - `ensureRemoteAuthSelect()` / `refreshRemoteAuthSelect(value)`：复用 `createSelect`，`onChange` 更新 `host.auth_type`，重置明文显示并刷新列表/表单/ActionBar。
3. **Draft 数据结构扩展**（`cloneRemoteHosts` & `addRemoteHost`）：
   - 新增字段：`auth_type`（默认 `'password'`）、`private_key_path`（`''`）、`passphrase`（`''`）、`has_passphrase`（`Boolean`）、`clear_passphrase`（`false`）。
4. **脏检测（`remoteComparableState` & `remoteHostIsDirty`）**：
   - `remoteComparableState` 增加 `auth_type`、`private_key_path: (host.private_key_path || '').trim()`、`passphrase: host.passphrase || ''`、`clear_passphrase: Boolean(host.clear_passphrase)`。
   - `remoteHostIsDirty` 对比 `auth_type`、`private_key_path.trim()`、`Boolean(host.passphrase)`、`Boolean(host.clear_passphrase)`。
5. **条件显隐与 `Clear Passphrase` 交互（`updateRemoteEditorFields`）**：
   - `isKeyAuth = normalizeRemoteAuthType(host.auth_type) === 'publickey'`。
   - `#remote-host-password-field`：`classList.toggle('hidden', isKeyAuth)`。
   - `#remote-host-key-path-field` & `#remote-host-passphrase-field`：`classList.toggle('hidden', !isKeyAuth)`。
   - Passphrase placeholder：
     - `host.has_passphrase && !ipChanged && !host.clear_passphrase` → `t('Leave empty to keep saved passphrase')`
     - `host.clear_passphrase` → `t('Saved passphrase will be cleared on Save')`
     - 其余 → `t('Leave empty if key has no passphrase')`
   - `#remote-clear-passphrase-btn`：仅当 `isKeyAuth && host.has_passphrase && !ipChanged` 时显示；点击后置 `host.clear_passphrase = true; host.passphrase = '';`，按钮 `disabled = true`；若用户随后在 `#remote-host-passphrase` 重新输入非空内容，自动置 `host.clear_passphrase = false`。
6. **左侧主机列表认证标签（`renderRemoteHostsList`）**：
   - 在 OS tag 之后追加：`item.appendChild(domEl('span', 'tag', isKeyAuth ? t('SSH Key') : t('Password')))`。
   - 严禁使用 `innerHTML`，全部使用 `domEl` / `textContent`；列表清空继续调用 `clearSegmentList(listEl)` 以兼容 Glass 主题。
7. **`saveRemote()` 载荷**：
   - 发送 `auth_type`、`password`、`private_key_path`、`passphrase`、`clear_passphrase`、`reset_host_key`。

### 6.3 样式与多语言（`assets/settings.css` & `assets/i18n_dict.js`）

- `assets/settings.css`：
  ```css
  .remote-passphrase-bar { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
  .remote-passphrase-bar .input-with-action { flex: 1 1 220px; }
  ```
- `assets/i18n_dict.js`（`Settings -> Remote` 区块追加）：
  - `'Auth Method': '认证方式'`
  - `'Authentication method': '认证方式'`
  - `'SSH Key': 'SSH 密钥'`
  - `'Private Key Path': '私钥文件路径'`
  - `'Key Passphrase (optional)': '私钥口令（可选）'`
  - `'Leave empty if key has no passphrase': '若私钥无口令可留空'`
  - `'Leave empty to keep saved passphrase': '留空则保留已保存的口令'`
  - `'Saved passphrase will be cleared on Save': '保存时将清除已保存的口令'`
  - `'Clear Passphrase': '清除口令'`
  - `'Show passphrase': '显示口令'`
  - `'Hide passphrase': '隐藏口令'`

---

## 7. TUI 弹窗与文案设计

### 7.1 `src/ui/main_content/panes.rs` 边界
- **不修改** `panes.rs` 的顶栏渲染格式（维持 `SSH <display_target>` + 连接态着色 + `remote_cwd` 展示），避免窄窗格空间被挤占。

### 7.2 弹窗数据模型与过滤（`src/app/overlay/`）
- `src/app/overlay/remote_connect.rs`：
  - `RemoteHostRow` 新增 `pub auth_type: RemoteAuthType`；
  - `build_rows` 透传 `auth_type: host.auth_type`；
  - `filtered_indices` 增加 `row.auth_type.short_label().contains(&needle) || row.auth_type.as_str().contains(&needle)`，支持搜索 `key` / `publickey` / `password`。
- `src/app/overlay/new_workspace.rs`：
  - `NewWorkspaceRemoteRow` 新增 `pub auth_type: RemoteAuthType`；
  - `build_remote_rows` 与 `filtered_remote_indices` 同步处理。

### 7.3 弹窗次行文案统一（`src/ui/text/remote.rs`）
```rust
/// 列表次行协议、认证方式与端口展示，如 `Linux · SSH · key · port 22` 或 `SSH · password · port 22`。
pub fn remote_host_subtitle(
    os: Option<RemoteOs>,
    auth_type: RemoteAuthType,
    port: u16,
) -> String {
    match os {
        Some(os) => format!(
            "{} · SSH · {} · port {}",
            os.label(),
            auth_type.short_label(),
            port
        ),
        None => format!("SSH · {} · port {}", auth_type.short_label(), port),
    }
}
```
- `src/ui/overlay/remote_connect.rs`（`render_host_row`）与 `src/ui/overlay/new_workspace.rs`（`render_remote_row`）统一调用 `text::remote_host_subtitle(row.os, row.auth_type, row.port)`，消除两处重复拼装逻辑。

---

## 8. 边界条件、失败模式与安全检查清单

1. **存量 `remote.json` 兼容**：旧文件缺少 `auth_type` / `private_key_path` / `passphrase` 时，`#[serde(default)]` 自动解析为 `Password` 模式，零破坏。
2. **RSA SHA-2 兼容**：OpenSSH 8.8+ 默认禁用 legacy `ssh-rsa`（SHA-1），`authenticate_with_publickey` 对 RSA 私钥必须先调用 `handle.best_supported_rsa_hash().await` 协商 `rsa-sha2-512` / `rsa-sha2-256`，防止现代 Linux/macOS 服务器拒绝 RSA 密钥。
3. **非阻塞解密**：OpenSSH 加密私钥使用 bcrypt KDF，必须在 `tokio::task::spawn_blocking` 中解码，避免阻塞异步运行时。
4. **凭据零泄漏**：
   - `RemoteHostConfig` 与 `RemoteConnectTarget` / `RemoteAuth` 的 `Debug` 实现严禁打印 `password` 与 `passphrase`；
   - `GET /api/remote` 与 `PUT /api/remote` 响应均走 `RedactedRemoteHostView`，严禁包含明文凭据；
   - `RemoteConnectError::short_reason()` 仅携带路径或错误分类，严禁携带私钥内容或口令。
5. **切换认证方式 & 改 IP 安全**：
   - `publickey` 与 `password` 严格互斥，保存时清空另一套凭据；
   - 修改 `(ip, port)` 时强制清空 TOFU 指纹与旧 `passphrase`（保留 `private_key_path`）。
6. **HTML 资源规范门禁**：
   - 禁止内联 `<style>` / `<script>`、禁止 `innerHTML`、禁止外链；
   - 新增静态 DOM ID 全部通过 `cargo test --test web_assets` 校验。

---

## 9. 验证与测试策略

实施完成后按受影响范围执行精确验证：
1. `cargo test --test web_assets`（校验 `web.html` DOM ID、`settings_remote.js` Node `--check` 语法与脚本加载顺序）
2. `cargo test config::remote`（配置模型、向后兼容、路径校验与脱敏）
3. `cargo test remote::`（`RemoteConnectTarget` 脱敏、私钥加载与错误分类）
4. `cargo test settings::service::tests::remote` & `cargo test settings::service::tests::page`（API 合并矩阵、脱敏与前端资源断言）
5. `cargo test ui::overlay::remote_connect` & `cargo test ui::overlay::new_workspace` & `cargo test app::overlay::new_workspace`（TUI 弹窗次行渲染与搜索过滤）
6. `cargo fmt --check` & `cargo clippy --all-targets -- -D warnings`
7. 实机 Windows 公钥联调：`cargo test --test remote_windows_live windows_remote_publickey_auth_live -- --ignored --nocapture`（已对 `lab-windows` `192.168.210.27` 实测通过）
8. 涉及交互与外观的改动（Web 设置页表单与 TUI 弹窗）由用户运行 `cargo run` 实际确认。
