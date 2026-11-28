//! Windows 受限令牌子进程环境构造与 best-effort 断网代理注入（对齐 Codex `env.rs`）。

use std::collections::BTreeMap;

/// 断网模式注入的不可达环回代理地址（RFC 863 Discard 端口 9）。
pub const DEAD_PROXY_URL: &str = "http://127.0.0.1:9";

/// 构造传给受限令牌子进程的环境变量列表（大小写不敏感去重）。
///
/// - 当 `network_access == false` 时，注入不可达环回代理、离线标志并禁用 `git` 协议/SSH；
/// - 统一把值为 `/dev/null` 的变量归一化为 `NUL`；
/// - 禁用交互式 pager，避免子进程阻塞在 `less`/`more`。
pub fn build_child_env<I>(base_env: I, network_access: bool) -> Vec<(String, String)>
where
    I: IntoIterator<Item = (String, String)>,
{
    // Windows 环境变量键名大小写不敏感；用大写键作为去重索引并保持确定性顺序。
    let mut map: BTreeMap<String, (String, String)> = BTreeMap::new();
    for (key, value) in base_env {
        if key.is_empty() || key.contains('\0') || value.contains('\0') {
            continue;
        }
        // Windows 驱动器工作目录特殊键 `=C:` 允许首字符 `=`，其余位置不得含 `=`。
        if key.get(1..).is_some_and(|rest| rest.contains('=')) {
            continue;
        }
        let upper = key.to_ascii_uppercase();
        map.entry(upper).or_insert((key, value));
    }

    normalize_null_device_env(&mut map);
    ensure_non_interactive_pager(&mut map);
    if !network_access {
        apply_no_network_env(&mut map);
    }

    map.into_values().collect()
}

/// 从宿主机 `vars_os()` 安全构造环境变量（非严格 UTF-16 变量经 lossy 转换，绝不 panic）。
pub fn build_child_env_os<I>(base_env: I, network_access: bool) -> Vec<(String, String)>
where
    I: IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
{
    build_child_env(
        base_env.into_iter().map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        }),
        network_access,
    )
}

/// 编码为 Windows `CreateProcessAsUserW(..., CREATE_UNICODE_ENVIRONMENT, ...)` 所需的
/// 双 NUL 终止 UTF-16 环境块（过滤内嵌 NUL 防止提前截断）。
pub fn encode_utf16_env_block(entries: &[(String, String)]) -> Vec<u16> {
    let mut block = Vec::new();
    for (key, value) in entries {
        if key.is_empty() || key.contains('\0') || value.contains('\0') {
            continue;
        }
        block.extend(key.encode_utf16());
        block.push(b'=' as u16);
        block.extend(value.encode_utf16());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

fn apply_no_network_env(map: &mut BTreeMap<String, (String, String)>) {
    // 明确标记处于离线沙箱，供诊断与下游工具识别。
    set_env(map, "LX_SANDBOX_NO_NETWORK", "1");
    set_env(map, "SBX_NONET_ACTIVE", "1");

    // 强制覆盖代理与离线开关，防止宿主机既有 HTTP_PROXY / NO_PROXY 绕过断网策略。
    for key in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "FTP_PROXY",
        "GIT_HTTP_PROXY",
        "GIT_HTTPS_PROXY",
    ] {
        set_env(map, key, DEAD_PROXY_URL);
    }
    map.remove("NO_PROXY");
    set_env(map, "PIP_NO_INDEX", "1");
    set_env(map, "PIP_DISABLE_PIP_VERSION_CHECK", "1");
    set_env(map, "NPM_CONFIG_OFFLINE", "true");
    set_env(map, "CARGO_NET_OFFLINE", "true");
    set_env(map, "GOPROXY", "off");
    set_env(map, "UV_OFFLINE", "1");
    set_env(map, "YARN_ENABLE_NETWORK", "0");
    set_env(map, "PNPM_CONFIG_OFFLINE", "true");
    set_env(map, "DENO_NO_REMOTE", "1");
    set_env(map, "GIT_SSH_COMMAND", "cmd.exe /c exit 1");
    set_env(map, "GIT_ALLOW_PROTOCOLS", "");
}

fn normalize_null_device_env(map: &mut BTreeMap<String, (String, String)>) {
    for (_, value) in map.values_mut() {
        let lower = value.trim().to_ascii_lowercase();
        if lower == "/dev/null" || lower == r"\\dev\null" {
            *value = "NUL".to_string();
        }
    }
}

fn ensure_non_interactive_pager(map: &mut BTreeMap<String, (String, String)>) {
    // 置空分页器并关闭 git 交互式终端提示，避免 `more.com` 或凭据弹窗阻塞 ConPTY/管道。
    insert_default(map, "GIT_PAGER", "");
    insert_default(map, "PAGER", "");
    insert_default(map, "LESS", "");
    insert_default(map, "GIT_TERMINAL_PROMPT", "0");
}

fn set_env(map: &mut BTreeMap<String, (String, String)>, key: &str, value: &str) {
    map.insert(
        key.to_ascii_uppercase(),
        (key.to_string(), value.to_string()),
    );
}

fn insert_default(map: &mut BTreeMap<String, (String, String)>, key: &str, value: &str) {
    map.entry(key.to_ascii_uppercase())
        .or_insert_with(|| (key.to_string(), value.to_string()));
}
