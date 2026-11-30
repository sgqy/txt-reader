//! txt-reader 中与界面无关的部分：编码识别、章节识别（含自定义规则）、分段、排版整理、
//! 折行与连续滚动、替换规则、全文搜索、前进后退、设置与书签读写。
//!
//! 全部以“解码后文本的 UTF-8 字节偏移”作为位置单位；
//! 只有排版结果（[`render::Rendered`]、[`layout::Laid`]）内部另用显示文字里的位置。

pub mod book;
pub mod decode;
pub mod flow;
pub mod history;
pub mod layout;
pub mod render;
pub mod replace;
pub mod search;
pub mod settings;
pub mod toc;

pub use book::{Book, LoadError, Segment};
pub use history::History;
pub use render::{ChapterEnd, RenderOptions, Rendered, render};
pub use replace::{ReplaceRule, Replacer};
pub use settings::{BookProgress, Bookmark, Settings};
pub use toc::{EntryKind, RuleKind, TocConfig, TocEntry, TocRule};
