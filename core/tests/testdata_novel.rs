//! 用 `tools/gen-novel` 生成的 50MB 测试小说检验章节识别和排版。
//! 测试数据不在仓库里；文件不存在时跳过。生成方法：
//!   cargo run -p gen-novel --release
//! 建议用 release 跑：cargo test -p reader-core --release -- --nocapture

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use reader_core::{Book, EntryKind, RenderOptions, Replacer, render};

const BOM_LEN: usize = 3;

struct Truth {
    title_start: usize,
    kind: String,
    title: String,
    flags: String,
}

fn testdata() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../testdata/novel-50mb.txt")
}

fn load_truth(path: &Path) -> Vec<Truth> {
    let text = std::fs::read_to_string(path.with_extension("truth.tsv")).expect("缺少 truth.tsv");
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let cols: Vec<&str> = l.split('\t').collect();
            Truth {
                title_start: cols[0].parse::<usize>().unwrap() - BOM_LEN,
                kind: cols[1].to_string(),
                title: cols[3].to_string(),
                flags: cols.get(4).unwrap_or(&"").to_string(),
            }
        })
        .collect()
}

#[test]
fn generated_novel() {
    let path = testdata();
    if !path.exists() {
        eprintln!("跳过：{} 不存在", path.display());
        return;
    }
    let started = Instant::now();
    let book = Book::open(&path, &Default::default()).expect("打开测试小说");
    eprintln!(
        "加载 {:.1} MiB，编码 {}，目录 {} 条，分段 {} 段，用时 {:.2?}",
        book.file_size as f64 / 1048576.0,
        book.encoding,
        book.toc.len(),
        book.segments.len(),
        started.elapsed()
    );
    assert_eq!(book.encoding, "UTF-8 BOM");

    let truth = load_truth(&path);
    let detected: HashSet<usize> =
        book.toc.iter().filter(|e| e.kind != EntryKind::Front).map(|e| e.title_start).collect();
    let expected: HashSet<usize> = truth.iter().map(|t| t.title_start).collect();

    let missed: Vec<&Truth> = truth.iter().filter(|t| !detected.contains(&t.title_start)).collect();
    let false_pos: Vec<_> = book
        .toc
        .iter()
        .filter(|e| e.kind != EntryKind::Front && !expected.contains(&e.title_start))
        .collect();
    let clean_missed = missed.iter().filter(|t| !t.flags.contains("typo")).count();
    let typo_total = truth.iter().filter(|t| t.flags.contains("typo")).count();
    let typo_missed = missed.iter().filter(|t| t.flags.contains("typo")).count();

    eprintln!(
        "标注 {} 条：漏识别 {}（其中错字标题 {}/{}），误识别 {}",
        truth.len(),
        missed.len(),
        typo_missed,
        typo_total,
        false_pos.len()
    );
    for t in missed.iter().take(15) {
        eprintln!("  漏：{} [{}] {}  {}", t.title_start, t.kind, t.title, t.flags);
    }
    for e in false_pos.iter().take(15) {
        let ctx: String = book.text[e.offset..].chars().take(40).collect();
        eprintln!("  误：{} {:?} {:?}", e.title_start, e.title, ctx);
    }

    // 标题文字（规整前）应与标注一致。
    let by_start: std::collections::HashMap<usize, &str> =
        book.toc.iter().map(|e| (e.title_start, &book.text[e.title_start..e.title_end])).collect();
    let mut wrong_title = 0;
    for t in &truth {
        if let Some(found) = by_start.get(&t.title_start)
            && *found != t.title.trim_end()
        {
            wrong_title += 1;
            if wrong_title <= 10 {
                eprintln!("  标题不符：期望 {:?}，得到 {:?}", t.title, found);
            }
        }
    }
    eprintln!("标题文字不符 {wrong_title} 条");

    assert_eq!(clean_missed, 0, "无错字的标题不应漏识别");
    assert!(false_pos.is_empty(), "不应有误识别");
    assert!(typo_missed * 4 <= typo_total, "错字标题识别率过低");
    assert!(wrong_title * 100 <= truth.len(), "标题截取错误过多");

    // 每一段都应以目录条目开头（除非是超长章节切出来的后续部分），不应有零碎的小段。
    for (i, seg) in book.segments.iter().enumerate() {
        let starts_entry = book.toc.iter().any(|e| e.offset == seg.range.start);
        let continues_long_chapter = i > 0 && book.segments[i - 1].range.len() > reader_core::book::MAX_SEGMENT_BYTES / 2;
        assert!(starts_entry || continues_long_chapter, "第 {i} 段 {:?} 不在章节开头", seg.range);
    }

    // 全书排版一遍：检查耗时、换行和不可见字符。
    let started = Instant::now();
    let opts = RenderOptions::default();
    let mut total_units = 0;
    let mut wrapped_segments = 0;
    for i in 0..book.segments.len() {
        let r = render(&book.text, book.segments[i].range.clone(), &book.headings_in(i), opts, &Replacer::default());
        assert!(!r.text.contains(['\r', '\0', '\u{200B}']), "第 {i} 段含有未清理的字符");
        assert_eq!(r.units, r.text.encode_utf16().count());
        total_units += r.units;
        wrapped_segments += usize::from(r.wrap_width.is_some());
    }
    eprintln!(
        "整理排版全部 {} 段用时 {:.2?}，共 {} 个 UTF-16 单位，识别出硬截断的段 {}",
        book.segments.len(),
        started.elapsed(),
        total_units,
        wrapped_segments
    );

    // 全文搜索：普通文本和正则各一次。
    use reader_core::search::{Query, search};
    use std::sync::atomic::AtomicBool;
    for (text, regex) in [("推开了房门", false), (r"第[一二三四五六七八九十]+次来到\S{2,4}了", true)] {
        let started = Instant::now();
        let re = Query { text: text.into(), regex, case_sensitive: true }.compile().unwrap();
        let out = search(&book, opts, &Replacer::default(), &re, 100_000, &AtomicBool::new(false), |_, _| {});
        eprintln!("搜索 {text:?}：{} 处，用时 {:.2?}", out.hits.len(), started.elapsed());
        assert!(!out.hits.is_empty() && !out.truncated);
        // 每个结果都能在对应段里按原文位置找回。
        let hit = &out.hits[out.hits.len() / 2];
        let r = render(&book.text, book.segments[hit.segment].range.clone(), &book.headings_in(hit.segment), opts, &Replacer::default());
        let found = r.find_near(&hit.matched, r.to_disp(hit.src)).expect("找回匹配");
        assert_eq!(found.start, hit.disp);
    }
}
