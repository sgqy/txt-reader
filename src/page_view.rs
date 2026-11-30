//! 阅读区：自己绘制的连续视图和代表全书的滚动条。
//!
//! 全书按段（通常是一章）排版、折行，上下相接成一条长卷（见 core 的 [`Flow`]）。
//! 只有视口附近的几段在内存里，滚到哪里加载到哪里。章节交界只是长卷上相邻的两行，
//! 翻过去不用换掉控件里的文字，所以不会闪。
//!
//! 右侧滚动条代表全书：范围是全书字节数，位置是视口首行的原文偏移，拖动滑块可以跳到书中任意位置。
//!
//! 这里只管显示和交互。用户滚动后调用 [`PageView::set_on_moved`] 设置的回调，
//! 主窗口据此更新状态栏和章节列表；主窗口主动跳转时不回调。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use reader_core::flow::{At, Flow, Source};
use reader_core::layout::{self, Laid, LineKind, Measure};
use reader_core::{Book, ChapterEnd, RenderOptions, Replacer, render};
use wxdragon::prelude::*;

use crate::debuglog::dlog;

/// wxWANTS_CHARS：方向键、PgUp/PgDn 交给我们处理，不用于焦点切换。
const WANTS_CHARS: i64 = 0x0004_0000;
/// wxFULL_REPAINT_ON_RESIZE。
const FULL_REPAINT_ON_RESIZE: i64 = 0x0001_0000;
/// 右键菜单“复制”。
const ID_COPY: i32 = ID_HIGHEST + 300;
/// 滚轮一格滚动的行数。
const WHEEL_LINES: i32 = 3;

/// 显示的内容和排版条件。
#[derive(Clone)]
pub struct Content {
    pub book: Arc<Book>,
    pub opts: RenderOptions,
    pub replacer: Arc<Replacer>,
    pub chapter_end: ChapterEnd,
}

/// 文字里的一个位置：段号 + 段内显示文字的字节偏移。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Mark {
    seg: usize,
    byte: usize,
}

/// 字体和字宽。字宽按字缓存，同一字体下每个字只量一次。
struct Metrics {
    body: Font,
    heading: Font,
    body_height: i32,
    heading_height: i32,
    /// 行距，十分之一行。
    spacing: i32,
    body_widths: HashMap<char, i32>,
    heading_widths: HashMap<char, i32>,
}

impl Metrics {
    fn new(canvas: &Panel, font: &Font, spacing: i32) -> Metrics {
        let mut heading = font.clone();
        heading.make_bold();
        heading.set_point_size(font.get_point_size() + 2);
        let dc = ClientDC::new(canvas);
        dc.set_font(font);
        let body_height = dc.get_char_height().max(1);
        dc.set_font(&heading);
        let heading_height = dc.get_char_height().max(1);
        Metrics {
            body: font.clone(),
            heading,
            body_height,
            heading_height,
            spacing: spacing.clamp(10, 30),
            body_widths: HashMap::new(),
            heading_widths: HashMap::new(),
        }
    }

    fn char_height(&self, kind: LineKind) -> i32 {
        if kind == LineKind::Heading { self.heading_height } else { self.body_height }
    }

    /// 量出 `rendered` 里还没量过的字。一个 DC 量完一批，比逐字创建 DC 快得多。
    fn prepare(&mut self, canvas: &Panel, rendered: &reader_core::Rendered) {
        let mut body = HashSet::new();
        let mut heading = HashSet::new();
        for (range, _, kind) in layout::paragraphs(rendered) {
            let (set, cache) = match kind {
                LineKind::Heading => (&mut heading, &self.heading_widths),
                _ => (&mut body, &self.body_widths),
            };
            set.extend(rendered.text[range].chars().filter(|c| !cache.contains_key(c)));
        }
        if body.is_empty() && heading.is_empty() {
            return;
        }
        let dc = ClientDC::new(canvas);
        for (set, font, cache) in
            [(body, &self.body, &mut self.body_widths), (heading, &self.heading, &mut self.heading_widths)]
        {
            if set.is_empty() {
                continue;
            }
            dc.set_font(font);
            let space = dc.get_text_extent(" ").0;
            for c in set {
                let width = match c {
                    '\t' => space * 4,
                    c if c.is_control() => 0,
                    c => dc.get_text_extent(c.encode_utf8(&mut [0; 4])).0,
                };
                cache.insert(c, width);
            }
        }
    }
}

