# 主区域窗格远程终端（SSH Console）— 详细设计

> 状态：**已实现并完成 Code Review 修复与自动化校验（工作区分支 `feat/pane-remote-terminal`，待用户人工实测并确认是否合并）**
> 关联任务：[task.md](task.md) · [review.md](review.md)
> 依据：用户需求 + Grill Me 7 轮边界确认（D1–D7）+ 既有代码架构实测核对。

---

## 1. 背景与目标

在 `lx-tui` 主区域（`src/ui/main_content/`）的终端窗格右键菜单中新增 `Remote terminal` 入口，允许用户无需离开 TUI 工作区，直接通过配置好的远程连接进入 **Windows / Linux / macOS** 目标主机的交互式控制台。

核心目标与硬约束：

1. **Web 控制台极简配置**：在 `assets/web.html` 的 Settings 页新增 `Remote` 导航项，页面采用对齐 `Prompt` 的主从分栏布局（左侧主机列表 + 可拖拽分隔条 + 右侧编辑卡片 + 顶栏 `Saved / Reset / Save` 脏态批量保存），**只提供 IP、用户名、密码 3 个配置输入框**（IP 默认 22 端口，同时兼容 `IP:端口` 与 IPv6）。
2. **原生模态选择弹窗**：主区域窗格右键点击 `Remote terminal` 后弹出居中模态框，布局与交互参考左侧 `Agents` 条目的 `Edit title` 弹窗（顶部单行输入框 + 紧凑分割线 + 双行列表 + 底部 3 枚胶囊按钮），顶部输入框承担实时搜索过滤，支持键盘与鼠标操作及滚动条。
3. **跨平台内置 SSH 客户端**：引入纯 Rust 异步 SSH 2.0 客户端 `russh`（选用 `ring` 加密后端复用既有依赖，避免 Windows 编译 CMake/NASM 依赖），支持本机 macOS / Linux / Windows 直连远端 Linux / macOS / Windows 10+（OpenSSH Server），自动兼容密码认证与 macOS/PAM 的 `keyboard-interactive` 认证。
4. **就地接管与严格资源释放**：先后台握手认证（失败不破坏原本地终端），成功后再替换当前窗格会话并清屏；支持 TOFU 主机指纹持久化校验；断开远程、关闭窗格/标签/工作区或退出 `lx-tui` 时确保释放全部 SSH 通道、网络连接与 Tokio 任务，不留僵尸任务或泄漏句柄。

---

## 2. 最终决策（Grill Me 收口）

| 编号 | 决策维度 | 最终结论 |
|---|---|---|
| D1 | 底层连接协议与实现 | 内置纯 Rust SSH 2.0 客户端 `russh`（`default-features = false, features = ["ring", "flate2", "rsa"]`），直连目标机 OpenSSH Server，申请远端 PTY（`xterm-256color`）+ shell，字节流直通窗格 `alacritty_terminal`。 |
| D2 | 远程终端打开位置 | 在被右键的主区域窗格内**就地进入**，不新建标签页、不自动分屏。 |
| D3 | 窗格会话生命周期与资源释放 | 先在后台完成 TCP + SSH 握手 + 主机指纹校验 + 认证 + 打开 shell 通道；**失败不破坏原本地终端**；成功后再终止原本地 PTY 并清屏切换为远程会话。处于远程态时右键菜单提供 `Disconnect remote`（行内二次确认）并隐藏本地路径项。远程断开（`exit` / 主动断开 / 断网）后立即释放 SSH 资源并自动拉起新的本地 shell。关闭窗格/标签/工作区或退出 `lx-tui` 时全量断开并终止全部 SSH 会话及在途连接任务。 |
| D4 | 模态弹窗交互 | 样式对齐左侧 Agents `Edit title`（宽 56、高 9–17 自适应、顶部单行 `>` 输入框 + `── remote hosts ──` 分割线 + 最多 5 条双行主机列表 + 底部 `↵ connect` / `^c clear` / `esc cancel`）。顶部输入框做实时模糊搜索（匹配 IP/用户名）；支持 `↑`/`↓`、滚轮与右侧滚动条 `▐`；单击选中，双击或 `Enter` / `↵ connect` 连接；`^c` / `clear` 清空搜索；`Esc` / `cancel` / 点击外部关闭。 |
| D5 | Web 配置字段与交互 | `assets/web.html` Settings 侧栏新增 `Remote` 页签，主区布局对齐 `Prompt` 主从分栏（工具栏 + 左侧主机列表与底部 `+ Add Host` + 可拖拽分隔条 `remote-resizer` + 右侧 `.editor-card` 空态/编辑区），脏态批量保存对齐 `actionBars`。表单**严格保留 IP、用户名、密码 3 个输入框**；IP 默认 22 端口，兼容 `IP:端口` 与 `[IPv6]:端口`；密码输入支持明文切换眼标，编辑已有项留空密码则保留旧密码（修改 IP 时要求重填密码并清空旧指纹，同批次删旧加新严禁复用旧 ID 继承旧密码/指纹）；配置文件 `~/.lx-t[-dev]/config/remote.json` 采用 `0600` 原子写入，GET API 严禁返回明文密码。 |
| D6 | SSH 主机指纹校验 | 采用 **TOFU（Trust On First Use）**：首次连接自动信任并把服务器公钥 SHA-256 指纹写入 `remote.json`；后续连接校验一致才放行认证；指纹变动时在发送密码前拦截并弹错误 Toast。修改 IP 或删除重加自动清空指纹；Web 编辑区在存在已保存指纹时额外展示只读指纹摘要与 `Reset Host Key` 操作按钮（不增加配置输入字段）。 |
| D7 | 重启持久化语义 | 远程会话为纯运行时内存态，不写入工作区布局数据库；退出并重启 `lx-tui` 后，所有窗格一律恢复为普通本地 shell，不自动重连远程。 |

---

## 3. 总体架构与模块依赖

严格遵守 `docs/standards/project-directory-structure.md` 的依赖方向与单文件 ≤ 1000 行规范：

```text
Web 浏览器 (assets/web.html + assets/settings_remote.js)
        │  GET / PUT /api/remote (带 token + 同源校验，密码脱敏)
        ▼
src/settings/service/remote.rs ──► src/config/remote.rs (~/.lx-t[-dev]/config/remote.json, 0600)
        │  SettingsEvent::RemoteChanged                ▲
        ▼                                              │ DiskConfigWatcher 热重载 / TOFU 指纹回写
src/event/inventory.rs & src/event/config_reload/ ─────┘
        │  更新 AppState.remote_config
        ▼
TUI 主区域窗格右键 ──► app::update::open_pane_menu (MenuCommand::RemoteTerminal / DisconnectRemote)
        │
        ▼
app::overlay::RemoteConnectDialog ◄──► ui::overlay::remote_connect (只读渲染)
        │  Effect::ConnectRemoteHost / Effect::DisconnectRemoteHost
        ▼
src/event/remote.rs (管理在途连接池 inflight + 调度后台 Tokio 连接任务)
        │
        ▼
src/remote/ (唯一依赖 russh 的模块：TCP/SSH 握手 + TOFU + 密码/PAM 认证 + PTY/Shell + 双向泵)
        │  AppEvent::RemoteConnected / RemoteConnectFailed / PaneOutput / PaneExit
        ▼
src/event/session.rs (HashMap<PaneId, PaneSession::{Local(PtySession), Remote(RemoteSshSession)}>)
        │  输出喂入 Terminal::feed，键盘/粘贴/鼠标/Resize 经 PaneSession 转发
        ▼
src/ui/main_content/panes.rs (顶部边框展示 SSH user@ip 标识)
```

### 模块边界与依赖铁律

