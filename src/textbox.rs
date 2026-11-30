//! 只读文本框的滚动查询与控制。
//!
//! wxWidgets 没有“首个可见字符”“是否滚到底”这类接口，这里直接调用原生控件：
//! - Windows：wxTextCtrl 是 RichEdit，发 EM_* / WM_VSCROLL 消息；
//! - Linux：wxTextCtrl 是 GtkScrolledWindow 里的 GtkTextView，用它的纵向 GtkAdjustment。
//!
//! 位置单位与 wxTextCtrl 一致：Windows 上是 UTF-16 码元，GTK 上是字符；换行都算 1。
//! 排版结果按 UTF-16 计数，两者只在基本平面以外的字符（如 emoji）上相差，影响可以忽略。

use wxdragon::prelude::*;

#[derive(Debug, Clone, Copy)]
pub enum Scroll {
    LineUp,
    LineDown,
    PageUp,
    PageDown,
    Top,
    Bottom,
}

#[cfg(not(any(windows, target_os = "linux")))]
compile_error!("文本框滚动控制目前只实现了 Windows 和 Linux（GTK）。");

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;

    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetScrollBarInfo, GetScrollInfo, OBJID_VSCROLL, SB_BOTTOM, SB_LINEDOWN, SB_LINEUP, SB_PAGEDOWN, SB_PAGEUP, SB_TOP,
        SB_VERT, SCROLLBARINFO, SCROLLINFO, SIF_ALL, SPI_GETWHEELSCROLLLINES, SendMessageW, SystemParametersInfoW,
        WM_VSCROLL,
    };

    use super::Scroll;

    // oleacc 的对象状态位（windows-sys 把它们放在 Accessibility 模块里，这里直接写值）。
    const STATE_SYSTEM_UNAVAILABLE: u32 = 0x0000_0001;
    const STATE_SYSTEM_INVISIBLE: u32 = 0x0000_8000;

    const EM_LINESCROLL: u32 = 0x00B6;
    const EM_LINEINDEX: u32 = 0x00BB;
    const EM_GETFIRSTVISIBLELINE: u32 = 0x00CE;
    const EM_EXLINEFROMCHAR: u32 = 0x0400 + 54;
    const EM_SETLANGOPTIONS: u32 = 0x0400 + 120;
    const EM_GETLANGOPTIONS: u32 = 0x0400 + 121;
    const IMF_AUTOFONT: isize = 0x0002;
    const IMF_AUTOFONTSIZEADJUST: isize = 0x0010;
    const IMF_DUALFONT: isize = 0x0080;

    /// 关掉 RichEdit 的自动字体绑定。开着时它按系统区域给汉字另选字体
    /// （日文系统上会换成日文字体），同一段里字形粗细不一，设置的字体也不能全文生效。
    pub fn disable_font_binding(hwnd: *mut c_void) {
        let options = send(hwnd, EM_GETLANGOPTIONS, 0, 0);
        let cleared = options & !(IMF_AUTOFONT | IMF_AUTOFONTSIZEADJUST | IMF_DUALFONT);
        send(hwnd, EM_SETLANGOPTIONS, 0, cleared);
    }

    fn send(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize {
        if hwnd.is_null() {
            return 0;
        }
        // SAFETY: hwnd 来自仍然存活的 wxTextCtrl；这些消息只读写控件自身状态。
        unsafe { SendMessageW(hwnd, msg, wparam, lparam) }
    }

    /// 首个可见行的第一个字符位置。
    pub fn top_position(hwnd: *mut c_void) -> i64 {
        let line = send(hwnd, EM_GETFIRSTVISIBLELINE, 0, 0);
        send(hwnd, EM_LINEINDEX, line as usize, 0).max(0) as i64
    }

    /// 让 `pos` 所在的行成为首个可见行（到末尾滚不动时就停在末尾）。
    pub fn scroll_to_top(hwnd: *mut c_void, pos: i64) {
        let target = send(hwnd, EM_EXLINEFROMCHAR, 0, pos as isize);
        let first = send(hwnd, EM_GETFIRSTVISIBLELINE, 0, 0);
        if target != first {
            send(hwnd, EM_LINESCROLL, 0, target - first);
        }
    }

    /// 内容超过一屏时返回滚动条信息；不足一屏（滚动条被禁用或隐藏）时返回 `None`。
    ///
    /// wx 给 RichEdit 加了 ES_DISABLENOSCROLL：内容放得下时滚动条只是变灰，
    /// RichEdit 不再更新它的范围，GetScrollInfo 会返回上一段的旧值，所以必须先看滚动条状态。
    fn scroll_info(hwnd: *mut c_void) -> Option<SCROLLINFO> {
        if hwnd.is_null() {
            return None;
        }
        let mut bar = SCROLLBARINFO {
            cbSize: size_of::<SCROLLBARINFO>() as u32,
            rcScrollBar: RECT { left: 0, top: 0, right: 0, bottom: 0 },
            dxyLineButton: 0,
            xyThumbTop: 0,
            xyThumbBottom: 0,
            reserved: 0,
            rgstate: [0; 6],
        };
        // SAFETY: bar 已初始化 cbSize；hwnd 有效。
        if unsafe { GetScrollBarInfo(hwnd, OBJID_VSCROLL, &mut bar) } != 0
            && bar.rgstate[0] & (STATE_SYSTEM_UNAVAILABLE | STATE_SYSTEM_INVISIBLE) != 0
        {
            return None;
        }
        let mut si = SCROLLINFO {
            cbSize: size_of::<SCROLLINFO>() as u32,
            fMask: SIF_ALL,
            nMin: 0,
            nMax: 0,
            nPage: 0,
            nPos: 0,
            nTrackPos: 0,
        };
        // SAFETY: si 已按要求初始化 cbSize；hwnd 有效。
        let ok = unsafe { GetScrollInfo(hwnd, SB_VERT, &mut si) } != 0;
        (ok && si.nMax > si.nMin && si.nPage > 0 && (si.nPage as i32) <= si.nMax - si.nMin).then_some(si)
    }

    pub fn describe(hwnd: *mut c_void) -> String {
        let first = send(hwnd, EM_GETFIRSTVISIBLELINE, 0, 0);
        match scroll_info(hwnd) {
            Some(si) => format!("first={first} pos={} page={} max={}", si.nPos, si.nPage, si.nMax),
            None => format!("first={first} (fits)"),
        }
    }

    /// 已在最上面（或内容不足一屏）。
    pub fn at_top(hwnd: *mut c_void) -> bool {
        scroll_info(hwnd).is_none_or(|si| si.nPos <= si.nMin)
    }

    /// 已在最下面（或内容不足一屏）。
    pub fn at_bottom(hwnd: *mut c_void) -> bool {
        scroll_info(hwnd).is_none_or(|si| si.nPos + si.nPage as i32 >= si.nMax)
    }

    pub fn scroll(hwnd: *mut c_void, how: Scroll) {
        let code = match how {
            Scroll::LineUp => SB_LINEUP,
            Scroll::LineDown => SB_LINEDOWN,
            Scroll::PageUp => SB_PAGEUP,
            Scroll::PageDown => SB_PAGEDOWN,
            Scroll::Top => SB_TOP,
            Scroll::Bottom => SB_BOTTOM,
        };
        send(hwnd, WM_VSCROLL, code as usize, 0);
    }

    /// 按滚轮格数滚动（正数向下），每格滚动系统设置的行数；设成“一次一屏”时每格一屏。
    pub fn scroll_wheel(hwnd: *mut c_void, notches: i32) {
        let mut lines: u32 = 3;
        // SAFETY: SPI_GETWHEELSCROLLLINES 把结果写进 u32。
        let ok = unsafe { SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, (&raw mut lines).cast(), 0) } != 0;
        let down = notches > 0;
        let (count, how) = match (ok, lines) {
            (true, u32::MAX) => (1, if down { Scroll::PageDown } else { Scroll::PageUp }),
            (true, n) => (n, if down { Scroll::LineDown } else { Scroll::LineUp }),
            (false, _) => (3, if down { Scroll::LineDown } else { Scroll::LineUp }),
        };
        for _ in 0..notches.unsigned_abs() * count {
            scroll(hwnd, how);
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::ffi::{c_double, c_int, c_void};
    use std::ptr::null_mut;

    use super::Scroll;

    type GType = usize;

    #[repr(C)]
    struct GdkRectangle {
        x: c_int,
        y: c_int,
        width: c_int,
        height: c_int,
    }

    /// GtkTextIter 是调用方在栈上分配的不透明结构（GTK 3 里 80 字节），这里留足空间。
    #[repr(C, align(8))]
    struct GtkTextIter([u8; 128]);

    #[link(name = "gtk-3")]
    unsafe extern "C" {
        fn gtk_text_view_get_type() -> GType;
        fn gtk_scrolled_window_get_type() -> GType;
        fn gtk_bin_get_child(bin: *mut c_void) -> *mut c_void;
        fn gtk_scrollable_get_vadjustment(scrollable: *mut c_void) -> *mut c_void;
        fn gtk_adjustment_get_value(adjustment: *mut c_void) -> c_double;
        fn gtk_adjustment_get_lower(adjustment: *mut c_void) -> c_double;
        fn gtk_adjustment_get_upper(adjustment: *mut c_void) -> c_double;
        fn gtk_adjustment_get_page_size(adjustment: *mut c_void) -> c_double;
        fn gtk_adjustment_get_step_increment(adjustment: *mut c_void) -> c_double;
        fn gtk_adjustment_get_page_increment(adjustment: *mut c_void) -> c_double;
        fn gtk_adjustment_set_value(adjustment: *mut c_void, value: c_double);
        fn gtk_text_view_get_visible_rect(view: *mut c_void, rect: *mut GdkRectangle);
        fn gtk_text_view_get_line_at_y(view: *mut c_void, iter: *mut GtkTextIter, y: c_int, line_top: *mut c_int);
        fn gtk_text_iter_get_offset(iter: *const GtkTextIter) -> c_int;
        fn gtk_text_view_get_buffer(view: *mut c_void) -> *mut c_void;
        fn gtk_text_buffer_get_insert(buffer: *mut c_void) -> *mut c_void;
        fn gtk_text_view_scroll_to_mark(
            view: *mut c_void,
            mark: *mut c_void,
            within_margin: c_double,
            use_align: c_int,
            xalign: c_double,
            yalign: c_double,
        );
    }

    #[link(name = "gobject-2.0")]
    unsafe extern "C" {
        fn g_type_check_instance_is_a(instance: *mut c_void, iface_type: GType) -> c_int;
    }

    /// wxGTK 的多行 wxTextCtrl：GetHandle() 返回外层 GtkScrolledWindow，里面是 GtkTextView。
    /// 拿不到 GtkTextView 时返回空指针，下面的函数都按“不可滚动”处理。
    fn text_view(handle: *mut c_void) -> *mut c_void {
        if handle.is_null() {
            return null_mut();
        }
        // SAFETY: handle 是存活的 GtkWidget；类型检查函数只读对象头。
        unsafe {
            if g_type_check_instance_is_a(handle, gtk_text_view_get_type()) != 0 {
                return handle;
            }
            if g_type_check_instance_is_a(handle, gtk_scrolled_window_get_type()) != 0 {
                let child = gtk_bin_get_child(handle);
                if !child.is_null() && g_type_check_instance_is_a(child, gtk_text_view_get_type()) != 0 {
                    return child;
                }
            }
        }
        null_mut()
    }

    struct Adjustment {
        ptr: *mut c_void,
        value: f64,
        lower: f64,
        upper: f64,
        page: f64,
    }

    fn adjustment(view: *mut c_void) -> Option<Adjustment> {
        if view.is_null() {
            return None;
        }
        // SAFETY: view 是 GtkTextView（实现 GtkScrollable）；返回的调整器归控件所有。
        unsafe {
            let ptr = gtk_scrollable_get_vadjustment(view);
            if ptr.is_null() {
                return None;
            }
            Some(Adjustment {
                ptr,
                value: gtk_adjustment_get_value(ptr),
                lower: gtk_adjustment_get_lower(ptr),
                upper: gtk_adjustment_get_upper(ptr),
                page: gtk_adjustment_get_page_size(ptr),
            })
        }
    }

    pub fn disable_font_binding(_handle: *mut c_void) {}

    /// 首个可见行的第一个字符位置。
    pub fn top_position(handle: *mut c_void) -> i64 {
        let view = text_view(handle);
        if view.is_null() {
            return 0;
        }
        let mut rect = GdkRectangle { x: 0, y: 0, width: 0, height: 0 };
        let mut iter = GtkTextIter([0; 128]);
        let mut line_top = 0;
        // SAFETY: view 有效；rect、iter、line_top 都是调用方分配、GTK 填写的输出参数。
        unsafe {
            gtk_text_view_get_visible_rect(view, &mut rect);
            gtk_text_view_get_line_at_y(view, &mut iter, rect.y, &mut line_top);
            i64::from(gtk_text_iter_get_offset(&iter))
        }
    }

    /// 让插入点所在的行成为首个可见行。调用前插入点已经放在 `_pos`。
    /// 用 scroll_to_mark：版面还没算完时它会等算完再滚。
    pub fn scroll_to_top(handle: *mut c_void, _pos: i64) {
        let view = text_view(handle);
        if view.is_null() {
            return;
        }
        // SAFETY: view 有效；insert 标记归缓冲区所有。
        unsafe {
            let mark = gtk_text_buffer_get_insert(gtk_text_view_get_buffer(view));
            gtk_text_view_scroll_to_mark(view, mark, 0.0, 1, 0.0, 0.0);
        }
    }

    pub fn describe(handle: *mut c_void) -> String {
        match adjustment(text_view(handle)) {
            Some(a) => format!("value={:.0} page={:.0} lower={:.0} upper={:.0}", a.value, a.page, a.lower, a.upper),
            None => "(no adjustment)".into(),
        }
    }

    /// 已在最上面（或内容不足一屏）。
    pub fn at_top(handle: *mut c_void) -> bool {
        adjustment(text_view(handle)).is_none_or(|a| a.value <= a.lower + 0.5)
    }

    /// 已在最下面（或内容不足一屏）。
    pub fn at_bottom(handle: *mut c_void) -> bool {
        adjustment(text_view(handle)).is_none_or(|a| a.value + a.page >= a.upper - 0.5)
    }

    fn set_value(a: &Adjustment, value: f64) {
        let value = value.clamp(a.lower, (a.upper - a.page).max(a.lower));
        // SAFETY: a.ptr 是刚取到的调整器。
        unsafe { gtk_adjustment_set_value(a.ptr, value) };
    }

    pub fn scroll(handle: *mut c_void, how: Scroll) {
        let Some(a) = adjustment(text_view(handle)) else { return };
        // SAFETY: a.ptr 是刚取到的调整器。
        let (step, page) = unsafe { (gtk_adjustment_get_step_increment(a.ptr), gtk_adjustment_get_page_increment(a.ptr)) };
        let target = match how {
            Scroll::LineUp => a.value - step,
            Scroll::LineDown => a.value + step,
            Scroll::PageUp => a.value - page,
            Scroll::PageDown => a.value + page,
            Scroll::Top => a.lower,
            Scroll::Bottom => a.upper,
        };
        set_value(&a, target);
    }

    /// 按滚轮格数滚动（正数向下）。每格的距离与 GTK 自己的滚轮一致：页高的 2/3 次方。
    pub fn scroll_wheel(handle: *mut c_void, notches: i32) {
        let Some(a) = adjustment(text_view(handle)) else { return };
        set_value(&a, a.value + f64::from(notches) * a.page.powf(2.0 / 3.0));
    }
}

/// 对 TextCtrl 的薄包装，集中所有平台相关的滚动操作。
#[derive(Clone, Copy)]
pub struct TextBox<'a>(pub &'a TextCtrl);

