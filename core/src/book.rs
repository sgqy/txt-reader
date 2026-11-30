//! 一本书：解码后的全文、目录，以及供界面逐段显示的分段。
//!
//! 界面按段排版、只加载视口附近的几段，所以再大的文件也只是解码和建目录的开销，
//! 界面上的响应速度只取决于单段长度。

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::decode;
use crate::toc::{self, EntryKind, TocConfig, TocEntry};

/// 单段上限：超过的章节（或没有章节的整本书）按换行切开。
pub const MAX_SEGMENT_BYTES: usize = 256 * 1024;
/// 短于这个长度的条目（例如单独一行的卷名）并入下一段显示，不单独占一页。
pub const MIN_SEGMENT_BYTES: usize = 300;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub range: Range<usize>,
    /// 段首所属的目录条目。
    pub toc_index: usize,
}

#[derive(Debug)]
pub struct Book {
    pub path: PathBuf,
    pub file_size: u64,
    pub encoding: String,
    pub had_decode_errors: bool,
    pub text: String,
    pub toc: Vec<TocEntry>,
    pub segments: Vec<Segment>,
    /// 读文件 + 解码 + 建目录的耗时。
    pub load_time: Duration,
}

#[derive(Debug)]
pub enum LoadError {
    Io(std::io::Error),
    Empty,
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use std::io::ErrorKind;
        match self {
            LoadError::Io(e) if e.kind() == ErrorKind::NotFound => f.write_str("文件不存在。"),
            LoadError::Io(e) if e.kind() == ErrorKind::PermissionDenied => f.write_str("没有读取这个文件的权限。"),
            LoadError::Io(e) if e.kind() == ErrorKind::IsADirectory => f.write_str("这是一个文件夹，不是文件。"),
            LoadError::Io(e) => write!(f, "读取文件失败：{e}"),
            LoadError::Empty => f.write_str("文件是空的。"),
        }
    }
}

impl std::error::Error for LoadError {}

impl Book {
    pub fn open(path: &Path, config: &TocConfig) -> Result<Book, LoadError> {
        let started = Instant::now();
        let bytes = std::fs::read(path).map_err(LoadError::Io)?;
        if bytes.is_empty() {
            return Err(LoadError::Empty);
        }
        let file_size = bytes.len() as u64;
        let decoded = decode::decode(bytes);
        let mut book = Book::from_text_with(decoded.text, config);
        book.path = path.to_path_buf();
        book.file_size = file_size;
        book.encoding = decoded.encoding;
        book.had_decode_errors = decoded.had_errors;
        book.load_time = started.elapsed();
        Ok(book)
    }

    /// 从已解码文本构建，只用内置章节规则（测试和内部使用）。
    pub fn from_text(text: String) -> Book {
        Book::from_text_with(text, &TocConfig::default())
    }

    pub fn from_text_with(text: String, config: &TocConfig) -> Book {
        let (toc, segments) = index(&text, config);
        Book {
            path: PathBuf::new(),
            file_size: text.len() as u64,
            encoding: "UTF-8".into(),
            had_decode_errors: false,
            text,
            toc,
            segments,
            load_time: Duration::ZERO,
        }
    }

    /// 用新的章节规则重建目录和分段，得到一本新书（复制一份文本）。偏移不变，阅读位置、书签仍然有效。
    pub fn retoc(&self, config: &TocConfig) -> Book {
        let started = Instant::now();
        let (toc, segments) = index(&self.text, config);
        Book {
            path: self.path.clone(),
            file_size: self.file_size,
            encoding: self.encoding.clone(),
            had_decode_errors: self.had_decode_errors,
            text: self.text.clone(),
            toc,
            segments,
            load_time: started.elapsed(),
        }
    }

    /// 这一段是否是一章的结尾（后面是新的目录条目，或者是全书最后一段）。
    /// 超长章节切出来的前几段不算。
    pub fn ends_chapter(&self, segment: usize) -> bool {
        match self.segments.get(segment + 1) {
            None => true,
            Some(next) => self.toc.get(next.toc_index).is_some_and(|e| e.offset == next.range.start),
        }
    }

