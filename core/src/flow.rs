//! 连续视图的滚动模型。
//!
//! 全书各段（通常是一章）排好版后首尾相接，成为一条长卷。内存里只放视口附近的几段：
//! 滚动时提前一屏加载前后的段，离视口较远的段丢掉。滚到全书末尾时，末尾对齐视口底部。
//!
//! 位置用“第几段 + 段内纵坐标（像素）”表示。和原文偏移互换靠各段的 [`Laid`]。

use std::collections::VecDeque;
use std::ops::Range;

use crate::layout::Laid;

/// 按段提供排好版的内容。
pub trait Source {
    /// 全书段数。
    fn count(&self) -> usize;
    /// 排版第 `segment` 段。
    fn load(&mut self, segment: usize) -> Laid;
}

/// 把某段的哪一处放到视口顶上。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    /// 段内纵坐标。
    Y(i32),
    /// 原文偏移所在的行。
    Src(usize),
    /// 段的最后一行对齐视口底部。
    End,
}

#[derive(Debug, Default)]
pub struct Flow {
    /// `segs[0]` 的段号。已加载的段总是连续的。
    first: usize,
    segs: VecDeque<Laid>,
    top_seg: usize,
    /// 视口顶在 `top_seg` 段内的纵坐标，`0..height`。
    top_y: i32,
    viewport: i32,
}

