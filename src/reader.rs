//! 主窗口：标题栏、菜单栏、只读文本框、可隐藏的章节列表、状态栏。
//!
//! 文本框一次只显示一段（通常是一章）；滚到段尾继续向下（滚轮、PgDn、空格、↓）自动接下一段，
//! 滚到段首继续向上接上一段的末尾。复杂功能以后做成子窗口，这里只负责阅读本身。
//!
//! 状态放在 `RefCell` 里。wx 的不少调用会同步触发事件（例如选中列表项），
//! 所以调用 wx 之前一律先结束对状态的借用。

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reader_core::settings::{self, BookProgress, Settings};
use reader_core::{
    Book, Bookmark, EntryKind, History, LoadError, RenderOptions, Rendered, ReplaceRule, Replacer, TocEntry, render,
};
use wxdragon::dnd::FileDropTarget;
use wxdragon::prelude::*;
use wxdragon::widgets::list_ctrl::{ListColumnFormat, ListItemState};
use wxdragon::widgets::textctrl::TextAttr;

use crate::bookmark_window::BookmarkWindow;
use crate::debuglog::dlog;
use crate::menu::{self, CHAPTER_ENDS, SPACINGS, ids};
use crate::search_window::SearchWindow;
use crate::sysfont;
use crate::textbox::{Scroll, TextBox};

const APP_NAME: &str = "TXT 阅读器";
/// 轮询阅读位置（更新状态栏和章节列表）的间隔。
const POLL_MS: i32 = 250;
/// 首次运行时的窗口大小（DIP，按系统缩放放大）。
const DEFAULT_WIDTH_DIP: i32 = 1100;
const DEFAULT_HEIGHT_DIP: i32 = 760;
/// 阅读位置有变化时，至多隔这么久写一次设置文件。
const AUTOSAVE: Duration = Duration::from_secs(10);
/// 滚动到头自动翻到相邻段后，这段时间内不再自动翻：
/// 避免一甩滚轮或按住 PgDn 时连跳好几章；GTK 刚换完文字时版面还没算完、
/// 滚动范围偏小，这段时间也让它算完，免得误判已到段尾。
const TURN_COOLDOWN: Duration = Duration::from_millis(400);
/// 状态栏临时消息的显示时长。
const FLASH_TIME: Duration = Duration::from_secs(3);
/// wxTEXT_ALIGNMENT_CENTRE。
const TEXT_ALIGNMENT_CENTRE: i32 = 2;
const HINT: &str = "用“文件 → 打开”（Ctrl+O），或把 txt 文件拖进窗口。";

thread_local! {
    static READER: RefCell<Option<Rc<Reader>>> = const { RefCell::new(None) };
}

/// 在主线程里取得主窗口对象。窗口还没建好或已关闭时返回 `None`。子窗口也通过它访问主窗口。
pub fn with_reader<R>(f: impl FnOnce(&Reader) -> R) -> Option<R> {
    let reader = READER.with(|r| r.borrow().clone());
    reader.map(|r| f(&r))
}

#[derive(Debug, Clone, Copy)]
enum Target {
    Start,
    End,
    /// 原文字节偏移。
    Src(usize),
}

/// 非模态子窗口按 Esc 时隐藏，并把焦点还给主窗口。返回是否处理了这个按键。
/// Windows 上对话框自带这个行为，GTK 上没有，所以统一自己处理。
pub fn hide_on_escape(dialog: &wxdragon::dialogs::Dialog, event: &WindowEventData) -> bool {
    let WindowEventData::Keyboard(key) = event else { return false };
    if key.get_key_code() != Some(WXK_ESCAPE) {
        return false;
    }
    dialog.show(false);
    with_reader(|r| {
        r.frame.raise();
        r.text.set_focus();
    });
    true
}

/// 跳转的来源。同一来源的连续跳转（例如在搜索结果里逐条看）只记一次历史，
/// 后退时直接回到开始跳转之前的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JumpKind {
    Toc,
    Search,
    Bookmark,
    Other,
}

/// 子窗口排版搜索结果时需要的东西：当前书和排版条件。
pub struct RenderContext {
    pub book: Arc<Book>,
    pub opts: RenderOptions,
    pub replacer: Arc<Replacer>,
}

struct View {
    segment: usize,
    rendered: Rendered,
    /// 首个可见行对应的原文偏移。
    top_src: usize,
    /// 首个可见行所在的目录条目；`None` 表示尚未计算。
    toc_index: Option<usize>,
}

struct State {
    settings: Settings,
    book: Option<Arc<Book>>,
    view: Option<View>,
    /// 由设置里的替换规则编译而来。
    replacer: Arc<Replacer>,
    history: History,
    /// 上一次跳转的来源；翻页、滚动后清空。
    last_jump: Option<JumpKind>,
    /// 每次打开文件加一；后台加载完成时用它丢弃过期结果。
    load_generation: u64,
    /// 每次按新规则重建目录加一；丢弃过期的重建结果。
    toc_generation: u64,
    last_turn: Instant,
    dirty: bool,
    last_save: Instant,
    font: Option<Font>,
    /// 状态栏临时消息的到期时间。
    flash_until: Option<Instant>,
}

pub struct Reader {
    frame: Frame,
    splitter: SplitterWindow,
    toc_list: ListCtrl,
    text: TextCtrl,
    status: StatusBar,
    menu_bar: MenuBar,
    timer: Timer<Frame>,
    /// 虚拟列表按需取文字，所以标签单独放一份，回调里只借用它。
    toc_labels: Rc<RefCell<Vec<String>>>,
    settings_path: Option<PathBuf>,
    /// 程序在同步列表选中项时置位，列表的选中事件据此忽略。
    syncing_toc: Cell<bool>,
    /// 不足一格的滚轮量（高精度滚轮、触控板）。
    wheel_remainder: Cell<i32>,
    /// 非模态子窗口，第一次打开时创建，关闭时只隐藏。
    search_window: RefCell<Option<Rc<SearchWindow>>>,
    bookmark_window: RefCell<Option<Rc<BookmarkWindow>>>,
    state: RefCell<State>,
}

