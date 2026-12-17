use std::time::Instant;

use super::*;

fn sample_entry(name: &str, kind: FileEntryKind, is_hidden: bool) -> FileEntry {
    FileEntry {
        name: name.to_string(),
        kind,
        size: (!kind.is_navigable_dir()).then_some(128),
        modified_secs: None,
        is_hidden,
        is_dummy: false,
    }
}

#[test]
fn posix_path_parse_parent_join_and_breadcrumbs() {
    let p = FilesPath::parse("/Users/yonah//projects/", PathStyle::Posix).expect("parse posix");
    assert_eq!(p, FilesPath::Posix("/Users/yonah/projects".into()));
    assert!(!p.is_top_root());
    assert_eq!(p.parent(), Some(FilesPath::Posix("/Users/yonah".into())));
    assert_eq!(
        FilesPath::Posix("/Users".into()).parent(),
        Some(FilesPath::Posix("/".into()))
    );
    assert_eq!(FilesPath::Posix("/".into()).parent(), None);
    assert!(FilesPath::Posix("/".into()).is_top_root());

    assert_eq!(
        FilesPath::Posix("/".into()).join("etc"),
        FilesPath::Posix("/etc".into())
    );
    assert_eq!(
        p.join("lx-tui"),
        FilesPath::Posix("/Users/yonah/projects/lx-tui".into())
    );

    let crumbs = p.breadcrumbs();
    assert_eq!(crumbs.len(), 4);
    assert_eq!(crumbs[0].0, "/");
    assert_eq!(crumbs[3].0, "projects");
    assert_eq!(crumbs[3].1, p);
}

#[test]
fn windows_path_parent_reaches_virtual_drives_and_joins_back() {
    let p = FilesPath::parse("c:\\Users\\yonah\\", PathStyle::Windows).expect("parse win");
    assert_eq!(p, FilesPath::Windows("C:/Users/yonah".into()));
    assert_eq!(p.display(), "C:\\Users\\yonah");

    let users = p.parent().expect("C:/Users");
    assert_eq!(users, FilesPath::Windows("C:/Users".into()));
    let c_root = users.parent().expect("C:/");
    assert_eq!(c_root, FilesPath::Windows("C:/".into()));
    assert!(!c_root.is_top_root());

    let drives = c_root.parent().expect("WindowsDrives");
    assert_eq!(drives, FilesPath::WindowsDrives);
    assert!(drives.is_top_root());
    assert_eq!(drives.parent(), None);
    assert_eq!(drives.display(), "Drives");

    let d_root = drives.join("D:\\");
    assert_eq!(d_root, FilesPath::Windows("D:/".into()));
    assert_eq!(d_root.join("repo"), FilesPath::Windows("D:/repo".into()));

    let crumbs = p.breadcrumbs();
    assert_eq!(crumbs[0].0, "Drives");
    assert_eq!(crumbs[1].0, "C:\\");
    assert_eq!(crumbs[2].0, "Users");
    assert_eq!(crumbs[3].0, "yonah");
}

#[test]
fn lru_cache_enforces_dir_count_and_total_entry_limits() {
    let mut cache = FolderLruCache::new();
    for i in 0..(FILES_LRU_MAX_DIRS + 3) {
        let key = FolderCacheKey::new("local", FilesPath::Posix(format!("/dir{i}")));
        cache.insert(
            key,
            CachedFolder {
                entries: vec![sample_entry("a.txt", FileEntryKind::File, false)],
                truncated: false,
                cached_at: Instant::now(),
            },
        );
    }
    assert_eq!(cache.len(), FILES_LRU_MAX_DIRS);
    assert!(
        cache
            .get(&FolderCacheKey::new(
                "local",
                FilesPath::Posix("/dir0".into())
            ))
            .is_none(),
        "oldest directory must be evicted"
    );
    assert!(
        cache
            .get(&FolderCacheKey::new(
                "local",
                FilesPath::Posix(format!("/dir{}", FILES_LRU_MAX_DIRS + 2))
            ))
            .is_some()
    );

    // 验证总条目数上限（20,000）
    let mut big_cache = FolderLruCache::new();
    for i in 0..3 {
        let key = FolderCacheKey::new("local", FilesPath::Posix(format!("/big{i}")));
        let entries = (0..9_000)
            .map(|j| sample_entry(&format!("f{j}"), FileEntryKind::File, false))
            .collect();
        big_cache.insert(
            key,
            CachedFolder {
                entries,
                truncated: false,
                cached_at: Instant::now(),
            },
        );
    }
    assert!(big_cache.total_entries() <= FILES_LRU_MAX_TOTAL_ENTRIES);
    assert_eq!(big_cache.len(), 2);
}

#[test]
fn fuzzy_filter_respects_hidden_toggle_and_dot_prefix_override() {
    let mut panel = FilesPanel {
        current_dir: Some(FilesPath::Posix("/repo".into())),
        entries: vec![
            sample_entry(".git", FileEntryKind::Directory, true),
            sample_entry("src", FileEntryKind::Directory, false),
            sample_entry(".env", FileEntryKind::File, true),
            sample_entry("Cargo.toml", FileEntryKind::File, false),
            sample_entry("README.md", FileEntryKind::File, false),
        ],
        ..FilesPanel::default()
    };
    panel.entries.sort_by(compare_entries);
    panel.recompute_filter();

    // 默认隐藏点文件：只看到 src, Cargo.toml, README.md
    let names: Vec<&str> = panel
        .filtered_indices
        .iter()
        .map(|&i| panel.entries[i].name.as_str())
        .collect();
    assert_eq!(names, vec!["src", "Cargo.toml", "README.md"]);

    // 输入模糊词 "cgtl" 命中 Cargo.toml
    panel.filter.insert_str("cgtl");
    panel.recompute_filter();
    assert_eq!(panel.filtered_indices.len(), 1);
    assert_eq!(panel.entries[panel.filtered_indices[0]].name, "Cargo.toml");

    // 输入以 `.` 开头的词自动包含隐藏文件
    panel.filter.clear();
    panel.filter.insert_str(".en");
    panel.recompute_filter();
    assert_eq!(panel.filtered_indices.len(), 1);
    assert_eq!(panel.entries[panel.filtered_indices[0]].name, ".env");
}