impl Flow {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.segs.clear();
        self.first = 0;
        self.top_seg = 0;
        self.top_y = 0;
    }

    pub fn is_empty(&self) -> bool {
        self.segs.is_empty()
    }

    pub fn viewport(&self) -> i32 {
        self.viewport.max(1)
    }

    pub fn set_viewport(&mut self, height: i32, src: &mut impl Source) {
        self.viewport = height.max(1);
        self.fill(src);
    }

    /// 已加载的段号范围。
    pub fn loaded(&self) -> Range<usize> {
        self.first..self.first + self.segs.len()
    }

    pub fn get(&self, segment: usize) -> Option<&Laid> {
        segment.checked_sub(self.first).and_then(|i| self.segs.get(i))
    }

    /// 视口顶：(段号, 段内纵坐标)。
    pub fn top(&self) -> (usize, i32) {
        (self.top_seg, self.top_y)
    }

    /// 跳到 `segment` 段的 `at` 处。目标段不在已加载范围里时，丢掉已加载的段重新开始。
    pub fn show(&mut self, src: &mut impl Source, segment: usize, at: At) {
        let count = src.count();
        if count == 0 {
            self.clear();
            return;
        }
        let segment = segment.min(count - 1);
        if !self.loaded().contains(&segment) {
            self.segs.clear();
            self.first = segment;
            self.segs.push_back(src.load(segment));
        }
        let laid = self.get(segment).expect("刚加载");
        self.top_y = match at {
            At::Y(y) => y,
            At::Src(o) => match laid.line_at_src(o) {
                0 => 0,
                line => laid.lines[line].y,
            },
            At::End => laid.content_bottom() - self.viewport(),
        };
        self.top_seg = segment;
        self.fill(src);
    }

    /// 向下滚 `dy` 像素（负数向上）。返回视口是否动了。
    pub fn scroll_by(&mut self, src: &mut impl Source, dy: i32) -> bool {
        if self.segs.is_empty() || dy == 0 {
            return false;
        }
        let before = self.top();
        self.top_y += dy;
        self.fill(src);
        self.top() != before
    }

    /// 宽度或字体变了：重新排版，保持视口顶那一行不动。
    pub fn relayout(&mut self, src: &mut impl Source) {
        let Some((seg, line)) = self.locate(0) else { return };
        let laid = self.get(seg).expect("locate 返回的段已加载");
        let at = At::Src(laid.src_at_line(line));
        self.segs.clear();
        self.show(src, seg, at);
    }

    /// 视口纵坐标 `y`（相对视口顶，可以是负数或超出视口）处的行：(段号, 行号)。
    /// 超出已加载内容时取最前或最后一行。
    pub fn locate(&self, y: i32) -> Option<(usize, usize)> {
        let mut seg_top = -self.top_y - self.height_between(self.first, self.top_seg);
        for (i, laid) in self.segs.iter().enumerate() {
            let last = i + 1 == self.segs.len();
            if y < seg_top + laid.height || last {
                let line = laid.line_at_y(y - seg_top);
                return Some((self.first + i, line));
            }
            seg_top += laid.height;
        }
        None
    }

    /// 与视口相交的段（视口上方再多看 `above` 像素）：(段号, 排版, 段顶的视口纵坐标)。
    pub fn visible(&self, above: i32) -> impl Iterator<Item = (usize, &Laid, i32)> {
        let mut seg_top = -self.top_y - self.height_between(self.first, self.top_seg);
        let viewport = self.viewport();
        self.segs
            .iter()
            .enumerate()
            .map(move |(i, laid)| {
                let item = (self.first + i, laid, seg_top);
                seg_top += laid.height;
                item
            })
            .filter(move |&(_, laid, top)| top + laid.height > -above && top < viewport)
    }

    /// 段顶的视口纵坐标。段未加载时返回 `None`。
    pub fn segment_top(&self, segment: usize) -> Option<i32> {
        self.loaded().contains(&segment).then(|| self.height_between(self.top_seg, segment) - self.top_y)
    }

    /// 视口顶那一行对应的原文偏移。
    pub fn top_src(&self) -> Option<usize> {
        let (seg, line) = self.locate(0)?;
        Some(self.get(seg)?.src_at_line(line))
    }

    /// 视口底那一行对应的原文偏移。
    pub fn bottom_src(&self) -> Option<usize> {
        let (seg, line) = self.locate(self.viewport() - 1)?;
        Some(self.get(seg)?.src_at_line(line))
    }

    /// 从 `from` 段顶到 `to` 段顶的距离（`to < from` 时为负）。两段之间的段都要已加载。
    fn height_between(&self, from: usize, to: usize) -> i32 {
        if to >= from {
            (from..to).map(|s| self.height(s)).sum()
        } else {
            -(to..from).map(|s| self.height(s)).sum::<i32>()
        }
    }

    fn height(&self, segment: usize) -> i32 {
        self.get(segment).map_or(0, |l| l.height)
    }

    /// 加载 `segment` 段。它必须与已加载的范围相邻（或已在其中）。
    fn load(&mut self, src: &mut impl Source, segment: usize) {
        if self.loaded().contains(&segment) {
            return;
        }
        if segment + 1 == self.first {
            self.segs.push_front(src.load(segment));
            self.first = segment;
        } else if segment == self.loaded().end {
            self.segs.push_back(src.load(segment));
        } else {
            self.segs.clear();
            self.first = segment;
            self.segs.push_back(src.load(segment));
        }
    }

    /// 规整视口位置，加载视口前后各一屏的内容，丢掉更远的段。
    fn fill(&mut self, src: &mut impl Source) {
        let count = src.count();
        if count == 0 || self.segs.is_empty() {
            return;
        }
        let viewport = self.viewport();
        let margin = viewport;

        // 视口顶越过了段界：换到相邻的段。
        while self.top_y < 0 {
            if self.top_seg == 0 {
                self.top_y = 0;
                break;
            }
            self.load(src, self.top_seg - 1);
            self.top_seg -= 1;
            self.top_y += self.height(self.top_seg);
        }
        while self.top_y >= self.height(self.top_seg) && self.top_seg + 1 < count {
            self.load(src, self.top_seg + 1);
            self.top_y -= self.height(self.top_seg);
            self.top_seg += 1;
        }

        // 往下加载到视口底再多一屏。到了全书末尾还不够一屏时，把末尾对齐视口底部。
        let mut below = self.height(self.top_seg) - self.top_y;
        let mut last = self.top_seg;
        while below < viewport + margin && last + 1 < count {
            last += 1;
            self.load(src, last);
            below += self.height(last);
        }
        if below < viewport && last + 1 >= count {
            let mut deficit = viewport - below;
            loop {
                if self.top_y >= deficit {
                    self.top_y -= deficit;
                    break;
                }
                deficit -= self.top_y;
                if self.top_seg == 0 {
                    self.top_y = 0;
                    break;
                }
                self.load(src, self.top_seg - 1);
                self.top_seg -= 1;
                self.top_y = self.height(self.top_seg);
            }
        }

        // 往上预取一屏。
        let mut above = self.top_y + self.height_between(self.first, self.top_seg);
        while above < margin && self.first > 0 {
            let segment = self.first - 1;
            self.load(src, segment);
            above += self.height(segment);
        }

        // 丢掉离视口两屏以外的段。
        let keep = 2 * viewport + margin;
        while self.first < self.top_seg && self.top_y + self.height_between(self.first + 1, self.top_seg) > keep {
            self.segs.pop_front();
            self.first += 1;
        }
        while self.loaded().end - 1 > self.top_seg
            && self.height_between(self.top_seg, self.loaded().end - 1) - self.top_y - viewport > keep
        {
            self.segs.pop_back();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{LineKind, Measure, layout};
    use crate::render::{RenderOptions, render};
    use crate::replace::Replacer;

    /// 每个字宽 10、行高 10，宽度足够，一行原文就是一行。
    struct Fixed;

    impl Measure for Fixed {
        fn advance(&mut self, _c: char, _kind: LineKind) -> i32 {
            10
        }
        fn line_height(&self, _kind: LineKind) -> i32 {
            10
        }
    }

    /// `sizes[i]` 是第 i 段的行数。段的原文偏移连续，第 i 段第 j 行的原文是 "s{i}l{j}\n"。
    struct Book {
        text: String,
        ranges: Vec<Range<usize>>,
        loads: usize,
    }

    impl Book {
        fn new(sizes: &[usize]) -> Book {
            let mut text = String::new();
            let mut ranges = Vec::new();
            for (i, &n) in sizes.iter().enumerate() {
                let start = text.len();
                for j in 0..n {
                    text.push_str(&format!("s{i}l{j}\n"));
                }
                ranges.push(start..text.len());
            }
            Book { text, ranges, loads: 0 }
        }

        fn offset(&self, s: usize, l: usize) -> usize {
            self.text.find(&format!("s{s}l{l}\n")).unwrap()
        }
    }

    impl Source for Book {
        fn count(&self) -> usize {
            self.ranges.len()
        }
        fn load(&mut self, segment: usize) -> Laid {
            self.loads += 1;
            let opts = RenderOptions { reflow: false, ..Default::default() };
            let r = render(&self.text, self.ranges[segment].clone(), &[], opts, &Replacer::default());
            layout(r, 1000, 0, &mut Fixed)
        }
    }

    fn flow(book: &mut Book, viewport: i32) -> Flow {
        let mut f = Flow::new();
        f.viewport = viewport;
        f.show(book, 0, At::Y(0));
        f
    }

    #[test]
    fn scrolls_across_segments() {
        let mut book = Book::new(&[5, 5, 5, 5, 5, 5]);
        let mut f = flow(&mut book, 30);
        assert_eq!(f.top(), (0, 0));
        assert!(f.scroll_by(&mut book, 70));
        assert_eq!(f.top(), (1, 20));
        assert_eq!(f.top_src(), Some(book.offset(1, 2)));
        // 视口下方至少预取了一屏。
        assert!(f.loaded().end >= 3);
        assert!(f.scroll_by(&mut book, -45));
        assert_eq!(f.top(), (0, 25));
        assert_eq!(f.top_src(), Some(book.offset(0, 2)));
        // 到头不再动。
        f.scroll_by(&mut book, -1000);
        assert_eq!(f.top(), (0, 0));
        assert!(!f.scroll_by(&mut book, -10));
    }

    #[test]
    fn end_of_book_is_aligned_to_viewport_bottom() {
        let mut book = Book::new(&[5, 5, 5]);
        let mut f = flow(&mut book, 30);
        f.scroll_by(&mut book, 10_000);
        // 全书 150 像素，视口 30：顶在 120 处，即第 2 段的 20 处。
        assert_eq!(f.top(), (2, 20));
        assert!(!f.scroll_by(&mut book, 10));
        assert_eq!(f.bottom_src(), Some(book.offset(2, 4)));
        // 全书不满一屏时停在开头。
        let mut short = Book::new(&[1, 1]);
        let mut f = flow(&mut short, 100);
        f.scroll_by(&mut short, 50);
        assert_eq!(f.top(), (0, 0));
    }

    #[test]
    fn show_and_relayout_keep_position() {
        let mut book = Book::new(&[5, 50, 5]);
        let mut f = flow(&mut book, 30);
        let target = book.offset(1, 33);
        f.show(&mut book, 1, At::Src(target + 2));
        assert_eq!(f.top(), (1, 330));
        assert_eq!(f.top_src(), Some(target));
        f.relayout(&mut book);
        assert_eq!(f.top_src(), Some(target));
        // 段尾对齐视口底部，可以越过段首进入上一段。
        f.show(&mut book, 0, At::End);
        assert_eq!(f.top(), (0, 20));
        assert_eq!(f.bottom_src(), Some(book.offset(0, 4)));
    }

    #[test]
    fn far_segments_are_dropped() {
        let sizes = vec![10; 100];
        let mut book = Book::new(&sizes);
        let mut f = flow(&mut book, 50);
        for _ in 0..200 {
            f.scroll_by(&mut book, 25);
        }
        assert_eq!(f.top(), (50, 0));
        // 视口 50，前后各保留几屏：已加载的段数有上限，且包含视口。
        assert!(f.loaded().len() <= 8, "{:?}", f.loaded());
        assert!(f.loaded().contains(&50));
        // 每段只加载一次。
        assert!(book.loads <= 60, "{}", book.loads);
        // 视口内的段能定位到行。
        assert_eq!(f.locate(15), Some((50, 1)));
        assert_eq!(f.segment_top(50), Some(0));
        assert_eq!(f.segment_top(49), Some(-100)); // 上方预取的一段
        let visible: Vec<usize> = f.visible(0).map(|(s, _, _)| s).collect();
        assert_eq!(visible, [50]);
    }
}
