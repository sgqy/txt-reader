//! 把一段原文排成文本框里显示的文字。
//!
//! 两种模式：
//! - 原样：只统一换行符（CRLF、CR → LF）并去掉 NUL；
//! - 整理排版：标题单独成行；合并被按固定字数硬截断的行；统一段首缩进；
//!   去掉多余空行、行首行尾空白和零宽字符；分割线不缩进。
//!
//! 同时记录“显示位置 ↔ 原文字节偏移”的锚点，用来保存和恢复阅读位置。
//! 显示位置以 UTF-16 码元计（Windows 文本框的位置单位，换行算 1）。

use std::borrow::Cow;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::replace::Replacer;
use crate::toc::is_blank;

/// 章末标记：在一章最后一段之后提醒“这一章完了”。只用于显示。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ChapterEnd {
    /// 空一行后画一条居中的浅色细线（由框线字符组成）。
    #[default]
    #[serde(rename = "line")]
    Line,
    /// 空三行。
    #[serde(rename = "blank")]
    BlankLines,
    #[serde(rename = "none")]
    Off,
}

/// 细线的文字：框线字符在常见中文字体里首尾相接，看起来是一条连续的细线。
pub const CHAPTER_END_LINE: &str = "────────────────";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderOptions {
    /// 整理排版；关闭时原样显示。
    pub reflow: bool,
    /// 整理排版时段首加两个全角空格。
    pub indent: bool,
    /// 整理排版时段与段之间空一行。
    pub blank_line: bool,
}