/// 创建主窗口。`initial` 为命令行传入的文件；没有时重新打开上次读的书。
pub fn launch(initial: Option<PathBuf>) {
    let settings_path = settings::path_next_to_exe();
    let (settings, settings_error) = match &settings_path {
        Some(p) => Settings::load(p),
        None => (Settings::default(), None),
    };
    let win = settings.window.clone();
    let (replacer, rule_errors) = Replacer::compile(&settings.replace_rules);

    // 先换界面字体（Linux 上改 GTK 全局字体），再创建控件。
    sysfont::apply_ui_font();

    // 构造时的尺寸按 DIP（随系统缩放放大），之后 get_size/set_size 用的是物理像素。
    // 设置里保存的是物理像素，所以首次运行用 DIP 默认值，之后一律用 set_size 恢复。
    let frame = Frame::builder().with_title(APP_NAME).with_size(Size::new(DEFAULT_WIDTH_DIP, DEFAULT_HEIGHT_DIP)).build();
    if let (Some(x), Some(y)) = (win.x, win.y) {
        let display = Display::from_point(Point::new(x + 40, y + 20));
        let area = display.as_ref().map(Display::client_area).or_else(|| Display::new(0).map(|d| d.client_area()));
        let (w, h) = match area {
            Some(a) => (win.width.min(a.width), win.height.min(a.height)),
            None => (win.width, win.height),
        };
        if display.is_some() {
            frame.set_size_with_pos(x, y, w, h);
        } else {
            frame.set_size(Size::new(w, h));
            frame.centre();
        }
    } else {
        frame.centre();
    }

    frame.set_menu_bar(menu::build_menu_bar(&settings.recent));
    let menu_bar = frame.get_menu_bar().expect("菜单栏刚设置过");

    let status = StatusBar::builder(&frame).with_fields_count(4).with_status_widths(vec![-1, 130, 80, 200]).build();
    frame.set_existing_status_bar(Some(&status));

    let splitter = SplitterWindow::builder(&frame)
        .with_style(SplitterWindowStyle::LiveUpdate | SplitterWindowStyle::ThinSash)
        .build();
    splitter.set_minimum_pane_size(80);

    let toc_list = ListCtrl::builder(&splitter)
        .with_style(ListCtrlStyle::Report | ListCtrlStyle::Virtual | ListCtrlStyle::SingleSel | ListCtrlStyle::NoHeader)
        .build();
    toc_list.insert_column(0, "章节", ListColumnFormat::Left, win.toc_width);

    let text = TextCtrl::builder(&splitter)
        .with_style(TextCtrlStyle::MultiLine | TextCtrlStyle::ReadOnly | TextCtrlStyle::Rich2 | TextCtrlStyle::NoHideSel)
        .build();
    TextBox(&text).disable_font_binding();
    text.set_value(HINT);

    if win.toc_visible {
        splitter.split_vertically(&toc_list, &text, win.toc_width);
    } else {
        splitter.initialize(&text);
        toc_list.show(false);
    }

    let reader = Rc::new(Reader {
        timer: Timer::new(&frame),
        frame,
        splitter,
        toc_list,
        text,
        status,
        menu_bar,
        toc_labels: Rc::new(RefCell::new(Vec::new())),
        settings_path,
        syncing_toc: Cell::new(false),
        wheel_remainder: Cell::new(0),
        search_window: RefCell::new(None),
        bookmark_window: RefCell::new(None),
        state: RefCell::new(State {
            settings,
            book: None,
            view: None,
            replacer: Arc::new(replacer),
            history: History::default(),
            last_jump: None,
            load_generation: 0,
            toc_generation: 0,
            last_turn: Instant::now(),
            dirty: false,
            last_save: Instant::now(),
            font: None,
            flash_until: None,
        }),
    });
    READER.with(|r| *r.borrow_mut() = Some(reader.clone()));

    reader.sync_view_menu();
    reader.apply_font();
    reader.apply_ui_font();
    reader.bind_events();
    reader.set_status_ready();

    reader.frame.show(true);
    if win.maximized {
        reader.frame.maximize(true);
    }
    reader.text.set_focus();
    reader.timer.start(POLL_MS, false);

    if let Some(err) = settings_error {
        let msg = format!("设置文件读取失败，已改名为 .broken 并使用默认设置。\n{err}");
        reader.message(&msg, MessageDialogStyle::IconWarning);
    }
    if !rule_errors.is_empty() {
        let lines: Vec<String> = rule_errors.iter().map(|e| format!("第 {} 条：{}", e.index + 1, e.message)).collect();
        let msg = format!("以下替换规则有错误，已跳过：\n{}", lines.join("\n"));
        reader.message(&msg, MessageDialogStyle::IconWarning);
    }
    reader.update_nav_menu();

    let last = reader.state.borrow().settings.recent.first().cloned();
    if let Some(path) = initial.or(last.filter(|p| p.exists())) {
        reader.open(path);
    }
}

impl Reader {
    fn bind_events(&self) {
        self.frame.on_menu(|event| {
            with_reader(|r| r.on_menu(event.get_id()));
        });
        self.frame.on_close(|event| {
            with_reader(|r| r.on_close());
            event.skip(true);
        });
        self.timer.on_tick(|_| {
            with_reader(|r| r.on_tick());
        });

        // wxDragon 调用处理函数前会把事件设为“已跳过”（继续交给原生控件），
        // 自己处理了的事件必须显式 skip(false)，否则 RichEdit 会再滚一次。
        self.text.on_key_down(|event| {
            let handled = match &event {
                WindowEventData::Keyboard(key) => with_reader(|r| r.on_key(key)).unwrap_or(false),
                _ => false,
            };
            event.skip(!handled);
        });
        self.text.on_mouse_wheel(|event| {
            let handled = match &event {
                WindowEventData::MouseButton(m) => {
                    let (rotation, delta) = (m.event.get_wheel_rotation(), m.event.get_wheel_delta());
                    with_reader(|r| r.on_wheel(rotation, delta)).unwrap_or(false)
                }
                _ => false,
            };
            event.skip(!handled);
        });

        let labels = self.toc_labels.clone();
        self.toc_list.set_virtual_text_callback(move |item, _col| {
            labels.borrow().get(item as usize).cloned().unwrap_or_default()
        });
        self.toc_list.on_item_selected(|event| {
            let index = event.get_item_index();
            with_reader(|r| r.on_toc_selected(index));
        });
        // 列表本身收不到尺寸事件；分隔窗口改变大小或拖动分隔条后，等它排好子窗口再调整列宽。
        let fit_later = || {
            call_after(Box::new(|| {
                with_reader(|r| r.fit_toc_column());
            }));
            wake_up_idle();
        };
        self.splitter.on_size(move |event| {
            fit_later();
            event.skip(true);
        });
        self.splitter.on_sash_position_changed(move |event| {
            fit_later();
            event.skip(true);
        });

        accept_dropped_files(&self.text);
        accept_dropped_files(&self.toc_list);
    }