impl Measure for Metrics {
    fn advance(&mut self, c: char, kind: LineKind) -> i32 {
        let cache = if kind == LineKind::Heading { &self.heading_widths } else { &self.body_widths };
        // 没量过的字（只会在 prepare 之外出现）按一个字高估计。
        cache.get(&c).copied().unwrap_or(self.body_height)
    }

    fn line_height(&self, kind: LineKind) -> i32 {
        (self.char_height(kind) * self.spacing + 5) / 10
    }
}

/// 按段排版、折行，供 [`Flow`] 加载。
struct Loader<'a> {
    content: &'a Content,
    metrics: &'a mut Metrics,
    canvas: Panel,
    width: i32,
}

impl Source for Loader<'_> {
    fn count(&self) -> usize {
        self.content.book.segments.len()
    }

    fn load(&mut self, segment: usize) -> Laid {
        let started = Instant::now();
        let book = &self.content.book;
        let range = book.segments[segment].range.clone();
        let mut rendered =
            render(&book.text, range, &book.headings_in(segment), self.content.opts, &self.content.replacer);
        let ends_chapter = book.ends_chapter(segment);
        if ends_chapter {
            rendered.add_chapter_end(self.content.chapter_end);
        }
        self.metrics.prepare(&self.canvas, &rendered);
        // 章与章之间、以及选了“段间空行”时，段尾空一行；超长章节切开的几段之间不空。
        let gap = if ends_chapter || self.content.opts.blank_line { self.metrics.line_height(LineKind::Body) } else { 0 };
        let laid = layout::layout(rendered, self.width, gap, self.metrics);
        dlog!("load segment {segment}: {} 行，高 {}，用时 {:.1?}", laid.lines.len(), laid.height, started.elapsed());
        laid
    }
}

struct State {
    content: Option<Content>,
    flow: Flow,
    metrics: Metrics,
    /// 排版宽度（画布宽度减去左右留白）。
    width: i32,
    /// 选中范围：(起点, 终点)，终点随鼠标移动。
    selection: Option<(Mark, Mark)>,
    dragging: bool,
    /// 正在拖动滚动条滑块：这期间不回写滚动条位置。
    tracking: bool,
    /// 不足一像素的滚轮量（乘以 wheel delta 保存）。
    wheel_rest: i32,
    /// 滚动条的位置单位（字节数超过 i32 时按比例缩小）。
    bar_scale: usize,
}

impl State {
    /// 左右留白：一个字高，至少 12 像素。
    fn pad_x(&self) -> i32 {
        self.metrics.body_height.max(12)
    }

    /// 视口顶部留白：半行。跳转到某一行时，这一行和窗口上沿之间有点空隙。
    fn inset(&self) -> i32 {
        self.metrics.line_height(LineKind::Body) / 2
    }

    fn line_step(&self) -> i32 {
        self.metrics.line_height(LineKind::Body)
    }

    fn page_step(&self) -> i32 {
        (self.flow.viewport() - self.line_step()).max(self.line_step())
    }

    /// 拆开借用：一边是 Flow，一边是加载器。没有内容时返回 `None`。
    fn split(&mut self, canvas: Panel) -> Option<(&mut Flow, Loader<'_>)> {
        let content = self.content.as_ref()?;
        Some((&mut self.flow, Loader { content, metrics: &mut self.metrics, canvas, width: self.width }))
    }

    fn ordered_selection(&self) -> Option<(Mark, Mark)> {
        let (a, b) = self.selection?;
        (a != b).then(|| if a < b { (a, b) } else { (b, a) })
    }
}