- `src/remote/`：**唯一允许导入 `russh` 的模块**，不依赖 `app/`、`ui/`、`event/`、`db/`。
- `src/config/remote.rs`：纯配置模型、IP/端口解析校验与 `0600` 原子读写，复用 `config::openclaw::write_private_file_atomic`（同属 `src/config/`），不依赖 `russh` 或 `app/`。
- `src/app/`：纯状态与状态转移，无 IO、无异步；仅新增 `AppState.remote_config`、`Pane.remote`、`Overlay::RemoteConnect`、`MenuCommand::{RemoteTerminal, DisconnectRemote}`、`Effect::{ConnectRemoteHost, DisconnectRemoteHost}`。
- `src/ui/`：纯只读渲染；新增 `src/ui/overlay/remote_connect.rs` 与 `src/ui/text/remote.rs`，修改 `src/ui/main_content/panes.rs` 顶部标题与 `src/ui/overlay/menu.rs` 菜单标签映射。
- `src/event/`：唯一持有 `PaneSession` 表与 `inflight_remote_connects` 任务表，负责连接调度、会话替换、TOFU 落盘、断线恢复本地 shell 与退出全量释放。

---

## 4. 数据模型与配置持久化（`src/config/remote.rs`）

### 4.1 配置文件路径与权限

- 路径：`user_data_root().join("config").join("remote.json")`
  - 生产：`~/.lx-t/config/remote.json`
  - 开发：`~/.lx-t-dev/config/remote.json`
- 写入方式：复用 `super::openclaw::write_private_file_atomic`，父目录收紧为 `0700`，文件独占创建为 `0600`，写满 `sync_all` 后原子 `rename_over`，写前持进程级 `remote_config_io_lock()` 防止并发 TOFU 回写与 Web PUT 覆盖冲突。

### 4.2 核心数据结构与脱敏 `Debug`

```rust
// src/config/remote.rs

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use super::ConfigError;

/// 默认 SSH 端口。
pub const DEFAULT_SSH_PORT: u16 = 22;

/// 单条远程主机配置（仅 IP、用户名、密码三项用户输入 + 系统维护的 id 与 TOFU 指纹）。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteHostConfig {
    /// 稳定唯一 ID（由服务端自动分配，如 `remote-1`，仅作内部引用键）。
    pub id: String,
    /// 用户配置的 IP 或 `IP:port`（支持 IPv4、IPv6、`[IPv6]:port`）。
    pub ip: String,
    /// SSH 登录用户名。
    pub username: String,
    /// SSH 登录密码（落盘 0600；GET API 与日志严禁透出明文）。
    pub password: String,
    /// TOFU 首次连接保存的远端主机公钥 SHA-256 指纹（格式 `SHA256:...`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_key_fingerprint: Option<String>,
}

/// 自定义 Debug，防止密码经日志或断言 panic 泄漏。
impl fmt::Debug for RemoteHostConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteHostConfig")
            .field("id", &self.id)
            .field("ip", &self.ip)
            .field("username", &self.username)
            .field("password", &"[REDACTED]")
            .field("host_key_fingerprint", &self.host_key_fingerprint)
            .finish()
    }
}

/// 远程连接配置根对象（对应 `config/remote.json`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSettings {
    #[serde(default)]
    pub hosts: Vec<RemoteHostConfig>,
}

/// 解析后的标准 IP 与端口。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParsedRemoteAddr {
    pub ip: IpAddr,
    pub port: u16,
}

impl ParsedRemoteAddr {
    pub fn socket_addr(self) -> SocketAddr {
        SocketAddr::new(self.ip, self.port)
    }

    /// 规范化展示地址：默认 22 端口隐藏端口，非 22 端口显示 `ip:port` 或 `[ipv6]:port`。
    pub fn display_host(self) -> String {
        match (self.ip, self.port) {
            (IpAddr::V4(v4), DEFAULT_SSH_PORT) => v4.to_string(),
            (IpAddr::V4(v4), port) => format!("{v4}:{port}"),
            (IpAddr::V6(v6), DEFAULT_SSH_PORT) => format!("[{v6}]"),
            (IpAddr::V6(v6), port) => format!("[{v6}]:{port}"),
        }
    }
}
```

### 4.3 IP / 端口解析与校验规则

严格满足“只支持 IP、用户、密码配置，IP 默认 22 端口且兼容 `IP:端口`”：

```rust
/// 解析用户输入 IP 字符串：
/// - `192.168.1.10`         -> (192.168.1.10, 22)
/// - `192.168.1.10:2222`    -> (192.168.1.10, 2222)
/// - `::1` / `fe80::1`      -> (::1, 22)
/// - `[::1]:2222`           -> (::1, 2222)
/// 拒绝域名、空白、控制字符、端口 0 或越界端口。
pub fn parse_remote_ip(raw: &str) -> Result<ParsedRemoteAddr, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("IP address is required".into());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("IP address must not contain whitespace or control characters".into());
    }
    // 1. `[ipv6]` 或 `[ipv6]:port`
    if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((ip_part, after)) = rest.split_once(']') else {
            return Err(format!("invalid IPv6 address: {trimmed}"));
        };
        let v6: Ipv6Addr = ip_part
            .parse()
            .map_err(|_| format!("invalid IPv6 address: {trimmed}"))?;
        let port = if after.is_empty() {
            DEFAULT_SSH_PORT
        } else if let Some(port_str) = after.strip_prefix(':') {
            parse_port(port_str)?
        } else {
            return Err(format!("invalid IPv6 port syntax: {trimmed}"));
        };
        return Ok(ParsedRemoteAddr {
            ip: IpAddr::V6(v6),
            port,
        });
    }
    // 2. 纯 IPv6（含两个及以上冒号，无端口）
    if trimmed.matches(':').count() >= 2 {
        let v6: Ipv6Addr = trimmed
            .parse()
            .map_err(|_| format!("invalid IPv6 address: {trimmed}"))?;
        return Ok(ParsedRemoteAddr {
            ip: IpAddr::V6(v6),
            port: DEFAULT_SSH_PORT,
        });
    }
    // 3. `ipv4:port`
    if let Some((ip_part, port_str)) = trimmed.split_once(':') {
        let v4: Ipv4Addr = ip_part
            .parse()
            .map_err(|_| format!("invalid IPv4 address: {trimmed}"))?;
        let port = parse_port(port_str)?;
        return Ok(ParsedRemoteAddr {
            ip: IpAddr::V4(v4),
            port,
        });
    }
    // 4. 纯 IPv4
    let v4: Ipv4Addr = trimmed
        .parse()
        .map_err(|_| format!("invalid IP address (IPv4 or IPv6 required): {trimmed}"))?;
    Ok(ParsedRemoteAddr {
        ip: IpAddr::V4(v4),
        port: DEFAULT_SSH_PORT,
    })
}

fn parse_port(raw: &str) -> Result<u16, String> {
    let port: u16 = raw
        .parse()
        .map_err(|_| format!("invalid port number: {raw}"))?;
    if port == 0 {
        return Err("port must be between 1 and 65535".into());
    }
    Ok(port)
}
```

整表校验 `validate_remote_settings(&RemoteSettings)`：
- 每条 `id` 非空、仅含 `[a-z0-9_-]` 且表内唯一；
- 每条 `ip` 经 `parse_remote_ip` 校验通过；
- 每条 `username` trim 后非空、长度 ≤ 128、不含控制字符与空白；
- 每条 `password` 非空、长度 ≤ 1024、不含 `\0` / `\r` / `\n`；
- `(ParsedRemoteAddr, username)` 二元组去重（禁止完全重复的同主机同用户条目）；
- `host_key_fingerprint` 若为 `Some`，必须非空、无控制字符/空白且以 `SHA256:` 开头。

### 4.4 TOFU 指纹原地安全更新

当 SSH 首次连接成功学习到新指纹时，不能整份覆盖磁盘上用户刚通过 Web 修改的其它主机；提供持锁 Read-Modify-Write 辅助函数：

