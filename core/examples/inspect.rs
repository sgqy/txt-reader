//! 查看一个 txt 的识别结果：编码、目录、分段。
//!
//! cargo run -p reader-core --release --example inspect -- <文件> [起始段号] [段数]

use reader_core::{Book, RenderOptions, Replacer, render};

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next() else {
        eprintln!("用法：inspect <文件> [起始段号] [段数]");
        std::process::exit(2);
    };
    let first: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let count: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(10);

    let book = Book::open(path.as_ref(), &Default::default()).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    println!(
        "编码 {}，{} 字节，目录 {} 条，分段 {} 段，用时 {:.0?}",
        book.encoding,
        book.file_size,
        book.toc.len(),
        book.segments.len(),
        book.load_time
    );
    for (i, seg) in book.segments.iter().enumerate().skip(first).take(count) {
        let r = render(&book.text, seg.range.clone(), &book.headings_in(i), RenderOptions::default(), &Replacer::default());
        let head: String = r.text.chars().take(30).collect::<String>().replace('\n', "⏎");
        println!(
            "段 {i:>5}  {:>9}..{:<9} 目录 {:>4} {:<24} 显示 {:>6} 单位 截断 {:>4}  {head}",
            seg.range.start,
            seg.range.end,
            seg.toc_index,
            book.toc[seg.toc_index].title,
            r.units,
            r.wrap_width.map_or("-".into(), |w| w.to_string())
        );
    }
}