impl TextBox<'_> {
    fn handle(&self) -> *mut std::ffi::c_void {
        self.0.get_handle()
    }

    /// 首个可见行的第一个字符位置。
    pub fn top_position(&self) -> i64 {
        imp::top_position(self.handle())
    }

    /// 创建文本框后调用一次。Windows 上关掉 RichEdit 的自动字体绑定，其他平台什么也不做。
    pub fn disable_font_binding(&self) {
        imp::disable_font_binding(self.handle());
    }

    /// 把 `pos` 所在行滚到顶部，并把插入点放在那里（避免之后按键时视图跳回插入点）。
    pub fn scroll_to(&self, pos: i64) {
        self.0.set_insertion_point(pos);
        imp::scroll_to_top(self.handle(), pos);
    }

    /// 已在最上面（或内容不足一屏）。
    pub fn at_top(&self) -> bool {
        imp::at_top(self.handle())
    }

    /// 已在最下面（或内容不足一屏）。
    pub fn at_bottom(&self) -> bool {
        imp::at_bottom(self.handle())
    }

    /// 滚动状态的文字描述，写调试日志用。
    pub fn describe(&self) -> String {
        imp::describe(self.handle())
    }

    pub fn scroll(&self, how: Scroll) {
        imp::scroll(self.handle(), how);
    }

    /// 按滚轮格数滚动：正数向下。
    pub fn scroll_wheel_notches(&self, notches: i32) {
        imp::scroll_wheel(self.handle(), notches);
    }
}
