//! 单元测试；仅测试构建编译。

use super::*;

/// 全文 token 摘要：语义分类与对应原文，按逻辑行组织。
fn summarize(text: &str) -> Vec<Vec<(TokenKind, &str)>> {
    let lines: Vec<&str> = text.split('\n').collect();
    scan(text)
        .into_iter()
        .enumerate()
        .map(|(index, tokens)| {
            let line = lines.get(index).copied().unwrap_or_default();
            tokens
                .into_iter()
                .map(|token| (token.kind, &line[token.range]))
                .collect()
        })
        .collect()
}

/// 单行 token 摘要。
fn kinds(line: &str) -> Vec<(TokenKind, &str)> {
    summarize(line).into_iter().next().unwrap_or_default()
}

#[test]
fn headings_marker_and_text() {
    assert_eq!(
        kinds("## title"),
        vec![
            (TokenKind::HeadingMarker, "## "),
            (TokenKind::Heading, "title")
        ]
    );
    assert_eq!(kinds("#hash"), vec![]);
    assert_eq!(kinds("####### x"), vec![]);
    assert_eq!(kinds("#"), vec![(TokenKind::HeadingMarker, "#")]);
}

#[test]
fn emphasis_family() {
    assert_eq!(
        kinds("**b**"),
        vec![
            (TokenKind::Marker, "**"),
            (TokenKind::Strong, "b"),
            (TokenKind::Marker, "**"),
        ]
    );
    assert_eq!(
        kinds("*i*"),
        vec![
            (TokenKind::Marker, "*"),
            (TokenKind::Emphasis, "i"),
            (TokenKind::Marker, "*"),
        ]
    );
    assert_eq!(kinds("_i_"), vec![]);
    assert_eq!(kinds("__bold__"), vec![]);
    assert_eq!(kinds("compare __init__ and __main__"), vec![]);
    assert_eq!(
        kinds("~~s~~"),
        vec![
            (TokenKind::Marker, "~~"),
            (TokenKind::Strikethrough, "s"),
            (TokenKind::Marker, "~~"),
        ]
    );
    assert_eq!(kinds("**b"), vec![]);
    assert_eq!(kinds("*"), vec![]);
}

#[test]
fn nested_emphasis_is_not_parsed() {
    assert_eq!(
        kinds("**a *b* c**"),
        vec![
            (TokenKind::Marker, "**"),
            (TokenKind::Strong, "a *b* c"),
            (TokenKind::Marker, "**"),
        ]
    );
}

#[test]
fn underscore_identifiers_do_not_trigger_emphasis_or_strong() {
    assert_eq!(kinds("file_version in read_versions"), vec![]);
    assert_eq!(kinds("text_with_underscores"), vec![]);
}

#[test]
fn code_spans_suppress_inner_markup() {
    assert_eq!(
        kinds("`a*b*`"),
        vec![
            (TokenKind::Marker, "`"),
            (TokenKind::InlineCode, "a*b*"),
            (TokenKind::Marker, "`"),
        ]
    );
    assert_eq!(kinds("`abc"), vec![]);
}

#[test]
fn fenced_blocks_span_lines() {
    let lines = summarize("```rust\nlet x = 1;\n```\n**b**");
    assert_eq!(lines[0], vec![(TokenKind::Marker, "```rust")]);
    assert_eq!(lines[1], vec![(TokenKind::CodeBlock, "let x = 1;")]);
    assert_eq!(lines[2], vec![(TokenKind::Marker, "```")]);
    assert_eq!(lines[3].len(), 3);
}

#[test]
fn quotes_lists_and_rules() {
    assert_eq!(
        kinds("> hi"),
        vec![(TokenKind::Marker, "> "), (TokenKind::Quote, "hi")]
    );
    assert_eq!(
        kinds(">>a"),
        vec![(TokenKind::Marker, ">>"), (TokenKind::Quote, "a")]
    );
    // 列表标记有独立语义（符号高亮用），不再并入通用 `Marker`。
    assert_eq!(kinds("- item"), vec![(TokenKind::ListBullet, "- ")]);
    assert_eq!(kinds("1. item"), vec![(TokenKind::ListOrdered, "1. ")]);
    assert_eq!(kinds("  - nested"), vec![(TokenKind::ListBullet, "  - ")]);
    assert_eq!(kinds("*item"), vec![]);
    assert_eq!(kinds("---"), vec![(TokenKind::Marker, "---")]);
    assert_eq!(kinds("* * *"), vec![(TokenKind::Marker, "* * *")]);
    assert_eq!(kinds("___"), vec![(TokenKind::Marker, "___")]);
}