#[test]
fn decode_preview_handles_utf8_truncation_binary_and_empty() {
    assert_eq!(
        decode_preview_bytes(b"", Some(0), "a.txt"),
        PreviewContent::Empty
    );

    let text = decode_preview_bytes(b"fn main() {}\n", Some(13), "main.rs");
    assert_eq!(
        text,
        PreviewContent::Text {
            lines: vec!["fn main() {}".into()],
            lang: Some("rust".into()),
            truncated: false,
        }
    );

    let bin = decode_preview_bytes(b"\x7fELF\x00\x01\x02", Some(7), "ls");
    assert_eq!(bin, PreviewContent::Binary { size: Some(7) });

    let big = vec![b'a'; FILES_PREVIEW_MAX_BYTES + 10];
    match decode_preview_bytes(&big, Some(big.len() as u64), "big.log") {
        PreviewContent::Text { truncated, .. } => assert!(truncated),
        other => panic!("expected truncated text, got {other:?}"),
    }
}

#[test]
fn path_browse_empty_leaf_sorts_hits_directory_first() {
    use crate::app::files::search::SearchHit;
    let mut panel = FilesPanel {
        current_dir: Some(FilesPath::Posix("/repo".into())),
        ..FilesPanel::default()
    };
    panel.filter.insert_str("/etc/");
    panel.search_hits = vec![
        SearchHit {
            rel_path: "z.txt".into(),
            full_path: FilesPath::Posix("/etc/z.txt".into()),
            name: "z.txt".into(),
            kind: FileEntryKind::File,
            size: Some(1),
            is_hidden: false,
        },
        SearchHit {
            rel_path: "Alpha".into(),
            full_path: FilesPath::Posix("/etc/Alpha".into()),
            name: "Alpha".into(),
            kind: FileEntryKind::Directory,
            size: None,
            is_hidden: false,
        },
        SearchHit {
            rel_path: "beta".into(),
            full_path: FilesPath::Posix("/etc/beta".into()),
            name: "beta".into(),
            kind: FileEntryKind::File,
            size: Some(1),
            is_hidden: false,
        },
    ];
    panel.recompute_search_filter();
    let names: Vec<&str> = panel
        .filtered_search_indices
        .iter()
        .map(|&idx| panel.search_hits[idx].name.as_str())
        .collect();
    assert_eq!(names, vec!["Alpha", "beta", "z.txt"]);
}

#[test]
fn parse_search_query_splits_abs_tilde_windows_relative_and_plain_words() {
    let cwd_posix = FilesPath::Posix("/Users/yonah/repo".into());
    assert_eq!(
        parse_search_query("fuzzy", Some(&cwd_posix), PathStyle::Posix),
        FilesSearchQuery::Recursive {
            query: "fuzzy".into()
        }
    );

    match parse_search_query("/etc/ng", Some(&cwd_posix), PathStyle::Posix) {
        FilesSearchQuery::PathBrowse {
            resolved_dir,
            leaf_query,
            ..
        } => {
            assert_eq!(resolved_dir, Some(FilesPath::Posix("/etc".into())));
            assert_eq!(leaf_query, "ng");
        }
        other => panic!("expected PathBrowse, got {other:?}"),
    }

    match parse_search_query("src/ui/fi", Some(&cwd_posix), PathStyle::Posix) {
        FilesSearchQuery::PathBrowse {
            resolved_dir,
            leaf_query,
            ..
        } => {
            assert_eq!(
                resolved_dir,
                Some(FilesPath::Posix("/Users/yonah/repo/src/ui".into()))
            );
            assert_eq!(leaf_query, "fi");
        }
        other => panic!("expected relative PathBrowse, got {other:?}"),
    }

    match parse_search_query("~/projects/lx", Some(&cwd_posix), PathStyle::Posix) {
        FilesSearchQuery::PathBrowse {
            raw_dir,
            resolved_dir,
            leaf_query,
            ..
        } => {
            assert_eq!(raw_dir, "~/projects");
            assert_eq!(resolved_dir, None);
            assert_eq!(leaf_query, "lx");
        }
        other => panic!("expected tilde PathBrowse, got {other:?}"),
    }

    let cwd_win = FilesPath::Windows("C:/Users/Lenovo".into());
    match parse_search_query("D:\\work\\sr", Some(&cwd_win), PathStyle::Windows) {
        FilesSearchQuery::PathBrowse {
            resolved_dir,
            leaf_query,
            ..
        } => {
            assert_eq!(resolved_dir, Some(FilesPath::Windows("D:/work".into())));
            assert_eq!(leaf_query, "sr");
        }
        other => panic!("expected win PathBrowse, got {other:?}"),
    }

    assert_eq!(choose_recursive_depth(&FilesPath::Posix("/".into())), 1);
    assert_eq!(choose_recursive_depth(&FilesPath::Windows("C:/".into())), 1);
    assert_eq!(choose_recursive_depth(&cwd_posix), FILES_SEARCH_MAX_DEPTH);
}
