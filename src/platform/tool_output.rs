//! 超大工具输出落盘目录推导与生命周期清理：
//! 生产 `~/.lx-t/tool-outputs/<session_id>/`，开发 `~/.lx-t-dev/tool-outputs/<session_id>/`。
//!
//! 测试通过 `test_home_override` 隔离，绝不污染真实用户目录或 Git 仓库。

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// 孤儿落盘目录默认保留天数（7 天）。
pub const DEFAULT_TOOL_OUTPUT_RETENTION: Duration = Duration::from_secs(7 * 24 * 3600);

/// 工具输出落盘根目录。
pub fn tool_output_root_dir() -> io::Result<PathBuf> {
    #[cfg(test)]
    if let Some(home) = super::test_home_override() {
        return Ok(resolve_tool_output_root(&home, true));
    }
    let home = super::home_dir()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "home directory unavailable"))?;
    Ok(resolve_tool_output_root(&home, super::dev_environment()))
}

/// 指定会话的落盘目录路径。
pub fn tool_output_session_dir(session_id: &str) -> io::Result<PathBuf> {
    let safe_session = sanitize_path_component(session_id);
    if safe_session.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "empty session_id for tool output directory",
        ));
    }
    Ok(tool_output_root_dir()?.join(safe_session))
}

/// 指定会话单次工具调用的落盘文件路径。
pub fn tool_output_file_path(session_id: &str, call_id: &str) -> io::Result<PathBuf> {
    let dir = tool_output_session_dir(session_id)?;
    let safe_call = sanitize_path_component(call_id);
    let stem = if safe_call.is_empty() {
        "call".to_string()
    } else {
        safe_call
    };
    Ok(dir.join(format!("{stem}.txt")))
}

/// 删除指定会话对应的全部落盘工具输出（最佳努力，忽略不存在）。
pub fn remove_session_tool_outputs(session_id: &str) {
    if let Ok(dir) = tool_output_session_dir(session_id)
        && dir.exists()
    {
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// 清理超过 `max_age` 未修改的孤儿会话输出目录（启动时后台调用，最佳努力）。
pub fn cleanup_stale_tool_outputs(max_age: Duration) -> usize {
    let Ok(root) = tool_output_root_dir() else {
        return 0;
    };
    cleanup_stale_in_root(&root, max_age, SystemTime::now())
}

pub(crate) fn cleanup_stale_in_root(root: &Path, max_age: Duration, now: SystemTime) -> usize {
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let Ok(age) = now.duration_since(modified) else {
            continue;
        };
        if age >= max_age && std::fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

pub(crate) fn resolve_tool_output_root(home: &Path, is_dev: bool) -> PathBuf {
    let root = if is_dev { ".lx-t-dev" } else { ".lx-t" };
    home.join(root).join("tool-outputs")
}

/// 将任意 ID 清洗为安全的单段文件名（只保留 ASCII 字母数字与 `-_`，限制长度；
/// 若发生字符替换或超长截断，在末尾附加 8 位确定性 FNV-1a 哈希避免碰撞）。
pub(crate) fn sanitize_path_component(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let clean_len_ok = raw.len() <= 96
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if clean_len_ok {
        return raw.to_string();
    }
    let mut hash: u32 = 0x811c_9dc5;
    for byte in raw.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    let prefix: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .take(87)
        .collect();
    format!("{prefix}_{hash:08x}")
}

#[cfg(test)]
mod tests;