#[test]
fn links_and_urls() {
    assert_eq!(
        kinds("[a](b)"),
        vec![
            (TokenKind::Marker, "["),
            (TokenKind::LinkText, "a"),
            (TokenKind::Marker, "]("),
            (TokenKind::Url, "b"),
            (TokenKind::Marker, ")"),
        ]
    );
    assert_eq!(
        kinds("[a]()"),
        vec![
            (TokenKind::Marker, "["),
            (TokenKind::LinkText, "a"),
            (TokenKind::Marker, "]("),
            (TokenKind::Marker, ")"),
        ]
    );
    assert_eq!(kinds("[a] b"), vec![]);
    assert_eq!(
        kinds("see https://x.y/z now"),
        vec![(TokenKind::Url, "https://x.y/z")]
    );
}

#[test]
fn empty_text_yields_single_empty_line() {
    assert_eq!(scan(""), vec![Vec::new()]);
    let lines = summarize("a\nb");
    assert_eq!(lines.len(), 2);
    assert!(lines[0].is_empty() && lines[1].is_empty());
}

// ---- 模板块与 @ 文件提及 ----

#[test]
fn template_start_line_tokens_split_by_semantics() {
    assert_eq!(
        kinds("&&& addTemplate --start {title: }"),
        vec![
            (TokenKind::TemplateMarker, "&&&"),
            (
                TokenKind::TemplateCommand(Some(SlashCommandId::Add)),
                "addTemplate"
            ),
            (TokenKind::TemplateMarker, "--start"),
            (TokenKind::TemplateTitle, "{title: }"),
        ]
    );
    assert_eq!(
        kinds("  &&& customTemplate --start"),
        vec![
            (TokenKind::TemplateMarker, "&&&"),
            (TokenKind::TemplateCommand(None), "customTemplate"),
            (TokenKind::TemplateMarker, "--start"),
        ]
    );
}

#[test]
fn template_title_on_own_line_is_styled_inside_block() {
    let lines =
        summarize("&&& addTemplate --start\n{title: }\n# Add\n&&& addTemplate --end\n{title: }");
    assert_eq!(
        lines[1],
        vec![(TokenKind::TemplateTitle, "{title: }")],
        "块内独立标题行高亮"
    );
    assert!(lines[4].is_empty(), "块外同名行不高亮: {:?}", lines[4]);
}

#[test]
fn template_end_line_tokens_include_status_and_metadata() {
    assert_eq!(
        summarize("&&& bugTemplate --start\n&&& bugTemplate --end done {id:abc}")[1],
        vec![
            (TokenKind::TemplateMarker, "&&&"),
            (
                TokenKind::TemplateCommand(Some(SlashCommandId::Bug)),
                "bugTemplate"
            ),
            (TokenKind::TemplateMarker, "--end"),
            (TokenKind::TemplateMarker, "done"),
            (TokenKind::TemplateMarker, "{id:abc}"),
        ]
    );
    assert_eq!(
        summarize("&&& bugTemplate --start\n&&& --end in_progress")[1],
        vec![
            (TokenKind::TemplateMarker, "&&&"),
            (TokenKind::TemplateMarker, "--end"),
            (TokenKind::TemplateMarker, "in_progress"),
        ]
    );
    assert_eq!(
        summarize("&&& bugTemplate --start\n&&&")[1],
        vec![(TokenKind::TemplateMarker, "&&&")]
    );
}

#[test]
fn second_template_and_nested_supple_are_plain_while_top_level_supple_is_highlighted() {
    let doc = concat!(
        "&&& addTemplate --start\n",
        "+++ nested --start\n",
        "+++ nested --end\n",
        "&&& addTemplate --end\n",
        "&&& bugTemplate --start\n",
        "&&& bugTemplate --end\n",
        "+++ supplement --start {title: T}\n",
        "{title: S}\n",
        "{wt:main}\n",
        "+++ supplement --end",
    );
    let lines = summarize(doc);
    assert!(
        lines[1].is_empty() && lines[2].is_empty(),
        "&&& 内的 +++ 不产生 SuppleMarker: {:?}",
        &lines[1..=2]
    );
    assert!(
        lines[4].is_empty() && lines[5].is_empty(),
        "第二个 &&& 不产生 TemplateMarker: {:?}",
        &lines[4..=5]
    );
    assert_eq!(
        lines[6],
        vec![
            (TokenKind::SuppleMarker, "+++"),
            (TokenKind::SuppleCommand, "supplement"),
            (TokenKind::SuppleMarker, "--start"),
            (TokenKind::TemplateTitle, "{title: T}"),
        ]
    );
    assert_eq!(lines[7], vec![(TokenKind::TemplateTitle, "{title: S}")]);
    assert_eq!(lines[8], vec![(TokenKind::TemplateMarker, "{wt:main}")]);
    assert_eq!(
        lines[9],
        vec![
            (TokenKind::SuppleMarker, "+++"),
            (TokenKind::SuppleCommand, "supplement"),
            (TokenKind::SuppleMarker, "--end"),
        ]
    );
}