impl Default for RenderOptions {
    fn default() -> Self {
        RenderOptions { reflow: true, indent: true, blank_line: false }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Anchor {
    disp: usize,
    src: usize,
}

#[derive(Debug, Clone)]
pub struct Rendered {
    pub text: String,
    /// 显示文字的长度（UTF-16 码元）。
    pub units: usize,
    /// 识别出的硬截断宽度（字数），未识别为 `None`。
    pub wrap_width: Option<usize>,
    /// 标题在显示文字中的范围（UTF-16 码元），供界面加粗。只有整理排版时才有。
    pub headings: Vec<Range<usize>>,
    /// 章末细线的范围（UTF-16 码元），供界面设成浅色、居中。
    pub end_marker: Option<Range<usize>>,
    anchors: Vec<Anchor>,
}

impl Rendered {
    /// 在末尾加章末标记。标记在最后一个锚点之后，不影响位置映射。
    pub fn add_chapter_end(&mut self, kind: ChapterEnd) {
        match kind {
            ChapterEnd::Off => {}
            ChapterEnd::BlankLines => self.append("\n\n\n"),
            ChapterEnd::Line => {
                self.append("\n\n");
                let start = self.units;
                self.append(CHAPTER_END_LINE);
                self.end_marker = Some(start..self.units);
            }
        }
    }

    fn append(&mut self, s: &str) {
        self.text.push_str(s);
        self.units += s.encode_utf16().count();
    }

    /// 显示位置 → 原文字节偏移（锚点之间按比例插值，结果不一定在字符边界上）。
    pub fn to_src(&self, disp: usize) -> usize {
        let i = self.anchors.partition_point(|a| a.disp <= disp).saturating_sub(1);
        let a = self.anchors[i];
        match self.anchors.get(i + 1) {
            Some(b) if b.disp > a.disp && disp >= a.disp => {
                let d = (disp - a.disp).min(b.disp - a.disp);
                a.src + d * (b.src - a.src) / (b.disp - a.disp)
            }
            _ => a.src,
        }
    }

    /// 在显示文字里找离 `around`（UTF-16 位置）最近的 `needle`，返回它的 UTF-16 范围。
    /// 用于跳到搜索结果：排版选项变过时，按原文偏移估出的位置会有偏差，这里校正到真正的匹配处。
    pub fn find_near(&self, needle: &str, around: usize) -> Option<Range<usize>> {
        if needle.is_empty() {
            return None;
        }
        let len = needle.encode_utf16().count();
        let (mut byte, mut units) = (0usize, 0usize);
        let mut best: Option<usize> = None;
        for (start, _) in self.text.match_indices(needle) {
            units += self.text[byte..start].encode_utf16().count();
            byte = start;
            if best.is_none_or(|b| units.abs_diff(around) < b.abs_diff(around)) {
                best = Some(units);
            } else if units > around {
                break;
            }
        }
        best.map(|start| start..start + len)
    }

    /// 从显示位置 `disp` 起找第一行正文，取最多 `max_chars` 个字（去掉行首空白），用作书签摘录。
    /// 跳过空行和标题行（标题已经单独记下）；之后没有正文时退回第一行非空文字。
    pub fn excerpt(&self, disp: usize, max_chars: usize) -> String {
        let (mut byte, mut units) = (self.text.len(), 0);
        let mut counted = 0;
        for (i, c) in self.text.char_indices() {
            if counted >= disp {
                byte = i;
                units = counted;
                break;
            }
            counted += c.len_utf16();
        }
        let mut fallback = None;
        for line in self.text[byte..].split('\n') {
            let line_units = units;
            units += line.encode_utf16().count() + 1;
            if line.chars().all(is_blank) {
                continue;
            }
            let text = line.trim_start_matches(is_blank);
            if self.headings.iter().any(|h| h.contains(&line_units)) {
                fallback.get_or_insert(text);
                continue;
            }
            return text.chars().take(max_chars).collect();
        }
        fallback.unwrap_or("").chars().take(max_chars).collect()
    }

    /// 原文字节偏移 → 显示位置。
    pub fn to_disp(&self, src: usize) -> usize {
        let i = self.anchors.partition_point(|a| a.src <= src).saturating_sub(1);
        let a = self.anchors[i];
        match self.anchors.get(i + 1) {
            Some(b) if b.src > a.src && src >= a.src => {
                let d = (src - a.src).min(b.src - a.src);
                a.disp + d * (b.disp - a.disp) / (b.src - a.src)
            }
            _ => a.disp,
        }
    }
}

/// 排版 `text[range]`。`headings` 是段内标题的绝对范围（按偏移排序）。
/// `replacer` 是替换规则，作用在每个显示段落上（原样模式下作用在每行上）。
pub fn render(
    text: &str,
    range: Range<usize>,
    headings: &[Range<usize>],
    opts: RenderOptions,
    replacer: &Replacer,
) -> Rendered {
    let mut out = Output::new(range.start);
    let wrap_width = if opts.reflow {
        reflow(text, range.clone(), headings, opts, replacer, &mut out)
    } else {
        raw(text, range.clone(), replacer, &mut out);
        None
    };
    // 去掉末尾空行，以及指向被去掉部分的锚点。
    while out.text.ends_with('\n') {
        out.text.pop();
        out.units -= 1;
    }
    while out.anchors.len() > 1 && out.anchors.last().is_some_and(|a| a.disp > out.units) {
        out.anchors.pop();
    }
    out.anchor(range.end);
    Rendered { text: out.text, units: out.units, wrap_width, headings: out.headings, end_marker: None, anchors: out.anchors }
}

struct Output {
    text: String,
    units: usize,
    anchors: Vec<Anchor>,
    headings: Vec<Range<usize>>,
}

impl Output {
    fn new(src: usize) -> Self {
        Output { text: String::new(), units: 0, anchors: vec![Anchor { disp: 0, src }], headings: Vec::new() }
    }

    fn anchor(&mut self, src: usize) {
        let last = *self.anchors.last().expect("至少有一个锚点");
        if src < last.src || self.units < last.disp {
            return;
        }
        if self.units == last.disp {
            self.anchors.pop();
        }
        self.anchors.push(Anchor { disp: self.units, src });
    }

    fn push(&mut self, c: char) {
        self.text.push(c);
        self.units += c.len_utf16();
    }

    /// 追加文字，去掉 NUL（界面层把文字转成 C 字符串，NUL 会截断）。
    fn push_str(&mut self, s: &str) {
        for c in s.chars().filter(|&c| c != '\0') {
            self.push(c);
        }
    }
}

/// 按行切分并带上每行的绝对起点；`\r\n`、`\r`、`\n` 都算换行。
fn lines(text: &str, range: Range<usize>) -> impl Iterator<Item = (usize, &str)> {
    let base = range.start;
    let slice = &text[range];
    let bytes = slice.as_bytes();
    let mut pos = 0;
    std::iter::from_fn(move || {
        if pos >= bytes.len() {
            return None;
        }
        let start = pos;
        let end = bytes[start..].iter().position(|&b| b == b'\n' || b == b'\r').map_or(bytes.len(), |i| start + i);
        pos = end;
        if pos < bytes.len() {
            pos += if bytes[pos] == b'\r' && bytes.get(pos + 1) == Some(&b'\n') { 2 } else { 1 };
        }
        Some((base + start, &slice[start..end]))
    })
}

fn raw(text: &str, range: Range<usize>, replacer: &Replacer, out: &mut Output) {
    for (src, line) in lines(text, range) {
        let line = replacer.apply(line);
        // 被规则替换成空白的行整行不显示（原本就是空行的保留）。
        if matches!(line, Cow::Owned(_)) && line.chars().all(is_blank) {
            continue;
        }
        out.anchor(src);
        out.push_str(&line);
        out.push('\n');
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PieceKind {
    Heading,
    Text,
}

#[derive(Debug, Clone, Copy)]
struct Piece<'a> {
    src: usize,
    text: &'a str,
    kind: PieceKind,
}

enum Para<'a> {
    Heading(Piece<'a>),
    Separator(Piece<'a>),
    Text(Vec<Piece<'a>>),
}

/// 清理并（按需）替换后待输出的段落。
struct OutPara {
    heading: bool,
    indent: bool,
    /// 各片段：原文起点和清理后的文字。替换规则改动了段落时合并成一个片段。
    parts: Vec<(usize, String)>,
}

impl OutPara {
    fn from_para(para: &Para, indent: bool) -> OutPara {
        /// 去掉片段首尾空白，返回去掉行首空白后的原文起点和文字。
        fn trim<'a>(p: &Piece<'a>) -> (usize, &'a str) {
            let lead = p.text.trim_start_matches(is_blank);
            (p.src + (p.text.len() - lead.len()), lead.trim_end_matches(is_blank))
        }
        match para {
            Para::Heading(p) | Para::Separator(p) => {
                let (src, t) = trim(p);
                OutPara { heading: matches!(para, Para::Heading(_)), indent: false, parts: vec![(src, collapse_blanks(t))] }
            }
            Para::Text(pieces) => OutPara {
                heading: false,
                indent,
                parts: pieces.iter().map(trim).map(|(src, t)| (src, strip_invisible(t))).collect(),
            },
        }
    }

    /// 应用替换规则。改动了就合并成一个片段（段内锚点失效，只留段首）。
    fn replace(&mut self, replacer: &Replacer) {
        if replacer.is_empty() {
            return;
        }
        let joined: String = self.parts.iter().map(|(_, t)| t.as_str()).collect();
        if let Cow::Owned(replaced) = replacer.apply(&joined) {
            let src = self.parts.first().map_or(0, |(s, _)| *s);
            let cleaned = strip_invisible(replaced.trim_matches(is_blank));
            self.parts = vec![(src, if self.heading { collapse_blanks(&cleaned) } else { cleaned })];
        }
    }

    fn is_empty(&self) -> bool {
        self.parts.iter().all(|(_, t)| t.is_empty())
    }
}

fn reflow(
    text: &str,
    range: Range<usize>,
    headings: &[Range<usize>],
    opts: RenderOptions,
    replacer: &Replacer,
    out: &mut Output,
) -> Option<usize> {
    let pieces = split_pieces(text, range, headings);
    let wrap = detect_wrap_width(&pieces);
    let paras = assemble(&pieces, wrap);

    let mut first = true;
    let mut prev_heading = false;
    for para in &paras {
        let mut p = OutPara::from_para(para, opts.indent);
        p.replace(replacer);
        // 被替换规则删空的段落整段不显示。
        if p.is_empty() {
            continue;
        }
        if !first {
            out.push('\n');
            if opts.blank_line || p.heading || prev_heading {
                out.push('\n');
            }
        }
        first = false;
        prev_heading = p.heading;
        if p.indent {
            out.push_str("\u{3000}\u{3000}");
        }
        let start = out.units;
        for (src, t) in &p.parts {
            out.anchor(*src);
            out.push_str(t);
        }
        if p.heading {
            out.headings.push(start..out.units);
        }
    }
    wrap
}

/// 去掉 NUL、零宽空格和 BOM。
fn strip_invisible(s: &str) -> String {
    s.chars().filter(|&c| !matches!(c, '\0' | '\u{200B}' | '\u{FEFF}')).collect()
}

/// 把行按标题位置切开：标题自成一块，同一行标题前后的文字各自成块。
fn split_pieces<'a>(text: &'a str, range: Range<usize>, headings: &[Range<usize>]) -> Vec<Piece<'a>> {
    let mut pieces = Vec::new();
    let mut h = headings.iter().peekable();
    for (src, line) in lines(text, range) {
        let line_end = src + line.len();
        let mut cursor = src;
        while let Some(hr) = h.next_if(|hr| hr.start < line_end) {
            if hr.start < cursor {
                continue;
            }
            if hr.start > cursor {
                let before = &text[cursor..hr.start];
                if !before.chars().all(is_blank) {
                    pieces.push(Piece { src: cursor, text: before, kind: PieceKind::Text });
                }
            }
            let end = hr.end.min(line_end);
            pieces.push(Piece { src: hr.start, text: &text[hr.start..end], kind: PieceKind::Heading });
            cursor = end;
        }
        let rest = &text[cursor..line_end];
        if cursor == src || !rest.chars().all(is_blank) {
            pieces.push(Piece { src: cursor, text: rest, kind: PieceKind::Text });
        }
    }
    pieces
}

fn char_len(s: &str) -> usize {
    s.trim_end_matches(is_blank).chars().count()
}

/// 硬截断宽度：较长的行里出现最多的长度，且占比足够高。
fn detect_wrap_width(pieces: &[Piece]) -> Option<usize> {
    const MIN_LEN: usize = 16;
    let mut counts = std::collections::HashMap::new();
    let mut long_lines = 0;
    for p in pieces.iter().filter(|p| p.kind == PieceKind::Text) {
        let len = char_len(p.text);
        if len >= MIN_LEN {
            long_lines += 1;
            *counts.entry(len).or_insert(0usize) += 1;
        }
    }
    let (&width, &count) = counts.iter().max_by_key(|&(&len, &count)| (count, len))?;
    (count >= 5 && count * 10 >= long_lines * 3).then_some(width)
}

fn starts_with_indent(s: &str) -> bool {
    s.starts_with(['\u{3000}', '\t', '\u{00A0}']) || s.starts_with("  ")
}

fn is_separator_line(s: &str) -> bool {
    let t = s.trim_matches(is_blank);
    !t.is_empty() && t.chars().count() <= 40 && t.chars().all(|c| !c.is_alphanumeric())
}

fn is_blank_line(s: &str) -> bool {
    s.chars().all(is_blank)
}

fn assemble<'a>(pieces: &[Piece<'a>], wrap: Option<usize>) -> Vec<Para<'a>> {
    let mut paras = Vec::new();
    let mut current: Vec<Piece<'a>> = Vec::new();
    let mut prev_len = 0;
    let flush = |current: &mut Vec<Piece<'a>>, paras: &mut Vec<Para<'a>>| {
        if !current.is_empty() {
            paras.push(Para::Text(std::mem::take(current)));
        }
    };
    for &p in pieces {
        if p.kind == PieceKind::Heading {
            flush(&mut current, &mut paras);
            paras.push(Para::Heading(p));
            continue;
        }
        if is_blank_line(p.text) {
            flush(&mut current, &mut paras);
            continue;
        }
        if is_separator_line(p.text) {
            flush(&mut current, &mut paras);
            paras.push(Para::Separator(p));
            continue;
        }
        let joins = wrap.is_some_and(|w| prev_len + 1 >= w) && !current.is_empty() && !starts_with_indent(p.text);
        if !joins {
            flush(&mut current, &mut paras);
        }
        prev_len = char_len(p.text);
        current.push(p);
    }
    flush(&mut current, &mut paras);
    paras
}

