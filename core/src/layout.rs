//! 折行：把排好的一段文字（[`Rendered`]）按显示宽度切成行，算出每行的纵向位置。
//!
//! 字宽由界面通过 [`Measure`] 提供，这里只管折行规则和坐标，可以脱离界面测试：
//! - 中文标点避头尾：句号、逗号、右引号等不放在行首，左引号、左括号不放在行尾；
//! - 英文单词、数字串不从中间断开，除非一个词比整行还长；
//! - 折行处的半角空格不放到下一行行首。
//!
//! 行的位置用显示文字里的字节偏移表示，同时记下行首的 UTF-16 位置，
//! 用来和原文偏移互换（见 [`Rendered::to_src`]）。

use std::ops::Range;

use crate::render::Rendered;
use crate::toc::is_blank;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Body,
    Heading,
    /// 章末细线：界面在这一行上画线，行里没有文字。
    Marker,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// 在显示文字里的字节范围，不含换行符。
    pub start: usize,
    pub end: usize,
    /// 行首的显示位置（UTF-16 码元）。
    pub unit: usize,
    /// 行顶相对段顶的位置和行高（像素）。
    pub y: i32,
    pub height: i32,
    pub kind: LineKind,
}

/// 界面提供的字体度量。
pub trait Measure {
    /// 一个字的宽度（像素）。
    fn advance(&mut self, c: char, kind: LineKind) -> i32;
    /// 行高（像素，已含行距）。
    fn line_height(&self, kind: LineKind) -> i32;
}

/// 排好版、折好行的一段。
#[derive(Debug, Clone)]
pub struct Laid {
    pub rendered: Rendered,
    /// 至少有一行。
    pub lines: Vec<Line>,
    /// 段的总高度，含段尾留白。
    pub height: i32,
}

/// 显示文字里的一个段落（两个换行之间的文字）：字节范围、起点的 UTF-16 位置和种类。
pub fn paragraphs(rendered: &Rendered) -> impl Iterator<Item = (Range<usize>, usize, LineKind)> + '_ {
    let (mut byte, mut unit) = (0, 0);
    rendered.text.split('\n').map(move |para| {
        let kind = if para.is_empty() && rendered.end_marker == Some(unit) {
            LineKind::Marker
        } else if rendered.headings.iter().any(|h| h.contains(&unit)) {
            LineKind::Heading
        } else {
            LineKind::Body
        };
        let item = (byte..byte + para.len(), unit, kind);
        byte += para.len() + 1;
        unit += para.encode_utf16().count() + 1;
        item
    })
}

/// 折行。`width` 是可用宽度，`gap` 是段尾留白（与下一段之间的距离）。
pub fn layout(rendered: Rendered, width: i32, gap: i32, m: &mut impl Measure) -> Laid {
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut y = 0;
    for (range, unit, kind) in paragraphs(&rendered) {
        wrap(&rendered.text[range.clone()], range.start, unit, kind, width, m, &mut y, &mut lines);
    }
    Laid { rendered, lines, height: y + gap }
}

struct Glyph {
    /// 段落内的字节偏移。
    byte: usize,
    /// 段落内的 UTF-16 偏移。
    unit: usize,
    c: char,
    width: i32,
}

#[allow(clippy::too_many_arguments)]
fn wrap(para: &str, base: usize, unit0: usize, kind: LineKind, width: i32, m: &mut impl Measure, y: &mut i32, lines: &mut Vec<Line>) {
    let height = m.line_height(kind);
    let mut push = |start: usize, end: usize, unit: usize, y: &mut i32| {
        lines.push(Line { start: base + start, end: base + end, unit: unit0 + unit, y: *y, height, kind });
        *y += height;
    };
    if para.is_empty() || kind == LineKind::Marker {
        push(0, para.len(), 0, y);
        return;
    }

    let mut glyphs = Vec::with_capacity(para.len() / 3 + 1);
    let mut unit = 0;
    for (byte, c) in para.char_indices() {
        glyphs.push(Glyph { byte, unit, c, width: m.advance(c, kind) });
        unit += c.len_utf16();
    }
    let n = glyphs.len();
    let byte_at = |i: usize| glyphs.get(i).map_or(para.len(), |g| g.byte);

    let mut start = 0;
    loop {
        // 放字，直到放不下；每行至少一个字。
        let (mut i, mut x) = (start, 0);
        while i < n && (i == start || x + glyphs[i].width <= width) {
            x += glyphs[i].width;
            i += 1;
        }
        if i >= n {
            push(byte_at(start), para.len(), glyphs[start].unit, y);
            return;
        }
        let cut = break_before(&glyphs, start, i);
        push(byte_at(start), byte_at(cut), glyphs[start].unit, y);
        start = cut;
        while start < n && glyphs[start].c == ' ' {
            start += 1;
        }
        if start >= n {
            return;
        }
    }
}

