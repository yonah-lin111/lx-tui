use super::*;
use crate::app::markdown::{
    MENTION_LIMIT, MentionEntry, MentionPanel, MentionTrigger, filter_mentions,
    filter_mentions_with_scope,
};

fn entry(path: &str, is_directory: bool) -> MentionEntry {
    MentionEntry {
        path: path.into(),
        is_directory,
    }
}

fn project_entries() -> Vec<MentionEntry> {
    vec![
        entry("Cargo.toml", false),
        entry("docs", true),
        entry("docs/guide.md", false),
        entry("docs/main.md", false),
        entry("src", true),
        entry("src/app", true),
        entry("src/app/markdown.rs", false),
        entry("src/app/markdown/slash.rs", false),
        entry("src/app/state/lx/mention.rs", false),
        entry("src/main.rs", false),
        entry("src/ui", true),
        entry("src/ui/main_content", true),
        entry("src/ui/main_content/lx", true),
        entry("src/ui/main_content/lx/mod.rs", false),
        entry("src/ui/main_content/lx/slash.rs", false),
        entry("src/ui/main_map.rs", false),
        entry("src/ui/right_panel", true),
        entry("src/ui/right_panel/prompt/mod.rs", false),
        entry("src/ui/right_panel/prompt/panels/slash.rs", false),
    ]
}

#[test]
fn cross_segment_ui_lx_matches_nested_lx_paths_with_no_scope() {
    let entries = project_entries();
    let result = filter_mentions_with_scope(&entries, "ui/lx");
    let paths: Vec<&str> = result.items.iter().map(|e| e.path.as_str()).collect();

    assert_eq!(result.scope, None, "非根目录前缀不应误设 scope");
    assert!(
        paths.contains(&"src/ui/main_content/lx"),
        "应命中目录 src/ui/main_content/lx: {paths:?}"
    );
    assert!(
        paths.contains(&"src/ui/main_content/lx/mod.rs"),
        "应命中子文件 src/ui/main_content/lx/mod.rs: {paths:?}"
    );
    assert!(
        paths.contains(&"src/ui/main_content/lx/slash.rs"),
        "应命中子文件 src/ui/main_content/lx/slash.rs: {paths:?}"
    );
    assert!(
        !paths.contains(&"src/app/state/lx/mention.rs"),
        "不含 ui 段不应误命中: {paths:?}"
    );
    assert_eq!(
        paths.first().copied(),
        Some("src/ui/main_content/lx"),
        "最短紧贴路径应排首位"
    );
}

#[test]
fn cross_segment_prompt_sl_hits_prompt_slash_file() {
    let entries = project_entries();
    let result = filter_mentions_with_scope(&entries, "prompt/sl");
    let paths: Vec<&str> = result.items.iter().map(|e| e.path.as_str()).collect();

    assert_eq!(result.scope, None);
    assert_eq!(
        paths,
        vec!["src/ui/right_panel/prompt/panels/slash.rs"],
        "应跨中间目录 panels 精准命中 prompt/panels/slash.rs"
    );
}

#[test]
fn abbreviated_multi_segment_sr_ui_sl_matches_and_prefers_shorter_path() {
    let entries = project_entries();
    let result = filter_mentions_with_scope(&entries, "sr/ui/sl");
    let paths: Vec<&str> = result.items.iter().map(|e| e.path.as_str()).collect();

    assert_eq!(result.scope, None);
    assert!(paths.contains(&"src/ui/main_content/lx/slash.rs"));
    assert!(paths.contains(&"src/ui/right_panel/prompt/panels/slash.rs"));
    assert!(
        !paths.contains(&"src/app/markdown/slash.rs"),
        "不含 ui 段不应匹配"
    );
    assert_eq!(
        paths.first().copied(),
        Some("src/ui/main_content/lx/slash.rs"),
        "路径更短的命中应排在更长路径之前"
    );
}

