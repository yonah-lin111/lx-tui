//! 参考 `opencode-v2` (`packages/cli-rs/crates/ui/src/fuzzy.rs`) 的零依赖 fuzzysort 路径模糊匹配器。
//!
//! 核心特性：
//! - 32 位字符位掩码 O(1) 快速剪枝，支持 20,000+ 文件列表毫秒级过滤；
//! - 识别 `/`、`_`、`-`、`.`、非字母数字分隔符与驼峰大写词边界，沿词首回溯寻找紧凑匹配；
//! - 连续子串、词首子串、开头前缀与文件名命中加权，兼顾跨目录段缩写与文件名直达；
//! - 复用工作缓冲区减少堆分配，全程无 `unwrap()` / `expect()`。

/// 词首回溯搜索上限，与 `opencode-v2` / `fuzzysort` 保持一致。
const MAX_BACKTRACKS: usize = 200;

/// 单次 `single` 匹配过程的工作下标缓冲。
#[derive(Default)]
struct MatchBuffers {
    simple: Vec<usize>,
    strict: Vec<usize>,
    best: Vec<usize>,
}

/// 跨候选复用的匹配工作缓冲区，避免过滤循环反复堆分配。
#[derive(Default)]
struct MatchScratch {
    target_lower: Vec<u16>,
    beginnings: Vec<usize>,
    next: Vec<usize>,
    matched: MatchBuffers,
}

/// 预处理后的查询串（小写 UTF-16 码元与 32 位字符位掩码）。
struct PreparedQuery {
    lower: Vec<u16>,
    bitflags: u32,
}

/// 计算单条候选与查询词的归一化匹配分值（`(0.0, 1.0]`，未命中返回 `None`）。
///
/// 供 `/cd` 历史过滤等小列表直接调用。
pub fn fuzzy_score(query: &str, target: &str) -> Option<f64> {
    let query = query.trim();
    if query.is_empty() || target.is_empty() {
        return None;
    }
    let prepared_q = prepare_query(query);
    let mut scratch = MatchScratch::default();
    score_single(&prepared_q, target, &mut scratch)
}

/// 对一组候选路径做全路径 fuzzysort 过滤与排序，返回按分值降序（同分按原始路径升序）的下标列表。
///
/// 目录条目在匹配时通过复用缓冲区追加尾 `/`（如 `"src/ui/"`），不修改底层 `path`；
/// 路径前缀命中给予 `2.0x` 加成；查询不含 `/` 时文件名精确/前缀命中分别给予 `1.5x` / `1.25x` 加成。
pub fn rank_paths<T>(
    entries: &[T],
    query: &str,
    limit: usize,
    path_of: impl Fn(&T) -> &str,
    is_dir_of: impl Fn(&T) -> bool,
) -> Vec<usize> {
    let query = query.trim();
    if query.is_empty() || limit == 0 {
        return Vec::new();
    }
    let prepared_q = prepare_query(query);
    let query_has_slash = query.contains('/');
    let mut scratch = MatchScratch::default();
    let mut scored: Vec<(f64, usize)> = Vec::new();
    let mut dir_buf = String::new();

    for (idx, entry) in entries.iter().enumerate() {
        let raw_path = path_of(entry);
        let candidate = if is_dir_of(entry) && !raw_path.ends_with('/') {
            dir_buf.clear();
            dir_buf.push_str(raw_path);
            dir_buf.push('/');
            dir_buf.as_str()
        } else {
            raw_path
        };
        let Some(base_score) = score_single(&prepared_q, candidate, &mut scratch) else {
            continue;
        };
        // 对齐 opencode-v2 `autocomplete::rank`：路径开头前缀命中 2.0x；
        // 无 `/` 查询时直接从 `target_lower` 切片提取文件名（剥离尾 `/`），零分配完成精确/前缀加权。
        let starts_bonus = if scratch.target_lower.starts_with(&prepared_q.lower) {
            2.0
        } else {
            1.0
        };
        let name_bonus = if !query_has_slash {
            let file_name = utf16_file_name(&scratch.target_lower);
            if file_name == prepared_q.lower.as_slice() {
                1.5
            } else if file_name.starts_with(&prepared_q.lower) {
                1.25
            } else {
                1.0
            }
        } else {
            1.0
        };
        let total = base_score * starts_bonus * name_bonus;
        if total > 0.0 && total.is_finite() {
            scored.push((total, idx));
        }
    }

    let cmp = |a: &(f64, usize), b: &(f64, usize)| {
        b.0.total_cmp(&a.0)
            .then_with(|| path_of(&entries[a.1]).cmp(path_of(&entries[b.1])))
            .then_with(|| a.1.cmp(&b.1))
    };
    if scored.len() > limit
        && let Some(nth) = limit.checked_sub(1)
    {
        // 大仓库仅用 O(M) 划分选出前 limit 项，再对截取后的前 limit 项做 O(K log K) 精排。
        scored.select_nth_unstable_by(nth, cmp);
        scored.truncate(limit);
    }
    scored.sort_by(cmp);
    scored.into_iter().map(|(_, idx)| idx).collect()
}

