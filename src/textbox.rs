//! 只读文本框的滚动查询与控制。
//!
//! wxWidgets 没有“首个可见字符”“是否滚到底”这类接口，Windows 上直接给 RichEdit 发消息。
//! 位置单位与 wxTextCtrl 一致：UTF-16 码元，换行算 1。

use wxdragon::prelude::*;

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;

    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetScrollBarInfo, GetScrollInfo, OBJID_VSCROLL, SB_BOTTOM, SB_LINEDOWN, SB_LINEUP, SB_PAGEDOWN, SB_PAGEUP, SB_TOP,
        SB_VERT, SCROLLBARINFO, SCROLLINFO, SIF_ALL, SPI_GETWHEELSCROLLLINES, SendMessageW, SystemParametersInfoW,
        WM_VSCROLL,
    };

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

    #[derive(Clone, Copy)]
    pub enum Scroll {
        LineUp,
        LineDown,
        PageUp,
        PageDown,
        Top,
        Bottom,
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

    /// 系统设置的“滚轮每格滚动行数”；设成“一次一屏”时返回 `None`。
    pub fn wheel_lines() -> Option<u32> {
        let mut lines: u32 = 3;
        // SAFETY: SPI_GETWHEELSCROLLLINES 把结果写进 u32。
        let ok = unsafe { SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, (&raw mut lines).cast(), 0) } != 0;
        match (ok, lines) {
            (false, _) => Some(3),
            (true, u32::MAX) => None,
            (true, n) => Some(n),
        }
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
}

#[cfg(windows)]
pub use imp::Scroll;

/// 对 TextCtrl 的薄包装，集中所有平台相关的滚动操作。
#[derive(Clone, Copy)]
pub struct TextBox<'a>(pub &'a TextCtrl);

#[cfg(windows)]
impl TextBox<'_> {
    fn hwnd(&self) -> *mut std::ffi::c_void {
        self.0.get_handle()
    }

    pub fn top_position(&self) -> i64 {
        imp::top_position(self.hwnd())
    }

    /// 创建文本框后调用一次，见 [`imp::disable_font_binding`]。
    pub fn disable_font_binding(&self) {
        imp::disable_font_binding(self.hwnd());
    }

    /// 把 `pos` 所在行滚到顶部，并把插入点放在那里（避免之后按键时视图跳回插入点）。
    pub fn scroll_to(&self, pos: i64) {
        self.0.set_insertion_point(pos);
        imp::scroll_to_top(self.hwnd(), pos);
    }

    pub fn at_top(&self) -> bool {
        imp::at_top(self.hwnd())
    }

    /// 滚动状态的文字描述，写调试日志用。
    pub fn describe(&self) -> String {
        imp::describe(self.hwnd())
    }

    pub fn at_bottom(&self) -> bool {
        imp::at_bottom(self.hwnd())
    }

    pub fn scroll(&self, how: Scroll) {
        imp::scroll(self.hwnd(), how);
    }

    /// 按滚轮格数滚动：正数向下。每格滚动系统设置的行数（或一屏）。
    pub fn scroll_wheel_notches(&self, notches: i32) {
        let down = notches > 0;
        let steps = match imp::wheel_lines() {
            Some(lines) => (notches.unsigned_abs() * lines, if down { Scroll::LineDown } else { Scroll::LineUp }),
            None => (notches.unsigned_abs(), if down { Scroll::PageDown } else { Scroll::PageUp }),
        };
        for _ in 0..steps.0 {
            imp::scroll(self.hwnd(), steps.1);
        }
    }
}
