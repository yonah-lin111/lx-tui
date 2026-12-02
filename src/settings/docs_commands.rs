//! 全局 Docs `/` 自定义纯 Markdown 命令存储：`~/.lx-t[-dev]/command/docsMD/<name>.md`。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::commands::{CommandParseError, CommandsError, Result, split_frontmatter, write_atomic};

/// Docs 内置 `/` 模板保留名，自定义命令不得占用（与 `settings::commands::RESERVED_NAMES` 对齐独立定义）。
pub const DOCS_RESERVED_NAMES: [&str; 5] = ["note", "meeting", "checklist", "table", "callout"];

/// 单条 Docs 自定义 Markdown 命令记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocsCommandRecord {
    pub name: String,
    pub description: String,
    pub body: String,
    pub path: PathBuf,
}

/// 全局 Docs 命令目录：`<user-root>/command/docsMD`。
pub fn docs_commands_dir(user_root: &Path) -> PathBuf {
    user_root.join("command").join("docsMD")
}

/// 校验 Docs 命令名：ASCII 字母开头，后随字母/数字/`_`/`-`，长度 <= 64，且不占用 Docs 内置保留名。
pub fn validate_docs_command_name(name: &str) -> Result<()> {
    let valid = name
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic())
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-');
    if !valid || name.len() > 64 {
        return Err(CommandsError::InvalidName(name.to_string()));
    }
    if DOCS_RESERVED_NAMES
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(name))
    {
        return Err(CommandsError::InvalidName(format!("{name} is reserved")));
    }
    Ok(())
}

/// 列出全局 Docs 自定义命令；目录缺失视为空。
pub fn list_docs_commands(user_root: &Path) -> (Vec<DocsCommandRecord>, Vec<CommandParseError>) {
    let dir = docs_commands_dir(user_root);
    let mut records = Vec::new();
    let mut errors = Vec::new();
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return (records, errors),
        Err(error) => {
            errors.push(CommandParseError {
                path: dir,
                message: error.to_string(),
            });
            return (records, errors);
        }
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
        .collect();
    paths.sort();
    for path in paths {
        let Some(name) = path.file_stem().and_then(|stem| stem.to_str()) else {
            errors.push(CommandParseError {
                path: path.clone(),
                message: "file name is not valid utf-8".into(),
            });
            continue;
        };
        if validate_docs_command_name(name).is_err() {
            errors.push(CommandParseError {
                path: path.clone(),
                message: format!("invalid command name: {name}"),
            });
            continue;
        }
        match std::fs::read_to_string(&path) {
            Ok(text) => match parse_docs_command(name, &text, &path) {
                Ok(record) => records.push(record),
                Err(message) => errors.push(CommandParseError { path, message }),
            },
            Err(error) => errors.push(CommandParseError {
                path,
                message: error.to_string(),
            }),
        }
    }
    records.sort_by(|left, right| left.name.cmp(&right.name));
    (records, errors)
}

/// 解析单个 Docs 命令文件（可选 `description:` frontmatter + 非空 Markdown 正文）。
pub fn parse_docs_command(
    name: &str,
    text: &str,
    path: &Path,
) -> std::result::Result<DocsCommandRecord, String> {
    validate_docs_command_name(name).map_err(|error| error.to_string())?;
    let (front, body) = split_frontmatter(text);
    let mut description = String::new();
    for line in front.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            return Err(format!("frontmatter line is not `key: value`: {line}"));
        };
        if key.trim() == "description" {
            description = parse_description(value)?;
        }
    }
    let body = body.trim_end().to_string();
    if body.is_empty() {
        return Err("command body is empty".into());
    }
    Ok(DocsCommandRecord {
        name: name.to_string(),
        description,
        body,
        path: path.to_path_buf(),
    })
}

/// 序列化 Docs 命令文件。
pub fn serialize_docs_command(record: &DocsCommandRecord) -> String {
    let mut out = String::from("---\n");
    if !record.description.is_empty() {
        out.push_str("description: ");
        out.push_str(&format_description(&record.description));
        out.push('\n');
    }
    out.push_str("---\n");
    out.push_str(record.body.trim_end());
    out.push('\n');
    out
}

