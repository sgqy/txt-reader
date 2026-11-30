//! 全文搜索子窗口（非模态）。
//!
//! 输入文字或正则表达式，按回车或点“搜索”；结果列表里选中一条就在主窗口跳过去并选中匹配文字。
//! 连续在结果里跳只记一次前进后退历史，后退直接回到搜索前的位置。
//! 搜索在后台线程里跑（50 MB 约 0.7 秒），可以随时重新搜索，旧的会被取消。

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use reader_core::search::{self, Hit, Query};
use wxdragon::dialogs::{Dialog, DialogStyle};
use wxdragon::prelude::*;
use wxdragon::widgets::list_ctrl::ListColumnFormat;

use crate::reader::{JumpKind, with_reader};
use crate::sysfont;

/// 结果上限：太常见的词（如“的”）会有上百万处，列出来没有意义。
const MAX_HITS: usize = 50_000;
/// 后台线程回报进度的最短间隔。
const PROGRESS_INTERVAL: Duration = Duration::from_millis(150);
const HELP: &str = "按回车开始搜索。搜索的是显示出来的文字：硬截断的行已接回、替换规则已生效。";

struct Row {
    hit: Hit,
    chapter: String,
}

pub struct SearchWindow {
    dialog: Dialog,
    query: TextCtrl,
    regex: CheckBox,
    case_sensitive: CheckBox,
    status: StaticText,
    list: ListCtrl,
    rows: Rc<RefCell<Vec<Row>>>,
    /// 每次开始搜索加一；后台结果据此丢弃过期的。
    generation: Cell<u64>,
    cancel: RefCell<Arc<AtomicBool>>,
}

/// 在主线程里拿到搜索窗口（后台线程的回调用）。
fn with_window(f: impl FnOnce(&SearchWindow)) {
    if let Some(w) = with_reader(|r| r.search_window()).flatten() {
        f(&w);
    }
}

/// 从后台线程把一段工作交回主线程。
fn post(f: impl FnOnce(&SearchWindow) + Send + 'static) {
    call_after(Box::new(move || with_window(f)));
    wake_up_idle();
}

impl SearchWindow {
    pub fn new(parent: &Frame) -> Rc<SearchWindow> {
        let dialog = Dialog::builder(parent, "全文搜索")
            .with_style(DialogStyle::DefaultDialogStyle | DialogStyle::ResizeBorder)
            .with_size(720, 560)
            .build();
        sysfont::set_ui_font(&dialog);

        let query = TextCtrl::builder(&dialog).with_style(TextCtrlStyle::ProcessEnter).build();
        let go = Button::builder(&dialog).with_label("搜索").build();
        let regex = CheckBox::builder(&dialog).with_label("正则表达式").build();
        let case_sensitive = CheckBox::builder(&dialog).with_label("区分大小写").build();
        let status = StaticText::builder(&dialog).with_label(HELP).build();
        let list = ListCtrl::builder(&dialog)
            .with_style(ListCtrlStyle::Report | ListCtrlStyle::Virtual | ListCtrlStyle::SingleSel)
            .build();
        list.insert_column(0, "章节", ListColumnFormat::Left, 220);
        list.insert_column(1, "内容", ListColumnFormat::Left, 620);

        let row1 = BoxSizer::builder(Orientation::Horizontal).build();
        row1.add(&query, 1, SizerFlag::AlignCenterVertical | SizerFlag::Right, 6);
        row1.add(&go, 0, SizerFlag::AlignCenterVertical, 0);
        let row2 = BoxSizer::builder(Orientation::Horizontal).build();
        row2.add(&regex, 0, SizerFlag::Right, 16);
        row2.add(&case_sensitive, 0, SizerFlag::All, 0);
        let main = BoxSizer::builder(Orientation::Vertical).build();
        main.add_sizer(&row1, 0, SizerFlag::Expand | SizerFlag::All, 8);
        main.add_sizer(&row2, 0, SizerFlag::Left | SizerFlag::Right, 8);
        main.add(&status, 0, SizerFlag::Expand | SizerFlag::All, 8);
        main.add(&list, 1, SizerFlag::Expand | SizerFlag::Left | SizerFlag::Right | SizerFlag::Bottom, 8);
        dialog.set_sizer(main, true);

        let window = Rc::new(SearchWindow {
            dialog,
            query,
            regex,
            case_sensitive,
            status,
            list,
            rows: Rc::new(RefCell::new(Vec::new())),
            generation: Cell::new(0),
            cancel: RefCell::new(Arc::new(AtomicBool::new(false))),
        });
        window.bind(&go);
        window
    }