    // ------------------------------------------------------------------ 打开与关闭

    fn open(&self, path: PathBuf) {
        self.record_progress();
        let (generation, toc_config) = {
            let mut s = self.state.borrow_mut();
            s.load_generation += 1;
            (s.load_generation, s.settings.toc.clone())
        };
        self.status.set_status_text(&format!("正在打开 {} …", path.display()), 0);
        std::thread::spawn(move || {
            let result = Book::open(&path, &toc_config);
            call_after(Box::new(move || {
                with_reader(|r| r.on_loaded(generation, path, result));
            }));
            wake_up_idle();
        });
    }

    fn on_loaded(&self, generation: u64, path: PathBuf, result: Result<Book, LoadError>) {
        if self.state.borrow().load_generation != generation {
            return; // 期间又打开了别的文件
        }
        let book = match result {
            Ok(book) => Arc::new(book),
            Err(err) => {
                if let LoadError::Io(e) = &err
                    && e.kind() == std::io::ErrorKind::NotFound
                {
                    self.state.borrow_mut().settings.remove_recent(&path);
                    self.refresh_recent_menu();
                }
                self.set_status_ready();
                self.message(&format!("无法打开 {}\n\n{err}", path.display()), MessageDialogStyle::IconError);
                return;
            }
        };

        self.set_toc_list(&book);

        let offset = {
            let mut s = self.state.borrow_mut();
            let saved = s.settings.book(&path).map(|b| b.offset);
            s.settings.push_recent(&path);
            s.book = Some(book.clone());
            s.view = None;
            s.history.clear();
            s.last_jump = None;
            saved.map_or(0, |o| book.clamp_offset(o))
        };
        self.refresh_recent_menu();
        self.update_nav_menu();
        self.notify_book_changed();

        let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
        self.frame.set_title(&format!("{name} - {APP_NAME}"));
        let mut info = format!("{} · {}", book.encoding, human_size(book.file_size));
        if book.had_decode_errors {
            info.push_str(" · 有乱码");
        }
        self.status.set_status_text(&info, 3);

        self.show_segment(book.segment_at(offset), Target::Src(offset));
        self.text.set_focus();
        self.save_settings();
        self.flash(&format!(
            "已打开：{} 个目录条目，{} 段，用时 {:.0?}",
            book.toc.len(),
            book.segments.len(),
            book.load_time
        ));
    }

    fn close_book(&self) {
        self.record_progress();
        {
            let mut s = self.state.borrow_mut();
            s.book = None;
            s.view = None;
            s.load_generation += 1;
            s.history.clear();
            s.last_jump = None;
        }
        self.update_nav_menu();
        self.notify_book_changed();
        self.toc_labels.borrow_mut().clear();
        self.toc_list.set_item_count(0);
        self.toc_list.refresh(true, None);
        self.text.change_value(HINT);
        self.frame.set_title(APP_NAME);
        self.set_status_ready();
        self.save_settings();
    }

    fn set_toc_list(&self, book: &Book) {
        let has_volumes = book.toc.iter().any(|e| e.kind == EntryKind::Volume);
        *self.toc_labels.borrow_mut() = book.toc.iter().map(|e| toc_label(e, has_volumes)).collect();
        self.toc_list.set_item_count(book.toc.len() as i64);
        self.toc_list.refresh(true, None);
    }

    /// 章节规则变了：在后台用新规则重建当前书的目录，完成后换上，阅读位置不变。
    fn rebuild_toc(&self) {
        let Some(book) = self.book() else { return };
        let (load_generation, toc_generation, config) = {
            let mut s = self.state.borrow_mut();
            s.toc_generation += 1;
            (s.load_generation, s.toc_generation, s.settings.toc.clone())
        };
        self.status.set_status_text("正在重新识别章节…", 0);
        std::thread::spawn(move || {
            let rebuilt = book.retoc(&config);
            call_after(Box::new(move || {
                with_reader(|r| r.on_toc_rebuilt(load_generation, toc_generation, rebuilt));
            }));
            wake_up_idle();
        });
    }

    fn on_toc_rebuilt(&self, load_generation: u64, toc_generation: u64, book: Book) {
        {
            let s = self.state.borrow();
            // 期间换了书，或者规则又改了（后一次重建的结果会再来）。
            if s.load_generation != load_generation || s.toc_generation != toc_generation {
                return;
            }
        }
        self.update_position();
        let book = Arc::new(book);
        let top = {
            let mut s = self.state.borrow_mut();
            let top = s.view.as_ref().map_or(0, |v| v.top_src);
            s.book = Some(book.clone());
            s.view = None;
            top
        };
        self.set_toc_list(&book);
        self.show_segment(book.segment_at(top), Target::Src(top));
        // 分段变了，旧的搜索结果作废。
        let search = self.search_window.borrow().clone();
        if let Some(w) = search {
            w.book_changed();
        }
        self.flash(&format!("目录已更新：{} 条，用时 {:.0?}", book.toc.len(), book.load_time));
    }