#[test]
fn template_preset_fields_highlight_inside_blocks() {
    let doc = concat!(
        "&&& addTemplate --start\n",
        "- Requirements: add flag\n",
        "  - Reference: docs/a.md\n",
        "&&& addTemplate --end\n",
        "+++ supplement --start\n",
        "- Goal: ship it\n",
        "+++ supplement --end",
    );
    let lines = summarize(doc);
    assert_eq!(
        lines[1],
        vec![
            (
                TokenKind::TemplateFieldMarker(TemplateFieldKind::Requirements),
                "- "
            ),
            (
                TokenKind::TemplateField(TemplateFieldKind::Requirements),
                "Requirements"
            ),
            (
                TokenKind::TemplateFieldMarker(TemplateFieldKind::Requirements),
                ":"
            ),
        ],
        "&&& 内顶层预设字段：`- ` 与 `:` 走无背景结构符，仅字段名走 TemplateField"
    );
    assert_eq!(
        lines[2],
        vec![
            (
                TokenKind::TemplateFieldMarker(TemplateFieldKind::Reference),
                "- "
            ),
            (
                TokenKind::TemplateField(TemplateFieldKind::Reference),
                "Reference"
            ),
            (
                TokenKind::TemplateFieldMarker(TemplateFieldKind::Reference),
                ":"
            ),
        ],
        "缩进的预设字段同样识别，token 从 `-` 开始，不包含前导缩进空白"
    );
    assert_eq!(
        lines[5],
        vec![
            (
                TokenKind::TemplateFieldMarker(TemplateFieldKind::Goal),
                "- "
            ),
            (TokenKind::TemplateField(TemplateFieldKind::Goal), "Goal"),
            (TokenKind::TemplateFieldMarker(TemplateFieldKind::Goal), ":"),
        ],
        "+++ 内预设字段同样识别"
    );
}

#[test]
fn template_preset_fields_are_distinguished_in_both_block_kinds() {
    let fields = [
        ("Reference", TemplateFieldKind::Reference),
        ("Location", TemplateFieldKind::Location),
        ("Description", TemplateFieldKind::Description),
        ("Reproduction", TemplateFieldKind::Reproduction),
        ("Requirements", TemplateFieldKind::Requirements),
        ("Expectations", TemplateFieldKind::Expectations),
        ("Notes", TemplateFieldKind::Notes),
        ("Goal", TemplateFieldKind::Goal),
    ];
    for (start, end) in [
        ("&&& addTemplate --start", "&&& addTemplate --end"),
        ("+++ supplement --start", "+++ supplement --end"),
    ] {
        let body = fields
            .iter()
            .map(|(name, _)| format!("- {name}: value\n"))
            .collect::<String>();
        let doc = format!("{start}\n{body}{end}");
        let lines = summarize(&doc);
        for (index, (name, kind)) in fields.iter().enumerate() {
            let line = &lines[index + 1];
            assert_eq!(
                line,
                &vec![
                    (TokenKind::TemplateFieldMarker(*kind), "- "),
                    (TokenKind::TemplateField(*kind), *name),
                    (TokenKind::TemplateFieldMarker(*kind), ":"),
                ],
                "{start} 块内 {name} 应拆分结构符与字段名并按字段分类着色"
            );
        }
    }
    assert_eq!(TemplateFieldKind::ALL.len(), fields.len());
}

#[test]
fn template_preset_field_accepts_full_width_colon() {
    assert_eq!(
        summarize("&&& addTemplate --start\n- Reference：docs/a.md\n&&& addTemplate --end")[1],
        vec![
            (
                TokenKind::TemplateFieldMarker(TemplateFieldKind::Reference),
                "- "
            ),
            (
                TokenKind::TemplateField(TemplateFieldKind::Reference),
                "Reference"
            ),
            (
                TokenKind::TemplateFieldMarker(TemplateFieldKind::Reference),
                "："
            ),
        ]
    );
}

