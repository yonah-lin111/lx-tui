//! 主区域窗格远程终端（SSH）用户可见英文文案。

/// 右键菜单：打开远程终端选择弹窗。
pub const MENU_REMOTE_TERMINAL: &str = "Remote terminal";
/// 右键菜单：重连远程工作区窗格。
pub const MENU_RECONNECT_REMOTE: &str = "Reconnect";
/// 右键菜单：复制远程工作区目标地址。
pub const MENU_COPY_REMOTE_TARGET: &str = "Copy target";
/// 右键菜单：断开当前窗格远程连接。
pub const MENU_DISCONNECT_REMOTE: &str = "Disconnect remote";
/// 右键菜单：断开远程连接的行内二次确认文案。
pub const MENU_CONFIRM_DISCONNECT_REMOTE: &str = "Confirm disconnect remote";

/// 远程终端选择弹窗标题。
pub const REMOTE_CONNECT_TITLE: &str = "Remote terminal";
/// 远程终端弹窗搜索框占位文案。
pub const REMOTE_CONNECT_SEARCH: &str = "search remote hosts";
/// 远程终端弹窗分割线标签。
pub const REMOTE_CONNECT_SECTION: &str = "remote hosts";
/// 未配置任何远程主机时的空态引导文案。
pub const REMOTE_CONNECT_EMPTY: &str = "No remote hosts configured · add in Web Settings";
/// 搜索过滤无命中时的空态文案。
pub const REMOTE_CONNECT_NO_MATCH: &str = "No matching remote hosts";
/// 远程终端弹窗主确认按钮。
pub const BUTTON_CONNECT: &str = " ↵ connect ";
/// 新建远程工作区弹窗对已打开主机的主确认按钮。
pub const BUTTON_OPEN: &str = " ↵ open ";
/// 当前窗格已连接主机标注。
pub const REMOTE_CONNECTED_TAG: &str = "(connected)";
/// 新建远程工作区弹窗中已在 Active 列表打开的主机标注。
pub const REMOTE_OPENED_TAG: &str = "(opened)";
use crate::config::remote::{RemoteAuthType, RemoteOs};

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
/// 远程连接态窗格顶边框标题前缀。
pub const PANE_REMOTE_PREFIX: &str = "SSH ";
/// 远程工作区窗格正在连接后缀。
pub const PANE_REMOTE_CONNECTING_SUFFIX: &str = " (connecting…)";
/// 远程工作区窗格断开连接后缀。
pub const PANE_REMOTE_DISCONNECTED_SUFFIX: &str = " (disconnected)";

/// Toast：后台正在连接指定远程主机。
pub fn remote_connecting_toast(target: &str) -> String {
    format!("Connecting to {target}…")
}

/// Toast：成功连接到指定远程主机。
pub fn remote_connected_toast(target: &str) -> String {
    format!("Connected to {target}")
}

/// Toast：远程连接已断开，恢复本地终端。
pub fn remote_disconnected_toast(target: &str) -> String {
    format!("Disconnected from {target}")
}

/// Toast：取消在途远程连接。
pub fn remote_connect_cancelled_toast(target: &str) -> String {
    format!("Cancelled connection to {target}")
}

/// Toast：配置中已不存在该远程主机。
pub const REMOTE_HOST_NOT_FOUND: &str = "Remote host configuration no longer exists";

/// Toast：远程连接失败（原因已经脱敏，不含密码）。
pub fn remote_connect_failed_toast(target: &str, reason: &str) -> String {
    format!("Failed to connect to {target}: {reason}")
}

/// Remote `@` 面板空态提示：终端正在连接。
pub const REMOTE_MENTION_CONNECTING: &str = "Connecting remote…";
/// Remote `@` 面板空态提示：终端已断开。
pub const REMOTE_MENTION_DISCONNECTED: &str = "Remote disconnected (reconnect terminal)";
/// Remote `@` 面板空态提示：主机配置已删除或不可用。
pub const REMOTE_MENTION_HOST_UNAVAILABLE: &str = "Remote host unavailable";
/// Remote `@` 面板空态提示：远端目录扫描失败。
pub const REMOTE_MENTION_SCAN_FAILED: &str = "Remote scan failed";