```rust
/// 在 IO 锁保护下为指定 `(host_id, expected_addr)` 持久化首次学习到的 TOFU 指纹。
/// 若用户在连接期间已删除该主机或修改了 IP，则静默跳过，避免写回脏数据。
pub fn save_learned_host_key_at(
    path: &Path,
    host_id: &str,
    expected_addr: ParsedRemoteAddr,
    fingerprint: &str,
) -> Result<Option<RemoteSettings>, ConfigError> {
    let _guard = remote_config_io_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut settings = load_remote_from(path)?;
    let Some(host) = settings.hosts.iter_mut().find(|h| h.id == host_id) else {
        return Ok(None);
    };
    if parse_remote_ip(&host.ip).ok() != Some(expected_addr) {
        return Ok(None);
    }
    if host.host_key_fingerprint.is_some() {
        return Ok(None);
    }
    host.host_key_fingerprint = Some(fingerprint.to_string());
    save_remote_unlocked(path, &settings)?;
    Ok(Some(settings))
}
```

---

## 5. 内置纯 Rust SSH 客户端模块（`src/remote/`）

### 5.1 Cargo 依赖选择

在 `Cargo.toml` 新增最小依赖：

```toml
# 远程终端内置 SSH 2.0 客户端：复用依赖树已有的 ring/flate2，避免 Windows 引入 aws-lc-rs 的 CMake/NASM 构建依赖。
russh = { version = "0.63", default-features = false, features = ["ring", "flate2", "rsa"] }
```

> 实现前以 `cargo check` 验证 `russh` 版本与 `ring 0.17` 在当前 `Cargo.lock` 的解析无版本冲突（若 crates.io 最新兼容版本微调，按实际 lockfile 版本锁定）。

### 5.2 模块拆分

- `src/remote/mod.rs`：对外公开类型 `RemoteConnectTarget`、`RemoteConnectOutcome`、`RemoteConnectError`、`RemoteSshSession`、`connect_ssh`。
- `src/remote/client.rs`：`SshClientHandler`（TOFU `check_server_key`）、密码 + `keyboard-interactive` 回退认证逻辑、PTY/Shell 启动与双向 `select!` I/O 泵。
- `src/remote/tests.rs`：纯逻辑单元测试（错误脱敏、TOFU 匹配/不匹配/首次信任状态机、输入命令队列关闭与资源释放测试；使用内存/回环 mock 覆盖断连与取消场景）。

### 5.3 核心连接与认证关键代码（兼容 Windows / Linux / macOS）

```rust
// src/remote/client.rs

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use russh::client::{self, AuthResult, KeyboardInteractiveAuthResponse};
use russh::keys::{HashAlg, PublicKeyOrCertificate};
use russh::{ChannelMsg, Disconnect, MethodKind};
use tokio::sync::mpsc;

use crate::config::remote::ParsedRemoteAddr;
use crate::pty::PtyEvent;
use crate::tiling::PaneId;

/// SSH 建连 + 认证 + 打开远端 shell 的总超时。
pub const SSH_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 心跳探测间隔（用于发现静默断网/VPN 掉线）。
pub const SSH_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);
/// 连续无响应心跳上限（3 × 30s = 90s）。
pub const SSH_KEEPALIVE_MAX: usize = 3;
/// 断开时等待远端优雅关闭的最大宽限时长。
pub const SSH_DISCONNECT_GRACE: Duration = Duration::from_millis(300);
/// keyboard-interactive 最多交互轮数，避免错误密码时服务端死循环提示。
const MAX_KBD_INT_ROUNDS: usize = 4;

/// 传给后台 I/O 泵的控制命令。
#[derive(Debug)]
pub(crate) enum RemoteCommand {
    Write(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    Disconnect,
}

/// TOFU 主机指纹校验状态。
#[derive(Debug, Default)]
struct HostKeyState {
    expected: Option<String>,
    observed: Option<String>,
    mismatch: Option<(String, String)>, // (expected, observed)
}

struct SshClientHandler {
    host_key: Arc<Mutex<HostKeyState>>,
}

impl client::Handler for SshClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let observed = server_public_key
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string();
        let mut guard = self.host_key.lock().unwrap_or_else(|e| e.into_inner());
        guard.observed = Some(observed.clone());
        match guard.expected.as_deref() {
            Some(expected) if expected == observed => Ok(true),
            Some(expected) => {
                guard.mismatch = Some((expected.to_string(), observed));
                Ok(false) // 在发送密码之前直接中止握手
            }
            None => Ok(true), // TOFU：首次连接信任，握手成功后持久化
        }
    }
}

/// 跨平台密码认证：
/// 1. 先走标准 `authenticate_password`（Linux / Windows OpenSSH Server / 大多数 macOS）；
/// 2. 若服务端拒绝但允许 `keyboard-interactive`（macOS PAM 默认配置常见），自动回退 PAM 问答。
async fn authenticate_with_password_fallback(
    handle: &mut client::Handle<SshClientHandler>,
    username: &str,
    password: &str,
) -> Result<(), RemoteConnectError> {
    let result = handle
        .authenticate_password(username, password)
        .await
        .map_err(|e| RemoteConnectError::Protocol(e.to_string()))?;
    if result.success() {
        return Ok(());
    }
    let allow_kbd_int = matches!(
        result,
        AuthResult::Failure { remaining_methods, .. }
            if remaining_methods.contains(&MethodKind::KeyboardInteractive)
    );
    if !allow_kbd_int {
        return Err(RemoteConnectError::AuthFailed);
    }

    let mut resp = handle
        .authenticate_keyboard_interactive_start(username, None)
        .await
        .map_err(|e| RemoteConnectError::Protocol(e.to_string()))?;

    for _ in 0..MAX_KBD_INT_ROUNDS {
        match resp {
            KeyboardInteractiveAuthResponse::Success => return Ok(()),
            KeyboardInteractiveAuthResponse::Failure { .. } => {
                return Err(RemoteConnectError::AuthFailed);
            }
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                let answers: Vec<String> = prompts
                    .iter()
                    .map(|_| password.to_string())
                    .collect();
                resp = handle
                    .authenticate_keyboard_interactive_respond(answers)
                    .await
                    .map_err(|e| RemoteConnectError::Protocol(e.to_string()))?;
            }
        }
    }
    Err(RemoteConnectError::AuthFailed)
}
```

### 5.4 PTY 分配、双向泵与资源释放关键代码

关键跨平台细节：
- `request_pty(true, "xterm-256color", cols.max(1) as u32, rows.max(1) as u32, 0, 0, &[])`：
  - Linux (`sshd`)：分配 POSIX PTY，`TERM=xterm-256color`，完整支持颜色、vim、htop、tmux、括号粘贴与鼠标上报。
  - macOS (`sshd`)：分配 BSD PTY，启动用户登录 shell（`zsh` / `bash`）。
  - Windows 10/11 (`OpenSSH Server`)：内部映射为 ConPTY（支持 VT100/ANSI 序列与窗口尺寸变更），启动默认 shell（`cmd.exe` / `powershell.exe` / `pwsh.exe`）。传空 `terminal_modes: &[]` 避免 POSIX 特有标志在 Windows 端引发兼容异常。
- `nodelay: true`：关闭 TCP Nagle 算法，保证单字节击键零延迟。
- `inactivity_timeout: None` + `keepalive_interval: Some(30s)` + `keepalive_max: 3`：长时静默交互不断线，但物理断网 90s 内可靠触发退出并回落本地 shell。