#[test]
fn template_preset_field_keeps_inline_tokens_after_colon() {
    assert_eq!(
        summarize("&&& addTemplate --start\n- Location: @src/main.rs `fn`\n&&& addTemplate --end")
            [1],
        vec![
            (
                TokenKind::TemplateFieldMarker(TemplateFieldKind::Location),
                "- "
            ),
            (
                TokenKind::TemplateField(TemplateFieldKind::Location),
                "Location"
            ),
            (
                TokenKind::TemplateFieldMarker(TemplateFieldKind::Location),
                ":"
            ),
            (TokenKind::FileMention, "@src/main.rs"),
            (TokenKind::Marker, "`"),
            (TokenKind::InlineCode, "fn"),
            (TokenKind::Marker, "`"),
        ],
        "冒号之后仍走行内语法"
    );
}

#[test]
fn template_preset_field_requires_preset_name_and_dash_bullet() {
    let custom =
        summarize("&&& addTemplate --start\n- Custom: foo\n&&& addTemplate --end")[1].clone();
    assert_eq!(custom, vec![(TokenKind::ListBullet, "- ")]);
    let star =
        summarize("&&& addTemplate --start\n* Requirements: foo\n&&& addTemplate --end")[1].clone();
    assert_eq!(star, vec![(TokenKind::ListBullet, "* ")]);
    assert_eq!(
        kinds("- Requirements: foo"),
        vec![(TokenKind::ListBullet, "- ")],
        "块外不识别字段"
    );
    // 块内普通子项（非预设字段名）仍保持常规列表符号色。
    assert_eq!(
        summarize("&&& addTemplate --start\n  - sub\n&&& addTemplate --end")[1],
        vec![(TokenKind::ListBullet, "  - ")],
        "普通子项仍是 ListBullet"
    );
    assert_eq!(
        summarize("&&& addTemplate --start\n- Custom: x\n&&& addTemplate --end")[1],
        vec![(TokenKind::ListBullet, "- ")],
        "自定义字段名仍是 ListBullet"
    );
}

#[test]
fn template_preset_field_skips_fenced_code_inside_block() {
    let lines = summarize(concat!(
        "&&& addTemplate --start\n",
        "```\n",
        "- Requirements: foo\n",
        "```\n",
        "&&& addTemplate --end",
    ));
    assert_eq!(
        lines[2],
        vec![(TokenKind::CodeBlock, "- Requirements: foo")]
    );
}

#[test]
fn template_preset_field_skips_tilde_and_longer_backtick_fences_inside_block() {
    let tilde_lines = summarize(concat!(
        "&&& addTemplate --start\n",
        "~~~\n",
        "- Requirements: foo\n",
        "~~~\n",
        "&&& addTemplate --end",
    ));
    assert_eq!(tilde_lines[1], vec![(TokenKind::Marker, "~~~")]);
    assert_eq!(
        tilde_lines[2],
        vec![(TokenKind::CodeBlock, "- Requirements: foo")]
    );
    assert_eq!(tilde_lines[3], vec![(TokenKind::Marker, "~~~")]);

    let nested_lines = summarize(concat!(
        "&&& addTemplate --start\n",
        "````\n",
        "```\n",
        "- Requirements: foo\n",
        "````\n",
        "- Requirements: outside\n",
        "&&& addTemplate --end",
    ));
    assert_eq!(nested_lines[1], vec![(TokenKind::Marker, "````")]);
    assert_eq!(nested_lines[2], vec![(TokenKind::CodeBlock, "```")]);
    assert_eq!(
        nested_lines[3],
        vec![(TokenKind::CodeBlock, "- Requirements: foo")]
    );
    assert_eq!(nested_lines[4], vec![(TokenKind::Marker, "````")]);
    assert_eq!(
        nested_lines[5],
        vec![
            (
                TokenKind::TemplateFieldMarker(TemplateFieldKind::Requirements),
                "- "
            ),
            (
                TokenKind::TemplateField(TemplateFieldKind::Requirements),
                "Requirements"
            ),
            (
                TokenKind::TemplateFieldMarker(TemplateFieldKind::Requirements),
                ":"
            ),
        ]
    );
}