#[test]
fn non_root_trailing_slash_ui_falls_back_to_fuzzy_without_mutating_paths() {
    let entries = project_entries();
    let result = filter_mentions_with_scope(&entries, "ui/");
    let paths: Vec<&str> = result.items.iter().map(|e| e.path.as_str()).collect();

    assert_eq!(result.scope, None, "根下不存在 ui/，不应进入精确目录模式");
    assert!(
        paths.contains(&"src/ui"),
        "目录候选在匹配时临时追加尾 /，应能命中 @ui/ 且返回原始无尾斜杠路径"
    );
    assert!(paths.contains(&"src/ui/main_map.rs"));
    assert!(paths.contains(&"src/ui/main_content/lx/mod.rs"));
    assert!(!paths.contains(&"docs/guide.md"));
    assert!(
        result.items.iter().all(|item| !item.path.ends_with('/')),
        "底层 MentionEntry.path 不可被追加尾 /"
    );
}

#[test]
fn exact_root_dir_trailing_slash_lists_direct_children_and_sets_scope() {
    let entries = project_entries();
    let src_res = filter_mentions_with_scope(&entries, "src/");
    let src_paths: Vec<&str> = src_res.items.iter().map(|e| e.path.as_str()).collect();

    assert_eq!(src_res.scope.as_deref(), Some("src"));
    assert_eq!(
        src_paths,
        vec!["src/app", "src/main.rs", "src/ui"],
        "精确根目录 + 尾 / 仅列直接子项并按路径升序"
    );

    let ui_res = filter_mentions_with_scope(&entries, "src/ui/");
    let ui_paths: Vec<&str> = ui_res.items.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(ui_res.scope.as_deref(), Some("ui"));
    assert_eq!(
        ui_paths,
        vec![
            "src/ui/main_content",
            "src/ui/main_map.rs",
            "src/ui/right_panel",
        ]
    );
}

#[test]
fn exact_root_dir_with_filter_keeps_scope_and_ranks_prefix_first() {
    let entries = project_entries();
    let result = filter_mentions_with_scope(&entries, "src/ma");
    let paths: Vec<&str> = result.items.iter().map(|e| e.path.as_str()).collect();

    assert_eq!(result.scope.as_deref(), Some("src"));
    assert_eq!(paths.first().copied(), Some("src/main.rs"));
    assert!(paths.contains(&"src/app/markdown.rs"));
    assert!(paths.contains(&"src/ui/main_map.rs"));
    assert!(!paths.contains(&"docs/main.md"));
}

#[test]
fn matching_is_case_insensitive_for_both_modes() {
    let entries = vec![
        entry("Src/UI/MainPanel.rs", false),
        entry("Src/UI/Other.rs", false),
        entry("Src/App.rs", false),
    ];

    let dir_mode = filter_mentions_with_scope(&entries, "SRC/");
    assert_eq!(dir_mode.scope.as_deref(), Some("SRC"));
    assert_eq!(
        dir_mode
            .items
            .iter()
            .map(|e| e.path.as_str())
            .collect::<Vec<_>>(),
        vec!["Src/App.rs"]
    );

    let fuzzy_mode = filter_mentions_with_scope(&entries, "UI/MAINP");
    assert_eq!(fuzzy_mode.scope, None);
    assert_eq!(
        fuzzy_mode
            .items
            .iter()
            .map(|e| e.path.as_str())
            .collect::<Vec<_>>(),
        vec!["Src/UI/MainPanel.rs"]
    );
}

#[test]
fn camel_case_and_word_boundary_matches_outrank_scattered_subsequences() {
    let camel_entries = vec![
        entry("src/mxpx.rs", false),
        entry("src/MainPanel.rs", false),
        entry("src/main_panel.rs", false),
    ];
    let camel_paths: Vec<String> = filter_mentions(&camel_entries, "mp")
        .into_iter()
        .map(|e| e.path)
        .collect();
    let idx_scattered = camel_paths
        .iter()
        .position(|p| p == "src/mxpx.rs")
        .expect("scattered match");
    let idx_camel = camel_paths
        .iter()
        .position(|p| p == "src/MainPanel.rs")
        .expect("camel match");
    let idx_snake = camel_paths
        .iter()
        .position(|p| p == "src/main_panel.rs")
        .expect("snake match");
    assert!(
        idx_camel < idx_scattered && idx_snake < idx_scattered,
        "驼峰与下划线词首匹配应高于散落子序列: {camel_paths:?}"
    );

    let boundary_entries = vec![entry("src/island.rs", false), entry("src/slash.rs", false)];
    let boundary_paths: Vec<String> = filter_mentions(&boundary_entries, "sl")
        .into_iter()
        .map(|e| e.path)
        .collect();
    assert_eq!(boundary_paths, vec!["src/slash.rs", "src/island.rs"]);
}