pub struct PageView {
    /// 放进分隔窗口的外框：画布 + 滚动条。
    pub panel: Panel,
    canvas: Panel,
    bar: ScrollBar,
    hint: String,
    state: RefCell<State>,
    on_moved: RefCell<Option<Box<dyn Fn()>>>,
}

impl PageView {
    pub fn new(parent: &dyn WxWidget, hint: &str, font: &Font, spacing: i32) -> Rc<PageView> {
        let panel = Panel::builder(parent).with_style(PanelStyle::BorderTheme).build();
        let canvas = Panel::builder(&panel)
            .with_style(PanelStyle::from_bits_retain(WANTS_CHARS | FULL_REPAINT_ON_RESIZE))
            .build();
        canvas.set_background_style(BackgroundStyle::Paint);
        if let Some(cursor) = Cursor::from_stock(StockCursor::IBeam) {
            canvas.set_cursor(Some(&cursor));
        }
        let bar = ScrollBar::builder(&panel).with_style(ScrollBarStyle::Vertical).build();
        let sizer = BoxSizer::builder(Orientation::Horizontal).build();
        sizer.add(&canvas, 1, SizerFlag::Expand, 0);
        sizer.add(&bar, 0, SizerFlag::Expand, 0);
        panel.set_sizer(sizer, true);

        let metrics = Metrics::new(&canvas, font, spacing);
        let view = Rc::new(PageView {
            panel,
            canvas,
            bar,
            hint: hint.to_string(),
            state: RefCell::new(State {
                content: None,
                flow: Flow::new(),
                metrics,
                width: 1,
                selection: None,
                dragging: false,
                tracking: false,
                wheel_rest: 0,
                bar_scale: 1,
            }),
            on_moved: RefCell::new(None),
        });
        view.bind_events();
        view.sync_bar();
        view
    }

    /// 画布：给主窗口设置焦点、接收拖放。
    pub fn canvas(&self) -> Panel {
        self.canvas
    }

    pub fn focus(&self) {
        self.canvas.set_focus();
    }

    /// 用户滚动（键盘、滚轮、滚动条、拖选）之后调用。
    pub fn set_on_moved(&self, f: impl Fn() + 'static) {
        *self.on_moved.borrow_mut() = Some(Box::new(f));
    }

    // ------------------------------------------------------------------ 供主窗口调用

    /// 换内容（换书、改排版选项或替换规则、重建目录）。阅读位置定在原文偏移 `at`。
    pub fn set_content(&self, content: Option<Content>, at: usize) {
        {
            let mut st = self.state.borrow_mut();
            st.selection = None;
            st.flow.clear();
            st.bar_scale = content.as_ref().map_or(1, |c| c.book.text.len() / i32::MAX as usize + 1);
            st.content = content;
        }
        self.show_src(at);
    }

    /// 换字体或行距，保持阅读位置。
    pub fn set_font(&self, font: &Font, spacing: i32) {
        {
            let mut st = self.state.borrow_mut();
            st.metrics = Metrics::new(&self.canvas, font, spacing);
        }
        self.update_geometry(true);
    }

    /// 把原文偏移 `src` 所在的行放到视口顶上。
    pub fn show_src(&self, src: usize) {
        self.show(|book| (book.segment_at(src), At::Src(src)));
    }

    /// 视口首行的原文偏移。没有内容时返回 `None`。
    pub fn top_src(&self) -> Option<usize> {
        self.state.borrow().flow.top_src()
    }

    /// 首行之后第一行正文的前 `max_chars` 个字，用作书签摘录。
    pub fn excerpt(&self, max_chars: usize) -> String {
        let st = self.state.borrow();
        let Some((seg, line)) = st.flow.locate(0) else { return String::new() };
        let laid = st.flow.get(seg).expect("locate 返回的段已加载");
        laid.rendered.excerpt(laid.lines[line].unit, max_chars)
    }

