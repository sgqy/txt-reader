//! 把一段原文排成文本框里显示的文字。
//!
//! 两种模式：
//! - 原样：只统一换行符（CRLF、CR → LF）并去掉 NUL；
//! - 整理排版：标题单独成行；合并被按固定字数硬截断的行；统一段首缩进；
//!   去掉多余空行、行首行尾空白和零宽字符；分割线不缩进。
//!
//! 同时记录“显示位置 ↔ 原文字节偏移”的锚点，用来保存和恢复阅读位置。
//! 显示位置以 UTF-16 码元计（Windows 文本框的位置单位，换行算 1）。

use std::ops::Range;

use crate::toc::is_blank;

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
    anchors: Vec<Anchor>,
}

impl Rendered {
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
pub fn render(text: &str, range: Range<usize>, headings: &[Range<usize>], opts: RenderOptions) -> Rendered {
    let mut out = Output::new(range.start);
    let wrap_width = if opts.reflow { reflow(text, range.clone(), headings, opts, &mut out) } else {
        raw(text, range.clone(), &mut out);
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
    Rendered { text: out.text, units: out.units, wrap_width, headings: out.headings, anchors: out.anchors }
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

    fn push_str(&mut self, s: &str, strip_invisible: bool) {
        for c in s.chars() {
            match c {
                '\0' => {}
                '\u{200B}' | '\u{FEFF}' if strip_invisible => {}
                _ => self.push(c),
            }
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

fn raw(text: &str, range: Range<usize>, out: &mut Output) {
    for (src, line) in lines(text, range) {
        out.anchor(src);
        out.push_str(line, false);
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

fn reflow(text: &str, range: Range<usize>, headings: &[Range<usize>], opts: RenderOptions, out: &mut Output) -> Option<usize> {
    let pieces = split_pieces(text, range, headings);
    let wrap = detect_wrap_width(&pieces);
    let paras = assemble(&pieces, wrap);

    let mut prev_heading = false;
    for (i, para) in paras.iter().enumerate() {
        let is_heading = matches!(para, Para::Heading(_));
        if i > 0 {
            out.push('\n');
            if opts.blank_line || is_heading || prev_heading {
                out.push('\n');
            }
        }
        prev_heading = is_heading;
        match para {
            Para::Heading(p) | Para::Separator(p) => {
                let trimmed = p.text.trim_start_matches(is_blank);
                out.anchor(p.src + (p.text.len() - trimmed.len()));
                let start = out.units;
                push_collapsed(out, trimmed.trim_end_matches(is_blank));
                if is_heading {
                    out.headings.push(start..out.units);
                }
            }
            Para::Text(parts) => {
                if opts.indent {
                    out.push_str("\u{3000}\u{3000}", false);
                }
                for p in parts {
                    let trimmed = p.text.trim_start_matches(is_blank);
                    out.anchor(p.src + (p.text.len() - trimmed.len()));
                    out.push_str(trimmed.trim_end_matches(is_blank), true);
                }
            }
        }
    }
    wrap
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

/// 标题里的连续空白折叠成一个半角空格。
fn push_collapsed(out: &mut Output, s: &str) {
    let mut pending = false;
    for c in s.chars().filter(|&c| c != '\0') {
        if is_blank(c) {
            pending = true;
        } else {
            if pending {
                out.push(' ');
                pending = false;
            }
            out.push(c);
        }
    }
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
            let r = render(&book.text, book.segments[i].range.clone(), &book.headings_in(i), opts);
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
        let r = render(text, 0..text.len(), &[], RenderOptions { reflow: false, ..Default::default() });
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
        let r = render(&book.text, book.segments[0].range.clone(), &book.headings_in(0), RenderOptions::default());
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
}
