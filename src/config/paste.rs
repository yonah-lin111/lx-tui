//! 粘贴行数阈值与自定义粘贴/选区右键折叠菜单项配置模型、调色板与校验。

use std::collections::HashSet;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// 触发文本粘贴面板的默认最小逻辑行数（1~4 行直接原文粘贴，5 行及以上弹出面板）。
pub const DEFAULT_PASTE_LINE_THRESHOLD: usize = 5;
/// 粘贴行数阈值允许下限（1 表示任意非空文本粘贴均弹出面板）。
pub const MIN_PASTE_LINE_THRESHOLD: usize = 1;
/// 粘贴行数阈值允许上限。
pub const MAX_PASTE_LINE_THRESHOLD: usize = 99;
/// 自定义项名称最大长度（ASCII 字节数）。
pub const MAX_CUSTOM_PASTE_ITEM_NAME_LEN: usize = 24;
/// 允许配置的自定义项数量上限。
pub const MAX_CUSTOM_PASTE_ITEMS: usize = 30;

/// 保留名称：内置折叠类型与报告类型，禁止自定义项重名。
pub const RESERVED_PASTE_NAMES: [&str; 6] = [
    "text",
    "code",
    "log",
    "subagent-report",
    "btw-report",
    "web-report",
];

/// 自定义粘贴/折叠芯片调色板（同时定义 TUI 前景/背景色与 Web 色值）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PasteItemColor {
    #[default]
    Purple,
    Blue,
    Orange,
    Red,
    Pink,
    Teal,
    Indigo,
    Yellow,
    Cyan,
    Green,
}

impl PasteItemColor {
    /// 调色板固定展示顺序（供 Web 设置页与服务端元数据共享）。
    pub const ALL: &'static [Self] = &[
        Self::Purple,
        Self::Blue,
        Self::Orange,
        Self::Red,
        Self::Pink,
        Self::Teal,
        Self::Indigo,
        Self::Yellow,
        Self::Cyan,
        Self::Green,
    ];

    /// 配置持久化使用的稳定小写键名。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Purple => "purple",
            Self::Blue => "blue",
            Self::Orange => "orange",
            Self::Red => "red",
            Self::Pink => "pink",
            Self::Teal => "teal",
            Self::Indigo => "indigo",
            Self::Yellow => "yellow",
            Self::Cyan => "cyan",
            Self::Green => "green",
        }
    }

    /// Web 设置页展示的人类可读色名。
    pub const fn label(self) -> &'static str {
        match self {
            Self::Purple => "Purple",
            Self::Blue => "Blue",
            Self::Orange => "Orange",
            Self::Red => "Red",
            Self::Pink => "Pink",
            Self::Teal => "Teal",
            Self::Indigo => "Indigo",
            Self::Yellow => "Yellow",
            Self::Cyan => "Cyan",
            Self::Green => "Green",
        }
    }

    /// Web 设置页色块使用的十六进制色值。
    pub const fn hex(self) -> &'static str {
        match self {
            Self::Purple => "#c084fc",
            Self::Blue => "#60a5fa",
            Self::Orange => "#fb923c",
            Self::Red => "#f87171",
            Self::Pink => "#f472b6",
            Self::Teal => "#2dd4bf",
            Self::Indigo => "#818cf8",
            Self::Yellow => "#facc15",
            Self::Cyan => "#22d3ee",
            Self::Green => "#4ade80",
        }
    }
}

impl FromStr for PasteItemColor {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "purple" => Ok(Self::Purple),
            "blue" => Ok(Self::Blue),
            "orange" => Ok(Self::Orange),
            "red" => Ok(Self::Red),
            "pink" => Ok(Self::Pink),
            "teal" => Ok(Self::Teal),
            "indigo" => Ok(Self::Indigo),
            "yellow" => Ok(Self::Yellow),
            "cyan" => Ok(Self::Cyan),
            "green" => Ok(Self::Green),
            other => Err(format!("unknown paste item color \"{other}\"")),
        }
    }
}

/// 内置只读粘贴项描述（供 Web 设置页展示）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinPasteItem {
    pub name: &'static str,
    pub color: PasteItemColor,
}

/// 内置只读粘贴项（固定顺序：`text` / `code` / `log`）。
pub const BUILTIN_PASTE_ITEMS: [BuiltinPasteItem; 3] = [
    BuiltinPasteItem {
        name: "text",
        color: PasteItemColor::Yellow,
    },
    BuiltinPasteItem {
        name: "code",
        color: PasteItemColor::Cyan,
    },
    BuiltinPasteItem {
        name: "log",
        color: PasteItemColor::Green,
    },
];

/// 用户自定义的折叠粘贴/选区右键菜单项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomPasteItem {
    pub name: String,
    #[serde(default)]
    pub color: PasteItemColor,
}

/// 注入到 `AppState` 的粘贴配置只读快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasteConfig {
    pub line_threshold: usize,
    pub custom_items: Vec<CustomPasteItem>,
}

impl Default for PasteConfig {
    fn default() -> Self {
        Self {
            line_threshold: DEFAULT_PASTE_LINE_THRESHOLD,
            custom_items: Vec::new(),
        }
    }
}