/// 从小写 UTF-16 路径码元切片中提取最后一段文件/目录名（剥离所有尾部 `'/'`）。
fn utf16_file_name(target_lower: &[u16]) -> &[u16] {
    const SLASH_U16: u16 = b'/' as u16;
    let mut end = target_lower.len();
    while end > 0 && target_lower[end - 1] == SLASH_U16 {
        end -= 1;
    }
    let trimmed = &target_lower[..end];
    match trimmed.iter().rposition(|&code| code == SLASH_U16) {
        Some(pos) => &trimmed[pos + 1..],
        None => trimmed,
    }
}

/// 预处理查询词为小写 UTF-16 码元与位掩码。
fn prepare_query(query: &str) -> PreparedQuery {
    let mut lower = Vec::with_capacity(query.len());
    let bitflags = lower_info_into(query, &mut lower);
    PreparedQuery { lower, bitflags }
}

/// 将字符串转小写 UTF-16 写入 `out`，同时返回 32 位字符位掩码（中文/非 ASCII 归入 bit 31）。
fn lower_info_into(text: &str, out: &mut Vec<u16>) -> u32 {
    out.clear();
    let mut bitflags = 0u32;
    let mut utf16_buf = [0u16; 2];

    for ch in text.chars() {
        if ch.is_ascii() {
            let code = ch.to_ascii_lowercase() as u16;
            out.push(code);
            bitflags |= code_bitflag(code);
        } else {
            for lc in ch.to_lowercase() {
                for &mut code in lc.encode_utf16(&mut utf16_buf) {
                    out.push(code);
                    bitflags |= code_bitflag(code);
                }
            }
        }
    }
    bitflags
}

/// 单个小写 UTF-16 码元对应的位掩码位（空格不置位，与 `opencode-v2` 保持一致）。
fn code_bitflag(code: u16) -> u32 {
    if code == 32 {
        return 0;
    }
    let bit = match code {
        97..=122 => code - 97,
        48..=57 => 26,
        0..=127 => 30,
        _ => 31,
    };
    1u32 << bit
}

/// 构造目标串的词边界跳跃表 `next`：`next[i]` 为严格大于 `i` 的下一个词首位置（无则为 `target_len`）。
///
/// 词边界规则对齐 `opencode-v2`：驼峰大写起点、紧跟 `/` `_` `-` `.` 等非字母数字分隔符后的首字母，
/// 以及非字母数字字符本身（含分隔符与中文字符）均视为词首；索引与 `lower_info_into` 产物严格等长。
fn fill_next_beginnings(
    target: &str,
    target_len: usize,
    beginnings: &mut Vec<usize>,
    next: &mut Vec<usize>,
) {
    beginnings.clear();
    let mut utf16_idx = 0usize;
    let mut was_upper = false;
    let mut was_alnum = false;
    let mut utf16_buf = [0u16; 2];

    for ch in target.chars() {
        let upper = ch.is_ascii_uppercase();
        let alnum = ch.is_ascii_alphanumeric();
        if (upper && !was_upper) || !was_alnum || !alnum {
            beginnings.push(utf16_idx);
        }
        was_upper = upper;
        was_alnum = alnum;
        if ch.is_ascii() {
            utf16_idx += 1;
        } else {
            for lc in ch.to_lowercase() {
                utf16_idx += lc.encode_utf16(&mut utf16_buf).len();
            }
        }
    }

    next.clear();
    next.resize(target_len, target_len);
    let mut next_b_idx = 0usize;
    for (i, slot) in next.iter_mut().enumerate() {
        while beginnings.get(next_b_idx).is_some_and(|&b| b <= i) {
            next_b_idx += 1;
        }
        *slot = beginnings.get(next_b_idx).copied().unwrap_or(target_len);
    }
}

/// 在 `haystack[from..]` 中查找连续子切片 `needle` 的首次起始下标。
fn find_subslice(haystack: &[u16], needle: &[u16], from: usize) -> Option<usize> {
    if needle.is_empty() {
        return Some(from.min(haystack.len()));
    }
    if needle.len() > haystack.len() {
        return None;
    }
    let last_start = haystack.len() - needle.len();
    if from > last_start {
        return None;
    }
    (from..=last_start).find(|&i| haystack[i..i + needle.len()] == *needle)
}

/// 单候选匹配与归一化打分：先做位掩码 O(1) 剪枝，再构造词边界表并执行 `single`。
fn score_single(query: &PreparedQuery, target: &str, scratch: &mut MatchScratch) -> Option<f64> {
    if query.lower.is_empty() || target.is_empty() {
        return None;
    }
    let target_bitflags = lower_info_into(target, &mut scratch.target_lower);
    if query.bitflags & target_bitflags != query.bitflags {
        return None;
    }
    if scratch.target_lower.len() < query.lower.len() {
        return None;
    }
    fill_next_beginnings(
        target,
        scratch.target_lower.len(),
        &mut scratch.beginnings,
        &mut scratch.next,
    );
    let raw = single(
        &query.lower,
        &scratch.target_lower,
        &scratch.next,
        &mut scratch.matched,
    )?;
    let score = normalize(raw);
    (score > 0.0 && score.is_finite()).then_some(score)
}