    pub fn segment_text(&self, index: usize) -> &str {
        &self.text[self.segments[index].range.clone()]
    }

    /// 包含该偏移的段。
    pub fn segment_at(&self, offset: usize) -> usize {
        self.segments.partition_point(|s| s.range.start <= offset).saturating_sub(1)
    }

    /// 该偏移所在的目录条目（最后一个起点不晚于它的条目）。
    pub fn toc_at(&self, offset: usize) -> usize {
        self.toc.partition_point(|e| e.offset <= offset).saturating_sub(1)
    }

    /// 段内的标题范围（绝对偏移），供排版时单独成行。
    pub fn headings_in(&self, segment: usize) -> Vec<Range<usize>> {
        let range = &self.segments[segment].range;
        let first = self.toc.partition_point(|e| e.title_start < range.start);
        self.toc[first..]
            .iter()
            .take_while(|e| e.title_start < range.end)
            .filter(|e| e.title_end > e.title_start)
            .map(|e| e.title_start..e.title_end)
            .collect()
    }

    /// 全书进度 0.0..=1.0。
    pub fn progress(&self, offset: usize) -> f64 {
        if self.text.is_empty() { 0.0 } else { offset.min(self.text.len()) as f64 / self.text.len() as f64 }
    }

    /// 章节数（不含卷首、卷名）。
    pub fn chapter_count(&self) -> usize {
        self.toc.iter().filter(|e| !matches!(e.kind, EntryKind::Front | EntryKind::Volume)).count()
    }

    /// 把任意偏移收拢到合法的字符边界上（文件变了或设置被手改时用）。
    pub fn clamp_offset(&self, offset: usize) -> usize {
        let mut o = offset.min(self.text.len());
        while !self.text.is_char_boundary(o) {
            o -= 1;
        }
        o
    }
}

/// 识别目录并分段。没有识别到任何标题时按长度切成若干“部分”。
fn index(text: &str, config: &TocConfig) -> (Vec<TocEntry>, Vec<Segment>) {
    let mut toc = toc::detect_with(text, config);
    if toc.is_empty() {
        toc = split_parts(text);
    }
    let segments = build_segments(text, &toc);
    (toc, segments)
}

/// 没有识别到任何标题时，按长度切成若干“部分”，让目录仍然可用。
fn split_parts(text: &str) -> Vec<TocEntry> {
    let mut entries = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let end = cut_point(text, start, start + MAX_SEGMENT_BYTES);
        entries.push(TocEntry {
            offset: start,
            title_start: start,
            title_end: start,
            title: format!("第 {} 部分", entries.len() + 1),
            kind: EntryKind::Part,
            number: Some(entries.len() as u32 + 1),
        });
        start = end;
    }
    entries
}

fn build_segments(text: &str, toc: &[TocEntry]) -> Vec<Segment> {
    let mut segments = Vec::with_capacity(toc.len());
    let mut i = 0;
    while i < toc.len() {
        let start = toc[i].offset;
        let first = i;
        // 太短的条目（只有一行卷名之类）和后面的条目合成一段。
        let mut end = toc.get(i + 1).map_or(text.len(), |e| e.offset);
        while end - start < MIN_SEGMENT_BYTES && i + 1 < toc.len() {
            i += 1;
            end = toc.get(i + 1).map_or(text.len(), |e| e.offset);
        }
        let mut piece = start;
        while piece < end {
            // 剩下的放得下就整段收下；只有超长时才找换行切开，否则以行内标题结尾的章节会被切出一小截尾巴。
            let piece_end = if end - piece <= MAX_SEGMENT_BYTES {
                end
            } else {
                cut_point(text, piece, piece + MAX_SEGMENT_BYTES).min(end)
            };
            segments.push(Segment { range: piece..piece_end, toc_index: if piece == start { first } else { toc_index_at(toc, piece) } });
            piece = piece_end;
        }
        i += 1;
    }
    if segments.is_empty() {
        segments.push(Segment { range: 0..text.len(), toc_index: 0 });
    }
    segments
}

