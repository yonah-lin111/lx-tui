//! 文件浏览器条目元数据与排序/格式化辅助。

use std::cmp::Ordering;

/// 目录条目类型（按排序优先级排列：驱动器/目录在前，文件在后）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileEntryKind {
    /// Windows 逻辑驱动器（仅出现在 `FilesPath::WindowsDrives` 下，如 `C:\`）。
    Drive,
    /// 普通目录。
    Directory,
    /// 指向目录的符号链接。
    SymlinkDir,
    /// 普通文件。
    File,
    /// 指向文件的符号链接（或悬空链接）。
    SymlinkFile,
}

impl FileEntryKind {
    /// 是否可进入（驱动器、普通目录、目录符号链接）。
    pub fn is_navigable_dir(self) -> bool {
        matches!(self, Self::Drive | Self::Directory | Self::SymlinkDir)
    }

    /// 是否为符号链接。
    pub fn is_symlink(self) -> bool {
        matches!(self, Self::SymlinkDir | Self::SymlinkFile)
    }

    /// 排序组别：驱动器 0、目录 1、文件 2。
    fn sort_group(self) -> u8 {
        match self {
            Self::Drive => 0,
            Self::Directory | Self::SymlinkDir => 1,
            Self::File | Self::SymlinkFile => 2,
        }
    }
}

/// 单个目录条目（紧凑结构，不保存完整父路径，单条堆内存约 ~80-120 B）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    /// 直接文件名（或 Windows 驱动器名如 `C:\`），不含父路径。
    pub name: String,
    pub kind: FileEntryKind,
    /// 文件字节大小（目录/驱动器/无法获取时为 `None`）。
    pub size: Option<u64>,
    /// 最近修改时间（Unix 秒，可选）。
    pub modified_secs: Option<i64>,
    /// 是否为隐藏项（POSIX 以 `.` 开头；Windows 以 `.` 开头或含 `Hidden` 属性）。
    pub is_hidden: bool,
    /// 元数据读取失败降级标记（参考 Yazi `File::from_dummy`）。
    pub is_dummy: bool,
}

/// 标准目录排序：驱动器 > 目录 > 文件，同类按大小写不敏感字典序，同音按原始字节序稳定兜底。
pub fn compare_entries(a: &FileEntry, b: &FileEntry) -> Ordering {
    compare_kind_and_name(a.kind, &a.name, b.kind, &b.name)
}

/// 按目录优先与大小写不敏感名称比较两个条目字段（供目录条目与跨目录命中共用排序）。
pub fn compare_kind_and_name(
    kind_a: FileEntryKind,
    name_a: &str,
    kind_b: FileEntryKind,
    name_b: &str,
) -> Ordering {
    kind_a
        .sort_group()
        .cmp(&kind_b.sort_group())
        .then_with(|| {
            name_a
                .chars()
                .flat_map(char::to_lowercase)
                .cmp(name_b.chars().flat_map(char::to_lowercase))
        })
        .then_with(|| name_a.cmp(name_b))
}

/// 紧凑格式化文件字节数（如 `0B`、`512B`、`4.2K`、`12M`、`1.5G`）。
pub fn format_file_size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    const TIB: f64 = GIB * 1024.0;

    if bytes < 1024 {
        return format!("{bytes}B");
    }
    let val = bytes as f64;
    let (scaled, unit) = if val < MIB {
        (val / KIB, "K")
    } else if val < GIB {
        (val / MIB, "M")
    } else if val < TIB {
        (val / GIB, "G")
    } else {
        (val / TIB, "T")
    };
    if scaled >= 10.0 {
        format!("{scaled:.0}{unit}")
    } else {
        format!("{scaled:.1}{unit}")
    }
}