    /// 选中的文字。跨段时各段之间用换行连接。
    pub fn selected_text(&self) -> String {
        let st = self.state.borrow();
        let (Some((a, b)), Some(content)) = (st.ordered_selection(), &st.content) else { return String::new() };
        let mut out = String::new();
        for seg in a.seg..=b.seg {
            let owned;
            let text = match st.flow.get(seg) {
                Some(laid) => &laid.rendered.text,
                None => {
                    let book = &content.book;
                    owned = render(&book.text, book.segments[seg].range.clone(), &book.headings_in(seg), content.opts, &content.replacer).text;
                    &owned
                }
            };
            let start = if seg == a.seg { a.byte.min(text.len()) } else { 0 };
            let end = if seg == b.seg { b.byte.min(text.len()) } else { text.len() };
            if seg > a.seg {
                out.push('\n');
            }
            out.push_str(&text[start..end.max(start)]);
        }
        out
    }

    /// 跳到原文偏移 `src`，在附近找 `needle` 并选中它（搜索结果）。找到时匹配行上方留两行。
    pub fn highlight_near(&self, src: usize, needle: &str) {
        self.show_src(src);
        let found = {
            let mut st = self.state.borrow_mut();
            let Some(book) = st.content.as_ref().map(|c| c.book.clone()) else { return };
            let seg = book.segment_at(src);
            let Some(laid) = st.flow.get(seg) else { return };
            let Some(units) = laid.rendered.find_near(needle, laid.rendered.to_disp(src)) else { return };
            let (start, end) = (laid.byte_at_unit(units.start), laid.byte_at_unit(units.end));
            let y = laid.lines[laid.line_at_byte(start)].y - 2 * st.line_step();
            st.selection = Some((Mark { seg, byte: start }, Mark { seg, byte: end }));
            Some((seg, y))
        };
        if let Some((seg, y)) = found {
            self.show(|_| (seg, At::Y(y)));
        }
    }

    /// 上一章、下一章：跳到相邻一章的开头。超长章节切成的几段算同一章。返回是否跳了。
    pub fn go_chapter(&self, forward: bool) -> bool {
        let target = {
            let st = self.state.borrow();
            let (Some(content), Some((seg, _))) = (&st.content, st.flow.locate(0)) else { return false };
            let book = &content.book;
            let start = chapter_start(book, seg);
            if forward {
                let mut s = seg + 1;
                while s < book.segments.len() && !book.ends_chapter(s - 1) {
                    s += 1;
                }
                (s < book.segments.len()).then_some(s)
            } else {
                (start > 0).then(|| chapter_start(book, start - 1))
            }
        };
        match target {
            Some(seg) => {
                self.show(|_| (seg, At::Y(0)));
                true
            }
            None => false,
        }
    }

    // ------------------------------------------------------------------ 内部

    fn show(&self, target: impl FnOnce(&Book) -> (usize, At)) {
        {
            let mut st = self.state.borrow_mut();
            let Some(book) = st.content.as_ref().map(|c| c.book.clone()) else {
                drop(st);
                self.sync_bar();
                self.refresh();
                return;
            };
            let (seg, at) = target(&book);
            if let Some((flow, mut loader)) = st.split(self.canvas) {
                flow.show(&mut loader, seg, at);
            }
        }
        self.sync_bar();
        self.refresh();
    }

    fn refresh(&self) {
        self.canvas.refresh(false, None);
    }

    fn moved(&self) {
        self.sync_bar();
        self.refresh();
        if let Some(f) = &*self.on_moved.borrow() {
            f();
        }
    }

    fn scroll_by(&self, dy: i32) {
        let changed = {
            let mut st = self.state.borrow_mut();
            match st.split(self.canvas) {
                Some((flow, mut loader)) => flow.scroll_by(&mut loader, dy),
                None => false,
            }
        };
        if changed {
            self.moved();
        }
    }

    /// 画布大小或字体变了：重算排版宽度和视口高度。宽度变了（或 `force`）时重新排版。
    fn update_geometry(&self, force: bool) {
        let size = self.canvas.get_client_size();
        {
            let mut st = self.state.borrow_mut();
            let width = (size.width - 2 * st.pad_x()).max(st.metrics.body_height);
            let viewport = (size.height - st.inset()).max(1);
            let relayout = force || width != st.width;
            st.width = width;
            if let Some((flow, mut loader)) = st.split(self.canvas) {
                flow.set_viewport(viewport, &mut loader);
                if relayout {
                    flow.relayout(&mut loader);
                }
            } else {
                st.flow.set_viewport(viewport, &mut NoSource);
            }
        }
        self.sync_bar();
        self.refresh();
    }

