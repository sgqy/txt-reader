//! txt-reader 中与界面无关的部分：编码识别、章节识别、分段、排版整理、设置读写。
//!
//! 全部以“解码后文本的 UTF-8 字节偏移”作为位置单位；
//! 只有 [`render::Rendered`] 额外提供文本框使用的 UTF-16 位置。

pub mod book;
pub mod decode;
pub mod render;
pub mod settings;
pub mod toc;

pub use book::{Book, LoadError, Segment};
pub use render::{RenderOptions, Rendered, render};
pub use settings::{BookProgress, Settings};
pub use toc::{EntryKind, TocEntry};
