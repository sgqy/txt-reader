//! 超长 txt 小说阅读器。
//!
//! 主窗口只有标题栏、菜单栏、阅读区、可隐藏的章节列表和状态栏；
//! 文本加载、章节识别、排版在 `reader-core` 里，与界面无关。
//! 设置和阅读进度保存在 exe 同目录的 `txt-reader.toml`。
//!
//! 用法：txt-reader.exe [文件.txt]

#![windows_subsystem = "windows"]

mod bookmark_window;
mod debuglog;
mod menu;
mod page_view;
mod reader;
mod replace_rules_dialog;
mod rule_list;
mod search_window;
mod sysfont;
mod toc_rules_dialog;

fn main() {
    let initial = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    if let Err(e) = wxdragon::main(move |_| reader::launch(initial)) {
        eprintln!("启动失败：{e}");
        std::process::exit(1);
    }
}