    /// 滚动条：范围是全书，位置是首行的原文偏移，滑块长度是一屏的字节数。
    fn sync_bar(&self) {
        let st = self.state.borrow();
        if st.tracking {
            return;
        }
        let (Some(content), Some(top), Some(bottom)) = (&st.content, st.flow.top_src(), st.flow.bottom_src()) else {
            self.bar.set_scrollbar(0, 1, 1, 1, true);
            self.bar.enable(false);
            return;
        };
        let scale = st.bar_scale;
        let range = (content.book.text.len() / scale).max(1) as i32;
        let thumb = ((bottom.saturating_sub(top)) / scale).max(1) as i32;
        self.bar.enable(true);
        self.bar.set_scrollbar((top / scale) as i32, thumb, range, thumb, true);
    }

    fn bind_events(self: &Rc<Self>) {
        let v = self.clone();
        self.canvas.on_paint(move |_| v.paint());
        self.canvas.on_erase_background(|event| event.skip(false));
        let v = self.clone();
        self.canvas.on_size(move |event| {
            v.update_geometry(false);
            event.skip(true);
        });

        let v = self.clone();
        self.canvas.on_key_down(move |event| {
            let handled = match &event {
                WindowEventData::Keyboard(key) => v.on_key(key),
                _ => false,
            };
            event.skip(!handled);
        });
        let v = self.clone();
        self.canvas.on_mouse_wheel(move |event| {
            if let WindowEventData::MouseButton(m) = &event {
                v.on_wheel(m.event.get_wheel_rotation(), m.event.get_wheel_delta());
            }
            event.skip(false);
        });
        let v = self.clone();
        self.bar.on_mouse_wheel(move |event| {
            if let WindowEventData::MouseButton(m) = &event {
                v.on_wheel(m.event.get_wheel_rotation(), m.event.get_wheel_delta());
            }
            event.skip(false);
        });

        let v = self.clone();
        self.canvas.on_mouse_left_down(move |event| {
            if let WindowEventData::MouseButton(m) = &event
                && let Some(p) = m.get_position()
            {
                v.on_left_down(p, m.event.event.shift_down());
            }
            event.skip(true);
        });
        let v = self.clone();
        self.canvas.on_mouse_motion(move |event| {
            if let WindowEventData::MouseMotion(m) = &event
                && let Some(p) = m.get_position()
            {
                v.on_drag(p);
            }
            event.skip(true);
        });
        let v = self.clone();
        self.canvas.on_mouse_left_up(move |event| {
            v.on_left_up();
            event.skip(true);
        });
        let v = self.clone();
        self.canvas.on_mouse_left_double_click(move |event| {
            if let WindowEventData::MouseButton(m) = &event
                && let Some(p) = m.get_position()
            {
                v.select_word(p);
            }
            event.skip(true);
        });
        let v = self.clone();
        self.canvas.on_mouse_right_up(move |_| v.context_menu());
        let v = self.clone();
        self.canvas.on_menu_selected(move |event| {
            if event.event().get_id() == ID_COPY {
                v.copy();
            } else {
                event.event().skip(true);
            }
        });

        // 滚动条：按钮和空白处按行、按页滚动；拖动滑块按原文偏移跳转。
        let v = self.clone();
        self.bar.on_scroll_lineup(move |_| v.bar_step(-1, false));
        let v = self.clone();
        self.bar.on_scroll_linedown(move |_| v.bar_step(1, false));
        let v = self.clone();
        self.bar.on_scroll_pageup(move |_| v.bar_step(-1, true));
        let v = self.clone();
        self.bar.on_scroll_pagedown(move |_| v.bar_step(1, true));
        let v = self.clone();
        self.bar.on_scroll_top(move |_| v.go_end(false));
        let v = self.clone();
        self.bar.on_scroll_bottom(move |_| v.go_end(true));
        let v = self.clone();
        self.bar.on_thumb_track(move |event| {
            if let Some(pos) = event.get_position() {
                v.on_thumb(pos, true);
            }
        });
        let v = self.clone();
        self.bar.on_thumb_release(move |event| {
            let pos = event.get_position().unwrap_or_else(|| v.bar.thumb_position());
            v.on_thumb(pos, false);
        });
    }

