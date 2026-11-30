//! 全文搜索。
//!
//! 在排版后的显示文字里找，结果和看到的一致：硬截断的行已经接回原段落，替换规则也已应用。
//! 代价是要把全书排一遍（50 MB 约 0.2 秒），所以放在后台线程里跑，可以中途取消。

use std::sync::atomic::{AtomicBool, Ordering};

use regex::{Regex, RegexBuilder};

use crate::book::Book;
use crate::render::{RenderOptions, render};
use crate::replace::Replacer;

/// 匹配前后各取多少字作上下文。
const CONTEXT_BEFORE: usize = 16;
const CONTEXT_AFTER: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    /// 按正则表达式搜索；否则按普通文本。
    pub regex: bool,
    pub case_sensitive: bool,
}

impl Query {
    pub fn compile(&self) -> Result<Regex, String> {
        if self.text.is_empty() {
            return Err("搜索内容为空".into());
        }
        let pattern = if self.regex { self.text.clone() } else { regex::escape(&self.text) };
        RegexBuilder::new(&pattern).case_insensitive(!self.case_sensitive).build().map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub segment: usize,
    /// 匹配起点对应的原文字节偏移（段落内按比例估算）。
    pub src: usize,
    /// 匹配在该段显示文字中的起点（UTF-16）。
    pub disp: usize,
    /// 匹配到的文字。
    pub matched: String,
    /// 匹配前后同一段落里的文字。
    pub before: String,
    pub after: String,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub hits: Vec<Hit>,
    /// 结果超过上限，后面的没有收集。
    pub truncated: bool,
    pub cancelled: bool,
}

/// 搜索全书。`progress(已完成段数, 总段数)` 每处理一段调用一次；`cancel` 置位后尽快返回。
pub fn search(
    book: &Book,
    opts: RenderOptions,
    replacer: &Replacer,
    re: &Regex,
    limit: usize,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, usize),
) -> Outcome {
    let mut outcome = Outcome::default();
    let total = book.segments.len();
    for (index, seg) in book.segments.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            outcome.cancelled = true;
            return outcome;
        }
        let rendered = render(&book.text, seg.range.clone(), &book.headings_in(index), opts, replacer);
        let text = rendered.text.as_str();
        // 逐个匹配累加 UTF-16 位置，避免每次从头数。
        let (mut byte, mut units) = (0usize, 0usize);
        for m in re.find_iter(text).filter(|m| !m.is_empty()) {
            if outcome.hits.len() >= limit {
                outcome.truncated = true;
                return outcome;
            }
            units += text[byte..m.start()].encode_utf16().count();
            byte = m.start();
            outcome.hits.push(Hit {
                segment: index,
                src: rendered.to_src(units),
                disp: units,
                matched: m.as_str().to_string(),
                before: context_before(&text[..m.start()]),
                after: context_after(&text[m.end()..]),
            });
        }
        progress(index + 1, total);
    }
    outcome
}

fn context_before(text: &str) -> String {
    let line = text.rsplit('\n').next().unwrap_or("");
    let chars: Vec<char> = line.chars().collect();
    let start = chars.len().saturating_sub(CONTEXT_BEFORE);
    chars[start..].iter().collect::<String>().trim_start_matches(crate::toc::is_blank).to_string()
}

fn context_after(text: &str) -> String {
    text.split('\n').next().unwrap_or("").chars().take(CONTEXT_AFTER).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str, query: &str, regex: bool, limit: usize) -> Outcome {
        let book = Book::from_text(text.to_string());
        let re = Query { text: query.into(), regex, case_sensitive: false }.compile().unwrap();
        search(&book, RenderOptions::default(), &Replacer::default(), &re, limit, &AtomicBool::new(false), |_, _| {})
    }

    #[test]
    fn finds_text_split_by_hard_wrap() {
        // 每 20 字硬截断一行，“房门”正好被切开；排版后接回同一段，能搜到。
        let filler = "山风呼啸而过，远处传来几声犬吠，街上行人渐渐稀少。".repeat(4);
        let para = format!("　　{}林凡推开了房门，走了出去。{}", &filler[..filler.len() - 3 * 7], filler);
        let chars: Vec<char> = para.chars().collect();
        let split_at = chars.iter().position(|&c| c == '房').unwrap() + 1;
        let pad = (20 - split_at % 20) % 20; // 让“房”落在一行的最后
        let para: String = "　".repeat(pad).chars().chain(chars).collect();
        let wrapped: Vec<String> = para.chars().collect::<Vec<_>>().chunks(20).map(|c| c.iter().collect()).collect();
        assert!(wrapped.iter().any(|l| l.ends_with('房')));
        let text = format!("第一章 甲\n{}\n", wrapped.join("\n"));
        let out = run(&text, "房门", false, 10);
        assert_eq!(out.hits.len(), 1);
        let hit = &out.hits[0];
        assert_eq!(hit.matched, "房门");
        assert!(hit.before.ends_with("林凡推开了"));
        assert!(hit.after.starts_with("，走了出去。"));
    }

    #[test]
    fn regex_case_and_limit() {
        // 第一章要长于最短段长，才不会和第二章并成一段。
        let body = "　　正文正文正文。\n".repeat(30);
        let text = format!("第一章 甲\nAbc abc ABC。\n{body}第二章 乙\n第3次，第12次。\n");
        let text = text.as_str();
        assert_eq!(run(text, "abc", false, 10).hits.len(), 3);
        let out = run(text, r"第\d+次", true, 10);
        assert_eq!(out.hits.iter().map(|h| h.matched.as_str()).collect::<Vec<_>>(), ["第3次", "第12次"]);
        assert_eq!(out.hits[0].segment, 1);
        let out = run(text, "abc", false, 2);
        assert!(out.truncated);
        assert_eq!(out.hits.len(), 2);
    }

    #[test]
    fn hit_positions_map_to_source() {
        let text = "第一章 甲\n第一段。\n林凡在这里。\n";
        let out = run(text, "林凡", false, 10);
        assert_eq!(out.hits[0].src, text.find("林凡").unwrap());
    }

    #[test]
    fn cancel_stops_early() {
        let book = Book::from_text("第一章 甲\n正文。\n".into());
        let re = Query { text: "正".into(), regex: false, case_sensitive: true }.compile().unwrap();
        let out = search(&book, RenderOptions::default(), &Replacer::default(), &re, 10, &AtomicBool::new(true), |_, _| {});
        assert!(out.cancelled);
        assert!(out.hits.is_empty());
    }

    #[test]
    fn bad_regex_is_reported() {
        assert!(Query { text: "(".into(), regex: true, case_sensitive: true }.compile().is_err());
        assert!(Query { text: "(".into(), regex: false, case_sensitive: true }.compile().is_ok());
    }
}