/// `i` 是这一行放不下的第一个字，返回实际的断行位置（下一行的第一个字），在 `start + 1..=i` 之内。
fn break_before(glyphs: &[Glyph], start: usize, i: usize) -> usize {
    let c = |k: usize| glyphs[k].c;
    let mut cut = i;
    // 英文单词、数字串整个移到下一行；比整行还长的词只好断开。
    if is_word_char(c(cut)) && is_word_char(c(cut - 1)) {
        let mut k = cut - 1;
        while k > start && is_word_char(c(k - 1)) {
            k -= 1;
        }
        if k > start {
            cut = k;
        }
    }
    // 避头尾：往前挪几个字，最多挪 4 个，挪不开就算了。
    let mut steps = 0;
    while cut > start + 1 && steps < 4 && (no_line_start(c(cut)) || no_line_end(c(cut - 1))) {
        cut -= 1;
        steps += 1;
    }
    cut
}

/// 不能出现在行首的标点。
fn no_line_start(c: char) -> bool {
    matches!(
        c,
        '，' | '。'
            | '、'
            | '；'
            | '：'
            | '？'
            | '！'
            | '）'
            | '」'
            | '』'
            | '】'
            | '〉'
            | '》'
            | '〕'
            | '］'
            | '｝'
            | '〗'
            | '”'
            | '’'
            | '…'
            | '—'
            | '～'
            | '·'
            | '・'
            | '．'
            | '％'
            | ','
            | '.'
            | ';'
            | ':'
            | '?'
            | '!'
            | ')'
            | ']'
            | '}'
            | '%'
    )
}

/// 不能出现在行尾的标点。
fn no_line_end(c: char) -> bool {
    matches!(c, '（' | '「' | '『' | '【' | '〈' | '《' | '〔' | '［' | '｛' | '〖' | '“' | '‘' | '(' | '[' | '{')
}

/// 组成英文单词、数字串的字符（不含全角字符和汉字）。
fn is_word_char(c: char) -> bool {
    (c.is_alphanumeric() && (c as u32) < 0x2E80) || c == '\'' || c == '_'
}

/// 双击选词用的字符类别。
fn char_class(c: char) -> u8 {
    if c.is_whitespace() || is_blank(c) {
        0
    } else if is_word_char(c) {
        1
    } else if c.is_alphanumeric() {
        2 // 汉字、假名、全角字母数字
    } else {
        3 // 标点：每个单独成“词”
    }
}

impl Laid {
    pub fn line_text(&self, line: usize) -> &str {
        let l = &self.lines[line];
        &self.rendered.text[l.start..l.end]
    }

    /// 包含纵坐标 `y`（相对段顶）的行；超出范围时取第一行或最后一行。
    pub fn line_at_y(&self, y: i32) -> usize {
        self.lines.partition_point(|l| l.y + l.height <= y).min(self.lines.len() - 1)
    }

    /// 包含显示位置 `unit` 的行。
    pub fn line_at_unit(&self, unit: usize) -> usize {
        self.lines.partition_point(|l| l.unit <= unit).saturating_sub(1)
    }

    /// 包含字节偏移 `byte` 的行。
    pub fn line_at_byte(&self, byte: usize) -> usize {
        self.lines.partition_point(|l| l.start <= byte).saturating_sub(1)
    }

    /// 段内最后一行文字的底部（不含段尾留白）。
    pub fn content_bottom(&self) -> i32 {
        self.lines.last().map_or(0, |l| l.y + l.height)
    }

    /// 第 `line` 行对应的原文偏移：取行首缩进之后第一个字的位置。
    /// 段首缩进是排版加上的，在原文里没有对应位置；跳过它才能精确落在锚点上。
    pub fn src_at_line(&self, line: usize) -> usize {
        let l = &self.lines[line];
        let lead: usize = self.line_text(line).chars().take_while(|&c| is_blank(c)).map(char::len_utf16).sum();
        self.rendered.to_src(l.unit + lead)
    }

