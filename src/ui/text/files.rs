//! 右侧 `Files` Tab 用户可见英文文案（集中管理，禁止中文泄漏到界面）。

/// 右侧顶栏 Tab 标签。
pub const RIGHT_TAB_FILES_LABEL: &str = "Files";

/// 顶部模糊搜索输入框占位文案。
pub const FILES_SEARCH_PLACEHOLDER: &str = "Filter files...";

/// 底部栏本地作用域标签。
pub const FILES_SCOPE_LOCAL: &str = "Local";

/// Windows 虚拟盘符根目录名称。
pub const FILES_DRIVES_ROOT: &str = "Drives";

/// 顶栏操作按钮。
pub const FILES_BTN_FAVORITES: &str = "[fav]";
pub const FILES_BTN_HIDDEN_ON: &str = "[H*]";
pub const FILES_BTN_HIDDEN_OFF: &str = "[H]";
pub const FILES_BTN_REFRESH: &str = "[↻]";
pub const FILES_BTN_BACK: &str = "←";
pub const FILES_BTN_COPY: &str = "[Copy]";

/// 底部收藏栏（参考 Prompt `rec` 抽屉）。
pub const FILES_FAVORITES_LABEL: &str = "favorites";
pub const FILES_FAVORITES_CLOSE: &str = "[x]";
pub const FILES_FAVORITES_EMPTY: &str = "No favorites yet";

/// 空态与加载态文案。
pub const FILES_EMPTY_DIR: &str = "Empty directory";
pub const FILES_NO_MATCHES: &str = "No matching files";
pub const FILES_LOADING: &str = "Loading...";
pub const FILES_SEARCHING: &str = "Searching...";
pub const FILES_TRUNCATED_LABEL: &str = "truncated (10,000+)";
pub const FILES_SEARCH_TRUNCATED_LABEL: &str = "truncated (2,000+)";

/// 只读预览状态文案。
pub const FILES_PREVIEW_LOADING: &str = "Loading preview...";
pub const FILES_PREVIEW_TRUNCATED: &str = "Preview truncated at 64 KiB";
pub const FILES_PREVIEW_BINARY: &str = "Binary file — preview not available";
pub const FILES_PREVIEW_EMPTY: &str = "Empty file";

/// 右键菜单操作文案。
pub const FILES_ACTION_OPEN: &str = "Open";
pub const FILES_ACTION_OPEN_PARENT: &str = "Open Parent Folder";
pub const FILES_ACTION_ADD_FAVORITE: &str = "Add to Favorites";
pub const FILES_ACTION_REMOVE_FAVORITE: &str = "Remove from Favorites";
pub const FILES_ACTION_COPY_PATH: &str = "Copy Path";
pub const FILES_ACTION_COPY_NAME: &str = "Copy Name";
pub const FILES_ACTION_REFRESH: &str = "Refresh";
pub const FILES_ACTION_SHOW_HIDDEN: &str = "Show Hidden Files";
pub const FILES_ACTION_HIDE_HIDDEN: &str = "Hide Hidden Files";

/// Toast 反馈文案。
pub const FILES_TOAST_PATH_COPIED: &str = "Path copied";