#[test]
fn template_body_lines_keep_markdown_highlight() {
    let summary =
        summarize("&&& addTemplate --start {title: }\n# Add Requirement\n&&& addTemplate --end");
    assert_eq!(
        summary[1],
        vec![
            (TokenKind::HeadingMarker, "# "),
            (TokenKind::Heading, "Add Requirement"),
        ]
    );
    assert_eq!(
        summary[2].first(),
        Some(&(TokenKind::TemplateMarker, "&&&"))
    );
}

#[test]
fn fence_suppresses_template_tokens() {
    assert_eq!(
        kinds("```\n&&& addTemplate --start"),
        vec![(TokenKind::Marker, "```")]
    );
    let summary = summarize("```\n&&& addTemplate --start");
    assert_eq!(
        summary[1],
        vec![(TokenKind::CodeBlock, "&&& addTemplate --start")]
    );
}

#[test]
fn file_mention_tokens_scan_paths() {
    assert_eq!(
        kinds("see @src/app.rs now"),
        vec![(TokenKind::FileMention, "@src/app.rs")]
    );
    assert_eq!(
        kinds("@README.md"),
        vec![(TokenKind::FileMention, "@README.md")]
    );
    assert_eq!(
        kinds("[@src/ui/]"),
        vec![(TokenKind::FileMention, "@src/ui/")],
        "`[` 后是提及边界，`]` 终止路径"
    );
    assert_eq!(kinds("mail a@b.com"), vec![], "非边界 @ 不视为文件提及");
    assert_eq!(kinds("@"), vec![], "空提及不成词");
    assert_eq!(
        kinds("@file, next"),
        vec![(TokenKind::FileMention, "@file")],
        "边界标点终止路径"
    );
    assert_eq!(
        kinds("`@not/mention`"),
        vec![
            (TokenKind::Marker, "`"),
            (TokenKind::InlineCode, "@not/mention"),
            (TokenKind::Marker, "`"),
        ]
    );
}

#[test]
fn refer_tokens_carry_kind_specific_highlights() {
    assert_eq!(
        kinds("see @[refer-file](/tmp/a.md) and @[refer-folder](/tmp/dir)"),
        vec![
            (TokenKind::ReferFile, "@[refer-file](/tmp/a.md)"),
            (TokenKind::ReferFolder, "@[refer-folder](/tmp/dir)"),
        ]
    );
    assert_eq!(
        kinds("@[refer-image](/tmp/a\\(1\\).png)"),
        vec![(TokenKind::ReferImage, "@[refer-image](/tmp/a\\(1\\).png)")],
        "括号转义的路径整段成一个引用 token"
    );
    assert_eq!(
        kinds("@[refer-file](/a_b*c.md) tail"),
        vec![(TokenKind::ReferFile, "@[refer-file](/a_b*c.md)")],
        "引用整段成一个 token，路径里的 * 不参与强调解析"
    );
    assert_eq!(
        kinds("@[refer-file](/a.md) @src/app.rs"),
        vec![
            (TokenKind::ReferFile, "@[refer-file](/a.md)"),
            (TokenKind::FileMention, "@src/app.rs"),
        ],
        "引用与 @ 提及各自独立分类"
    );
    assert!(
        !kinds("@[refer-unknown](/a.md)")
            .iter()
            .any(|(kind, _)| matches!(
                kind,
                TokenKind::ReferFile | TokenKind::ReferFolder | TokenKind::ReferImage
            )),
        "类型非法的标记不按引用着色"
    );
    assert_eq!(kinds("@[refer-file]"), vec![], "缺路径不成标记");
}

#[test]
fn short_ref_tokens_are_one_highlight() {
    assert_eq!(
        kinds("see @ref/agent/lx-agent/ and @ref/src/main.rs"),
        vec![
            (TokenKind::ShortRef, "@ref/agent/lx-agent/"),
            (TokenKind::ShortRef, "@ref/src/main.rs"),
        ]
    );
    // 整段一个 token：路径内的 `*`、`_` 不参与强调解析。
    assert_eq!(
        kinds("@ref/a_b*c.md tail"),
        vec![(TokenKind::ShortRef, "@ref/a_b*c.md")]
    );
    // 句末 `.` 属于句子标点，不进 token。
    assert_eq!(
        kinds("see @ref/a/b.md."),
        vec![(TokenKind::ShortRef, "@ref/a/b.md")]
    );
    // 与既有 `@` 提及、`@[refer-*]` 引用各自独立分类。
    assert_eq!(
        kinds("@ref/a/b @src/app.rs @[refer-file](/x/y.md)"),
        vec![
            (TokenKind::ShortRef, "@ref/a/b"),
            (TokenKind::FileMention, "@src/app.rs"),
            (TokenKind::ReferFile, "@[refer-file](/x/y.md)"),
        ],
        "短引用不复用提及或引用分类"
    );
    assert_eq!(
        kinds("@ref/"),
        vec![(TokenKind::FileMention, "@ref/")],
        "只输入前缀时退回普通 @ 提及，不当作短引用"
    );
    assert_eq!(
        kinds("`@ref/a/b`"),
        vec![
            (TokenKind::Marker, "`"),
            (TokenKind::InlineCode, "@ref/a/b"),
            (TokenKind::Marker, "`"),
        ]
    );
}

