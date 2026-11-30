//! 章节（目录）识别。
//!
//! 只认“第…章/回/节/卷/部/集/篇”形式的标题和少数固定的特殊标题（序章、楔子、番外等），
//! 但对格式混乱有容忍度：
//! - 标题可以接在上一段句末之后（同一行），也可以后面直接跟正文；
//! - 卷名和章名可以挤在同一行；
//! - “弟”代“第”、“张”代“章”、“白”代“百”这类输入错误，只有章号和前后章衔接上时才接受；
//! - 正文里的“第三回合，……”“翻到第三章……”不会被当成标题；
//! - 可选：段落中间的标题（前面不是句末标点），只在章号与前后章严格衔接时接受。
//!
//! 内置规则之外还可以加自定义正则规则（[`TocRule`]）：匹配到的文字当作章标题或卷标题，
//! 或者标记为“不是标题”，排除内置规则的误判。见 [`detect_with`]。
//!
//! 偏移全部是 UTF-8 字节偏移。

use std::ops::Range;
use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// 第一个标题之前的内容（书名、简介等）。
    Front,
    Volume,
    Chapter,
    /// 序章、楔子、番外、后记等不带章号的标题。
    Special,
    /// 找不到任何标题时按长度切出的片段。
    Part,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocEntry {
    /// 条目起点：独占一行（或在行首）的标题从行首算，接在正文后面的标题从标题本身算。
    pub offset: usize,
    /// 标题文字在原文中的范围；`Front`、`Part` 为空范围。
    pub title_start: usize,
    pub title_end: usize,
    /// 规整后的标题：空白折叠成一个半角空格。
    pub title: String,
    pub kind: EntryKind,
    pub number: Option<u32>,
}

/// 视为空白的字符：半角空格、Tab、全角空格、不间断空格、零宽空格、BOM。
pub(crate) fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\u{3000}' | '\u{00A0}' | '\u{200B}' | '\u{FEFF}')
}

/// 标题前一个字符是这些时，认为上一段已经结束，标题可以接在同一行。
fn ends_sentence(c: char) -> bool {
    matches!(
        c,
        '。' | '！' | '？' | '!' | '?' | '…' | '”' | '」' | '』' | '）' | ')' | '】' | '.' | '"' | '~' | '～' | '—'
    )
}

/// 标题编号与标题文字之间常见的分隔符。
fn is_title_separator(c: char) -> bool {
    is_blank(c) || matches!(c, ':' | '：' | '、' | '.' | '．' | '-' | '—' | '_' | '·')
}

static HEADING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"([第弟])[ \t\u{3000}\u{00A0}]*([0-9０-９]{1,6}|[零〇一二两三四五六七八九十百白千万壹贰叁肆伍陆柒捌玖拾佰仟]{1,12})[ \t\u{3000}\u{00A0}]*([章张回节卷部集篇])",
    )
    .expect("HEADING 正则")
});

static SPECIAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?mR)^[ \t\u{3000}\u{00A0}\u{FEFF}]*(序章|序言|楔子|引子|前言|尾声|终章|后记|完本感言|上架感言|番外[0-9０-９一二三四五六七八九十]*)",
    )
    .expect("SPECIAL 正则")
});

/// 往回找行首、往后找行尾时最多看的字节数，避免超长单行把识别拖成平方复杂度。
const LINE_SCAN_LIMIT: usize = 4096;
/// 标题文字（编号之后）最多这么多字，再长就当正文。
const MAX_TITLE_CHARS: usize = 30;
/// 带逗号的标题超过这么多字就当正文。
const COMMA_TITLE_MAX_CHARS: usize = 15;
/// 标题里单个空白之后的部分最多这么多字（如“风起 (上)”），再长就是同行正文。
const SPACED_TITLE_PART_CHARS: usize = 6;

/// 每条自定义规则最多收这么多个匹配，防止 `.` 这类规则把整本书切成碎片。
const MAX_RULE_MATCHES: usize = 100_000;

