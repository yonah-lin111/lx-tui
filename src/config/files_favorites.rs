//! 右侧 `Files` 面板底部收藏栏（Favorites）JSON 持久化配置。
//!
//! 存放在 `<user-data-root>/config/files_favorites.json`（与 `remote.json` 同目录），
//! 按主机作用域（`local` / `remote://<host_id>`）隔离，零 SQLite 迁移冲突。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 单条收藏记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesFavoriteRecord {
    /// 所属作用域键：`local` 或 `remote://<host_id>`。
    pub scope_key: String,
    /// 规范化展示/原始路径（POSIX 如 `/Users/yonah/proj`，Windows 如 `C:\Users\Lenovo`）。
    pub path: String,
    /// 展示名称（末段目录/文件名或盘符）。
    pub name: String,
    /// 是否为目录（驱动器/目录/目录符号链接均为 `true`）。
    pub is_dir: bool,
}

/// 持久化根结构。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesFavoritesConfig {
    #[serde(default)]
    pub items: Vec<FilesFavoriteRecord>,
}

/// 收藏配置文件路径：`<user-data-root>/config/files_favorites.json`。
pub fn favorites_config_path() -> Option<PathBuf> {
    super::user_data_root()
        .ok()
        .map(|root| root.join("config").join("files_favorites.json"))
}

/// 从指定路径读取收藏列表；文件不存在或解析失败时返回空列表。
pub fn load_favorites_from(path: &Path) -> FilesFavoritesConfig {
    let Ok(raw) = fs::read_to_string(path) else {
        return FilesFavoritesConfig::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

/// 从默认路径读取收藏列表。
pub fn load_favorites_or_default() -> Vec<FilesFavoriteRecord> {
    favorites_config_path()
        .map(|p| load_favorites_from(&p).items)
        .unwrap_or_default()
}

/// 将收藏列表原子写入指定路径。
pub fn save_favorites_to(path: &Path, items: &[FilesFavoriteRecord]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let payload = FilesFavoritesConfig {
        items: items.to_vec(),
    };
    let json = serde_json::to_string_pretty(&payload)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

/// 将收藏列表原子写入默认配置路径。
pub fn save_favorites(items: &[FilesFavoriteRecord]) -> io::Result<()> {
    let Some(path) = favorites_config_path() else {
        return Ok(());
    };
    save_favorites_to(&path, items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorites_roundtrip_saves_and_loads_atomically() {
        let dir = std::env::temp_dir().join(format!("lx-tui-fav-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("files_favorites.json");
        let items = vec![
            FilesFavoriteRecord {
                scope_key: "local".into(),
                path: "/Users/yonah/projects".into(),
                name: "projects".into(),
                is_dir: true,
            },
            FilesFavoriteRecord {
                scope_key: "remote://windows-box".into(),
                path: "C:\\Users\\Lenovo".into(),
                name: "Lenovo".into(),
                is_dir: true,
            },
        ];
        save_favorites_to(&path, &items).expect("save");
        let loaded = load_favorites_from(&path);
        assert_eq!(loaded.items, items);
        let _ = fs::remove_dir_all(&dir);
    }
}
