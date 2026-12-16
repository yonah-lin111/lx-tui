//! 跨操作系统纯语义路径模型（POSIX `/` 与 Windows 盘符/虚拟 `Drives` 根）。
//!
//! 严禁使用 `std::path::PathBuf` 处理远端路径：本机为 macOS/Linux 时 `PathBuf`
//! 无法理解 Windows 盘符（`C:\`），因此本模块以纯字符串规则处理两套路径语义。

/// 路径语义风格。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PathStyle {
    Posix,
    Windows,
}

/// 文件浏览器当前或目标路径。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum FilesPath {
    /// POSIX 绝对路径：始终以 `/` 开头，除根目录 `/` 外无尾部 `/`。
    Posix(String),
    /// Windows 虚拟盘符根目录（列出 `C:\`、`D:\` 等逻辑驱动器）。
    WindowsDrives,
    /// Windows 绝对路径：内部统一用 `/` 分隔存储；盘符根规范为 `C:/`，其余无尾 `/`。
    Windows(String),
}

impl FilesPath {
    /// 返回路径语义风格。
    pub fn style(&self) -> PathStyle {
        match self {
            Self::Posix(_) => PathStyle::Posix,
            Self::WindowsDrives | Self::Windows(_) => PathStyle::Windows,
        }
    }

    /// 按指定风格解析原始路径字符串。
    pub fn parse(raw: &str, style: PathStyle) -> Option<Self> {
        let trimmed = raw.trim();
        match style {
            PathStyle::Posix => {
                if trimmed.is_empty() {
                    return None;
                }
                let mut norm = String::with_capacity(trimmed.len() + 1);
                if !trimmed.starts_with('/') {
                    norm.push('/');
                }
                let mut prev_slash = false;
                for ch in trimmed.chars() {
                    if ch == '/' {
                        if !prev_slash {
                            norm.push('/');
                        }
                        prev_slash = true;
                    } else {
                        norm.push(ch);
                        prev_slash = false;
                    }
                }
                while norm.len() > 1 && norm.ends_with('/') {
                    norm.pop();
                }
                Some(Self::Posix(norm))
            }
            PathStyle::Windows => {
                if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("DRIVES") {
                    return Some(Self::WindowsDrives);
                }
                let replaced = trimmed.replace('\\', "/");
                let mut collapsed = String::with_capacity(replaced.len() + 1);
                let mut prev_slash = false;
                for ch in replaced.chars() {
                    if ch == '/' {
                        if !prev_slash {
                            collapsed.push('/');
                        }
                        prev_slash = true;
                    } else {
                        collapsed.push(ch);
                        prev_slash = false;
                    }
                }
                let bytes = collapsed.as_bytes();
                if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                    let drive = (bytes[0] as char).to_ascii_uppercase();
                    let rest = &collapsed[2..];
                    let rest = rest.trim_matches('/');
                    if rest.is_empty() {
                        Some(Self::Windows(format!("{drive}:/")))
                    } else {
                        Some(Self::Windows(format!("{drive}:/{rest}")))
                    }
                } else {
                    None
                }
            }
        }
    }

    /// 是否处于顶层根（无法继续向上返回）。
    pub fn is_top_root(&self) -> bool {
        matches!(self, Self::Posix(p) if p == "/") || matches!(self, Self::WindowsDrives)
    }

    /// 是否为 Windows 虚拟盘符根目录。
    pub fn is_windows_drives(&self) -> bool {
        matches!(self, Self::WindowsDrives)
    }

    /// 返回父目录；已处于顶层根（POSIX `/` 或 `WindowsDrives`）时返回 `None`。
    pub fn parent(&self) -> Option<Self> {
        match self {
            Self::Posix(p) => {
                if p == "/" {
                    return None;
                }
                match p.rfind('/') {
                    Some(0) | None => Some(Self::Posix("/".to_string())),
                    Some(idx) => Some(Self::Posix(p[..idx].to_string())),
                }
            }
            Self::WindowsDrives => None,
            Self::Windows(p) => {
                // 盘符根如 `C:/` 向上即进入虚拟盘符列表。
                if p.len() == 3 && p.ends_with(":/") {
                    return Some(Self::WindowsDrives);
                }
                match p.rfind('/') {
                    Some(idx) if idx <= 2 => Some(Self::Windows(format!("{}/", &p[..2]))),
                    Some(idx) => Some(Self::Windows(p[..idx].to_string())),
                    None => Some(Self::WindowsDrives),
                }
            }
        }
    }

    /// 拼接直接子项名称（或从 `WindowsDrives` 进入盘符如 `C:\`）。
    pub fn join(&self, name: &str) -> Self {
        let name = name.trim();
        match self {
            Self::Posix(p) => {
                let clean = name.trim_matches('/');
                if clean.is_empty() {
                    return self.clone();
                }
                if p == "/" {
                    Self::Posix(format!("/{clean}"))
                } else {
                    Self::Posix(format!("{p}/{clean}"))
                }
            }
            Self::WindowsDrives => {
                Self::parse(name, PathStyle::Windows).unwrap_or(Self::WindowsDrives)
            }
            Self::Windows(p) => {
                let clean = name.trim_matches(|c| c == '/' || c == '\\');
                if clean.is_empty() {
                    return self.clone();
                }
                if p.ends_with('/') {
                    Self::Windows(format!("{p}{clean}"))
                } else {
                    Self::Windows(format!("{p}/{clean}"))
                }
            }
        }
    }

    /// 用于传给本地 OS / 远端命令的原始路径文本（`WindowsDrives` 返回 `None`）。
    pub fn as_native_str(&self) -> Option<String> {
        match self {
            Self::Posix(p) => Some(p.clone()),
            Self::WindowsDrives => None,
            Self::Windows(p) => Some(p.replace('/', "\\")),
        }
    }

    /// 用于界面展示与复制到剪贴板的路径文本。
    pub fn display(&self) -> String {
        match self {
            Self::Posix(p) => p.clone(),
            Self::WindowsDrives => "Drives".to_string(),
            Self::Windows(p) => p.replace('/', "\\"),
        }
    }

    /// 生成从顶层根到当前目录的面包屑段 `(展示标签, 对应目标路径)`。
    pub fn breadcrumbs(&self) -> Vec<(String, Self)> {
        match self {
            Self::Posix(p) => {
                let mut out = vec![("/".to_string(), Self::Posix("/".to_string()))];
                if p == "/" {
                    return out;
                }
                let mut acc = String::new();
                for seg in p.split('/').filter(|s| !s.is_empty()) {
                    acc.push('/');
                    acc.push_str(seg);
                    out.push((seg.to_string(), Self::Posix(acc.clone())));
                }
                out
            }
            Self::WindowsDrives => {
                vec![("Drives".to_string(), Self::WindowsDrives)]
            }
            Self::Windows(p) => {
                let mut out = vec![("Drives".to_string(), Self::WindowsDrives)];
                if p.len() >= 2 {
                    let drive = &p[..2];
                    let drive_root = format!("{drive}/");
                    out.push((format!("{drive}\\"), Self::Windows(drive_root.clone())));
                    let rest = p.get(3..).unwrap_or("");
                    let mut acc = drive_root;
                    for seg in rest.split('/').filter(|s| !s.is_empty()) {
                        if !acc.ends_with('/') {
                            acc.push('/');
                        }
                        acc.push_str(seg);
                        out.push((seg.to_string(), Self::Windows(acc.clone())));
                    }
                }
                out
            }
        }
    }
}
