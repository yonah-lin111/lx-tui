//! Web 控制台多语言静态 DOM 标注与简体中文字典覆盖校验。

use std::collections::HashSet;

use super::read;

fn decode_entities(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

fn tag_attr(tag: &str, name: &str) -> Option<String> {
    let start = tag.find(&format!("{name}=\""))? + name.len() + 2;
    Some(decode_entities(
        &tag[start..start + tag[start..].find('"')?],
    ))
}

#[test]
fn web_html_i18n_annotations_have_zh_translations() {
    let (html, dict_js, i18n_js) = (read("web.html"), read("i18n_dict.js"), read("i18n.js"));
    for (name, body) in [("i18n_dict.js", &dict_js), ("i18n.js", &i18n_js)] {
        assert!(
            !body.contains(".innerHTML") && !body.contains("http://") && !body.contains("https://"),
            "{name}"
        );
    }
    assert!(read("theme.css").contains(".web-lang-select .select-button"));
    let (mut required, mut rest) = (Vec::new(), html.as_str());
    while let Some(lt) = rest.find('<') {
        let Some(gt) = rest[lt..].find('>') else {
            break;
        };
        let tag = &rest[lt..lt + gt + 1];
        rest = &rest[lt + gt + 1..];
        if tag.starts_with("</") || tag.starts_with("<!") {
            continue;
        }
        if tag.contains("data-i18n ") || tag.contains("data-i18n>") || tag.contains("data-i18n=\"")
        {
            let name = tag[1..]
                .split(|c: char| c.is_whitespace() || c == '>')
                .next()
                .unwrap_or("");
            let end = rest.find(&format!("</{name}>")).expect("closing tag");
            assert!(
                !rest[..end].contains('<'),
                "data-i18n wraps child tag: {tag}"
            );
            required
                .push(tag_attr(tag, "data-i18n").unwrap_or_else(|| decode_entities(&rest[..end])));
        }
        if tag.contains("data-i18n-legend") {
            let s = rest.find("<legend>").expect("legend") + 8;
            required.push(decode_entities(
                &rest[s..s + rest[s..].find("</legend>").expect("</legend>")],
            ));
        }
        for (ia, ta) in [
            ("data-i18n-placeholder", "placeholder"),
            ("data-i18n-aria", "aria-label"),
            ("data-i18n-title", "title"),
        ] {
            if tag.contains(ia) {
                required.push(tag_attr(tag, ia).or_else(|| tag_attr(tag, ta)).expect(ta));
            }
        }
    }
    assert!(required.len() >= 250, "only {} i18n keys", required.len());
    let shell_keys = "Language|Theme|Theme: Default|Theme: Glass|lx-tui · Settings|lx-tui · Usage|lx-tui · Todo|Loading overview…|Loading settings…|Loading usage…|Loading todos…|Failed to save theme: {msg}|Failed to save language: {msg}|Failed to initialise {view}: {msg}";
    required.extend(shell_keys.split('|').map(str::to_string));
    let zh_keys: HashSet<String> = dict_js
        .lines()
        .filter_map(|line| {
            let t = line.trim();
            let q = t.chars().next().filter(|c| *c == '\'' || *c == '"')?;
            let (k, v) = t[1..].split_once(&format!("{q}:"))?;
            (v.trim().trim_end_matches(',').len() > 2 && !k.contains('\\')).then(|| k.to_string())
        })
        .collect();
    for key in required {
        assert!(
            zh_keys.contains(&key),
            "I18N_ZH missing non-empty translation for `{key}`"
        );
    }
}