```rust
// src/remote/mod.rs

/// 单个窗格的远端 SSH 会话句柄。
pub struct RemoteSshSession {
    cmd_tx: Option<mpsc::UnboundedSender<RemoteCommand>>,
    task: Option<tokio::task::JoinHandle<()>>,
    closed: Arc<AtomicBool>,
    size: (u16, u16),
    token: u64,
}

impl RemoteSshSession {
    pub fn token(&self) -> u64 {
        self.token
    }

    pub fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let Some(tx) = self.cmd_tx.as_ref() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "remote ssh session closed",
            ));
        };
        tx.send(RemoteCommand::Write(bytes.to_vec())).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::BrokenPipe, "remote ssh task exited")
        })
    }

    pub fn resize(&mut self, cols: u16, rows: u16) -> std::io::Result<()> {
        let next = (cols.max(1), rows.max(1));
        if self.size == next {
            return Ok(());
        }
        self.size = next;
        if let Some(tx) = self.cmd_tx.as_ref() {
            let _ = tx.send(RemoteCommand::Resize {
                cols: next.0,
                rows: next.1,
            });
        }
        Ok(())
    }

    /// 非阻塞触发断开：置位 closed 阻断后续事件、发 Disconnect、后台限时回收并 abort。
    pub fn kill(&mut self) {
        self.closed.store(true, Ordering::Release);
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(RemoteCommand::Disconnect);
        }
        if let Some(task) = self.task.take() {
            // 在 Tokio 运行时内限时等待优雅发完 SSH_MSG_DISCONNECT，超时强制 abort。
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move {
                    let mut task = task;
                    if tokio::time::timeout(SSH_DISCONNECT_GRACE, &mut task)
                        .await
                        .is_err()
                    {
                        task.abort();
                    }
                });
            } else {
                task.abort();
            }
        }
    }

    /// 退出 lx-tui 时的同步受控关闭：限时等待优雅断开，超时 abort，保证退出不泄漏任务。
    pub async fn shutdown(&mut self) {
        self.closed.store(true, Ordering::Release);
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(RemoteCommand::Disconnect);
        }
        if let Some(mut task) = self.task.take() {
            if tokio::time::timeout(SSH_DISCONNECT_GRACE, &mut task)
                .await
                .is_err()
            {
                task.abort();
            }
        }
    }
}

impl Drop for RemoteSshSession {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(RemoteCommand::Disconnect);
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}
```

双向 I/O 泵的关键退场逻辑：
- 收到 `ChannelMsg::ExitStatus` 时**不立即 break**，继续读直到 `ChannelMsg::Eof` / `ChannelMsg::Close` / `None`，避免截断远端最后几行退出输出；
- 退出循环后依次执行 `timeout(300ms, channel.close())` → `timeout(300ms, handle.disconnect(Disconnect::ByApplication, "", "en"))`；
- 仅当 `!closed.swap(true, Ordering::AcqRel)`（非宿主主动 kill/shutdown）时才回调 `on_event(PtyEvent::Exited)`，避免主动切换/退出触发多余的断线提示。

---

## 6. 状态层与更新层（`src/app/`）

### 6.1 `AppState` 与 `Pane` 扩展

1. `src/app/state.rs`：
   - 新增字段 `pub remote_config: crate::config::remote::RemoteSettings`（启动加载，热重载与 `SettingsEvent::RemoteChanged` 同步更新）。
2. `src/app/state/pane.rs`：
   - 新增类型与字段（纯运行时内存，**不写入 `db/` 工作区布局表**）：

```rust
/// 窗格远程 SSH 连接阶段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneRemoteStatus {
    /// 后台正在握手/认证，此时原本地终端保持完整可用。
    Connecting { connect_id: u64 },
    /// 已切换至远端 SSH 控制台。
    Connected,
}

/// 窗格当前关联的远程连接元信息（纯运行时内存，重启丢失）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneRemoteState {
    pub host_id: String,
    /// 展示用目标，例如 `ubuntu@192.168.1.10` 或 `root@10.0.0.5:2222`。
    pub display_target: String,
    pub status: PaneRemoteStatus,
}
```

在 `Pane` 上增加：
- `pub remote: Option<PaneRemoteState>`（默认 `None`）
- 辅助方法：
  - `pub fn is_remote_connected(&self) -> bool`
  - `pub fn is_remote_connecting(&self) -> bool`
  - `pub fn remote_display_target(&self) -> Option<&str>`

### 6.2 右键菜单与浮层模型

1. `src/app/overlay/mod.rs`：
   - `OverlayKind` 新增 `RemoteConnect`
   - `Overlay` 新增 `RemoteConnect(RemoteConnectDialog)`（`Overlay::input` / `input_mut` 返回 `Some(&dialog.query)`）
   - `MenuCommand` 新增：
     - `RemoteTerminal`（`requires_confirm() == false`）
     - `DisconnectRemote`（`requires_confirm() == true`，行内二次确认 `Disconnect remote` → `Confirm disconnect remote`）
2. `src/app/overlay/remote_connect.rs`（新文件，避免 `overlay/mod.rs` 超 1000 行）：

```rust
/// 弹窗内单条远程主机快照（打开时自 `AppState.remote_config` 生成）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteHostRow {
    pub id: String,
    /// 第 1 行主标识：`user@ip`（默认 22 端口）或 `user@ip:port`。
    pub display_target: String,
    /// 原始 IP 字符串（用于搜索过滤）。
    pub ip: String,
    /// 解析后的端口号（用于第 2 行展示 `SSH · port 22`）。
    pub port: u16,
    /// 用户名（用于搜索过滤）。
    pub username: String,
    /// 目标窗格当前是否已连接此主机。
    pub connected: bool,
}

/// 主区域窗格右键打开的远程终端选择弹窗（结构对齐 `AgentTitleDialog`）。
#[derive(Debug)]
pub struct RemoteConnectDialog {
    pub workspace: usize,
    pub tab: usize,
    pub pane: PaneId,
    pub query: TextInput,
    pub rows: Vec<RemoteHostRow>,
    /// 当前选中项在 `filtered_indices()` 中的下标。
    pub selected: usize,
    /// 滚轮/滚动条拖动后的显式视口起点；键盘上下移动时清空以自动跟随选中项。
    pub viewport: Option<usize>,
    /// 滚动条 thumb 拖拽偏移（置于 dialog 内，关窗即释放，无全局残留）。
    pub scroll_drag: Option<u16>,
    /// 双击检测状态（记录上次点击行下标与时间，参考 `NewAgentDialog`）。
    pub last_click: Option<(usize, Instant)>,
}

impl RemoteConnectDialog {
    /// 大小写不敏感子串过滤：匹配 `display_target`、`ip`、`username` 与端口字符串。
    pub fn filtered_indices(&self) -> Vec<usize> { ... }
    pub fn selected_host(&self) -> Option<&RemoteHostRow> { ... }
    pub fn normalize_selection(&mut self) { ... }
    pub fn move_selection(&mut self, delta: isize) -> bool { ... }
    pub fn select(&mut self, filtered_index: usize) -> bool { ... }
    pub fn clear_query(&mut self) -> bool { ... }
    pub fn scroll_viewport(&mut self, delta: isize, current_start: usize, visible: usize) -> bool { ... }
    pub fn set_viewport(&mut self, offset: usize, visible: usize) -> bool { ... }
}
```

### 6.3 窗格右键菜单排序与显隐（`src/app/update/menu/mod.rs`）

严格遵守 `docs/standards/tui-design-requirements.md` 分组规范（新建/打开 → 切换/导航 → 重命名 → 关闭，`Close` 恒末位）：

```rust
// open_pane_menu 片段
let pane_state = state.active_tab().pane(pane);
let is_remote_connected = pane_state.is_some_and(Pane::is_remote_connected);
let has_remote_state = pane_state.is_some_and(|p| p.remote.is_some());

let mut commands = vec![
    MenuCommand::SplitRight,
    MenuCommand::SplitDown,
    MenuCommand::OpenPrompt,
    MenuCommand::RemoteTerminal,
];
if has_remote_state {
    commands.push(MenuCommand::DisconnectRemote);
}
// 远程连接态下隐藏本地工作区路径命令，避免误把本地路径 cd 写进远端主机
if !is_remote_connected {
    if state.workspaces.get(workspace).is_some_and(|ws| ws.cwd.is_some()) {
        commands.push(MenuCommand::SwitchToWorkspaceCwd);
    }
    if let Some(pane_target) = pane_state
        && let Some(terminal_cwd) = pane_effective_cwd(pane_target)
        && state
            .workspaces
            .get(workspace)
            .is_some_and(|ws| ws.cwd.as_deref() != Some(terminal_cwd.as_path()))
    {
        commands.push(MenuCommand::SyncWorkspaceToTerminalCwd);
    }
    if state.workspaces.get(workspace).is_some_and(|ws| {
        ws.cwd.is_some()
            || ws
                .tabs
                .get(tab)
                .and_then(|t| t.pane(pane))
                .and_then(pane_effective_cwd)
                .is_some()
    }) {
        commands.push(MenuCommand::CopyPath);
    }
}
if state.active_tab().layout.pane_ids().len() > 1 {
    commands.push(MenuCommand::ClosePane);
}
```