    // ------------------------------------------------------------------ 键盘、滚轮、滚动条

    fn on_key(&self, key: &wxdragon::event::KeyboardEvent) -> bool {
        let e = &key.event;
        if e.alt_down() || self.state.borrow().content.is_none() {
            return false;
        }
        let Some(code) = key.get_key_code() else { return false };
        let (line, page) = {
            let st = self.state.borrow();
            (st.line_step(), st.page_step())
        };
        if e.control_down() {
            match code {
                c if c == 'C' as i32 || c == WXK_INSERT => self.copy(),
                c if c == 'A' as i32 => self.select_segment(),
                WXK_HOME | WXK_NUMPAD_HOME => self.go_end(false),
                WXK_END | WXK_NUMPAD_END => self.go_end(true),
                _ => return false,
            }
            return true;
        }
        match code {
            WXK_DOWN | WXK_NUMPAD_DOWN => self.scroll_by(line),
            WXK_UP | WXK_NUMPAD_UP => self.scroll_by(-line),
            WXK_PAGEDOWN | WXK_NUMPAD_PAGEDOWN => self.scroll_by(page),
            WXK_PAGEUP | WXK_NUMPAD_PAGEUP => self.scroll_by(-page),
            WXK_SPACE if e.shift_down() => self.scroll_by(-page),
            WXK_SPACE => self.scroll_by(page),
            WXK_HOME | WXK_NUMPAD_HOME => self.go_chapter_edge(false),
            WXK_END | WXK_NUMPAD_END => self.go_chapter_edge(true),
            _ => return false,
        }
        true
    }

    fn on_wheel(&self, rotation: i32, delta: i32) {
        if rotation == 0 {
            return;
        }
        let dy = {
            let mut st = self.state.borrow_mut();
            let delta = if delta > 0 { delta } else { 120 };
            // 一格滚 3 行；高精度滚轮一次只给几分之一格，余数攒着。
            let total = st.wheel_rest - rotation * WHEEL_LINES * st.line_step();
            st.wheel_rest = total % delta;
            total / delta
        };
        self.scroll_by(dy);
    }

    fn bar_step(&self, direction: i32, page: bool) {
        let step = {
            let st = self.state.borrow();
            if page { st.page_step() } else { st.line_step() }
        };
        self.scroll_by(direction * step);
        self.sync_bar();
        self.focus();
    }

    /// 拖动滑块：`pos` 是滚动条位置（原文偏移 / bar_scale）。松开时把滚动条对齐实际位置。
    fn on_thumb(&self, pos: i32, tracking: bool) {
        let src = {
            let mut st = self.state.borrow_mut();
            st.tracking = tracking;
            let Some(content) = &st.content else { return };
            content.book.clamp_offset(pos.max(0) as usize * st.bar_scale)
        };
        self.show_src(src);
        self.moved();
        if !tracking {
            self.focus();
        }
    }

    /// 全书开头或末尾。
    fn go_end(&self, end: bool) {
        self.show(|book| if end { (book.segments.len() - 1, At::End) } else { (0, At::Y(0)) });
        self.moved();
    }

    /// Home、End：本章开头、本章末尾。
    fn go_chapter_edge(&self, end: bool) {
        let Some((seg, _)) = self.state.borrow().flow.locate(0) else { return };
        self.show(|book| {
            if end {
                let mut s = seg;
                while !book.ends_chapter(s) {
                    s += 1;
                }
                (s, At::End)
            } else {
                (chapter_start(book, seg), At::Y(0))
            }
        });
        self.moved();
    }

    // ------------------------------------------------------------------ 选中与复制