    /// 原文偏移 `src` 所在的行：最后一个 [`src_at_line`](Self::src_at_line) 不大于它的行。
    /// 与 `src_at_line` 互逆，保存再恢复阅读位置不会漂移。
    pub fn line_at_src(&self, src: usize) -> usize {
        let (mut lo, mut hi) = (0, self.lines.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.src_at_line(mid) <= src {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo.saturating_sub(1)
    }

    /// 字节偏移 → 显示位置（UTF-16）。
    pub fn unit_at_byte(&self, byte: usize) -> usize {
        let byte = byte.min(self.rendered.text.len());
        let l = &self.lines[self.line_at_byte(byte)];
        l.unit + self.rendered.text[l.start..byte].encode_utf16().count()
    }

    /// 显示位置（UTF-16）→ 字节偏移。落在代理对中间时取这个字的起点。
    pub fn byte_at_unit(&self, unit: usize) -> usize {
        let l = &self.lines[self.line_at_unit(unit)];
        let mut u = l.unit;
        for (i, c) in self.rendered.text[l.start..].char_indices() {
            if u + c.len_utf16() > unit {
                return l.start + i;
            }
            u += c.len_utf16();
        }
        self.rendered.text.len()
    }

    /// 第 `line` 行里，字节偏移 `byte` 处的横坐标（相对行首）。
    pub fn x_at(&self, line: usize, byte: usize, m: &mut impl Measure) -> i32 {
        let l = &self.lines[line];
        let end = byte.clamp(l.start, l.end);
        self.rendered.text[l.start..end].chars().map(|c| m.advance(c, l.kind)).sum()
    }

    /// 第 `line` 行里离横坐标 `x` 最近的字间位置（字节偏移）。
    pub fn byte_at_x(&self, line: usize, x: i32, m: &mut impl Measure) -> usize {
        let l = &self.lines[line];
        let mut left = 0;
        for (i, c) in self.rendered.text[l.start..l.end].char_indices() {
            let w = m.advance(c, l.kind);
            if x < left + w / 2 {
                return l.start + i;
            }
            left += w;
        }
        l.end
    }

    /// 双击选词：`byte` 处同一类字符的连续范围（汉字连成一片、英文按单词、标点单个）。
    pub fn word_at(&self, byte: usize) -> Range<usize> {
        let l = &self.lines[self.line_at_byte(byte)];
        let para_start = self.rendered.text[..l.start].rfind('\n').map_or(0, |i| i + 1);
        let para_end = self.rendered.text[l.start..].find('\n').map_or(self.rendered.text.len(), |i| l.start + i);
        let text = &self.rendered.text[para_start..para_end];
        let at = byte.clamp(para_start, para_end) - para_start;
        let Some(c) = text[at..].chars().next() else { return byte..byte };
        let class = char_class(c);
        if class == 3 {
            return para_start + at..para_start + at + c.len_utf8();
        }
        let start = text[..at].char_indices().rev().take_while(|&(_, c)| char_class(c) == class).last().map_or(at, |(i, _)| i);
        let end = text[at..].char_indices().find(|&(_, c)| char_class(c) != class).map_or(text.len(), |(i, _)| at + i);
        para_start + start..para_start + end
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{ChapterEnd, RenderOptions, render};
    use crate::replace::Replacer;

    /// 汉字、全角标点宽 10，其他宽 5；正文行高 20，标题行高 30。
    struct Fixed;

    impl Measure for Fixed {
        fn advance(&mut self, c: char, _kind: LineKind) -> i32 {
            if (c as u32) < 0x2E80 { 5 } else { 10 }
        }
        fn line_height(&self, kind: LineKind) -> i32 {
            if kind == LineKind::Heading { 30 } else { 20 }
        }
    }

    fn raw(text: &str) -> Rendered {
        render(text, 0..text.len(), &[], RenderOptions { reflow: false, ..Default::default() }, &Replacer::default())
    }

    fn texts(laid: &Laid) -> Vec<&str> {
        (0..laid.lines.len()).map(|i| laid.line_text(i)).collect()
    }

    #[test]
    fn wraps_by_width() {
        let text = "一二三四五六七八九十一二三四五六七八九十一二三四五";
        let laid = layout(raw(text), 100, 7, &mut Fixed);
        assert_eq!(texts(&laid), ["一二三四五六七八九十", "一二三四五六七八九十", "一二三四五"]);
        assert_eq!(laid.lines.iter().map(|l| l.y).collect::<Vec<_>>(), [0, 20, 40]);
        assert_eq!(laid.height, 67);
        assert_eq!(laid.lines[1].unit, 10);
    }

    #[test]
    fn punctuation_does_not_start_or_end_a_line() {
        // 句号排不下，不能落到下一行行首：把前一个字一起带下去。
        let laid = layout(raw("一二三四五六七八九十。后面"), 100, 0, &mut Fixed);
        assert_eq!(texts(&laid), ["一二三四五六七八九", "十。后面"]);
        // 省略号成对出现，也不能拆开（测试度量里“…”宽 5）。
        let laid = layout(raw("一二三四五六七八九……好"), 95, 0, &mut Fixed);
        assert_eq!(texts(&laid), ["一二三四五六七八", "九……好"]);
        // 左引号不能留在行尾。
        let laid = layout(raw("一二三四五六七八九“十”"), 100, 0, &mut Fixed);
        assert_eq!(texts(&laid), ["一二三四五六七八九", "“十”"]);
    }

    #[test]
    fn english_words_are_kept_whole() {
        let laid = layout(raw("aaa bbbb cccc"), 50, 0, &mut Fixed);
        assert_eq!(texts(&laid), ["aaa bbbb ", "cccc"]);
        // 比整行还长的词只好断开。
        let laid = layout(raw("abcdefghijklmn"), 50, 0, &mut Fixed);
        assert_eq!(texts(&laid), ["abcdefghij", "klmn"]);
        // 折行处的空格不放到下一行行首。
        let laid = layout(raw("aaaaaaaaaa   bb"), 50, 0, &mut Fixed);
        assert_eq!(texts(&laid), ["aaaaaaaaaa", "bb"]);
    }

    #[test]
    fn headings_markers_and_positions() {
        let text = "第一章 甲\n正文。";
        let book = crate::Book::from_text(text.into());
        let mut r = render(&book.text, book.segments[0].range.clone(), &book.headings_in(0), RenderOptions::default(), &Replacer::default());
        r.add_chapter_end(ChapterEnd::Line);
        // "第一章 甲\n\n　　正文。\n\n"
        let laid = layout(r, 1000, 0, &mut Fixed);
        let kinds: Vec<_> = laid.lines.iter().map(|l| l.kind).collect();
        use LineKind::*;
        assert_eq!(kinds, [Heading, Body, Body, Body, Marker]);
        assert_eq!(laid.lines.iter().map(|l| l.y).collect::<Vec<_>>(), [0, 30, 50, 70, 90]);
        assert_eq!(laid.line_at_y(55), 2);
        assert_eq!(laid.line_at_y(-5), 0);
        assert_eq!(laid.line_at_y(10_000), 4);
        // 正文行（跳过缩进）映射回原文里“正文”的位置，而且能原样映射回来。
        assert_eq!(laid.src_at_line(2), text.find("正文").unwrap());
        for line in 0..laid.lines.len() - 2 {
            assert_eq!(laid.line_at_src(laid.src_at_line(line)), line, "第 {line} 行");
        }
        assert_eq!(laid.line_at_src(text.find("文。").unwrap()), 2);
        // 字节、UTF-16、横坐标互换。
        let line = 2;
        let start = laid.lines[line].start;
        let zheng = start + "　　".len();
        assert_eq!(laid.x_at(line, zheng, &mut Fixed), 20);
        assert_eq!(laid.byte_at_x(line, 24, &mut Fixed), zheng);
        assert_eq!(laid.byte_at_x(line, 26, &mut Fixed), zheng + "正".len());
        assert_eq!(laid.byte_at_x(line, 999, &mut Fixed), laid.lines[line].end);
        let unit = laid.unit_at_byte(zheng);
        assert_eq!(laid.byte_at_unit(unit), zheng);
    }

    #[test]
    fn double_click_word() {
        let laid = layout(raw("他说：“Hello world，你好世界。”"), 1000, 0, &mut Fixed);
        let text = &laid.rendered.text;
        let at = |s: &str| text.find(s).unwrap();
        assert_eq!(&text[laid.word_at(at("ello"))], "Hello");
        assert_eq!(&text[laid.word_at(at("好世"))], "你好世界");
        assert_eq!(&text[laid.word_at(at("："))], "：");
    }
}