impl PasteConfig {
    /// 提取自定义项名称列表（供面板与选区右键菜单构造使用）。
    pub fn custom_names(&self) -> Vec<String> {
        self.custom_items
            .iter()
            .map(|item| item.name.clone())
            .collect()
    }
}

/// 校验 `<pasted-<name>>` 中的 `<name>` 合法性：
/// 1..=24 字节，首字节为 ASCII 小写字母 `a..=z`，其余为 `a..=z` / `0..=9` / `-` / `_`。
pub fn is_valid_paste_item_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_CUSTOM_PASTE_ITEM_NAME_LEN {
        return false;
    }
    if !bytes[0].is_ascii_lowercase() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_')
}

/// 校验自定义项名称：合法标识且不得与内置/报告保留名冲突。
pub fn is_valid_custom_paste_item_name(name: &str) -> bool {
    is_valid_paste_item_name(name) && !RESERVED_PASTE_NAMES.contains(&name)
}

/// 归一化自定义项名称（裁剪首尾空白并转小写）。
pub fn normalize_custom_paste_items(items: Vec<CustomPasteItem>) -> Vec<CustomPasteItem> {
    items
        .into_iter()
        .map(|item| CustomPasteItem {
            name: item.name.trim().to_ascii_lowercase(),
            color: item.color,
        })
        .collect()
}

/// 校验粘贴行数阈值与自定义项列表；失败时返回面向界面的英文错误说明。
pub fn validate_paste_config(
    line_threshold: usize,
    custom_items: &[CustomPasteItem],
) -> Result<(), String> {
    if !(MIN_PASTE_LINE_THRESHOLD..=MAX_PASTE_LINE_THRESHOLD).contains(&line_threshold) {
        return Err(format!(
            "paste_line_threshold must be within {MIN_PASTE_LINE_THRESHOLD}..={MAX_PASTE_LINE_THRESHOLD}"
        ));
    }
    if custom_items.len() > MAX_CUSTOM_PASTE_ITEMS {
        return Err(format!(
            "paste_custom_items supports at most {MAX_CUSTOM_PASTE_ITEMS} items"
        ));
    }
    let mut seen = HashSet::with_capacity(custom_items.len());
    for item in custom_items {
        let name = item.name.as_str();
        if !is_valid_paste_item_name(name) {
            return Err(format!(
                "invalid paste item name \"{name}\": use 1-24 characters starting with a lowercase letter, then lowercase letters, digits, '-' or '_'"
            ));
        }
        if RESERVED_PASTE_NAMES.contains(&name) {
            return Err(format!(
                "paste item name \"{name}\" is reserved by a built-in type"
            ));
        }
        if !seen.insert(name) {
            return Err(format!("duplicate paste item name \"{name}\""));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_and_invalid_paste_item_names() {
        assert!(is_valid_paste_item_name("sql"));
        assert!(is_valid_paste_item_name("my_tag-1"));
        assert!(is_valid_paste_item_name("subagent-report"));
        assert!(!is_valid_paste_item_name(""));
        assert!(!is_valid_paste_item_name("SQL"));
        assert!(!is_valid_paste_item_name("1abc"));
        assert!(!is_valid_paste_item_name("a b"));
        assert!(!is_valid_paste_item_name(&"a".repeat(25)));

        assert!(is_valid_custom_paste_item_name("sql"));
        for reserved in RESERVED_PASTE_NAMES {
            assert!(!is_valid_custom_paste_item_name(reserved));
        }
    }

    #[test]
    fn validate_paste_config_checks_bounds_reserved_and_duplicates() {
        assert!(validate_paste_config(4, &[]).is_ok());
        assert!(validate_paste_config(1, &[]).is_ok());
        assert!(validate_paste_config(99, &[]).is_ok());
        assert!(validate_paste_config(0, &[]).is_err());
        assert!(validate_paste_config(100, &[]).is_err());

        let dup = vec![
            CustomPasteItem {
                name: "sql".into(),
                color: PasteItemColor::Purple,
            },
            CustomPasteItem {
                name: "sql".into(),
                color: PasteItemColor::Blue,
            },
        ];
        assert!(validate_paste_config(4, &dup).is_err());

        let reserved = vec![CustomPasteItem {
            name: "code".into(),
            color: PasteItemColor::Cyan,
        }];
        assert!(validate_paste_config(4, &reserved).is_err());

        let too_many: Vec<CustomPasteItem> = (0..=MAX_CUSTOM_PASTE_ITEMS)
            .map(|i| CustomPasteItem {
                name: format!("item_{i}"),
                color: PasteItemColor::Purple,
            })
            .collect();
        assert!(validate_paste_config(4, &too_many).is_err());
    }

    #[test]
    fn color_roundtrip_covers_all_palette_entries() {
        for &color in PasteItemColor::ALL {
            let parsed = PasteItemColor::from_str(color.as_str()).expect("valid color");
            assert_eq!(parsed, color);
            assert!(color.hex().starts_with('#'));
            assert!(!color.label().is_empty());
        }
        assert!(PasteItemColor::from_str("neon").is_err());
    }
}