    /// 画布坐标 → 文字位置。
    fn hit(&self, st: &mut State, p: Point) -> Option<Mark> {
        let (seg, line) = st.flow.locate(p.y - st.inset())?;
        let x = p.x - st.pad_x();
        let laid = st.flow.get(seg)?;
        let byte = laid.byte_at_x(line, x, &mut st.metrics);
        Some(Mark { seg, byte })
    }

    fn on_left_down(&self, p: Point, extend: bool) {
        self.focus();
        {
            let mut st = self.state.borrow_mut();
            let Some(mark) = self.hit(&mut st, p) else { return };
            st.selection = match st.selection {
                Some((anchor, _)) if extend => Some((anchor, mark)),
                _ => Some((mark, mark)),
            };
            st.dragging = true;
        }
        self.canvas.capture_mouse();
        self.refresh();
    }

    fn on_drag(&self, p: Point) {
        if !self.state.borrow().dragging {
            return;
        }
        // 拖到视口外时顺势滚动。
        let height = self.canvas.get_client_size().height;
        let dy = if p.y < 0 {
            p.y / 2 - 1
        } else if p.y > height {
            (p.y - height) / 2 + 1
        } else {
            0
        };
        if dy != 0 {
            self.scroll_by(dy);
        }
        {
            let mut st = self.state.borrow_mut();
            let clamped = Point::new(p.x, p.y.clamp(0, height - 1));
            if let (Some((anchor, _)), Some(mark)) = (st.selection, self.hit(&mut st, clamped)) {
                st.selection = Some((anchor, mark));
            }
        }
        self.refresh();
    }

    fn on_left_up(&self) {
        let was_dragging = std::mem::replace(&mut self.state.borrow_mut().dragging, false);
        if was_dragging && self.canvas.has_capture() {
            self.canvas.release_mouse();
        }
    }

    fn select_word(&self, p: Point) {
        {
            let mut st = self.state.borrow_mut();
            let Some(mark) = self.hit(&mut st, p) else { return };
            let Some(laid) = st.flow.get(mark.seg) else { return };
            let word = laid.word_at(mark.byte);
            st.selection = Some((Mark { seg: mark.seg, byte: word.start }, Mark { seg: mark.seg, byte: word.end }));
        }
        self.refresh();
    }

    /// Ctrl+A：选中首行所在的整段（通常是一章）。
    fn select_segment(&self) {
        {
            let mut st = self.state.borrow_mut();
            let Some((seg, _)) = st.flow.locate(0) else { return };
            let len = st.flow.get(seg).map_or(0, |l| l.rendered.text.len());
            st.selection = Some((Mark { seg, byte: 0 }, Mark { seg, byte: len }));
        }
        self.refresh();
    }

    fn copy(&self) {
        let text = self.selected_text();
        if !text.is_empty() {
            Clipboard::get().set_text(&text);
        }
    }

    fn context_menu(&self) {
        let has_selection = self.state.borrow().ordered_selection().is_some();
        let mut menu = Menu::builder().append_item(ID_COPY, "复制(&C)\tCtrl+C", "复制选中的文字").build();
        menu.enable_item(ID_COPY, has_selection);
        self.canvas.popup_menu(&mut menu, None);
    }

    // ------------------------------------------------------------------ 绘制