/// `fuzzysort` 核心单串匹配：先验证 `simple` 子序列可达，再沿词首回溯找 `strict` 匹配，
/// 并结合连续子串与词首连续子串加权计算原始分值（`<= 0.0`，越大越优）。
fn single(
    search: &[u16],
    codes: &[u16],
    next: &[usize],
    matched: &mut MatchBuffers,
) -> Option<f64> {
    let search_len = search.len();
    let target_len = codes.len();
    if search_len == 0 || target_len == 0 || next.len() != target_len {
        return None;
    }

    let MatchBuffers {
        simple,
        strict,
        best,
    } = matched;
    simple.clear();
    strict.clear();

    // 1. 线性子序列可达性扫描
    let (mut search_i, mut target_i) = (0usize, 0usize);
    loop {
        if search[search_i] == codes[target_i] {
            simple.push(target_i);
            search_i += 1;
            if search_i == search_len {
                break;
            }
        }
        target_i += 1;
        if target_i >= target_len {
            return None;
        }
    }

    // 2. 沿词边界跳跃表回溯查找更紧凑的词首对齐匹配（上限 200 次回溯）
    let mut success = false;
    search_i = 0;
    target_i = if simple[0] == 0 {
        0
    } else {
        next[simple[0] - 1]
    };
    let mut backtracks = 0usize;
    if target_i != target_len {
        loop {
            if target_i >= target_len {
                if search_i == 0 {
                    break;
                }
                backtracks += 1;
                if backtracks > MAX_BACKTRACKS {
                    break;
                }
                search_i -= 1;
                let Some(last) = strict.pop() else {
                    break;
                };
                target_i = next[last];
            } else if search[search_i] == codes[target_i] {
                strict.push(target_i);
                search_i += 1;
                if search_i == search_len {
                    success = true;
                    break;
                }
                target_i += 1;
            } else {
                target_i = next[target_i];
            }
        }
    }

    // 3. 连续子串与词首连续子串检测
    let mut substring = if search_len <= 1 {
        None
    } else {
        find_subslice(codes, search, simple[0])
    };
    let mut substring_beginning = substring.is_some_and(|i| i == 0 || next[i - 1] == i);
    if let Some(found) = substring.filter(|_| !substring_beginning) {
        let mut i = 0usize;
        while i < next.len() {
            if i > found
                && i.checked_add(search_len).and_then(|end| codes.get(i..end)) == Some(search)
            {
                substring = Some(i);
                substring_beginning = true;
                break;
            }
            i = next[i];
        }
    }
    let is_substring = substring.is_some();

    // 4. 选定最佳匹配位置序列
    match (success, substring) {
        (false, Some(start)) => {
            best.clear();
            best.extend(start..start + search_len);
        }
        (false, None) => std::mem::swap(best, simple),
        (true, Some(start)) if substring_beginning => {
            best.clear();
            best.extend(start..start + search_len);
        }
        (true, _) => std::mem::swap(best, strict),
    }

    Some(score_matches(
        best.as_slice(),
        next,
        target_len,
        search_len,
        success,
        is_substring,
        substring_beginning,
    ))
}

/// 按 `fuzzysort` 原始公式计算位置序列分值（分组惩罚、跨度惩罚、首字符偏移、长度差与子串加成）。
fn score_matches(
    matches: &[usize],
    next: &[usize],
    target_len: usize,
    search_len: usize,
    success: bool,
    is_substring: bool,
    substring_beginning: bool,
) -> f64 {
    let mut score = 0.0;
    let mut groups = 0.0;
    for i in 1..search_len {
        if matches[i] != matches[i - 1] + 1 {
            score -= matches[i] as f64;
            groups += 1.0;
        }
    }
    let unmatched = matches[search_len - 1] as f64 - matches[0] as f64 - (search_len as f64 - 1.0);
    score -= (12.0 + unmatched) * groups;
    if matches[0] != 0 {
        let first = matches[0] as f64;
        score -= first * first * 0.2;
    }
    if !success {
        score *= 1000.0;
    } else {
        let mut unique = 1usize;
        let mut i = next[0];
        while i < target_len {
            unique += 1;
            i = next[i];
        }
        if unique > 24 {
            score *= (unique - 24) as f64 * 10.0;
        }
    }
    let longer = (target_len as f64 - search_len as f64) / 2.0;
    score -= longer;
    let search_len_f = search_len as f64;
    let bonus = 1.0 + search_len_f * search_len_f;
    if is_substring {
        score /= bonus;
    }
    if substring_beginning {
        score /= bonus;
    }
    score - longer
}

/// 将 `fuzzysort` 原始非正分值映射到 `(0.0, 1.0]`。
fn normalize(score: f64) -> f64 {
    if !score.is_finite() {
        return 0.0;
    }
    if score > 1.0 {
        return score;
    }
    std::f64::consts::E.powf(((-score + 1.0).powf(0.04307) - 1.0) * -2.0)
}

#[cfg(test)]
mod tests;