fn toc_index_at(toc: &[TocEntry], offset: usize) -> usize {
    toc.partition_point(|e| e.offset <= offset).saturating_sub(1)
}

/// 在 `limit` 附近找切分点：优先切在最后一个换行之后，找不到就切在字符边界上。
fn cut_point(text: &str, start: usize, limit: usize) -> usize {
    if limit >= text.len() {
        return text.len();
    }
    let window_start = limit.saturating_sub(MAX_SEGMENT_BYTES / 4).max(start + 1);
    if let Some(i) = text.as_bytes()[window_start..limit].iter().rposition(|&b| b == b'\n') {
        return window_start + i + 1;
    }
    let mut cut = limit;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_volume_line_merges_into_next_segment() {
        let body = "　　正文正文正文正文正文。\n".repeat(40);
        let text = format!("第一卷 风起\n第一章 甲\n{body}第二章 乙\n{body}");
        let book = Book::from_text(text);
        assert_eq!(book.toc.len(), 3);
        assert_eq!(book.segments.len(), 2);
        assert_eq!(book.segments[0].toc_index, 0);
        assert_eq!(book.segments[1].toc_index, 2);
        assert_eq!(book.headings_in(0).len(), 2);
        assert_eq!(book.toc_at(book.segments[1].range.start + 5), 2);
    }

    #[test]
    fn long_text_without_headings_is_split() {
        let line = "没有章节标题的长文本，一行又一行。\n";
        let text = line.repeat(MAX_SEGMENT_BYTES * 3 / line.len());
        let book = Book::from_text(text.clone());
        assert!(book.segments.len() >= 3);
        assert_eq!(book.toc.len(), book.segments.len());
        assert!(book.segments.iter().all(|s| s.range.len() <= MAX_SEGMENT_BYTES));
        assert!(book.segments.iter().all(|s| text[..s.range.end].ends_with('\n')));
        let total: usize = book.segments.iter().map(|s| s.range.len()).sum();
        assert_eq!(total, text.len());
    }

    #[test]
    fn chapter_ending_mid_line_is_not_split() {
        // 第二章接在第一章最后一段的句末，第一章的结尾不在换行处。
        let body = "　　正文正文正文正文正文。\n".repeat(40);
        let text = format!("第一章 甲\n{body}　　最后一段。第二章 乙\n{body}");
        let book = Book::from_text(text);
        assert_eq!(book.segments.len(), 2);
        assert!(book.text[book.segments[0].range.clone()].ends_with("最后一段。"));
    }

    #[test]
    fn chapter_end_only_after_last_part_of_a_chapter() {
        // 第一章超过单段上限，被切成两段；只有第二段是章尾。
        let long = "　　很长的一章里的一行正文。\n".repeat(MAX_SEGMENT_BYTES / 40 + 100);
        let book = Book::from_text(format!("第一章 甲\n{long}第二章 乙\n正文。\n"));
        assert_eq!(book.segments.len(), 3);
        assert!(!book.ends_chapter(0));
        assert!(book.ends_chapter(1));
        assert!(book.ends_chapter(2));
    }

    #[test]
    fn retoc_keeps_text_and_changes_entries() {
        let book = Book::from_text("第一章 甲\n正文。\n※第二话※\n正文。\n".into());
        assert_eq!(book.toc.len(), 1);
        let config = TocConfig { rules: vec![crate::TocRule { pattern: "※第.话※".into(), ..Default::default() }], ..Default::default() };
        let rebuilt = book.retoc(&config);
        assert_eq!(rebuilt.text, book.text);
        assert_eq!(rebuilt.toc.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["第一章 甲", "※第二话※"]);
    }

    #[test]
    fn segment_lookup() {
        let body = "　　正文。\n".repeat(100);
        let book = Book::from_text(format!("第一章 甲\n{body}第二章 乙\n{body}"));
        let second = book.segments[1].range.start;
        assert_eq!(book.segment_at(0), 0);
        assert_eq!(book.segment_at(second - 1), 0);
        assert_eq!(book.segment_at(second), 1);
        assert_eq!(book.segment_at(book.text.len()), 1);
    }
}