/// 章节识别的设置：内置规则开关和自定义规则。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TocConfig {
    /// 使用内置的“第…章/回/节/卷”和序章、番外等识别。
    pub builtin: bool,
    /// 内置识别也接受段落中间的标题（要求章号与前后章严格衔接）。
    pub mid_paragraph: bool,
    pub rules: Vec<TocRule>,
}

impl Default for TocConfig {
    fn default() -> Self {
        TocConfig { builtin: true, mid_paragraph: true, rules: Vec::new() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleKind {
    /// 匹配到的文字是章标题。
    #[default]
    Chapter,
    /// 匹配到的文字是卷标题。
    Volume,
    /// 匹配到的文字不是标题：落在其中的内置识别结果被丢弃。
    Exclude,
}

/// 自定义章节规则。正则按多行模式匹配（`^`、`$` 匹配行首行尾），可以出现在段落中间。
/// 有名为 `title` 的分组时，标题取该分组，否则取整个匹配。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TocRule {
    pub enabled: bool,
    pub kind: RuleKind,
    pub pattern: String,
    pub note: String,
}

impl Default for TocRule {
    fn default() -> Self {
        TocRule { enabled: true, kind: RuleKind::Chapter, pattern: String::new(), note: String::new() }
    }
}

impl TocRule {
    pub fn compile(&self) -> Result<Regex, String> {
        if self.pattern.is_empty() {
            return Err("正则为空".into());
        }
        RegexBuilder::new(&self.pattern).multi_line(true).crlf(true).build().map_err(|e| e.to_string())
    }

    /// 在 `text` 里试用：返回匹配数和前 `limit` 个标题（排除规则返回匹配到的文字）。
    pub fn preview(&self, text: &str, limit: usize) -> Result<(usize, Vec<String>), String> {
        let re = self.compile()?;
        let mut count = 0;
        let mut samples = Vec::new();
        for caps in re.captures_iter(text).take(MAX_RULE_MATCHES) {
            let Some(span) = title_span(text, &caps) else { continue };
            count += 1;
            if samples.len() < limit {
                samples.push(normalize_title(&text[span]));
            }
        }
        Ok((count, samples))
    }
}

/// 匹配里的标题范围：`title` 分组或整个匹配，去掉首尾空白。空的返回 `None`。
fn title_span(text: &str, caps: &regex::Captures) -> Option<Range<usize>> {
    let m = caps.name("title").or_else(|| caps.get(0))?;
    let span = trim_span(text, m.range());
    (!span.is_empty()).then_some(span)
}

/// 去掉范围首尾的空白和换行。
fn trim_span(text: &str, range: Range<usize>) -> Range<usize> {
    let is_space = |c: char| is_blank(c) || c == '\r' || c == '\n';
    let s = &text[range.clone()];
    let lead = s.len() - s.trim_start_matches(is_space).len();
    let trimmed = s.trim_matches(is_space);
    range.start + lead..range.start + lead + trimmed.len()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placement {
    /// 行首（前面只有空白），或紧跟在同一行上一个标题之后。
    LineStart,
    /// 接在上一段句末之后。
    AfterSentence,
    /// 段落中间，前面不是句末标点。
    MidParagraph,
}

#[derive(Debug, Clone)]
struct Candidate {
    entry: TocEntry,
    placement: Placement,
    /// 含“弟/张/白”这类输入错误。
    typo: bool,
}

impl Candidate {
    fn is_strong(&self) -> bool {
        self.placement == Placement::LineStart && !self.typo
    }
}

/// 用默认设置（只有内置规则）识别全文目录。
pub fn detect(text: &str) -> Vec<TocEntry> {
    detect_with(text, &TocConfig::default())
}

/// 识别全文目录。结果按偏移排序；第一个标题前有实际内容时，开头会有一个 `Front` 条目。
///
/// 顺序：内置识别 → 去掉落在排除规则匹配里的结果 → 加入自定义规则的结果（与内置结果重叠时以自定义为准）。
/// 编译失败的自定义规则跳过（界面在保存前会检查）。
pub fn detect_with(text: &str, config: &TocConfig) -> Vec<TocEntry> {
    let mut entries = Vec::new();
    if config.builtin {
        let mut candidates = collect_candidates(text, config.mid_paragraph);
        candidates.sort_by_key(|c| c.entry.title_start);
        entries = filter_by_sequence(candidates);
    }

    let rules: Vec<(RuleKind, Regex)> = config
        .rules
        .iter()
        .filter(|r| r.enabled)
        .filter_map(|r| r.compile().ok().map(|re| (r.kind, re)))
        .collect();

    let mut excluded: Vec<Range<usize>> = Vec::new();
    for (_, re) in rules.iter().filter(|(k, _)| *k == RuleKind::Exclude) {
        excluded.extend(re.find_iter(text).take(MAX_RULE_MATCHES).filter(|m| !m.is_empty()).map(|m| m.range()));
    }
    if !excluded.is_empty() {
        entries.retain(|e| !excluded.iter().any(|r| r.contains(&e.title_start)));
    }

    let mut custom = Vec::new();
    for (kind, re) in rules.iter().filter(|(k, _)| *k != RuleKind::Exclude) {
        for caps in re.captures_iter(text).take(MAX_RULE_MATCHES) {
            let Some(title) = title_span(text, &caps) else { continue };
            // 匹配占满一整行时，整行都是标题行（如“※第三话※”，两边的装饰不留在正文里）；
            // 在段落中间时只把标题文字切出来。目录里显示的总是 title 分组。
            let whole = trim_span(text, caps.get(0).map_or(title.clone(), |m| m.range()));
            let whole_line = line_start(text, whole.start);
            let full_line = text[whole_line..whole.start].chars().all(is_blank)
                && line_after(text, whole.end).chars().all(is_blank);
            let span = if full_line { whole } else { title.clone() };
            if excluded.iter().any(|r| r.contains(&span.start)) {
                continue;
            }
            let span_line = line_start(text, span.start);
            let at_line_start = text[span_line..span.start].chars().all(is_blank);
            let title_text = &text[title];
            custom.push(TocEntry {
                offset: if at_line_start { span_line } else { span.start },
                title_start: span.start,
                title_end: span.end,
                title: normalize_title(title_text),
                kind: if *kind == RuleKind::Volume { EntryKind::Volume } else { EntryKind::Chapter },
                number: HEADING.captures(title_text).and_then(|c| parse_number(&c[2])),
            });
        }
    }
    if !custom.is_empty() {
        // 自定义结果优先：去掉与它们标题范围重叠的内置结果。
        custom.sort_by_key(|e| e.title_start);
        custom.dedup_by_key(|e| e.title_start);
        entries.retain(|e| {
            let i = custom.partition_point(|c| c.title_end <= e.title_start);
            custom.get(i).is_none_or(|c| c.title_start >= e.title_end.max(e.title_start + 1))
        });
        entries.extend(custom);
        entries.sort_by_key(|e| e.title_start);
    }

    if let Some(first) = entries.first()
        && !text[..first.offset].trim_matches(|c: char| is_blank(c) || c == '\r' || c == '\n').is_empty()
    {
        entries.insert(
            0,
            TocEntry {
                offset: 0,
                title_start: 0,
                title_end: 0,
                title: "卷首".into(),
                kind: EntryKind::Front,
                number: None,
            },
        );
    }
    entries
}

fn collect_candidates(text: &str, mid_paragraph: bool) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();

    for caps in HEADING.captures_iter(text) {
        let whole = caps.get(0).expect("整体匹配");
        let start = whole.start();
        let di = &caps[1];
        let numeral = &caps[2];
        let keyword = &caps[3];

        let Some(number) = parse_number(numeral) else { continue };
        let kind = if matches!(keyword, "卷" | "部" | "集" | "篇") { EntryKind::Volume } else { EntryKind::Chapter };
        let typo = di == "弟" || keyword == "张" || numeral.contains('白');

        let line_start = line_start(text, start);
        let prefix = &text[line_start..start];
        let placement = if prefix.chars().all(is_blank) {
            Placement::LineStart
        } else {
            let before = prefix.trim_end_matches(is_blank);
            let after_heading = out.last().is_some_and(|prev| prev.entry.title_end == line_start + before.len());
            match before.chars().next_back() {
                _ if after_heading => Placement::LineStart,
                Some(c) if ends_sentence(c) && kind == EntryKind::Chapter => Placement::AfterSentence,
                Some(_) if mid_paragraph && kind == EntryKind::Chapter && !typo => Placement::MidParagraph,
                _ => continue,
            }
        };

        let Some(title_end) = extract_title(text, whole.end()) else { continue };
        let offset = if placement == Placement::LineStart && prefix.chars().all(is_blank) { line_start } else { start };
        out.push(Candidate {
            entry: TocEntry {
                offset,
                title_start: start,
                title_end,
                title: normalize_title(&text[start..title_end]),
                kind,
                number: Some(number),
            },
            placement,
            typo,
        });
    }

    for caps in SPECIAL.captures_iter(text) {
        let keyword = caps.get(1).expect("关键字");
        let Some(title_end) = extract_title(text, keyword.end()) else { continue };
        // 特殊标题后面必须是分隔符或行尾，避免“序章”开头的正文句子。
        let next = text[keyword.end()..].chars().next();
        if next.is_some_and(|c| !is_title_separator(c) && c != '\r' && c != '\n') {
            continue;
        }
        let whole = caps.get(0).expect("整体匹配");
        out.push(Candidate {
            entry: TocEntry {
                offset: whole.start(),
                title_start: keyword.start(),
                title_end,
                title: normalize_title(&text[keyword.start()..title_end]),
                kind: EntryKind::Special,
                number: None,
            },
            placement: Placement::LineStart,
            typo: false,
        });
    }
    out
}

/// 从编号关键字之后提取标题文字，返回标题结束的字节偏移。
///
/// 标题在这些位置结束：行尾；两个以上空白；空白后面是另一个标题或像正文的内容。
/// 标题本身像正文（含句号、引号、句中感叹号，或过长）时：
/// - 编号和它之间隔着空白，认为是“无标题 + 同行正文”，返回编号结尾；
/// - 否则认为整行就是以“第X章”开头的正文句子，返回 `None`。
fn extract_title(text: &str, from: usize) -> Option<usize> {
    let line = line_after(text, from);
    let sep_len = line.find(|c: char| !is_title_separator(c)).unwrap_or(line.len());
    let separated_by_blank = line[..sep_len].chars().any(is_blank);
    let rest = &line[sep_len..];

    let mut end = rest.trim_end_matches(is_blank).len();
    for (i, c) in rest.char_indices() {
        if !is_blank(c) {
            continue;
        }
        let after = rest[i..].trim_start_matches(is_blank);
        let gap = rest[i..].len() - after.len();
        let wide_gap = gap > c.len_utf8() || c == '\t';
        // 单个空白后面只允许跟很短的补充（“(上)”“二合一”），且不能像句子：
        // 硬截断的行会把正文切成没有句号的短片段，所以不能只靠标点判断。
        let after_trim = after.trim_end_matches(is_blank);
        let continues_title = after_trim.chars().count() <= SPACED_TITLE_PART_CHARS
            && !after_trim.ends_with(['！', '？', '!', '?', '。', '…', '—'])
            && !after_trim.contains(['，', ','])
            && !HEADING.find(after).is_some_and(|m| m.start() == 0)
            && !looks_like_body(after);
        if after.is_empty() || wide_gap || !continues_title {
            end = i;
            break;
        }
    }

    let title = &rest[..end];
    if title.is_empty() {
        return Some(from);
    }
    if looks_like_body(title) || title.chars().count() > MAX_TITLE_CHARS {
        return separated_by_blank.then_some(from);
    }
    Some(from + sep_len + end)
}

/// 像正文而不像标题：括号外含句号、引号、省略号、分号，句中有感叹号或问号
/// （句末的、连续的、后面跟括号注释的都允许，如“杀！！（二合一）”），带逗号且偏长，或者整体过长。
fn looks_like_body(s: &str) -> bool {
    let s = s.trim_end_matches(is_blank);
    let mut depth = 0i32;
    let mut count = 0;
    let mut comma = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        count += 1;
        match c {
            '（' | '(' | '【' | '[' | '《' => depth += 1,
            '）' | ')' | '】' | ']' | '》' => depth -= 1,
            _ if depth > 0 => {}
            '。' | '“' | '”' | '"' | '…' | '；' | ';' | '「' | '」' => return true,
            '！' | '？' | '!' | '?'
                if chars.peek().is_some_and(|&n| !matches!(n, '！' | '？' | '!' | '?' | '（' | '(' | '【' | '[')) =>
            {
                return true;
            }
            '，' | ',' => comma = true,
            _ => {}
        }
    }
    count > MAX_TITLE_CHARS || (comma && count > COMMA_TITLE_MAX_CHARS)
}

fn line_start(text: &str, pos: usize) -> usize {
    let bytes = text.as_bytes();
    let lower = pos.saturating_sub(LINE_SCAN_LIMIT);
    match bytes[lower..pos].iter().rposition(|&b| b == b'\n' || b == b'\r') {
        Some(i) => lower + i + 1,
        // 往回很远都没有换行：当作超长行，以前一个字符为“行首”，这样前缀非空，不会被当成行首标题。
        None if lower > 0 => text[..pos].char_indices().next_back().map_or(0, |(i, _)| i),
        None => 0,
    }
}

/// `from` 到行尾（不含换行）的文字，最多 `LINE_SCAN_LIMIT` 字节。
fn line_after(text: &str, from: usize) -> &str {
    let mut limit = (from + LINE_SCAN_LIMIT).min(text.len());
    while !text.is_char_boundary(limit) {
        limit -= 1;
    }
    let rest = &text[from..limit];
    match rest.find(['\r', '\n']) {
        Some(i) => &rest[..i],
        None => rest,
    }
}

fn normalize_title(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for c in raw.chars() {
        if is_blank(c) {
            pending_space = !out.is_empty();
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(c);
        }
    }
    out
}

/// 用章号衔接关系过滤候选：
/// - 强候选（行首、无错字）只剔除孤立的离群值（前后章号相近而它差得很远，例如第一千章附近冒出“第三回”）；
/// - 弱候选（接在句末、含错字）必须和前一章或后一个强候选的章号衔接上。
fn filter_by_sequence(candidates: Vec<Candidate>) -> Vec<TocEntry> {
    let numbered_strong: Vec<(usize, u32)> = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| c.is_strong() && c.entry.kind == EntryKind::Chapter)
        .filter_map(|(i, c)| c.entry.number.map(|n| (i, n)))
        .collect();