/// 原子保存 Docs 命令文件。
pub fn save_docs_command(
    user_root: &Path,
    record: &DocsCommandRecord,
    overwrite: bool,
) -> Result<()> {
    validate_docs_command_name(&record.name)?;
    if record.description.contains(['\r', '\n']) {
        return Err(CommandsError::InvalidMetadata(
            "description must be single-line".into(),
        ));
    }
    if record.body.trim().is_empty() {
        return Err(CommandsError::InvalidMetadata(
            "command body is empty".into(),
        ));
    }
    let dir = docs_commands_dir(user_root);
    std::fs::create_dir_all(&dir)?;
    for existing in dir_md_stems(&dir)? {
        if existing.eq_ignore_ascii_case(&record.name) {
            if existing != record.name {
                return Err(CommandsError::AlreadyExists(existing));
            }
            if !overwrite {
                return Err(CommandsError::AlreadyExists(record.name.clone()));
            }
        }
    }
    let path = dir.join(format!("{}.md", record.name));
    if path.exists() && !overwrite {
        return Err(CommandsError::AlreadyExists(record.name.clone()));
    }
    write_atomic(&path, &serialize_docs_command(record))?;
    Ok(())
}

/// 删除 Docs 命令文件（校验精确文件名大小写，避免大小写不敏感文件系统误删异大小写文件）。
pub fn delete_docs_command(path: &Path) -> Result<()> {
    let missing_name = || {
        path.file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string())
    };
    if let (Some(dir), Some(stem)) = (path.parent(), path.file_stem().and_then(|s| s.to_str())) {
        let stems = dir_md_stems(dir)?;
        if !stems.iter().any(|existing| existing == stem) {
            return Err(CommandsError::NotFound(missing_name()));
        }
    }
    super::commands::delete(path)
}

/// 重命名 Docs 命令文件（内容不变）；支持仅改大小写的重命名，同时防御跨大小写冲突。
pub fn rename_docs_command(path: &Path, new_name: &str) -> Result<PathBuf> {
    validate_docs_command_name(new_name)?;
    let dir = path
        .parent()
        .ok_or_else(|| CommandsError::InvalidName(new_name.to_string()))?;
    let old_stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| CommandsError::InvalidName(new_name.to_string()))?;
    let stems = dir_md_stems(dir)?;
    if !stems.iter().any(|existing| existing == old_stem) {
        return Err(CommandsError::NotFound(old_stem.to_string()));
    }
    if old_stem == new_name {
        return Err(CommandsError::AlreadyExists(new_name.to_string()));
    }
    if stems
        .iter()
        .any(|existing| existing != old_stem && existing.eq_ignore_ascii_case(new_name))
    {
        return Err(CommandsError::AlreadyExists(new_name.to_string()));
    }
    let target = dir.join(format!("{new_name}.md"));
    if old_stem.eq_ignore_ascii_case(new_name) {
        static RENAME_SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = RENAME_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp = dir.join(format!(
            ".{old_stem}.md.rename.{}.{seq}",
            std::process::id()
        ));
        std::fs::rename(path, &temp)?;
        if let Err(error) = std::fs::rename(&temp, &target) {
            let _ = std::fs::rename(&temp, path);
            return Err(CommandsError::Io(error));
        }
        return Ok(target);
    }
    if target.exists() {
        return Err(CommandsError::AlreadyExists(new_name.to_string()));
    }
    std::fs::rename(path, &target)?;
    Ok(target)
}

/// 格式化 frontmatter `description` 值：含引号、反斜杠或首尾空白时按 JSON 字符串转义，保证往返无损。
fn format_description(value: &str) -> String {
    let needs_quote = value.starts_with('"')
        || value.ends_with('"')
        || value.contains('"')
        || value.contains('\\')
        || value.trim() != value;
    if needs_quote {
        serde_json::to_string(value).unwrap_or_else(|_| value.to_string())
    } else {
        value.to_string()
    }
}

/// 解析 frontmatter `description` 值：双引号开头按 JSON 字符串反转义，其余原样 trim，并禁止换行。
fn parse_description(raw: &str) -> std::result::Result<String, String> {
    let trimmed = raw.trim();
    let parsed = if trimmed.starts_with('"') {
        serde_json::from_str::<String>(trimmed)
            .map_err(|_| format!("invalid quoted description: {trimmed}"))?
    } else {
        trimmed.to_string()
    };
    if parsed.contains(['\r', '\n']) {
        return Err("description must be single-line".into());
    }
    Ok(parsed)
}

/// 列出目录下现有 `.md` 文件的精确 UTF-8 文件名（不含扩展名）；目录不存在视为空。
fn dir_md_stems(dir: &Path) -> Result<Vec<String>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(CommandsError::Io(error)),
    };
    let mut stems = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "md")
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            stems.push(stem.to_string());
        }
    }
    Ok(stems)
}

#[cfg(test)]
mod tests;