    fn edit_toc_rules(&self) {
        let rules = self.state.borrow().settings.toc.rules.clone();
        let Some(rules) = crate::toc_rules_dialog::edit(&self.frame, rules) else { return };
        self.state.borrow_mut().settings.toc.rules = rules;
        self.save_settings();
        self.rebuild_toc();
    }

    fn on_close(&self) {
        self.timer.stop();
        self.record_progress();
        self.save_settings();
        READER.with(|r| r.borrow_mut().take());
    }

    // ------------------------------------------------------------------ 显示

    fn book(&self) -> Option<Arc<Book>> {
        self.state.borrow().book.clone()
    }

    fn render_options(&self) -> RenderOptions {
        let v = &self.state.borrow().settings.view;
        RenderOptions { reflow: v.reflow, indent: v.indent, blank_line: v.blank_line }
    }

    /// 当前书和排版条件，供子窗口在后台线程里排版、搜索。没有打开书时返回 `None`。
    pub fn render_context(&self) -> Option<RenderContext> {
        let opts = self.render_options();
        let s = self.state.borrow();
        Some(RenderContext { book: s.book.clone()?, opts, replacer: s.replacer.clone() })
    }

    pub fn search_window(&self) -> Option<Rc<SearchWindow>> {
        self.search_window.borrow().clone()
    }

    fn show_segment(&self, segment: usize, target: Target) {
        let started = Instant::now();
        let Some(book) = self.book() else { return };
        let Some(seg) = book.segments.get(segment) else { return };
        let replacer = self.state.borrow().replacer.clone();
        let mut rendered = render(&book.text, seg.range.clone(), &book.headings_in(segment), self.render_options(), &replacer);
        if book.ends_chapter(segment) {
            rendered.add_chapter_end(self.state.borrow().settings.view.chapter_end);
        }
        let disp = match target {
            Target::Start => 0,
            Target::End => rendered.units,
            Target::Src(o) => rendered.to_disp(o),
        };

        // 不要用 freeze()：RichEdit 在禁止重绘期间换掉文字后不会重算滚动条范围，
        // 之后 GetScrollInfo 拿到的是上一段的值，到顶/到底判断就错了。
        self.text.change_value(&rendered.text);
        self.apply_text_style(&rendered);
        TextBox(&self.text).scroll_to(disp as i64);
        if matches!(target, Target::End) {
            TextBox(&self.text).scroll(Scroll::Bottom);
        }

        let units = rendered.units;
        {
            let mut s = self.state.borrow_mut();
            s.view = Some(View { segment, rendered, top_src: seg.range.start, toc_index: None });
            s.dirty = true;
        }
        self.update_position();
        dlog!("show segment {segment} {target:?}: {units} 单位，用时 {:.1?}", started.elapsed());
    }

    /// 跳到原文偏移 `src`，记入前进后退历史。`highlight` 给出时，在跳到的位置附近选中这段文字。
    pub fn jump(&self, src: usize, kind: JumpKind, highlight: Option<&str>) {
        let Some(book) = self.book() else { return };
        self.update_position();
        {
            let s = &mut *self.state.borrow_mut();
            if let Some(view) = &s.view
                && s.last_jump != Some(kind)
            {
                s.history.record(view.top_src);
            }
            s.last_jump = Some(kind);
        }
        let src = book.clamp_offset(src);
        self.show_segment(book.segment_at(src), Target::Src(src));
        if let Some(needle) = highlight {
            self.highlight_near(src, needle);
        }
        self.update_nav_menu();
        dlog!("jump {kind:?} to {src}");
    }

    /// 在显示文字里找离原文偏移 `src` 最近的 `needle`，滚到那一行并选中它。
    fn highlight_near(&self, src: usize, needle: &str) {
        let range = {
            let s = self.state.borrow();
            let Some(view) = &s.view else { return };
            view.rendered.find_near(needle, view.rendered.to_disp(src))
        };
        if let Some(range) = range {
            TextBox(&self.text).scroll_to(range.start as i64);
            self.text.set_selection(range.start as i64, range.end as i64);
            self.update_position();
        }
    }

    fn go_back(&self) {
        self.travel(true);
    }

    fn go_forward(&self) {
        self.travel(false);
    }

    fn travel(&self, back: bool) {
        let Some(book) = self.book() else { return };
        self.update_position();
        let target = {
            let s = &mut *self.state.borrow_mut();
            let Some(current) = s.view.as_ref().map(|v| v.top_src) else { return };
            s.last_jump = None;
            if back { s.history.back(current) } else { s.history.forward(current) }
        };
        match target {
            Some(src) => self.show_segment(book.segment_at(src), Target::Src(src)),
            None => self.flash(if back { "没有可以后退的位置" } else { "没有可以前进的位置" }),
        }
        self.update_nav_menu();
    }

    fn update_nav_menu(&self) {
        let (back, forward) = {
            let s = self.state.borrow();
            (s.history.can_back(), s.history.can_forward())
        };
        self.menu_bar.enable_item(ids::BACK, back);
        self.menu_bar.enable_item(ids::FORWARD, forward);
    }

    /// 换书或关书后通知子窗口。
    fn notify_book_changed(&self) {
        let search = self.search_window.borrow().clone();
        if let Some(w) = search {
            w.book_changed();
        }
        let bookmarks = self.bookmark_window.borrow().clone();
        if let Some(w) = bookmarks {
            w.refresh();
        }
    }

    /// 用当前设置重排当前段，保持阅读位置。
    fn rerender(&self) {
        let current = self.state.borrow().view.as_ref().map(|v| (v.segment, v.top_src));
        if let Some((segment, top)) = current {
            self.show_segment(segment, Target::Src(top));
        }
    }