    fn bind(self: &Rc<Self>, go: &Button) {
        let rows = self.rows.clone();
        self.list.set_virtual_text_callback(move |item, col| {
            let rows = rows.borrow();
            let Some(row) = rows.get(item as usize) else { return String::new() };
            match col {
                0 => row.chapter.clone(),
                _ => format!("{}【{}】{}", row.hit.before, row.hit.matched, row.hit.after),
            }
        });

        let weak: Weak<SearchWindow> = Rc::downgrade(self);
        let w = weak.clone();
        self.query.on_enter_pressed(move |_| {
            if let Some(w) = w.upgrade() {
                w.start();
            }
        });
        let w = weak.clone();
        go.on_click(move |_| {
            if let Some(w) = w.upgrade() {
                w.start();
            }
        });
        let w = weak.clone();
        self.list.on_item_selected(move |event| {
            if let Some(w) = w.upgrade() {
                w.jump_to(event.get_item_index());
            }
        });
        // 关闭只是隐藏，下次打开还能看到上次的结果。
        let w = weak.clone();
        self.dialog.on_close(move |event| {
            if let Some(w) = w.upgrade() {
                w.dialog.show(false);
            }
            event.skip(false);
        });
        let w = weak;
        self.dialog.on_char_hook(move |event| {
            if let Some(w) = w.upgrade() {
                event.skip(!crate::reader::hide_on_escape(&w.dialog, &event));
            }
        });
    }

    /// 显示窗口。`initial` 非空时用它作为搜索内容（主窗口里选中的文字）。
    pub fn present(&self, initial: &str) {
        if !initial.is_empty() && !initial.contains('\n') {
            self.query.set_value(initial);
        }
        self.dialog.show(true);
        self.dialog.raise();
        self.query.set_focus();
        self.query.select_all();
    }

    /// 换书或关书：取消搜索，清空结果。
    pub fn book_changed(&self) {
        self.cancel.borrow().store(true, Ordering::Relaxed);
        self.generation.set(self.generation.get() + 1);
        self.set_rows(Vec::new());
        self.status.set_label("已换书，请重新搜索。");
    }

    fn set_rows(&self, rows: Vec<Row>) {
        let count = rows.len();
        *self.rows.borrow_mut() = rows;
        self.list.set_item_count(count as i64);
        self.list.refresh(true, None);
    }

    fn start(&self) {
        let query = Query {
            text: self.query.get_value(),
            regex: self.regex.is_checked(),
            case_sensitive: self.case_sensitive.is_checked(),
        };
        let re = match query.compile() {
            Ok(re) => re,
            Err(e) => {
                self.status.set_label(&format!("搜索内容有误：{e}"));
                return;
            }
        };
        let Some(ctx) = with_reader(|r| r.render_context()).flatten() else {
            self.status.set_label("没有打开的书。");
            return;
        };

        self.cancel.borrow().store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        *self.cancel.borrow_mut() = cancel.clone();
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.set_rows(Vec::new());
        self.status.set_label("正在搜索…");

        std::thread::spawn(move || {
            let started = Instant::now();
            let mut last_report = Instant::now();
            let outcome = search::search(&ctx.book, ctx.opts, &ctx.replacer, &re, MAX_HITS, &cancel, |done, total| {
                if last_report.elapsed() >= PROGRESS_INTERVAL {
                    last_report = Instant::now();
                    let percent = done * 100 / total.max(1);
                    post(move |w| w.on_progress(generation, percent));
                }
            });
            if outcome.cancelled {
                return;
            }
            let book = &ctx.book;
            let rows: Vec<Row> = outcome
                .hits
                .into_iter()
                .map(|hit| Row { chapter: book.toc.get(book.toc_at(hit.src)).map(|e| e.title.clone()).unwrap_or_default(), hit })
                .collect();
            let truncated = outcome.truncated;
            let elapsed = started.elapsed();
            post(move |w| w.on_finished(generation, rows, truncated, elapsed));
        });
    }

    fn on_progress(&self, generation: u64, percent: usize) {
        if generation == self.generation.get() {
            self.status.set_label(&format!("正在搜索… {percent}%"));
        }
    }

    fn on_finished(&self, generation: u64, rows: Vec<Row>, truncated: bool, elapsed: Duration) {
        if generation != self.generation.get() {
            return;
        }
        let count = rows.len();
        self.set_rows(rows);
        let mut label = if count == 0 { "没有找到。".to_string() } else { format!("共 {count} 处") };
        if truncated {
            label = format!("结果太多，只列出前 {MAX_HITS} 处");
        }
        self.status.set_label(&format!("{label}（用时 {:.1} 秒）", elapsed.as_secs_f64()));
    }

    fn jump_to(&self, index: i32) {
        let target = {
            let rows = self.rows.borrow();
            usize::try_from(index).ok().and_then(|i| rows.get(i)).map(|r| (r.hit.src, r.hit.matched.clone()))
        };
        if let Some((src, matched)) = target {
            with_reader(|r| r.jump(src, JumpKind::Search, Some(&matched)));
        }
    }
}