### 6.4 Effect 定义与更新逻辑（`src/app/effects.rs` + `src/app/update/remote_connect.rs`）

在 `Effect` 新增两个变体：
- `Effect::ConnectRemoteHost { pane: PaneId, host_id: String }`
- `Effect::DisconnectRemoteHost { pane: PaneId }`

弹窗交互更新（`src/app/update/remote_connect.rs`）：
- `open_remote_connect_dialog(state, workspace, tab, pane)`：
  - 校验目标窗格仍存在；
  - 将 `state.remote_config.hosts` 映射为 `Vec<RemoteHostRow>`（若该窗格当前正连接某 `host_id`，标记 `connected = true` 并默认高亮该条，否则高亮第 0 条）；
  - 写入 `state.overlay = Some(Overlay::RemoteConnect(dialog))`。
- `apply_remote_connect_key(state, key)`：
  - `Esc`：若输入框有选区优先清选区，否则 `close_overlay(state)`；
  - `Enter`：`commit_remote_connect(state)`（若无可选主机则静默忽略、保持弹窗）；
  - `Up` / `Down`：`dialog.move_selection(-1 / 1)`；
  - `Clear`（`^c` 无选区）：`dialog.clear_query()`，保持弹窗；
  - 其他编辑键（字符/Backspace/Delete/移动/全选）：编辑 `dialog.query` 后调用 `dialog.normalize_selection()`；
  - 粘贴（`apply_overlay_paste`）：注入 `dialog.query` 后调用 `dialog.normalize_selection()`。
- `commit_remote_connect(state)`：
  - 取出当前选中 `RemoteHostRow` 与 `(pane, host_id)`；
  - 再次校验目标窗格仍存在于 `state` 中；
  - 关闭弹窗 `close_overlay(state)`；
  - 推入 `Effect::ConnectRemoteHost { pane, host_id }`。
- Toast 归属规范遵循 `AGENTS.md`：确认连接后弹窗立即关闭（`state.overlay == None`），因此连接中/成功/失败/断开的 Toast 统一经 `app::update::show_toast_at(state, Some(pane), toast)` 锚定到该终端窗格顶部居中显示！

---

## 7. UI 渲染层（`src/ui/`）

### 7.1 远程终端选择模态弹窗（`src/ui/overlay/remote_connect.rs`）

视觉结构与 `src/ui/overlay/agent_title.rs` 保持高度一致，并融合 `NewAgentDialog` 的滚动条能力：

```text
┌ Remote terminal ─────────────────────────────────────┐
│                                                      │
│ > search remote hosts                                │  ← 行 0: modal_input 暗底条 + 硬件光标
│ ──remote hosts────────────────────────────────────── │  ← 行 1: 紧凑分割线 (同 AgentTitleDialog)
│ ❯ ubuntu@192.168.1.20                    (connected) │  ← 双行条目 1 (选中铺 overlay_selection)
│   SSH · port 22                                      │  ← 次行 muted
│   admin@192.168.211.135                            ▐ │  ← 双行条目 2 (溢出时右缘显示滚动条 ▐)
│   SSH · port 22                                      │
│   dev@10.0.0.8:2222                                  │
│   SSH · port 2222                                    │
│                                                      │
│  ↵ connect    ^c clear    esc cancel                 │  ← 末行: 3 枚胶囊按钮 (无可选时 connect 置灰)
└──────────────────────────────────────────────────────┘
```

关键几何与命中函数（全部纯函数，渲染与鼠标命中共享单一口径）：
- 常量：`REMOTE_CONNECT_WIDTH = 56`、`REMOTE_CONNECT_MIN_HEIGHT = 9`、`REMOTE_CONNECT_MAX_HEIGHT = 17`、`REMOTE_CONNECT_MAX_ENTRIES = 5`；
- `remote_connect_shell(screen: Rect, row_count: usize) -> Option<ModalShell>`：
  - `entries = row_count.clamp(1, 5)`，`height = (entries * 2 + 7).clamp(9, 17)`（与 `agent_title_shell` 完全同公式！）；
- `remote_connect_max_rows(shell) -> usize`：`usize::from(shell.inner.height.saturating_sub(3)) / 2`；
- `remote_connect_visible_start(dialog, filtered_len, max_rows) -> usize`：有 `dialog.viewport` 时夹取使用，否则跟随 `dialog.selected`；
- `remote_connect_search_rect(shell) -> Option<Rect>`：用于 `overlay_input_rect` 支持点击定位光标、拖选与双击选词；
- `remote_connect_scrollbar(shell, dialog) -> Option<ScrollbarLayout>`：`filtered.len() > max_rows` 时沿列表区最右 1 列绘制纯 `▐` 滚动条（不画轨道竖线），列表渲染宽度同步 −1；
- `remote_connect_row_at(shell, dialog, col, row) -> Option<usize>`：映射两行到同一个 `filtered_index`，排除滚动条列；
- `remote_connect_button_at(shell, col, row) -> Option<RemoteConnectButton>`：`Connect / Clear / Cancel`，内框高度 < 2 时返回 `None` 避免重叠。

空态展示：
- `dialog.rows.is_empty()`：居中 muted 显示 `No remote hosts configured · add in Web Settings`；
- `!dialog.rows.is_empty() && filtered.is_empty()`：居中 muted 显示 `No matching remote hosts`；
- 无可选项时 `↵ connect` 胶囊按钮降级为 `style::muted()`（点击无效）。

### 7.2 窗格顶边框标题（`src/ui/main_content/panes.rs`）

修改 `pane_display_title(id, pane)`：
- 当 `pane.remote` 为 `Some(remote)` 且 `remote.status == PaneRemoteStatus::Connected` 时：
  - 优先构造 `SSH <display_target>`；若远端 shell 通过 OSC 0/2 推送了非空窗口标题，拼接为 `SSH <display_target> · <osc_title>`（遵循既有 `MAX_PANE_TITLE_WIDTH = 36` 与 `truncate_to_width`）；
  - 标题着色使用 `style::lx_cwd_switched()`（青色高亮）或 `style::border_title()`，让用户一眼区分哪个窗格正在操作远端电脑（避免把危险命令敲错到生产服务器！这里建议 `SSH ` 前缀用 `style::accent()` + `<display_target>` 用 `style::border_title()`，与左侧 worktree/右栏标签语义一致且不破坏静默暗灰边框）。
- 当 `pane.remote` 为 `None` 或 `Connecting` 时：保持原有 `text::pane_title(...)` 不变。
- 右侧 Agent 路径：`pane.is_remote_connected()` 为真时直接不展示本地 Agent 路径。

### 7.3 集中英文文案（`src/ui/text/remote.rs`）

遵循 `docs/standards/code-writing-standards.md`（TUI 用户可见文案全部英文并收敛于 `ui/text/`）：
- 菜单项：`MENU_REMOTE_TERMINAL = "Remote terminal"`、`MENU_DISCONNECT_REMOTE = "Disconnect remote"`、`MENU_CONFIRM_DISCONNECT_REMOTE = "Confirm disconnect remote"`；
- 弹窗：`REMOTE_CONNECT_TITLE = "Remote terminal"`、`REMOTE_CONNECT_SEARCH = "search remote hosts"`、`REMOTE_CONNECT_SECTION = "remote hosts"`、`REMOTE_CONNECT_EMPTY = "No remote hosts configured · add in Web Settings"`、`REMOTE_CONNECT_NO_MATCH = "No matching remote hosts"`、`BUTTON_CONNECT = " ↵ connect "`、`REMOTE_CONNECTED_TAG = "(connected)"`、`REMOTE_SSH_PORT_PREFIX = "SSH · port "`；
- Toast：`remote_connecting_toast(target)`、`remote_connected_toast(target)`、`remote_disconnected_toast(target)`、`remote_connect_cancelled_toast(target)`、`remote_host_not_found_toast()`、`remote_connect_failed_toast(target, reason)`、`remote_host_key_mismatch_toast(target)`。