    /// 正文统一字体和行距；标题加粗、放大两号。
    fn apply_text_style(&self, rendered: &Rendered) {
        let (spacing, font) = {
            let s = self.state.borrow();
            (s.settings.view.line_spacing, s.font.clone())
        };
        let mut attr = TextAttr::new();
        attr.set_line_spacing(spacing);
        if let Some(font) = &font {
            attr.set_font(font);
        }
        self.text.set_style(0, rendered.units as i64, &attr);

        if let Some(font) = &font
            && !rendered.headings.is_empty()
        {
            let mut heading_font = font.to_owned();
            heading_font.make_bold();
            heading_font.set_point_size(font.get_point_size() + 2);
            let mut heading = TextAttr::new();
            heading.set_font(&heading_font);
            for span in &rendered.headings {
                self.text.set_style(span.start as i64, span.end as i64, &heading);
            }
        }

        // 章末细线：浅灰、居中。
        if let Some(span) = &rendered.end_marker {
            let mut marker = TextAttr::new();
            marker.set_text_colour(Colour::rgb(176, 176, 176));
            marker.set_alignment(TEXT_ALIGNMENT_CENTRE);
            self.text.set_style(span.start as i64, span.end as i64, &marker);
        }
    }

    fn apply_font(&self) {
        let (face, size) = {
            let v = &self.state.borrow().settings.view;
            (v.font_face.clone(), v.font_size)
        };
        // 设置里留空时，用按简体中文挑选的系统字体（只在 Linux 上有值）。
        let face = if face.is_empty() { sysfont::default_chinese_face().unwrap_or_default() } else { face };
        dlog!("font face={face:?} size={size}");
        let mut builder = Font::builder().with_point_size(size);
        if !face.is_empty() {
            builder = builder.with_face_name(&face);
        }
        let font = builder.build();
        if let Some(font) = &font {
            self.text.set_font(font);
        }
        self.state.borrow_mut().font = font;

    }

    /// 章节列表和状态栏用界面字体（与正文字体无关）：系统界面字体在日文等区域设置下
    /// 会用日文字形显示简体字。
    fn apply_ui_font(&self) {
        sysfont::set_ui_font(&self.toc_list);
        sysfont::set_ui_font(&self.status);
    }

    /// 读取首个可见行，更新阅读位置、状态栏和章节列表。
    fn update_position(&self) {
        let top = TextBox(&self.text).top_position().max(0) as usize;
        let (book, src, toc_index, toc_changed) = {
            let mut s = self.state.borrow_mut();
            let Some(book) = s.book.clone() else { return };
            let Some(view) = s.view.as_mut() else { return };
            let src = book.clamp_offset(view.rendered.to_src(top).max(book.segments[view.segment].range.start));
            if view.toc_index.is_some() && src == view.top_src {
                return;
            }
            let toc_index = book.toc_at(src);
            let toc_changed = view.toc_index != Some(toc_index);
            view.top_src = src;
            view.toc_index = Some(toc_index);
            s.dirty = true;
            (book, src, toc_index, toc_changed)
        };

        self.show_chapter_title();
        self.status.set_status_text(&format!("{} / {}", toc_index + 1, book.toc.len()), 1);
        self.status.set_status_text(&format!("{:.2}%", book.progress(src) * 100.0), 2);
        if toc_changed {
            self.sync_toc(toc_index);
        }
    }

    fn sync_toc(&self, index: usize) {
        if index as i32 >= self.toc_list.get_item_count() {
            return;
        }
        let both = ListItemState::Selected | ListItemState::Focused;
        self.syncing_toc.set(true);
        self.toc_list.set_item_state(index as i64, both, both);
        self.toc_list.ensure_visible(index as i64);
        self.syncing_toc.set(false);
    }

    fn fit_toc_column(&self) {
        let width = self.toc_list.get_client_size().width;
        if width > 20 {
            self.toc_list.set_column_width(0, width);
        }
    }

    // ------------------------------------------------------------------ 导航

    fn current_segment(&self) -> Option<usize> {
        self.state.borrow().view.as_ref().map(|v| v.segment)
    }

    /// 翻到相邻段：向后从段首开始，向前从段尾开始。
    fn turn(&self, forward: bool) {
        let (Some(book), Some(current)) = (self.book(), self.current_segment()) else { return };
        dlog!("turn forward={forward} from segment {current}");
        {
            let mut s = self.state.borrow_mut();
            s.last_turn = Instant::now();
            s.last_jump = None;
        }
        if forward && current + 1 < book.segments.len() {
            self.show_segment(current + 1, Target::Start);
        } else if !forward && current > 0 {
            self.show_segment(current - 1, Target::End);
        } else {
            self.flash(if forward { "已经是最后一章" } else { "已经是开头" });
        }
    }

    /// 滚动到头时的自动翻页，受 [`TURN_COOLDOWN`] 限制。
    fn turn_at_edge(&self, forward: bool) {
        if self.state.borrow().last_turn.elapsed() >= TURN_COOLDOWN {
            self.turn(forward);
        }
    }

    fn go_segment(&self, segment: usize) {
        self.show_segment(segment, Target::Start);
        self.text.set_focus();
    }

    fn go_toc(&self, index: usize) {
        let Some(book) = self.book() else { return };
        let Some(entry) = book.toc.get(index) else { return };
        self.jump(entry.offset, JumpKind::Toc, None);
    }

    fn on_toc_selected(&self, index: i32) {
        let current = self.state.borrow().view.as_ref().and_then(|v| v.toc_index);
        dlog!("toc selected {index} syncing={} current={current:?}", self.syncing_toc.get());
        if self.syncing_toc.get() || index < 0 {
            return;
        }
        if current != Some(index as usize) {
            self.go_toc(index as usize);
        }
    }

    /// 文本框按键：上下翻页键只滚动视图（不移动插入点），到头时接到相邻段。
    fn on_key(&self, key: &wxdragon::event::KeyboardEvent) -> bool {
        let data = &key.event;
        if data.control_down() || data.alt_down() || self.book().is_none() {
            return false;
        }
        let Some(code) = key.get_key_code() else { return false };
        let how = match code {
            WXK_DOWN | WXK_NUMPAD_DOWN => Scroll::LineDown,
            WXK_UP | WXK_NUMPAD_UP => Scroll::LineUp,
            WXK_PAGEDOWN | WXK_NUMPAD_PAGEDOWN => Scroll::PageDown,
            WXK_PAGEUP | WXK_NUMPAD_PAGEUP => Scroll::PageUp,
            WXK_SPACE if data.shift_down() => Scroll::PageUp,
            WXK_SPACE => Scroll::PageDown,
            WXK_HOME | WXK_NUMPAD_HOME => Scroll::Top,
            WXK_END | WXK_NUMPAD_END => Scroll::Bottom,
            _ => return false,
        };
        let tb = TextBox(&self.text);
        dlog!("key {code} top={} bottom={} {}", tb.at_top(), tb.at_bottom(), tb.describe());
        self.state.borrow_mut().last_jump = None;
        match how {
            Scroll::LineDown | Scroll::PageDown if tb.at_bottom() => self.turn_at_edge(true),
            Scroll::LineUp | Scroll::PageUp if tb.at_top() => self.turn_at_edge(false),
            _ => tb.scroll(how),
        }
        true
    }

