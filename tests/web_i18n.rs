//! Web 控制台全量 i18n 字典覆盖与无重复键契约测试。

use std::collections::HashSet;
use std::path::PathBuf;
use std::process::Command;

fn assets_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets")
}

#[test]
fn i18n_dict_has_no_duplicate_keys_and_covers_all_js_translation_literals() {
    let probe = Command::new("node").arg("--version").output();
    if probe.is_err() {
        return;
    }
    let dir = assets_dir();
    let script = r#"
const fs = require('fs');
const path = require('path');
const vm = require('vm');
const dir = process.argv[1];
const dictSrc = fs.readFileSync(path.join(dir, 'i18n_dict.js'), 'utf8');
const seen = new Set();
const dups = [];
for (const line of dictSrc.split('\n')) {
  const m = line.match(/^\s*('(?:\\.|[^'\\])*'|"(?:\\.|[^"\\])*")\s*:/);
  if (!m) continue;
  const key = vm.runInNewContext(m[1]);
  if (seen.has(key)) dups.push(key);
  seen.add(key);
}
if (dups.length > 0) {
  console.error('Duplicate I18N_ZH keys:', dups);
  process.exit(1);
}
const ctx = {};
vm.runInNewContext(dictSrc + '\nthis.__D = I18N_ZH;', ctx);
const dict = ctx.__D;
for (const [k, v] of Object.entries(dict)) {
  if (typeof v !== 'string' || v.trim().length === 0) {
    console.error('Empty I18N_ZH value for key:', k);
    process.exit(1);
  }
}
const files = fs.readdirSync(dir)
  .filter((f) => f.endsWith('.js') && f !== 'i18n_dict.js' && f !== 'i18n.js');
const re = /\b(?:t|tf|webTranslate|webTranslateFormat)\(\s*('(?:\\.|[^'\\])*'|"(?:\\.|[^"\\])*")/g;
const missing = [];
for (const f of files) {
  const src = fs.readFileSync(path.join(dir, f), 'utf8');
  let m;
  while ((m = re.exec(src))) {
    const key = vm.runInNewContext(m[1]);
    if (!Object.prototype.hasOwnProperty.call(dict, key)) {
      missing.push(f + ': ' + key);
    }
  }
}
if (missing.length > 0) {
  console.error('Missing I18N_ZH keys:\n' + missing.join('\n'));
  process.exit(1);
}
"#;
    let output = Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&dir)
        .output()
        .expect("run node i18n coverage check");
    assert!(
        output.status.success(),
        "i18n check failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn i18n_dict_has_substantial_zh_coverage_and_no_forbidden_patterns() {
    let dict = std::fs::read_to_string(assets_dir().join("i18n_dict.js"))
        .expect("read assets/i18n_dict.js");
    assert!(!dict.contains(".innerHTML"));
    assert!(!dict.contains("http://") && !dict.contains("https://"));
    let keys: HashSet<&str> = dict
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            let rest = trimmed.strip_prefix('\'')?;
            let (k, _) = rest.split_once("':")?;
            Some(k)
        })
        .collect();
    assert!(
        keys.len() >= 800,
        "expected >= 800 i18n entries, found {}",
        keys.len()
    );
}