---

## 8. 事件循环、会话抽象与资源释放（`src/event/`）

### 8.1 统一窗格会话抽象 `PaneSession`

将 `src/event/mod.rs` 中的 `HashMap<PaneId, PtySession>` 升级为 `HashMap<PaneId, PaneSession>`（定义在 `src/event/session.rs` 或 `src/event/remote.rs`）：

```rust
/// 单个终端窗格背后的真实传输会话：本地 PTY 或远端 SSH。
pub(crate) enum PaneSession {
    Local(PtySession),
    Remote(RemoteSshSession),
}

impl PaneSession {
    pub(crate) fn token(&self) -> u64 {
        match self {
            Self::Local(s) => s.token(),
            Self::Remote(s) => s.token(),
        }
    }

    pub(crate) fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        match self {
            Self::Local(s) => s.write(bytes),
            Self::Remote(s) => s.write(bytes),
        }
    }

    pub(crate) fn resize(&mut self, cols: u16, rows: u16) -> std::io::Result<()> {
        match self {
            Self::Local(s) => s.resize(cols, rows),
            Self::Remote(s) => s.resize(cols, rows),
        }
    }

    /// 远程会话没有本机进程 PID，天然跳过本地 cwd 轮询与本地 Agent 探测。
    pub(crate) fn process_id(&self) -> Option<u32> {
        match self {
            Self::Local(s) => s.process_id(),
            Self::Remote(_) => None,
        }
    }

    pub(crate) fn is_remote(&self) -> bool {
        matches!(self, Self::Remote(_))
    }

    pub(crate) fn kill(&mut self) {
        match self {
            Self::Local(s) => s.kill(),
            Self::Remote(s) => s.kill(),
        }
    }
}
```

优势：
- 键盘（`handle_key_event`）、粘贴（`handle_paste_event`）、鼠标上报（`handle_pane_wheel` / `forward_pane_mouse_event`）、尺寸同步（`resize_sessions`）、输出喂入（`handle_pane_output`）**全部零分叉复用同一 `write_to_pane` / `resize` / `token` 通道**；
- `process_id()` 对 `Remote` 返回 `None`，`poll_process_cwds` 与 `poll_active_agents_with_tracker` 零侵入自动跳过远程窗格；
- `reconcile_sessions_with_host` 清理已关闭窗格时自动调用 `session.kill()` 断开 SSH。

### 8.2 异步连接与竞态防护（`src/event/remote.rs`）

维护 `RemoteConnectManager`（栈上由 `run_loop` 持有）：

```rust
pub(crate) struct RemoteConnectManager {
    next_connect_id: u64,
    /// 每个窗格至多一个在途 SSH 连接任务：重新发起连接/取消/关窗/退出时立刻 abort。
    inflight: HashMap<PaneId, (u64, tokio::task::JoinHandle<()>)>,
}
```

在 `AppEvent`（`src/event/app_event.rs`）新增两个事件：

```rust
RemoteConnected {
    pane: PaneId,
    connect_id: u64,
    host_id: String,
    display_target: String,
    addr: ParsedRemoteAddr,
    learned_fingerprint: Option<String>,
    session: RemoteSshSession,
},
RemoteConnectFailed {
    pane: PaneId,
    connect_id: u64,
    display_target: String,
    error: RemoteConnectError,
},
```

完整状态流转：
1. **发起连接**（消费 `Effect::ConnectRemoteHost { pane, host_id }`）：
   - 从 `state.remote_config` 查找 `host_id`（不存在则锚定该窗格弹 Warning Toast 返回）；
   - 若该窗格已有在途连接任务，先 `abort()` 旧任务；
   - 分配 `connect_id` 与新的 `token = next_pty_token()`；
   - 若窗格尚未处于 `Connected`，将 `pane.remote = Some(PaneRemoteState { host_id, display_target, status: Connecting { connect_id } })`（**不杀当前本地 PTY**！若窗格已在另一台远程机上，保持旧远程会话直到新连接成功）；
   - 弹窗格锚定 Toast `Connecting to <user@ip>…`；
   - `tokio::spawn` 执行 `remote::connect_ssh(...)`（带 10s 超时、TOFU 校验、密码 + PAM 回退、PTY + Shell），完成后通过 `sender` 回投 `RemoteConnected` 或 `RemoteConnectFailed`。
2. **连接成功**（`AppEvent::RemoteConnected`）：
   - 校验 `remote_mgr.take_if_matching(pane, connect_id)` 且 `state.pane_mut_anywhere(pane)` 仍存活；若已过期或窗格已被关闭，**立刻调用 `session.kill()` 并丢弃**（防止竞态泄漏连接！）；
   - 若 `learned_fingerprint` 为 `Some(fp)`：先调用 `config::remote::save_learned_host_key(...)` 落盘；若并发首连遇到磁盘已有不同指纹（`SaveLearnedHostKeyOutcome::Conflict`），**在替换本地终端前直接 `session.kill()` 并弹出 `HostKeyMismatch` 危险提示**；若为 `Saved(updated)` 则更新 `state.remote_config` 并 `disk_config.mark_synced(state)`；
   - 关闭指向该窗格的过期 `Overlay::Menu`（防 `Connecting` 期间打开的本地路径菜单误写入远端）；
   - 从 `sessions` 移除旧会话并调用 `old.kill()`；插入 `PaneSession::Remote(session)`；
   - 重置 `pane.terminal = Terminal::new(cols, rows)`，彻底清理本地运行态（`exited/cwd/cwd_label/agent/terminal_agent_pid/pending_launch/restoring_agent/terminal_agent_*` 及终端选区/滚动拖拽），设置 `pane.remote = Some(PaneRemoteState { host_id, display_target, status: Connected })`；
   - 同步当前实际窗格几何尺寸（防止连接耗时期间用户拖了边框导致列宽过期），然后调用 `session.start()` 放行 `run_io_pump` 启动闸门（确保首屏输出与远端退出事件严格晚于会话就位）；
   - 弹窗格锚定 Toast `Connected to <user@ip>`。
3. **连接失败**（`AppEvent::RemoteConnectFailed`）：
   - 校验 `remote_mgr.take_if_matching(pane, connect_id)` 且 `state.pane_anywhere(pane).is_some()`（窗格已关则静默早退，避免降级为全局幻影 Toast）；
   - 若 `pane.remote` 正是该 `Connecting { connect_id }`，清回 `None`（原本地终端毫发无损！）；
   - 弹窗格锚定 Danger Toast（区分认证失败、超时、网络不可达、主机指纹变更）。
4. **远端退出或断网**（`AppEvent::PaneExit(pane, token)`）：
   - 校验 `sessions.get(&pane).map(PaneSession::token) == Some(token)`；
   - 若该会话是 `PaneSession::Remote`：
     - 取消该窗格可能挂起的切换连接 `remote_mgr.cancel(pane)`，并关闭指向该窗格的 `Overlay::Menu`；
     - 移除会话并调用 `old.kill()`；
     - 取出 `display_target`，清空 `pane.remote = None`，重置 `pane.terminal = Terminal::new(cols, rows)`，`pane.exited = false`，`pane.terminal_in_shell = true`；
     - 弹窗格锚定 Toast `Disconnected from <user@ip>`；
     - 立即调用 `reconcile_sessions_with_host` 自动为该窗格重新拉起新的本地 shell！
   - 若该会话是 `PaneSession::Local`：保持原有 `update::mark_pane_exited` 行为不变。
5. **主动断开**（消费 `Effect::DisconnectRemoteHost { pane }`）：
   - 若有在途连接任务，先 `remote_mgr.cancel(pane)`；
   - 若处于 `Connecting`（尚未替换会话），仅清 `pane.remote = None` 并弹 Toast `Cancelled connection to <user@ip>`；
   - 若处于 `Connected`，移除并 `kill()` 远端 `PaneSession::Remote`，清空 `pane.remote`，重置 `pane.terminal`，弹 Toast `Disconnected from <user@ip>`，再调用 `reconcile_sessions_with_host` 恢复本地 shell。