    /// 滚轮：自己滚动，到头后继续滚就接到相邻段。返回 true 表示已处理（不再交给文本框）。
    ///
    /// 不交给 RichEdit 处理：它的平滑滚动有动画，翻页时还没播完的滚动量会带到新的一章上。
    fn on_wheel(&self, rotation: i32, delta: i32) -> bool {
        if rotation == 0 || self.book().is_none() {
            return false;
        }
        let forward = rotation < 0;
        let tb = TextBox(&self.text);
        let at_edge = if forward { tb.at_bottom() } else { tb.at_top() };
        dlog!("wheel {rotation} at_edge={at_edge} {}", tb.describe());
        self.state.borrow_mut().last_jump = None;
        if at_edge {
            self.wheel_remainder.set(0);
            self.turn_at_edge(forward);
            return true;
        }
        // 高精度滚轮一次只给一格的几分之一，攒满一格再滚。
        let delta = if delta > 0 { delta } else { 120 };
        let total = self.wheel_remainder.get() - rotation;
        self.wheel_remainder.set(total % delta);
        tb.scroll_wheel_notches(total / delta);
        true
    }

    fn on_tick(&self) {
        let flash_expired = {
            let mut s = self.state.borrow_mut();
            let expired = s.flash_until.is_some_and(|t| Instant::now() >= t);
            if expired {
                s.flash_until = None;
            }
            expired
        };
        if flash_expired {
            self.show_chapter_title();
        }
        self.update_position();
        let due = {
            let s = self.state.borrow();
            s.dirty && s.last_save.elapsed() >= AUTOSAVE
        };
        if due {
            self.record_progress();
            self.save_settings();
        }
    }

    // ------------------------------------------------------------------ 菜单

    fn on_menu(&self, id: i32) {
        match id {
            ids::OPEN => self.choose_file(),
            ids::CLOSE_BOOK => self.close_book(),
            ids::EXIT => {
                self.frame.close(false);
            }
            ids::TOGGLE_TOC => self.set_toc_visible(self.menu_bar.is_item_checked(ids::TOGGLE_TOC)),
            ids::REFLOW | ids::INDENT | ids::BLANK_LINE => {
                {
                    let v = &mut self.state.borrow_mut().settings.view;
                    v.reflow = self.menu_bar.is_item_checked(ids::REFLOW);
                    v.indent = self.menu_bar.is_item_checked(ids::INDENT);
                    v.blank_line = self.menu_bar.is_item_checked(ids::BLANK_LINE);
                }
                self.sync_view_menu();
                self.rerender();
            }
            ids::FONT => self.choose_font(),
            ids::FONT_BIGGER => self.change_font_size(1),
            ids::FONT_SMALLER => self.change_font_size(-1),
            ids::PREV => self.turn_to_chapter_start(false),
            ids::NEXT => self.turn_to_chapter_start(true),
            ids::FIRST => {
                if let Some(book) = self.book() {
                    self.jump(book.segments[0].range.start, JumpKind::Other, None);
                }
            }
            ids::LAST => {
                if let Some(book) = self.book() {
                    let last = book.segment_at(book.toc.last().map_or(0, |e| e.offset));
                    self.jump(book.segments[last].range.start, JumpKind::Other, None);
                }
            }
            ids::BACK => self.go_back(),
            ids::FORWARD => self.go_forward(),
            ids::BOOKMARK_ADD => self.add_bookmark_here(),
            ids::BOOKMARK_LIST => self.show_bookmark_window(),
            ids::SEARCH => self.show_search_window(),
            ids::RULES => self.edit_replace_rules(),
            ids::TOC_RULES => self.edit_toc_rules(),
            ids::TOC_BUILTIN | ids::TOC_MID => {
                {
                    let toc = &mut self.state.borrow_mut().settings.toc;
                    toc.builtin = self.menu_bar.is_item_checked(ids::TOC_BUILTIN);
                    toc.mid_paragraph = self.menu_bar.is_item_checked(ids::TOC_MID);
                }
                self.sync_view_menu();
                self.save_settings();
                self.rebuild_toc();
            }
            ids::LOCATE => {
                self.set_toc_visible(true);
                let current = self.state.borrow().view.as_ref().and_then(|v| v.toc_index);
                if let Some(i) = current {
                    self.sync_toc(i);
                }
                self.toc_list.set_focus();
            }
            ids::ABOUT => self.about(),
            ids::RECENT_CLEAR => {
                self.state.borrow_mut().settings.recent.clear();
                self.refresh_recent_menu();
                self.save_settings();
            }
            id if (ids::RECENT_BASE..ids::RECENT_BASE + settings::MAX_RECENT as i32).contains(&id) => {
                let path = self.state.borrow().settings.recent.get((id - ids::RECENT_BASE) as usize).cloned();
                if let Some(path) = path {
                    self.open(path);
                }
            }
            id => {
                if let Some(&(_, spacing)) = SPACINGS.iter().find(|(sid, _)| *sid == id) {
                    self.state.borrow_mut().settings.view.line_spacing = spacing;
                    self.rerender();
                } else if let Some(&(_, end)) = CHAPTER_ENDS.iter().find(|(eid, _)| *eid == id) {
                    self.state.borrow_mut().settings.view.chapter_end = end;
                    self.rerender();
                }
            }
        }
    }

    // ------------------------------------------------------------------ 子窗口、书签、替换规则