#[test]
fn template_and_supple_start_do_not_mis_tokenize_flag_inside_title() {
    let line = "&&& addTemplate {title: --start }";
    let tokens = scan(line).into_iter().next().unwrap_or_default();
    for pair in tokens.windows(2) {
        assert!(
            pair[0].range.end <= pair[1].range.start,
            "token 区间必须严格递增且互不重叠: {tokens:?}"
        );
    }
    assert_eq!(
        kinds(line),
        vec![
            (TokenKind::TemplateMarker, "&&&"),
            (
                TokenKind::TemplateCommand(Some(SlashCommandId::Add)),
                "addTemplate"
            ),
            (TokenKind::TemplateTitle, "{title: --start }"),
        ]
    );

    assert_eq!(
        kinds("&&& addTemplate{title: foo}"),
        vec![
            (TokenKind::TemplateMarker, "&&&"),
            (
                TokenKind::TemplateCommand(Some(SlashCommandId::Add)),
                "addTemplate"
            ),
            (TokenKind::TemplateTitle, "{title: foo}"),
        ]
    );

    let supple = "+++ supplement --start {title: --start }";
    let supple_tokens = scan(supple).into_iter().next().unwrap_or_default();
    for pair in supple_tokens.windows(2) {
        assert!(
            pair[0].range.end <= pair[1].range.start,
            "补充块 token 区间必须严格递增且互不重叠: {supple_tokens:?}"
        );
    }
    assert_eq!(
        kinds(supple),
        vec![
            (TokenKind::SuppleMarker, "+++"),
            (TokenKind::SuppleCommand, "supplement"),
            (TokenKind::SuppleMarker, "--start"),
            (TokenKind::TemplateTitle, "{title: --start }"),
        ]
    );

    assert_eq!(
        TemplateFieldKind::ALL,
        [
            TemplateFieldKind::Reference,
            TemplateFieldKind::Location,
            TemplateFieldKind::Description,
            TemplateFieldKind::Reproduction,
            TemplateFieldKind::Requirements,
            TemplateFieldKind::Expectations,
            TemplateFieldKind::Goal,
            TemplateFieldKind::Notes,
        ]
    );
}

#[test]
fn file_mention_lexical_fallback_supports_drive_lines_brackets_and_scoped_at() {
    assert_eq!(
        kinds("@C:\\Users\\Lenovo\\Desktop\\eol"),
        vec![(TokenKind::FileMention, "@C:\\Users\\Lenovo\\Desktop\\eol")]
    );
    assert_eq!(
        kinds("@src/app/(auth)/login.tsx @pages/[id].tsx @file(1).txt"),
        vec![
            (TokenKind::FileMention, "@src/app/(auth)/login.tsx"),
            (TokenKind::FileMention, "@pages/[id].tsx"),
            (TokenKind::FileMention, "@file(1).txt"),
        ]
    );
    assert_eq!(
        kinds("@src/main.rs:42 @src/main.rs:10-20 @src/main.rs: note"),
        vec![
            (TokenKind::FileMention, "@src/main.rs:42"),
            (TokenKind::FileMention, "@src/main.rs:10-20"),
            (TokenKind::FileMention, "@src/main.rs"),
        ]
    );
    assert_eq!(
        kinds("@node_modules/@types/node/index.d.ts @assets/icon@2x.png"),
        vec![
            (
                TokenKind::FileMention,
                "@node_modules/@types/node/index.d.ts"
            ),
            (TokenKind::FileMention, "@assets/icon@2x.png"),
        ]
    );
    assert_eq!(
        kinds("[@src/main.rs]"),
        vec![(TokenKind::FileMention, "@src/main.rs")],
        "外层方括号不应被吞入提及"
    );
    assert_eq!(
        kinds("@file(1,2).txt"),
        vec![(TokenKind::FileMention, "@file")],
        "括号内含非法逗号标点时不吞入半截未闭合括号"
    );
}
