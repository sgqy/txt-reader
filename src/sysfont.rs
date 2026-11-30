//! 设置里没指定字体时，按简体中文挑选系统字体。
//!
//! Linux：汉字由中日韩共用，区域设置没有给出语言时（例如 `C.UTF-8`），
//! fontconfig 的回退顺序里排在前面的常是日文字体（Noto Sans CJK JP），
//! 简体字会显示成日文字形。设置 `PANGO_LANGUAGE` 也不起作用。
//! 这里直接问 fontconfig“简体中文用哪个无衬线字体”，确认它真能显示汉字后作为默认字体。
//!
//! Windows：默认字体已是微软雅黑（见 reader-core 的设置默认值），这里返回 `None`。

/// 系统里适合显示简体中文的字体名；找不到能显示汉字的字体时返回 `None`。
pub fn default_chinese_face() -> Option<String> {
    use std::sync::OnceLock;
    static FACE: OnceLock<Option<String>> = OnceLock::new();
    FACE.get_or_init(imp::query).clone()
}

/// 界面字体（章节列表、状态栏、子窗口）。字号沿用系统界面字号，只换字体名。
/// Windows 用微软雅黑 UI；Linux 用按简体中文挑选的字体。
pub fn ui_face() -> Option<String> {
    if cfg!(windows) { Some("Microsoft YaHei UI".into()) } else { default_chinese_face() }
}

/// 给控件设置界面字体：字体名用 [`ui_face`]，字号沿用控件当前的（系统界面字号）。
/// 对窗口调用时，之后在它里面创建的子控件会继承这个字体。
pub fn set_ui_font(widget: &dyn wxdragon::WxWidget) {
    use wxdragon::prelude::Font;
    let Some(face) = ui_face() else { return };
    let size = widget.get_font().map_or(9, |f| f.get_point_size());
    if let Some(font) = Font::builder().with_face_name(&face).with_point_size(size).build() {
        widget.set_font(&font);
    }
}

/// 把整个程序的界面字体换成 [`ui_face`]（在创建任何控件之前调用）。
///
/// Linux：改 GTK 的 `gtk-font-name`，菜单、对话框、列表都跟着变，字号保持不变。
/// Windows：菜单栏用系统菜单字体，wxWidgets 没有按程序修改的接口；其余控件由调用方逐个设置。
pub fn apply_ui_font() {
    #[cfg(target_os = "linux")]
    if let Some(face) = ui_face() {
        imp::set_gtk_font_family(&face);
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::ffi::{CStr, c_char, c_int, c_void};
    use std::ptr::null_mut;

    const FC_MATCH_PATTERN: c_int = 0;
    const FC_RESULT_MATCH: c_int = 0;

    #[link(name = "fontconfig")]
    unsafe extern "C" {
        fn FcNameParse(name: *const u8) -> *mut c_void;
        fn FcConfigSubstitute(config: *mut c_void, pattern: *mut c_void, kind: c_int) -> c_int;
        fn FcDefaultSubstitute(pattern: *mut c_void);
        fn FcFontMatch(config: *mut c_void, pattern: *mut c_void, result: *mut c_int) -> *mut c_void;
        fn FcPatternGetString(pattern: *mut c_void, object: *const c_char, n: c_int, value: *mut *mut u8) -> c_int;
        fn FcPatternGetCharSet(pattern: *mut c_void, object: *const c_char, n: c_int, value: *mut *mut c_void)
        -> c_int;
        fn FcCharSetHasChar(charset: *const c_void, ucs4: u32) -> c_int;
        fn FcPatternDestroy(pattern: *mut c_void);
    }

    #[link(name = "gtk-3")]
    unsafe extern "C" {
        fn gtk_settings_get_default() -> *mut c_void;
    }

    #[link(name = "gobject-2.0")]
    unsafe extern "C" {
        fn g_object_get(object: *mut c_void, first_property: *const c_char, ...);
        fn g_object_set(object: *mut c_void, first_property: *const c_char, ...);
    }

    #[link(name = "glib-2.0")]
    unsafe extern "C" {
        fn g_free(mem: *mut c_void);
    }

    #[link(name = "pango-1.0")]
    unsafe extern "C" {
        fn pango_font_description_from_string(text: *const c_char) -> *mut c_void;
        fn pango_font_description_set_family(desc: *mut c_void, family: *const c_char);
        fn pango_font_description_to_string(desc: *const c_void) -> *mut c_char;
        fn pango_font_description_free(desc: *mut c_void);
    }

    /// 把 GTK 默认界面字体的字体名换成 `family`，字号、粗细不变。
    pub fn set_gtk_font_family(family: &str) {
        let Ok(family) = std::ffi::CString::new(family) else { return };
        // SAFETY: GtkSettings 在 GTK 初始化后一直存在；g_object_get 返回的字符串和
        // pango_font_description_to_string 的结果都由我们用 g_free 释放；描述对象用完即释放。
        unsafe {
            let settings = gtk_settings_get_default();
            if settings.is_null() {
                return;
            }
            let mut current: *mut c_char = null_mut();
            g_object_get(settings, c"gtk-font-name".as_ptr(), &mut current as *mut *mut c_char, null_mut::<c_void>());
            let desc = pango_font_description_from_string(if current.is_null() { c"Sans 10".as_ptr() } else { current });
            let before = if current.is_null() { String::new() } else { CStr::from_ptr(current).to_string_lossy().into_owned() };
            g_free(current.cast());
            pango_font_description_set_family(desc, family.as_ptr());
            let name = pango_font_description_to_string(desc);
            pango_font_description_free(desc);
            g_object_set(settings, c"gtk-font-name".as_ptr(), name, null_mut::<c_void>());
            crate::debuglog::dlog!("gtk-font-name: {before:?} → {:?}", CStr::from_ptr(name).to_string_lossy());
            g_free(name.cast());
        }
    }

    pub fn query() -> Option<String> {
        // SAFETY: 按 fontconfig 文档的标准用法：解析模式、替换、匹配，再从匹配结果里读属性。
        // 返回的字符串和字符集归匹配结果所有，复制出来之后才销毁它。
        unsafe {
            let pattern = FcNameParse(c"sans-serif:lang=zh-cn".as_ptr().cast());
            if pattern.is_null() {
                return None;
            }
            FcConfigSubstitute(null_mut(), pattern, FC_MATCH_PATTERN);
            FcDefaultSubstitute(pattern);
            let mut result = 0;
            let matched = FcFontMatch(null_mut(), pattern, &mut result);
            FcPatternDestroy(pattern);
            if matched.is_null() {
                return None;
            }

            let mut charset = null_mut();
            let shows_han = FcPatternGetCharSet(matched, c"charset".as_ptr(), 0, &mut charset) == FC_RESULT_MATCH
                && FcCharSetHasChar(charset, u32::from('中')) != 0;
            let mut family = null_mut();
            let face = (shows_han
                && FcPatternGetString(matched, c"family".as_ptr(), 0, &mut family) == FC_RESULT_MATCH
                && !family.is_null())
            .then(|| CStr::from_ptr(family.cast()).to_string_lossy().into_owned());
            FcPatternDestroy(matched);
            face
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    pub fn query() -> Option<String> {
        None
    }
}