/// 标题、分割线里的连续空白折叠成一个半角空格，并去掉 NUL。
fn collapse_blanks(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut pending = false;
    for c in s.chars().filter(|&c| c != '\0') {
        if is_blank(c) {
            pending = true;
        } else {
            if pending && !out.is_empty() {
                out.push(' ');
            }
            pending = false;
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::Book;

    fn render_all(text: &str, opts: RenderOptions) -> Rendered {
        let book = Book::from_text(text.to_string());
        let mut all = String::new();
        let mut last = None;
        for i in 0..book.segments.len() {
            let r = render(&book.text, book.segments[i].range.clone(), &book.headings_in(i), opts, &Replacer::default());
            if !all.is_empty() {
                all.push('\n');
            }
            all.push_str(&r.text);
            last = Some(r);
        }
        let mut r = last.expect("至少一段");
        r.text = all;
        r
    }

    fn reflowed(text: &str) -> String {
        render_all(text, RenderOptions::default()).text
    }

    #[test]
    fn raw_mode_only_normalizes_newlines() {
        let text = "第一章 甲\r\n　　正文\r第二行\n\n";
        let r = render(text, 0..text.len(), &[], RenderOptions { reflow: false, ..Default::default() }, &Replacer::default());
        assert_eq!(r.text, "第一章 甲\n　　正文\n第二行");
        assert_eq!(r.units, r.text.encode_utf16().count());
    }

    #[test]
    fn heading_is_isolated_and_indent_normalized() {
        let text = "第一章 风起云涌　　夜色如墨，林凡推开了房门。\n    他走了出去。\n\n\n\t天亮了。";
        assert_eq!(reflowed(text), "第一章 风起云涌\n\n　　夜色如墨，林凡推开了房门。\n　　他走了出去。\n　　天亮了。");
    }

    #[test]
    fn hard_wrapped_lines_are_joined() {
        // 每行 20 字硬截断，段首有缩进。
        let para1 = "　　林凡缓缓推开了房门，山风呼啸而过，远处传来几声犬吠，街上行人渐渐稀少，他抬头望向远方。";
        let para2 = "　　苏瑶默默收起了铜镜，转身离去，大殿之中一片寂静，空气中弥漫着淡淡的药香，一只白鹤掠过云端。";
        let wrap = |p: &str| {
            p.chars().collect::<Vec<_>>().chunks(20).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join("\r\n")
        };
        let text = format!("第一章 甲\r\n{}\r\n{}\r\n{}\r\n", wrap(para1), wrap(para2), wrap(para1));
        let r = render_all(&text, RenderOptions::default());
        assert_eq!(r.wrap_width, Some(20));
        assert_eq!(r.text, format!("第一章 甲\n\n{para1}\n{para2}\n{para1}"));
    }

    #[test]
    fn separators_and_blank_line_option() {
        let text = "第一章 甲\n正文一。\n＊＊＊\n正文二。";
        let r = render_all(text, RenderOptions { blank_line: true, ..Default::default() });
        assert_eq!(r.text, "第一章 甲\n\n　　正文一。\n\n＊＊＊\n\n　　正文二。");
        // 标题范围只含标题，分割线不算标题。
        assert_eq!(r.headings.len(), 1);
        assert_eq!(r.headings[0], 0.."第一章 甲".encode_utf16().count());
    }

    #[test]
    fn invisible_and_nul_chars_are_removed() {
        let text = "第一章 甲\n正\u{200B}文\0。";
        assert_eq!(reflowed(text), "第一章 甲\n\n　　正文。");
    }

    #[test]
    fn anchors_map_both_ways() {
        let body: String = (0..50).map(|i| format!("　　第{i}段正文，内容内容内容。\r\n")).collect();
        let text = format!("第一章 甲\r\n{body}");
        let book = Book::from_text(text.clone());
        let r = render(&book.text, book.segments[0].range.clone(), &book.headings_in(0), RenderOptions::default(), &Replacer::default());
        // 每个段落开头的原文偏移都能映射回显示文字里同一段落的开头。
        for i in [0, 7, 49] {
            let needle = format!("第{i}段正文");
            let src = text.find(&needle).unwrap();
            let disp_char = r.text.find(&needle).unwrap();
            let disp = r.text[..disp_char].encode_utf16().count();
            assert_eq!(r.to_disp(src), disp, "段落 {i}");
            assert_eq!(r.to_src(disp), src, "段落 {i}");
        }
        assert_eq!(r.to_src(0), 0);
        assert_eq!(r.to_src(r.units), text.len());
    }

    fn replacer(rules: &[(&str, &str, bool)]) -> Replacer {
        let rules: Vec<_> = rules
            .iter()
            .map(|&(p, r, regex)| crate::ReplaceRule { pattern: p.into(), replacement: r.into(), regex, ..Default::default() })
            .collect();
        Replacer::compile(&rules).0
    }

    #[test]
    fn replace_rules_change_and_remove_paragraphs() {
        let text = "第一章 甲（求订阅）\n林凡推开了房门。\n最新章节请到某某书屋阅读。\n林凡走了。";
        let book = Book::from_text(text.to_string());
        let rules = replacer(&[("林凡", "张三", false), (r"^最新章节.*$", "", true), ("（求订阅）", "", false)]);
        let r = render(&book.text, book.segments[0].range.clone(), &book.headings_in(0), RenderOptions::default(), &rules);
        assert_eq!(r.text, "第一章 甲\n\n　　张三推开了房门。\n　　张三走了。");
        assert_eq!(r.headings.len(), 1);
        // 被改动段落的段首仍能映射回原文。
        let src = text.find("林凡走了").unwrap();
        let disp = r.text[..r.text.find("张三走了").unwrap()].encode_utf16().count();
        assert_eq!(r.to_src(disp), src);
    }

    #[test]
    fn find_near_and_excerpt() {
        let text = "第一章 甲\n林凡来了。\n\n林凡又来了。\n";
        let book = Book::from_text(text.to_string());
        let r = render(&book.text, book.segments[0].range.clone(), &book.headings_in(0), RenderOptions::default(), &Replacer::default());
        // r.text = "第一章 甲\n\n　　林凡来了。\n　　林凡又来了。"
        let second = r.text[..r.text.rfind("林凡").unwrap()].encode_utf16().count();
        assert_eq!(r.find_near("林凡", second + 3), Some(second..second + 2));
        assert_eq!(r.find_near("林凡", 0).map(|x| x.start), Some(9));
        assert_eq!(r.find_near("不存在", 0), None);
        assert_eq!(r.excerpt(0, 3), "林凡来"); // 跳过标题行
        assert_eq!(r.excerpt(6, 10), "林凡来了。"); // 从空行开始时取下一行
    }

    #[test]
    fn chapter_end_markers() {
        let text = "第一章 甲\n正文。";
        let book = Book::from_text(text.to_string());
        let base = render(&book.text, book.segments[0].range.clone(), &book.headings_in(0), RenderOptions::default(), &Replacer::default());
        let mut blank = base.clone();
        blank.add_chapter_end(ChapterEnd::BlankLines);
        assert_eq!(blank.text, format!("{}\n\n\n", base.text));
        assert_eq!(blank.end_marker, None);
        let mut line = base.clone();
        line.add_chapter_end(ChapterEnd::Line);
        assert!(line.text.ends_with(&format!("。\n\n{CHAPTER_END_LINE}")));
        assert_eq!(line.units, line.text.encode_utf16().count());
        let marker = line.end_marker.clone().unwrap();
        assert_eq!(marker.len(), CHAPTER_END_LINE.chars().count());
        // 标记部分映射回段尾。
        assert_eq!(line.to_src(line.units), text.len());
        assert_eq!(line.to_disp(text.len()), base.units);
    }

    #[test]
    fn replace_rules_in_raw_mode_drop_emptied_lines() {
        let text = "第一章 甲\n广告行\n\n正文。";
        let rules = replacer(&[("广告行", "", false)]);
        let r = render(text, 0..text.len(), &[], RenderOptions { reflow: false, ..Default::default() }, &rules);
        assert_eq!(r.text, "第一章 甲\n\n正文。");
    }
}