    fn show_search_window(&self) {
        let existing = self.search_window.borrow().clone();
        let window = existing.unwrap_or_else(|| {
            let w = SearchWindow::new(&self.frame);
            *self.search_window.borrow_mut() = Some(w.clone());
            w
        });
        // 当前有选中文字时，用它作为搜索内容。
        let (from, to) = self.text.get_selection();
        let selected = if to > from { self.text.get_string_selection() } else { String::new() };
        window.present(selected.trim());
    }

    fn show_bookmark_window(&self) {
        let existing = self.bookmark_window.borrow().clone();
        let window = existing.unwrap_or_else(|| {
            let w = BookmarkWindow::new(&self.frame);
            *self.bookmark_window.borrow_mut() = Some(w.clone());
            w
        });
        window.present();
    }

    /// 在当前首行添加书签。
    pub fn add_bookmark_here(&self) {
        self.update_position();
        let added = {
            let s = &mut *self.state.borrow_mut();
            let (Some(book), Some(view)) = (&s.book, &s.view) else { return };
            let chapter = view.toc_index.and_then(|i| book.toc.get(i)).map(|e| e.title.clone()).unwrap_or_default();
            let top = TextBox(&self.text).top_position().max(0) as usize;
            let excerpt = view.rendered.excerpt(top, 40);
            let path = book.path.clone();
            s.settings.add_bookmark(&path, Bookmark::new(view.top_src, chapter.clone(), excerpt));
            s.dirty = true;
            chapter
        };
        self.save_settings();
        self.flash(&format!("已添加书签：{added}"));
        let window = self.bookmark_window.borrow().clone();
        if let Some(w) = window {
            w.refresh();
        }
    }

    /// 当前书的书签（按位置排序）。
    pub fn bookmarks(&self) -> Vec<Bookmark> {
        let s = self.state.borrow();
        let Some(book) = &s.book else { return Vec::new() };
        s.settings.bookmarks(&book.path).to_vec()
    }

    /// 修改当前书的书签列表并保存。`f` 返回 false 表示没有改动。
    pub fn edit_bookmarks(&self, f: impl FnOnce(&mut Vec<Bookmark>) -> bool) {
        let changed = {
            let s = &mut *self.state.borrow_mut();
            let Some(path) = s.book.as_ref().map(|b| b.path.clone()) else { return };
            f(s.settings.bookmarks_mut(&path))
        };
        if changed {
            self.save_settings();
        }
    }

    pub fn replace_rules(&self) -> Vec<ReplaceRule> {
        self.state.borrow().settings.replace_rules.clone()
    }

    fn edit_replace_rules(&self) {
        let rules = self.replace_rules();
        let Some(rules) = crate::replace_rules_dialog::edit(&self.frame, rules) else { return };
        let (replacer, errors) = Replacer::compile(&rules);
        {
            let mut s = self.state.borrow_mut();
            s.settings.replace_rules = rules;
            s.replacer = Arc::new(replacer);
        }
        self.save_settings();
        self.rerender();
        let enabled = self.state.borrow().settings.replace_rules.iter().filter(|r| r.enabled).count();
        self.flash(&format!("替换规则已更新：启用 {enabled} 条，有错误 {} 条", errors.len()));
    }

    /// 菜单“上一章/下一章”：总是跳到相邻段的开头。
    fn turn_to_chapter_start(&self, forward: bool) {
        let (Some(book), Some(current)) = (self.book(), self.current_segment()) else { return };
        let target = if forward { current + 1 } else { current.wrapping_sub(1) };
        if target < book.segments.len() {
            self.go_segment(target);
        } else {
            self.flash(if forward { "已经是最后一章" } else { "已经是开头" });
        }
    }

    fn set_toc_visible(&self, visible: bool) {
        let currently = self.state.borrow().settings.window.toc_visible;
        self.menu_bar.check_item(ids::TOGGLE_TOC, visible);
        if visible == currently {
            return;
        }
        if visible {
            let width = self.state.borrow().settings.window.toc_width;
            self.toc_list.show(true);
            self.splitter.split_vertically(&self.toc_list, &self.text, width);
            let current = self.state.borrow().view.as_ref().and_then(|v| v.toc_index);
            if let Some(i) = current {
                self.sync_toc(i);
            }
        } else {
            let width = self.splitter.sash_position();
            self.splitter.unsplit(Some(&self.toc_list));
            self.state.borrow_mut().settings.window.toc_width = width;
            self.text.set_focus();
        }
        self.state.borrow_mut().settings.window.toc_visible = visible;
        self.save_settings();
    }

    /// 让菜单勾选状态与设置一致。
    fn sync_view_menu(&self) {
        let (window, view, toc) = {
            let s = self.state.borrow();
            (s.settings.window.clone(), s.settings.view.clone(), s.settings.toc.clone())
        };
        self.menu_bar.check_item(ids::TOGGLE_TOC, window.toc_visible);
        self.menu_bar.check_item(ids::REFLOW, view.reflow);
        self.menu_bar.check_item(ids::INDENT, view.indent);
        self.menu_bar.check_item(ids::BLANK_LINE, view.blank_line);
        self.menu_bar.enable_item(ids::INDENT, view.reflow);
        self.menu_bar.enable_item(ids::BLANK_LINE, view.reflow);
        let spacing = SPACINGS.iter().min_by_key(|(_, s)| (s - view.line_spacing).abs()).map_or(ids::SPACING_15, |&(id, _)| id);
        self.menu_bar.check_item(spacing, true);
        if let Some(&(id, _)) = CHAPTER_ENDS.iter().find(|(_, e)| *e == view.chapter_end) {
            self.menu_bar.check_item(id, true);
        }
        self.menu_bar.check_item(ids::TOC_BUILTIN, toc.builtin);
        self.menu_bar.check_item(ids::TOC_MID, toc.mid_paragraph);
        self.menu_bar.enable_item(ids::TOC_MID, toc.builtin);
    }

    fn refresh_recent_menu(&self) {
        let recent = self.state.borrow().settings.recent.clone();
        menu::update_recent_menu(&self.menu_bar, &recent);
    }