#[test]
fn filename_exact_and_prefix_priority_when_query_has_no_slash() {
    let entries = vec![
        entry("src/main_utils/helper.rs", false),
        entry("src/main.rs", false),
        entry("main.rs", false),
        entry("src/domain.rs", false),
    ];

    let exact_paths: Vec<String> = filter_mentions(&entries, "main.rs")
        .into_iter()
        .map(|e| e.path)
        .collect();
    assert_eq!(
        exact_paths.get(..2),
        Some(&["main.rs".to_string(), "src/main.rs".to_string()][..]),
        "精确文件名命中应排在最前: {exact_paths:?}"
    );
    assert!(
        exact_paths.contains(&"src/domain.rs".to_string()),
        "domain.rs 含连续子串 main.rs 但非词首，应排在精确文件名之后: {exact_paths:?}"
    );

    let prefix_paths: Vec<String> = filter_mentions(&entries, "main")
        .into_iter()
        .map(|e| e.path)
        .collect();
    assert_eq!(prefix_paths[0], "main.rs");
    assert_eq!(prefix_paths[1], "src/main.rs");
    let pos_main_rs = prefix_paths
        .iter()
        .position(|p| p == "src/main.rs")
        .expect("src/main.rs");
    let pos_nested = prefix_paths
        .iter()
        .position(|p| p == "src/main_utils/helper.rs")
        .expect("helper");
    assert!(pos_main_rs < pos_nested);
}

#[test]
fn empty_whitespace_and_root_slash_queries_behave_safely() {
    let entries = vec![
        entry("z.rs", false),
        entry("a/b.rs", false),
        entry("m.rs", false),
    ];

    let empty = filter_mentions_with_scope(&entries, "");
    assert_eq!(empty.scope, None);
    assert_eq!(
        empty
            .items
            .iter()
            .map(|e| e.path.as_str())
            .collect::<Vec<_>>(),
        vec!["a/b.rs", "m.rs", "z.rs"]
    );

    let ws = filter_mentions_with_scope(&entries, "   ");
    assert_eq!(ws, empty);

    let root_slash = filter_mentions_with_scope(&entries, "/");
    assert_eq!(root_slash.scope, None);
    assert_eq!(
        root_slash
            .items
            .iter()
            .map(|e| e.path.as_str())
            .collect::<Vec<_>>(),
        vec!["a/b.rs"]
    );
}

#[test]
fn caps_results_at_mention_limit_for_empty_and_fuzzy_queries() {
    let many: Vec<MentionEntry> = (0..150)
        .map(|i| entry(&format!("src/module_{i:03}.rs"), false))
        .collect();

    assert_eq!(filter_mentions(&many, "").len(), MENTION_LIMIT);
    assert_eq!(filter_mentions(&many, "mod").len(), MENTION_LIMIT);
    assert_eq!(filter_mentions(&many, "src/").len(), MENTION_LIMIT);
}

#[test]
fn unicode_chinese_and_length_expanding_lowercase_paths_work_without_panic() {
    let entries = vec![
        entry("文档/设计/架构说明.md", false),
        entry("文档/测试/用例清单.md", false),
        entry("src/İstanbul/config.rs", false),
        entry("notes/😀_demo/readme.md", false),
    ];

    let cn = filter_mentions_with_scope(&entries, "设计/说明");
    assert_eq!(cn.scope, None);
    assert_eq!(
        cn.items.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(),
        vec!["文档/设计/架构说明.md"]
    );

    // 土耳其语大 I（U+0130）转小写后 UTF-16 长度由 1 扩为 2，验证不越界且可正常匹配
    let expanded = filter_mentions(&entries, "config");
    assert_eq!(
        expanded.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(),
        vec!["src/İstanbul/config.rs"]
    );

    let emoji = filter_mentions(&entries, "demo/read");
    assert_eq!(
        emoji.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(),
        vec!["notes/😀_demo/readme.md"]
    );
}