    let mut outlier = vec![false; candidates.len()];
    for w in numbered_strong.windows(3) {
        let [(_, p), (i, n), (_, q)] = [w[0], w[1], w[2]];
        let (p, n, q) = (i64::from(p), i64::from(n), i64::from(q));
        if (q - p).abs() <= 3 && (n - p).abs() > 10 && (q - n).abs() > 10 {
            outlier[i] = true;
        }
    }

    let mut next_strong_number = vec![None; candidates.len()];
    let mut upcoming = None;
    for i in (0..candidates.len()).rev() {
        next_strong_number[i] = upcoming;
        let c = &candidates[i];
        if c.is_strong() && c.entry.kind == EntryKind::Chapter && !outlier[i] {
            upcoming = c.entry.number;
        }
    }

    let mut accepted: Vec<TocEntry> = Vec::with_capacity(candidates.len());
    let mut last_number: Option<u32> = None;
    for (i, c) in candidates.into_iter().enumerate() {
        if outlier[i] {
            continue;
        }
        let keep = if c.is_strong() || c.entry.kind == EntryKind::Special {
            true
        } else if c.entry.kind != EntryKind::Chapter {
            false
        } else {
            let n = c.entry.number.unwrap_or(0);
            // 段落中间的候选最容易是正文里提到的章号，只接受严格的下一章（或后一章的前一章）。
            let slack = if c.placement == Placement::MidParagraph { 1 } else { 2 };
            let fits_prev = last_number.is_some_and(|p| n > p && n <= p + slack);
            let fits_next = next_strong_number[i].is_some_and(|q| n < q && n + slack >= q);
            fits_prev || fits_next
        };
        if !keep {
            continue;
        }
        // 同一位置不重复收录（理论上不会发生，防御性处理）。
        if accepted.last().is_some_and(|prev| prev.title_start == c.entry.title_start) {
            continue;
        }
        if c.entry.kind == EntryKind::Chapter {
            last_number = c.entry.number;
        }
        accepted.push(c.entry);
    }
    accepted
}