### 8.3 全路径资源释放清单（响应用户特别要求）

| 触发场景 | 释放动作 | 保障机制 |
|---|---|---|
| 远程敲 `exit` / 远端断开 / keepalive 超时 | 双向泵发送 `channel.close()` + `handle.disconnect()` → `PaneExit` → 移除 `PaneSession::Remote` → 重起本地 shell | `closed` 原子位防止重复通知；任务自然结束 |
| 右键 `Disconnect remote` | `remote_mgr.cancel(pane)` + `session.kill()`（发 `Disconnect` + 300ms 超时 `abort()`）→ 重起本地 shell | 不阻塞 UI 线程，后台限时回收 |
| 窗格切换到另一台远程主机 | 新连接成功后才移除旧 `PaneSession` 并 `kill()`；若重复点连接则先 `abort()` 旧在途任务 | `connect_id` + `token` 双重防竞态 |
| 关闭窗格 / 关闭标签 / 关闭工作区 | `reconcile_sessions_with_host` 中 `sessions.retain(...)` 对被移除窗格执行 `session.kill()`，同时 `remote_mgr.prune_to_live_panes(...)` 中止已关窗格的在途连接 | `Pane` 消失即回收 |
| 退出 `lx-tui`（`shutdown_for_exit`） | 1) `remote_mgr.abort_all()` 中止全部在途握手任务（配合 `AbortableStream` 立刻中断 KEX 阻塞套接字）；<br>2) `shutdown_all_ptys` 并发对所有 `PaneSession::Remote` 执行 `session.shutdown().await`（最多 300ms 优雅断开否则 `abort()`），对所有 `PaneSession::Local` 走原有 SIGTERM→200ms→SIGKILL；<br>3) `sessions.clear()` | `Drop for RemoteSshSession` 兜底 `abort()`，panic 展开也不漏任务 |

### 8.4 键鼠事件路由补齐

- `src/input/mod.rs`：`overlay_key(key, kind)` 将 `OverlayKind::RemoteConnect` 纳入带搜索框模态分支（支持输入、选区、`Ctrl+C`、`↑`/`↓`、`Enter`、`Esc`）；
- `src/event/overlay/mod.rs`：
  - `overlay_input_rect` 增加 `Overlay::RemoteConnect` → `ui::overlay::remote_connect_search_rect(shell)`；
  - `handle_overlay_click` 分派至新子模块 `src/event/overlay/remote_connect.rs`（处理外部点击关闭、行单击选中/双击连接、按钮 `Connect`/`Clear`/`Cancel`）；
- `src/event/mouse/press/overlay_scrollbar.rs`：增加 `Overlay::RemoteConnect` 滚动条轨道点击与 thumb 拖拽按下；
- `src/event/mouse/drag/overlay.rs`：增加 `Overlay::RemoteConnect` 滚动条拖动更新与 `finish_overlay_scroll_drag` 清理 `dialog.scroll_drag = None`；
- `src/event/mouse/wheel/overlay.rs`：增加 `Overlay::RemoteConnect` 滚轮滚动。

---

## 9. Web 设置页与 HTTP API（`src/settings/service/remote.rs` + `assets/`）

### 9.1 后端 API 路由（`src/settings/service/remote.rs`）

注册进 `src/settings/service/handlers.rs::route`：
- `GET /api/remote` → 读取 `remote.json`（缺失返回空数组，损坏降级空数组并附带 `warning`），返回脱敏 JSON（**绝对不包含 `password` 字段**，仅返回 `has_password: true`）；
- `PUT /api/remote` → 持 `config_write_lock` + `remote_config_io_lock`：
  - 请求体 DTO：
    ```rust
    #[derive(Debug, Deserialize)]
    struct PutRemoteHostRequest {
        #[serde(default)]
        id: String,
        #[serde(default)]
        ip: String,
        #[serde(default)]
        username: String,
        #[serde(default)]
        password: String,
        #[serde(default)]
        reset_host_key: bool,
    }
    #[derive(Debug, Deserialize)]
    struct PutRemoteRequest {
        #[serde(default)]
        hosts: Vec<PutRemoteHostRequest>,
    }
    ```
  - 合并与安全规则：
    1. 已有 `id` 且解析后的 `(ip, port)` **未变化**：
       - 若提交的 `password` 为空 → 继承磁盘已保存的旧密码；
       - 若 `reset_host_key == true` → `host_key_fingerprint = None`，否则保留磁盘已保存指纹；
    2. 已有 `id` 但解析后的 `(ip, port)` **发生了变化**：
       - 强制清空 `host_key_fingerprint = None`；
       - **禁止把旧密码继承到新 IP**（防密码误发往陌生主机），若 `password` 为空直接返回 `400 Bad Request` 提示重新输入密码；
    3. 新建主机（`id` 为空）：
       - 自动分配唯一 ID（`used_ids` 预填充磁盘既有 ID + 本次提交 ID，避免同批次删旧加新复用旧 ID）；
       - 严禁从被删旧条目继承密码或 TOFU 指纹；`password` 必填；
    4. 请求体必须显式包含 `hosts` 数组（缺字段返回 `400 Bad Request`，防 `{}` 误清空）；校验 `validate_remote_settings`（400 返回清晰错误消息）→ 0600 原子写入 → 广播 `SettingsEvent::RemoteChanged(Box::new(next))` → 返回最新脱敏 JSON。

### 9.2 `assets/web.html` 结构（对齐 `Prompt` 主从分栏交互）

1. Settings 侧栏 `<nav class="side">` 新增按钮（位于 `OpenClaw` 之后）：
   ```html
   <button id="tab-remote" onclick="showTab('remote')" data-i18n>Remote</button>
   ```
2. `<main class="settings-main">` 新增视图（复用 `.commands-toolbar`、`.models-grid`、`.commands-nav`、`.command-list`、`.models-resizer`、`.editor-card` / `.editor-empty`）：
   ```html
   <section id="view-remote" class="view hidden">
     <div class="view-head">
       <h2 data-i18n>Remote</h2>
       <div id="actions-remote" class="view-actions"></div>
     </div>
     <div class="commands-toolbar">
       <h3 class="view-section-title" data-i18n>Remote Hosts</h3>
       <span id="remote-hosts-summary" class="status" data-i18n>0 host(s)</span>
       <button id="remote-reload-btn" type="button" class="ghost" onclick="loadRemote(true)" data-i18n>Reload</button>
       <span class="status" id="remote-status" data-i18n>Loading…</span>
     </div>
     <div class="models-grid">
       <nav class="commands-nav" aria-label="Remote hosts" data-i18n-aria>
         <div id="remote-hosts-list" class="command-list"></div>
         <button id="remote-add-host-btn" type="button" class="nav-item new">
           <span class="nav-slash">+</span>
           <span class="nav-name" data-i18n>Add Host</span>
         </button>
       </nav>
       <div class="models-resizer" id="remote-resizer" role="separator" aria-orientation="vertical" aria-label="Resize remote host list" data-i18n-aria></div>

       <section class="editor-card">
         <div id="remote-editor-empty" class="editor-empty">
           <p data-i18n>Select a host to edit.</p>
           <button id="remote-empty-add-btn" type="button" class="primary" data-i18n>Add Host</button>
         </div>

         <div id="remote-host-editor" class="hidden">
           <div class="editor-head">
             <h3 id="remote-editor-title" data-i18n>Edit Host</h3>
             <div class="actions">
               <button id="remote-editor-close-btn" type="button" class="ghost" data-i18n="Done (action)">Done</button>
               <button id="remote-editor-delete-btn" type="button" class="danger" data-i18n>Delete</button>
             </div>
           </div>
           <div class="editor-body">
             <fieldset>
               <div class="field-grid">
                 <div>
                   <label for="remote-host-ip" data-i18n>IP</label>
                   <input id="remote-host-ip" type="text" autocomplete="off" spellcheck="false" placeholder="192.168.1.10 or 192.168.1.10:2222" data-i18n-placeholder>
                 </div>
                 <div>
                   <label for="remote-host-username" data-i18n>Username</label>
                   <input id="remote-host-username" type="text" autocomplete="off" spellcheck="false" placeholder="root" data-i18n-placeholder>
                 </div>
                 <div class="field-wide">
                   <label for="remote-host-password" data-i18n>Password</label>
                   <div class="input-with-action">
                     <input id="remote-host-password" type="password" autocomplete="new-password" placeholder="Enter password" data-i18n-placeholder>
                     <button id="remote-host-password-toggle" type="button" class="input-action" aria-label="Show password" aria-pressed="false" data-i18n-aria>
                       <svg viewBox="0 0 16 16" aria-hidden="true" focusable="false"><path d="M8 3.2C4.7 3.2 2.2 5.7 1.3 8c.9 2.3 3.4 4.8 6.7 4.8s5.8-2.5 6.7-4.8C13.8 5.7 11.3 3.2 8 3.2Z"/><circle cx="8" cy="8" r="2.1"/></svg>
                     </button>
                   </div>
                 </div>
                 <div id="remote-host-key-row" class="field-wide hidden">
                   <label data-i18n>Trusted Host Key</label>
                   <div class="remote-host-key-bar">
                     <code id="remote-host-key-fp">—</code>
                     <button id="remote-reset-host-key-btn" type="button" class="ghost" data-i18n>Reset Host Key</button>
                   </div>
                 </div>
               </div>
             </fieldset>
           </div>
         </div>
       </section>
     </div>
   </section>
   ```
   > 严格核对：用户输入字段仅有 **IP / Username / Password** 三项；`Trusted Host Key` 为只读 TOFU 指纹展示与重置按钮，仅在该主机已建立过 TOFU 信任且 IP 未变更时显示。

