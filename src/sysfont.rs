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