#[test]
fn fuzzy_score_direct_api_ranks_and_rejects_cleanly() {
    assert_eq!(fuzzy_score("", "src/main.rs"), None);
    assert_eq!(fuzzy_score("   ", "src/main.rs"), None);
    assert_eq!(fuzzy_score("main", ""), None);
    assert_eq!(fuzzy_score("zzz", "src/main.rs"), None);

    let exact = fuzzy_score("main", "main").expect("exact");
    let prefix = fuzzy_score("main", "main_panel").expect("prefix");
    let scattered = fuzzy_score("main", "m_a_i_n_panel").expect("scattered");
    assert!(
        (exact - 1.0).abs() < 1e-9,
        "完全一致应归一化为 1.0: {exact}"
    );
    assert!(exact > prefix && prefix > scattered);
}

#[test]
fn mention_panel_with_scope_overrides_raw_query_scope_derivation() {
    let trigger = MentionTrigger {
        from: 0,
        to: 6,
        query: "ui/lx".into(),
    };
    let items = vec![entry("src/ui/main_content/lx/mod.rs", false)];

    let explicit = MentionPanel::with_scope(trigger.clone(), items.clone(), 0, None);
    assert_eq!(explicit.scope_name(), None);

    let with_real_scope =
        MentionPanel::with_scope(trigger.clone(), items.clone(), 0, Some("src".into()));
    assert_eq!(with_real_scope.scope_name(), Some("src"));

    // 兼容既有纯构造测试：MentionPanel::new 从 trigger.query 派生末段名
    let legacy = MentionPanel::new(trigger, items, 0);
    assert_eq!(legacy.scope_name(), Some("ui"));
}

#[test]
fn case_folding_length_changing_directory_preserves_direct_children() {
    let entries = vec![
        entry("İİ", true),
        entry("İİ/中.rs", false),
        entry("İİ/sub/deep.rs", false),
        entry("K", true),
        entry("K/a.rs", false),
        entry("K/nested/b.rs", false),
        entry("src", true),
        entry("src/中文.rs", false),
        entry("src/nested", true),
        entry("src/nested/deep.rs", false),
    ];

    // `'İ'` 小写折叠后 UTF-8 字节 2→3，必须完整保留直属子项 `İİ/中.rs` 且排除更深层子项。
    let turkish = filter_mentions_with_scope(&entries, "İİ/");
    assert_eq!(turkish.scope.as_deref(), Some("İİ"));
    assert_eq!(
        turkish
            .items
            .iter()
            .map(|e| e.path.as_str())
            .collect::<Vec<_>>(),
        vec!["İİ/中.rs"]
    );

    // `'K'`（U+212A）小写折叠后 UTF-8 字节 3→1，用 `@k/` 与 `@K/` 均应命中直属子项 `K/a.rs`。
    for query in ["k/", "K/"] {
        let kelvin = filter_mentions_with_scope(&entries, query);
        assert_eq!(
            kelvin.scope.as_deref(),
            Some(query.strip_suffix('/').unwrap_or(query))
        );
        assert_eq!(
            kelvin
                .items
                .iter()
                .map(|e| e.path.as_str())
                .collect::<Vec<_>>(),
            vec!["K/a.rs"]
        );
    }

    // ASCII 目录前缀 + 非 ASCII 文件名快路径同样只返回直属子项。
    let ascii_prefix = filter_mentions_with_scope(&entries, "src/");
    assert_eq!(ascii_prefix.scope.as_deref(), Some("src"));
    assert_eq!(
        ascii_prefix
            .items
            .iter()
            .map(|e| e.path.as_str())
            .collect::<Vec<_>>(),
        vec!["src/nested", "src/中文.rs"]
    );
}