3. 脚本与资源登记（四处严格同序）：
   - `assets/web.html` 底部在 `settings_ai_web.js` 后追加 `<script src="/settings_remote.js"></script>`；
   - `src/settings/service/page.rs::asset` 新增 `"/settings_remote.js"`；
   - `assets/settings.js`：
     - `TAB_KEYS` 加入 `'remote'`；
     - `initSettingsView` 将 `['remote-resizer', '#view-remote .models-grid']` 注册进列表拖拽宽度组；
     - `showTab` 切走时重置密码明文显示（`resetRemotePasswordReveal()`），切入 `'remote'` 时懒加载 `loadRemote(false)`；
     - `refreshSettingsI18n` 增加 `if (typeof renderRemoteView === 'function') renderRemoteView();`；
   - `tests/web_assets/main.rs::SCRIPTS` 同序追加 `"settings_remote.js"`；`tests/web_assets/glass.rs` 纳入 `"settings_remote.js"`。

### 9.3 `assets/settings_remote.js` 交互细节

- 严格遵守 `html-assets.md` 安全与 DOM 规范：禁止 `.innerHTML`、禁止外部 URL、使用 `domEl(tag, className, text)` / `textContent` 构建列表行；
- 列表渲染使用 `clearSegmentList(listEl)` 以保留 Glass 主题 `.seg-pill` 滑动胶囊；选中项标记 `.selected` 与 `aria-current="true"`，未保存项标记 `.dirty` 黄点；
- 脏态管理与批量保存：
  - 注册 `actionBars.remote = createActionBar('actions-remote', { isDirty: remoteDirty, save: saveRemote, reset: resetRemote })`；
  - `remoteDirty()` 对比草稿与基线（`hosts[{id, ip, username, password, reset_host_key}]`）；初始加载未完成/失败（`remoteBaseline === null`）时禁用新增按钮防误编辑；
  - 前端使用 `normalizeRemoteAddrKey` 对 `:22` / IPv6 括号做与后端一致的归一化比对；IP 变更时同步隐藏右侧指纹栏与左侧列表指纹标签；
  - `Reload` 与 `Save` 返回后按 `host.id` 重新定位正在编辑的主机，避免外部删改导致编辑错位；
  - 保存成功弹出 `'ok'` Toast，失败弹出 `'error'` Toast 并重新抛出供 `actionBars` 标红。

### 9.4 样式与多语言

- `assets/settings.css`：复用 Prompt/Models 主从分栏样式（`#remote-host-editor` 加入编辑区 flex 组，`@media (max-width: 900px)` 下 `.models-grid` 支持纵排滚动），仅新增 `.remote-host-key-bar` 与 `#remote-host-key-fp`（严禁出现 `--glass-*` 变量）；
- `assets/theme.css`：Glass 主题自动继承 `.command-list` / `.editor-card` / `.nav-item` 玻璃胶囊与圆角规则，并将 `#remote-host-key-fp` 纳入代码徽标圆角样式；
- `assets/i18n_dict.js`：补全全部新增 `data-i18n*` 与 `t()` / `tf()` 英文原文的简体中文翻译，无死键、无重复键、占位符完全匹配。

---

## 10. 热重载对接（`src/event/config_reload/` + `src/event/inventory.rs`）

1. `src/event/mod.rs` 启动时调用 `config::remote::load_remote_or_default()` 灌入 `state.remote_config`；
2. `src/event/inventory.rs::drain_settings_events` 处理 `SettingsEvent::RemoteChanged(updated)` → `state.remote_config = *updated`；
3. `src/event/config_reload/mod.rs`：
   - `ConfigPaths` 新增 `pub remote: Option<PathBuf>`（`discover()` 取 `config::remote::remote_config_path().ok()`）；
   - `ReloadReport` 新增 `remote: bool`；
   - `DiskConfigWatcher` 新增 `remote: Option<FileStamp>`；
   - `reload_all` / `sync_if_changed` 增加 `reload_remote`（文件损坏只 `tracing::warn!` 并保留内存旧值）；
   - `mark_synced` 同步更新 `remote` 文件指纹（避免本进程 TOFU 回写触发无谓重载）。

---

## 11. 风险与边界清单

| 风险点 | 应对措施 |
|---|---|
| macOS OpenSSH Server 默认走 PAM `keyboard-interactive` 而拒绝纯 `password` | `authenticate_with_password_fallback` 自动检测 `MethodKind::KeyboardInteractive` 并用已配密码完成 PAM 应答（上限 4 轮防死循环）。 |
| Windows OpenSSH Server 对 POSIX TTY modes / 信号行为差异 | `request_pty` 传 `xterm-256color` 与空 `terminal_modes: &[]`；依赖 `window_change` 同步 ConPTY 尺寸；退出通过 `channel.close()` + `handle.disconnect()` 清理远端 shell。 |
| 连接耗时期间用户关闭窗格 / 切换主机 / 退出 `lx-tui` | `RemoteConnectManager` 按 `PaneId` + `connect_id` 追踪在途 `JoinHandle`，重连/关窗/退出立即 `abort()`；回投结果时二次校验 `connect_id` 与窗格存活，过期立即 `session.kill()`。 |
| 密码泄漏至日志、panic 或 HTTP GET 响应 | `RemoteHostConfig` 自定义 `Debug` 脱敏为 `[REDACTED]`；`remote.json` 采用 `0600` 原子写；`GET /api/remote` 仅返回 `has_password: bool`；修改 IP 禁止继承旧密码。 |
| `russh` 加密后端在 Windows 编译失败 | 显式关闭默认 `aws-lc-rs`，启用 `ring` + `flate2` + `rsa` 复用项目既有依赖树。 |
| 生产文件接近 1000 行上限 | 弹窗状态、弹窗更新、弹窗渲染、弹窗点击路由、事件层远程生命周期、文案均独立建子文件（`remote_connect.rs` / `event/remote.rs` / `ui/text/remote.rs`），不把大段逻辑塞进既有大文件。 |
| `tests/web_assets` 与 `tests/web_i18n` 契约漂移 | 同步登记 `SCRIPTS`、`page::asset`、`i18n_dict.js` 并补齐 Node + Rust 专项集成测试。 |