    fn paint(&self) {
        let dc = AutoBufferedPaintDC::new(&self.canvas);
        let size = self.canvas.get_client_size();
        let background = SystemSettings::get_colour(SystemColour::Window);
        let text_colour = SystemSettings::get_colour(SystemColour::WindowText);
        dc.set_background(background);
        dc.clear();

        let mut st = self.state.borrow_mut();
        let (pad, inset) = (st.pad_x(), st.inset());
        let width = st.width;
        if st.content.is_none() {
            dc.set_font(&st.metrics.body);
            dc.set_text_foreground(SystemSettings::get_colour(SystemColour::GrayText));
            dc.draw_text(&self.hint, pad, inset);
            return;
        }

        let dark = luminance(background) < 128;
        let selection_colour = if dark { Colour::rgb(38, 79, 120) } else { Colour::rgb(204, 232, 255) };
        let marker_colour = blend(text_colour, background, 0.3);
        let selection = st.ordered_selection();
        let State { flow, metrics, .. } = &mut *st;
        let mut current_font: Option<LineKind> = None;
        dc.set_text_foreground(text_colour);
        dc.set_background_mode(BackgroundMode::Transparent);
        // 顶部留白里不画字：滚动时半行文字从留白下沿出入，留白始终干净。
        dc.set_clipping_region(0, inset, size.width, (size.height - inset).max(0));

        for (seg, laid, seg_top) in flow.visible(0) {
            let first = laid.line_at_y(-seg_top);
            for (i, line) in laid.lines.iter().enumerate().skip(first) {
                let y = inset + seg_top + line.y;
                if y >= size.height {
                    break;
                }
                if line.kind == LineKind::Marker {
                    // 章末细线：居中，宽度为排版宽度的三分之一，最多 12 个字。
                    let w = (width / 3).min(metrics.body_height * 12);
                    let x = pad + (width - w) / 2;
                    let mid = y + line.height / 2;
                    dc.set_pen(marker_colour, 1, PenStyle::Solid);
                    dc.draw_line(x, mid, x + w, mid);
                    continue;
                }
                if let Some((a, b)) = selection {
                    let line_start = Mark { seg, byte: line.start };
                    let line_end = Mark { seg, byte: line.end };
                    if a <= line_end && b > line_start {
                        let x0 = if a > line_start { laid.x_at(i, a.byte, metrics) } else { 0 };
                        // 选区越过行尾时多画半个字宽，表示换行也选中了。
                        let x1 = if b <= line_end {
                            laid.x_at(i, b.byte, metrics)
                        } else {
                            laid.x_at(i, line.end, metrics) + metrics.body_height / 2
                        };
                        dc.set_pen(selection_colour, 1, PenStyle::Transparent);
                        dc.set_brush(selection_colour, BrushStyle::Solid);
                        dc.draw_rectangle(pad + x0, y, (x1 - x0).max(1), line.height);
                    }
                }
                let text = laid.line_text(i);
                if text.is_empty() {
                    continue;
                }
                if current_font != Some(line.kind) {
                    dc.set_font(if line.kind == LineKind::Heading { &metrics.heading } else { &metrics.body });
                    current_font = Some(line.kind);
                }
                let baseline = y + (line.height - metrics.char_height(line.kind)) / 2;
                dc.draw_text(&printable(text), pad, baseline);
            }
        }
    }
}

/// 没有内容时给 Flow 用的空来源。
struct NoSource;

impl Source for NoSource {
    fn count(&self) -> usize {
        0
    }
    fn load(&mut self, _segment: usize) -> Laid {
        unreachable!("没有内容时不会加载")
    }
}

/// 一章的第一段：超长章节切成的几段里最前面的那段。
fn chapter_start(book: &Book, mut seg: usize) -> usize {
    while seg > 0 && !book.ends_chapter(seg - 1) {
        seg -= 1;
    }
    seg
}

/// 绘制用的文字：Tab 换成 4 个空格，其他控制字符去掉（与 Metrics::prepare 的量法一致）。
fn printable(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.chars().any(char::is_control) {
        return text.into();
    }
    text.chars()
        .filter_map(|c| match c {
            '\t' => Some("    ".to_string()),
            c if c.is_control() => None,
            c => Some(c.to_string()),
        })
        .collect::<String>()
        .into()
}

fn luminance(c: Colour) -> u32 {
    (c.r as u32 * 299 + c.g as u32 * 587 + c.b as u32 * 114) / 1000
}

/// `a` 占 `t`，`b` 占 `1 - t` 的混合色。
fn blend(a: Colour, b: Colour, t: f32) -> Colour {
    let mix = |x: u8, y: u8| (x as f32 * t + y as f32 * (1.0 - t)).round() as u8;
    Colour::rgb(mix(a.r, b.r), mix(a.g, b.g), mix(a.b, b.b))
}