#[test]
fn empty_directory_query_enters_mode_a_without_fuzzy_fallback() {
    let entries = vec![
        entry("empty_dir", true),
        entry("empty_dir_notes.md", false),
        entry("nested/sub_empty/", true),
        entry("nested/sub_empty_notes.md", false),
        entry("README", false),
    ];

    let empty = filter_mentions_with_scope(&entries, "empty_dir/");
    assert!(
        empty.items.is_empty(),
        "真实空目录应返回空列表而非回退全局模糊匹配: {:?}",
        empty.items
    );
    assert_eq!(empty.scope.as_deref(), Some("empty_dir"));

    let empty_upper = filter_mentions_with_scope(&entries, "EMPTY_DIR/");
    assert!(empty_upper.items.is_empty());
    assert_eq!(empty_upper.scope.as_deref(), Some("EMPTY_DIR"));

    let trailing_slash_dir = filter_mentions_with_scope(&entries, "nested/sub_empty/");
    assert!(trailing_slash_dir.items.is_empty());
    assert_eq!(trailing_slash_dir.scope.as_deref(), Some("sub_empty"));

    // 同名普通文件不能冒充空目录进入模式 A。
    let non_dir = filter_mentions_with_scope(&entries, "README/");
    assert_eq!(non_dir.scope, None);
}

#[test]
fn mode_b_clears_scope_when_matches_include_paths_outside_scope() {
    let mut entries = project_entries();
    entries.push(entry("packages/web/src/zzz.rs", false));
    entries.push(entry("packages/web/src/alpha.rs", false));
    entries.push(entry("src/alpha.rs", false));

    // 仅命中 `src/` 外部路径时，即使根下存在 `src/` 也不得保留误导性 `scope`。
    let outside_only = filter_mentions_with_scope(&entries, "src/zzz");
    assert_eq!(outside_only.scope, None);
    assert_eq!(
        outside_only
            .items
            .iter()
            .map(|e| e.path.as_str())
            .collect::<Vec<_>>(),
        vec!["packages/web/src/zzz.rs"]
    );

    // 混合命中 `src/` 内外路径时同样清空 `scope`。
    let mixed = filter_mentions_with_scope(&entries, "src/alpha");
    assert_eq!(mixed.scope, None);
    let mixed_paths: Vec<&str> = mixed.items.iter().map(|e| e.path.as_str()).collect();
    assert!(mixed_paths.contains(&"src/alpha.rs"));
    assert!(mixed_paths.contains(&"packages/web/src/alpha.rs"));

    // 全部命中均位于 `src/` 内时保留 `scope = Some("src")`。
    let scoped_only = filter_mentions_with_scope(&entries, "src/ma");
    assert_eq!(scoped_only.scope.as_deref(), Some("src"));
    assert!(!scoped_only.items.is_empty());
    assert!(scoped_only.items.iter().all(|e| e.path.starts_with("src/")));
}

#[test]
fn scope_last_segment_rejects_double_slash_and_empty_segments() {
    assert_eq!(crate::app::markdown::scope_last_segment("src//"), None);
    assert_eq!(crate::app::markdown::scope_last_segment("/"), None);
    assert_eq!(crate::app::markdown::scope_last_segment("//"), None);
    assert_eq!(crate::app::markdown::scope_last_segment("src"), None);
    assert_eq!(
        crate::app::markdown::scope_last_segment("src/"),
        Some("src")
    );
    assert_eq!(
        crate::app::markdown::scope_last_segment("src/ui/"),
        Some("ui")
    );

    let entries = project_entries();
    let double_slash = filter_mentions_with_scope(&entries, "src//");
    assert_eq!(double_slash.scope, None);
}

#[test]
fn rank_paths_with_trailing_slash_directory_still_boosts_filename() {
    let entries = vec![entry("dir/apps", false), entry("dir/app/", true)];
    let ranked = rank_paths(&entries, "app", 10, |e| e.path.as_str(), |e| e.is_directory);
    assert_eq!(
        ranked,
        vec![1, 0],
        "带尾 / 目录名剥离尾斜杠后应拿到 1.5x 精确文件名加成并排在前缀命中前"
    );
}

#[test]
fn rank_paths_partial_selection_matches_full_sort_top_k() {
    let entries: Vec<MentionEntry> = (0..250)
        .map(|i| entry(&format!("pkg_{:02}/item_{i:03}.rs", i % 10), false))
        .collect();
    let top_25 = rank_paths(
        &entries,
        "item",
        25,
        |e| e.path.as_str(),
        |e| e.is_directory,
    );
    let full = rank_paths(
        &entries,
        "item",
        entries.len(),
        |e| e.path.as_str(),
        |e| e.is_directory,
    );
    assert_eq!(top_25.len(), 25);
    assert_eq!(top_25, full[..25]);
}
