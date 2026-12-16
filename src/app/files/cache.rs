//! Yazi 风格有界 LRU 目录缓存：严格限制缓存目录数与全局条目总数，防止内存刷爆。

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use super::entry::FileEntry;
use super::path::FilesPath;

/// 流式分批推送单批条目数。
pub const FILES_CHUNK_SIZE: usize = 500;
/// 单目录硬上限（超过即停止读取并标记 `truncated = true`）。
pub const FILES_MAX_DIR_ENTRIES: usize = 10_000;
/// LRU 缓存最多保留的目录数。
pub const FILES_LRU_MAX_DIRS: usize = 16;
/// LRU 缓存全局总条目上限（单条 ~120 B，总内存封顶 ~2.5 MB）。
pub const FILES_LRU_MAX_TOTAL_ENTRIES: usize = 20_000;
/// 缓存软过期时间（命中仍立即展示，过期则在后台静默刷新）。
pub const FILES_LRU_TTL: Duration = Duration::from_secs(30);

/// 缓存键：`(作用域键, 规范化路径)`。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FolderCacheKey {
    pub scope_key: String,
    pub dir: FilesPath,
}

impl FolderCacheKey {
    pub fn new(scope_key: impl Into<String>, dir: FilesPath) -> Self {
        Self {
            scope_key: scope_key.into(),
            dir,
        }
    }
}

/// 单个已缓存目录快照。
#[derive(Debug, Clone)]
pub struct CachedFolder {
    pub entries: Vec<FileEntry>,
    pub truncated: bool,
    pub cached_at: Instant,
}

impl CachedFolder {
    pub fn is_stale(&self) -> bool {
        self.cached_at.elapsed() >= FILES_LRU_TTL
    }
}

/// 有界 LRU 目录缓存。
#[derive(Debug, Default)]
pub struct FolderLruCache {
    /// 队首为最久未访问，队尾为最近访问。
    order: VecDeque<FolderCacheKey>,
    map: HashMap<FolderCacheKey, CachedFolder>,
    total_entries: usize,
}

impl FolderLruCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// 已缓存目录数。
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// 已缓存的全局总条目数。
    pub fn total_entries(&self) -> usize {
        self.total_entries
    }

    /// 查询缓存并将命中项刷新到最近访问位置（LRU 队尾）。
    pub fn get(&mut self, key: &FolderCacheKey) -> Option<&CachedFolder> {
        if !self.map.contains_key(key) {
            return None;
        }
        self.touch(key);
        self.map.get(key)
    }

    /// 写入或覆盖目录缓存；自动按目录数与总条目数双上限淘汰最久未访问目录。
    pub fn insert(&mut self, key: FolderCacheKey, folder: CachedFolder) {
        let new_len = folder.entries.len();
        if let Some(old) = self.map.remove(&key) {
            self.total_entries = self.total_entries.saturating_sub(old.entries.len());
            self.order.retain(|k| k != &key);
        }
        if new_len > FILES_LRU_MAX_TOTAL_ENTRIES {
            return;
        }
        while !self.order.is_empty()
            && (self.map.len() >= FILES_LRU_MAX_DIRS
                || self.total_entries.saturating_add(new_len) > FILES_LRU_MAX_TOTAL_ENTRIES)
        {
            if let Some(oldest) = self.order.pop_front()
                && let Some(removed) = self.map.remove(&oldest)
            {
                self.total_entries = self.total_entries.saturating_sub(removed.entries.len());
            }
        }
        self.total_entries = self.total_entries.saturating_add(new_len);
        self.order.push_back(key.clone());
        self.map.insert(key, folder);
    }

    /// 使指定目录缓存失效。
    pub fn invalidate(&mut self, key: &FolderCacheKey) {
        if let Some(removed) = self.map.remove(key) {
            self.total_entries = self.total_entries.saturating_sub(removed.entries.len());
            self.order.retain(|k| k != key);
        }
    }

    /// 清除某个作用域（如某个已删除/断开的远端主机）下的全部缓存。
    pub fn clear_scope(&mut self, scope_key: &str) {
        let mut removed_entries = 0usize;
        self.map.retain(|k, v| {
            if k.scope_key == scope_key {
                removed_entries = removed_entries.saturating_add(v.entries.len());
                false
            } else {
                true
            }
        });
        self.total_entries = self.total_entries.saturating_sub(removed_entries);
        self.order.retain(|k| k.scope_key != scope_key);
    }

    fn touch(&mut self, key: &FolderCacheKey) {
        if self.order.back() == Some(key) {
            return;
        }
        self.order.retain(|k| k != key);
        self.order.push_back(key.clone());
    }
}