/// 解析章号：半角/全角阿拉伯数字，或中文数字（含大写数字、“两”、“〇”、逐位写法和“白”这个错字）。
pub fn parse_number(s: &str) -> Option<u32> {
    if s.chars().all(|c| c.is_ascii_digit() || ('０'..='９').contains(&c)) {
        let ascii: String = s
            .chars()
            .map(|c| if c.is_ascii_digit() { c } else { char::from(b'0' + (c as u32 - '０' as u32) as u8) })
            .collect();
        return ascii.parse().ok();
    }

    let mut total: u64 = 0; // 万以上
    let mut section: u64 = 0; // 万以下已结算部分
    let mut current: u64 = 0; // 当前数字
    let mut last_was_digit = false;
    for c in s.chars() {
        let digit = match c {
            '零' | '〇' => Some(0),
            '一' | '壹' => Some(1),
            '二' | '两' | '贰' => Some(2),
            '三' | '叁' => Some(3),
            '四' | '肆' => Some(4),
            '五' | '伍' => Some(5),
            '六' | '陆' => Some(6),
            '七' | '柒' => Some(7),
            '八' | '捌' => Some(8),
            '九' | '玖' => Some(9),
            _ => None,
        };
        if let Some(d) = digit {
            // “一二三”这种逐位写法。
            current = if last_was_digit { current * 10 + d } else { d };
            last_was_digit = true;
            continue;
        }
        last_was_digit = false;
        let unit = match c {
            '十' | '拾' => 10,
            '百' | '佰' | '白' => 100,
            '千' | '仟' => 1000,
            '万' => {
                total += (section + current).max(1) * 10_000;
                section = 0;
                current = 0;
                continue;
            }
            _ => return None,
        };
        section += current.max(1) * unit;
        current = 0;
    }
    u32::try_from(total + section + current).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(text: &str) -> Vec<String> {
        detect(text).into_iter().map(|e| e.title).collect()
    }

    #[test]
    fn numbers() {
        assert_eq!(parse_number("十二"), Some(12));
        assert_eq!(parse_number("一百零五"), Some(105));
        assert_eq!(parse_number("两千两百零三"), Some(2203));
        assert_eq!(parse_number("二白零一"), Some(201));
        assert_eq!(parse_number("一二三"), Some(123));
        assert_eq!(parse_number("１２３"), Some(123));
        assert_eq!(parse_number("0042"), Some(42));
        assert_eq!(parse_number("一万零一"), Some(10_001));
        assert_eq!(parse_number("壹佰贰拾"), Some(120));
    }

    #[test]
    fn plain_headings_and_front_matter() {
        let text = "《书名》\n作者：某人\n\n第一章 初入江湖\n　　正文。\n\n　　第二章　风起云涌\n正文。\n第3章:标题三\n正文\n";
        assert_eq!(titles(text), ["卷首", "第一章 初入江湖", "第二章 风起云涌", "第3章:标题三"]);
        let toc = detect(text);
        assert_eq!(toc[1].offset, text.find("第一章").unwrap());
        // 有缩进的标题从行首算起。
        assert_eq!(toc[2].offset, text.find("　　第二章").unwrap());
    }

    #[test]
    fn heading_after_sentence_on_same_line() {
        let text = "第一章 开始\n他转身离开。第二章 风起云涌\n正文。\n（本章完）第三章 夜探\n正文。";
        let toc = detect(text);
        assert_eq!(titles(text), ["第一章 开始", "第二章 风起云涌", "第三章 夜探"]);
        assert_eq!(toc[1].offset, text.find("第二章").unwrap());
    }

    #[test]
    fn body_on_same_line_as_heading() {
        let text = "第一章 开始\n正文。\n第二章 风起云涌　　夜色如墨，林凡推开了房门，山风呼啸而过。\n";
        let toc = detect(text);
        assert_eq!(toc[1].title, "第二章 风起云涌");
        assert_eq!(&text[toc[1].title_end..toc[1].title_end + 6], "　　");
    }

    #[test]
    fn volume_and_chapter_on_same_line() {
        let text = "第一卷 激战江湖 第一章 初入江湖\n正文。\n";
        let toc = detect(text);
        assert_eq!(titles(text), ["第一卷 激战江湖", "第一章 初入江湖"]);
        assert_eq!(toc[0].kind, EntryKind::Volume);
        assert_eq!(toc[1].kind, EntryKind::Chapter);
    }

    #[test]
    fn traps_in_body_are_ignored() {
        let text = "第一章 开始\n林凡翻开古卷，第三章的内容让他大吃一惊。\n第三回合，林凡终于抓住了破绽。\n\
                    第二节课是苏瑶讲的符箓课，林凡听得昏昏欲睡。\n他想起师父讲过的第七章心法。第二章 结束\n正文";
        assert_eq!(titles(text), ["第一章 开始", "第二章 结束"]);
    }

    #[test]
    fn outlier_short_line_is_ignored() {
        let mut text = String::new();
        for n in 1..=30 {
            text.push_str(&format!("第{n}章 标题{n}\n正文。\n"));
            if n == 20 {
                text.push_str("第三回\n"); // 短行但章号离群
            }
        }
        let toc = detect(&text);
        assert_eq!(toc.len(), 30);
        assert!(toc.iter().all(|e| e.title != "第三回"));
    }

    #[test]
    fn typo_headings_need_matching_numbers() {
        let text = "第一章 甲\n正文。\n弟二章 乙\n正文。\n第三张 丙\n正文。\n第四章 丁\n正文。\n弟九十章 错\n正文。\n第五章 戊\n";
        assert_eq!(titles(text), ["第一章 甲", "弟二章 乙", "第三张 丙", "第四章 丁", "第五章 戊"]);
    }

    #[test]
    fn specials() {
        let text = "楔子 风起云涌\n正文。\n第一章 开始\n正文。\n番外一 往事\n正文。\n序章是个好词，但这一行是正文。\n后记\n感谢。";
        assert_eq!(titles(text), ["楔子 风起云涌", "第一章 开始", "番外一 往事", "后记"]);
    }

    #[test]
    fn crlf_and_lone_cr() {
        let text = "第一章 甲\r\n正文。\r\n第二章 乙\r正文。\r\n";
        assert_eq!(titles(text), ["第一章 甲", "第二章 乙"]);
    }

    #[test]
    fn hard_wrapped_body_after_title() {
        // 硬截断把同行正文切成了没有句号的短片段。
        let text = "第一章 开始\n正文。\n第二章 大功告成 楚枫脚下一点，整个人如同大\n鹏一般腾空而起。\n\
                    第三章:真相大白 据传银针出世的那一天，玄冥山\n上空异象频生。\n\
                    第4章　夺宝藏经阁　这已经是秦衡第三次来到落霞坊市 \n了。\n\
                    第五章 风起 (上)\n正文。\n第六章　“小心，有埋伏”独孤夜笑道。\n";
        assert_eq!(
            titles(text),
            ["第一章 开始", "第二章 大功告成", "第三章:真相大白", "第4章 夺宝藏经阁", "第五章 风起 (上)", "第六章"]
        );
    }

    fn titles_with(text: &str, config: &TocConfig) -> Vec<String> {
        detect_with(text, config).into_iter().map(|e| e.title).collect()
    }

    #[test]
    fn mid_paragraph_titles_need_exact_sequence() {
        let text = "第一章 甲\n他转身离开 第二章 风起云涌 林凡推开门，走了出去。\n\
                    他想起 第九章 旧事 心中一动。\n他走了第三章夜探\n第四章 丁\n";
        let on = TocConfig::default();
        assert_eq!(titles_with(text, &on), ["第一章 甲", "第二章 风起云涌", "第三章夜探", "第四章 丁"]);
        let toc = detect_with(text, &on);
        assert_eq!(toc[1].offset, text.find("第二章").unwrap());
        let off = TocConfig { mid_paragraph: false, ..Default::default() };
        assert_eq!(titles_with(text, &off), ["第一章 甲", "第四章 丁"]);
    }

    #[test]
    fn custom_rules_add_and_exclude() {
        let text = "第一章 甲\n正文。\n第二回合\n正文。※卷二 风云※ 正文继续，Chapter 3: Night 夜里。\n第四章 丁\n";
        let rule = |kind, pattern: &str| TocRule { kind, pattern: pattern.into(), ..Default::default() };
        let config = TocConfig {
            rules: vec![
                rule(RuleKind::Exclude, "^第二回合$"),
                rule(RuleKind::Volume, r"※(?P<title>卷\S+ \S+)※"),
                rule(RuleKind::Chapter, r"Chapter \d+: \w+"),
            ],
            ..Default::default()
        };
        let toc = detect_with(text, &config);
        let got: Vec<_> = toc.iter().map(|e| (e.title.as_str(), e.kind)).collect();
        assert_eq!(
            got,
            [
                ("第一章 甲", EntryKind::Chapter),
                ("卷二 风云", EntryKind::Volume),
                ("Chapter 3: Night", EntryKind::Chapter),
                ("第四章 丁", EntryKind::Chapter)
            ]
        );
        // 段落中间的自定义标题从标题本身开始。
        assert_eq!(toc[1].offset, text.find("卷二").unwrap());
        // 不加排除规则时，“第二回合”这种短行会被内置规则当成标题。
        assert!(titles(text).contains(&"第二回合".to_string()));
    }

    #[test]
    fn decorated_title_line_belongs_to_the_new_chapter() {
        let text = "第一章 甲\n正文。\n※第二话※\n正文。\n";
        let config = TocConfig { rules: vec![TocRule { pattern: r"^※(?P<title>第.话)※$".into(), ..Default::default() }], ..Default::default() };
        let toc = detect_with(text, &config);
        let e = &toc[1];
        assert_eq!(e.title, "第二话"); // 目录里只显示标题分组
        assert_eq!(e.offset, text.find("※第二话").unwrap()); // 两个 ※ 都归新的一章
        assert_eq!(&text[e.title_start..e.title_end], "※第二话※"); // 整行作为标题行显示
    }

    #[test]
    fn builtin_can_be_turned_off_and_custom_overrides_builtin() {
        let text = "第一章 甲\n正文。\n第二章 乙丙丁\n正文。\n";
        let only_custom = TocConfig {
            builtin: false,
            rules: vec![TocRule { pattern: r"^第.章".into(), ..Default::default() }],
            ..Default::default()
        };
        assert_eq!(titles_with(text, &only_custom), ["第一章", "第二章"]);
        let both = TocConfig { rules: only_custom.rules.clone(), ..Default::default() };
        assert_eq!(titles_with(text, &both), ["第一章", "第二章"]);
    }

    #[test]
    fn rule_preview_and_validation() {
        let rule = TocRule { pattern: r"第(?P<title>\d+)次".into(), ..Default::default() };
        assert_eq!(rule.preview("第1次，第22次，第3次", 2), Ok((3, vec!["1".into(), "22".into()])));
        assert!(TocRule { pattern: "(".into(), ..Default::default() }.compile().is_err());
        assert!(TocRule::default().compile().is_err());
    }
}