    fn choose_file(&self) {
        let dir = self.book().and_then(|b| b.path.parent().map(Path::to_path_buf));
        let mut builder = FileDialog::builder(&self.frame)
            .with_message("打开 txt 文件")
            .with_wildcard("文本文件 (*.txt)|*.txt|所有文件 (*.*)|*.*")
            .with_style(FileDialogStyle::Open | FileDialogStyle::FileMustExist);
        let dir_string = dir.map(|d| d.display().to_string());
        if let Some(d) = &dir_string {
            builder = builder.with_default_dir(d);
        }
        let dialog = builder.build();
        if dialog.show_modal() == ID_OK
            && let Some(path) = dialog.get_path()
        {
            self.open(PathBuf::from(path));
        }
    }

    fn choose_font(&self) {
        let current = self.state.borrow().font.clone();
        let mut data = FontData::new();
        if let Some(font) = &current {
            data.set_initial_font(font);
        }
        let dialog = FontDialog::builder(&self.frame).with_title("正文字体").with_font_data(&data).build();
        if dialog.show_modal() != ID_OK {
            return;
        }
        let Some(font) = dialog.get_font() else { return };
        {
            let v = &mut self.state.borrow_mut().settings.view;
            v.font_face = font.get_face_name();
            v.font_size = font.get_point_size().clamp(6, 72);
        }
        self.apply_font();
        self.rerender();
        self.save_settings();
    }

    fn change_font_size(&self, delta: i32) {
        {
            let v = &mut self.state.borrow_mut().settings.view;
            v.font_size = (v.font_size + delta).clamp(6, 72);
        }
        self.apply_font();
        self.rerender();
        let size = self.state.borrow().settings.view.font_size;
        self.flash(&format!("字号 {size}"));
    }

    fn about(&self) {
        let config = self.settings_path.as_ref().map_or_else(|| "（无法确定）".to_string(), |p| p.display().to_string());
        let msg = format!(
            "{APP_NAME} {}\n\n用 Rust 和 wxWidgets 编写的超长 txt 小说阅读器。\n\n设置与阅读进度保存在：\n{config}",
            env!("CARGO_PKG_VERSION")
        );
        self.message(&msg, MessageDialogStyle::IconInformation);
    }

    // ------------------------------------------------------------------ 设置与状态栏

    /// 把当前阅读位置写进设置（不落盘）。
    fn record_progress(&self) {
        let s = &mut *self.state.borrow_mut();
        let (Some(book), Some(view)) = (&s.book, &s.view) else { return };
        let progress = BookProgress {
            path: book.path.clone(),
            offset: view.top_src,
            file_size: book.file_size,
            chapter: view.toc_index.and_then(|i| book.toc.get(i)).map(|e| e.title.clone()).unwrap_or_default(),
            progress: book.progress(view.top_src),
            last_read: 0,
            bookmarks: Vec::new(), // update_book 会保留已有书签
        };
        s.settings.update_book(progress);
    }

    fn capture_window_state(&self) {
        let maximized = self.frame.is_maximized();
        let iconized = self.frame.is_iconized();
        let toc_visible = self.state.borrow().settings.window.toc_visible;
        let sash = toc_visible.then(|| self.splitter.sash_position());
        let (pos, size) = (self.frame.get_position(), self.frame.get_size());
        let w = &mut self.state.borrow_mut().settings.window;
        if !iconized {
            w.maximized = maximized;
        }
        if !maximized && !iconized {
            (w.x, w.y, w.width, w.height) = (Some(pos.x), Some(pos.y), size.width, size.height);
        }
        if let Some(sash) = sash.filter(|&s| s > 0) {
            w.toc_width = sash;
        }
    }

    fn save_settings(&self) {
        let Some(path) = self.settings_path.clone() else { return };
        self.capture_window_state();
        let result = {
            let mut s = self.state.borrow_mut();
            s.dirty = false;
            s.last_save = Instant::now();
            s.settings.save(&path)
        };
        if let Err(e) = result {
            self.status.set_status_text(&format!("保存设置失败（{}）：{e}", path.display()), 0);
        }
    }

    fn set_status_ready(&self) {
        self.status.set_status_text(HINT, 0);
        for field in 1..4 {
            self.status.set_status_text("", field);
        }
    }

    /// 在状态栏第一栏临时显示一条消息，[`FLASH_TIME`] 后换回章节标题。
    fn flash(&self, msg: &str) {
        self.status.set_status_text(msg, 0);
        self.state.borrow_mut().flash_until = Some(Instant::now() + FLASH_TIME);
    }

    /// 状态栏第一栏显示当前章节标题（临时消息显示期间除外）。
    fn show_chapter_title(&self) {
        let title = {
            let s = self.state.borrow();
            if s.flash_until.is_some() {
                return;
            }
            let (Some(book), Some(view)) = (&s.book, &s.view) else { return };
            view.toc_index.and_then(|i| book.toc.get(i)).map(|e| e.title.clone())
        };
        if let Some(title) = title {
            self.status.set_status_text(&title, 0);
        }
    }

    fn message(&self, msg: &str, icon: MessageDialogStyle) {
        MessageDialog::builder(&self.frame, msg, APP_NAME).with_style(MessageDialogStyle::OK | icon).build().show_modal();
    }
}

/// 拖进窗口的文件：打开第一个。
fn accept_dropped_files<W: WxWidget>(window: &W) {
    FileDropTarget::builder(window)
        .with_on_drop_files(|files, _, _| {
            let Some(first) = files.into_iter().next() else { return false };
            with_reader(|r| r.open(PathBuf::from(first)));
            true
        })
        .build();
}

fn toc_label(entry: &TocEntry, indent_chapters: bool) -> String {
    match entry.kind {
        EntryKind::Volume => format!("【{}】", entry.title),
        EntryKind::Front => format!("（{}）", entry.title),
        _ if indent_chapters => format!("\u{3000}{}", entry.title),
        _ => entry.title.clone(),
    }
}

fn human_size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.2} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.1} KB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}
