//! 菜单 ID 与菜单栏。

use std::path::PathBuf;

use reader_core::ChapterEnd;
use wxdragon::prelude::*;

pub mod ids {
    use wxdragon::id::{ID_ABOUT, ID_EXIT, ID_HIGHEST, Id};

    pub const OPEN: Id = ID_HIGHEST + 1;
    pub const CLOSE_BOOK: Id = ID_HIGHEST + 2;
    pub const EXIT: Id = ID_EXIT;

    pub const TOGGLE_TOC: Id = ID_HIGHEST + 10;
    pub const REFLOW: Id = ID_HIGHEST + 11;
    pub const INDENT: Id = ID_HIGHEST + 12;
    pub const BLANK_LINE: Id = ID_HIGHEST + 13;
    pub const FONT: Id = ID_HIGHEST + 14;
    pub const FONT_BIGGER: Id = ID_HIGHEST + 15;
    pub const FONT_SMALLER: Id = ID_HIGHEST + 16;
    pub const SPACING_10: Id = ID_HIGHEST + 20;
    pub const SPACING_12: Id = ID_HIGHEST + 21;
    pub const SPACING_15: Id = ID_HIGHEST + 22;
    pub const SPACING_20: Id = ID_HIGHEST + 23;
    pub const CHAPTER_END_LINE: Id = ID_HIGHEST + 24;
    pub const CHAPTER_END_BLANK: Id = ID_HIGHEST + 25;
    pub const CHAPTER_END_OFF: Id = ID_HIGHEST + 26;

    pub const PREV: Id = ID_HIGHEST + 30;
    pub const NEXT: Id = ID_HIGHEST + 31;
    pub const FIRST: Id = ID_HIGHEST + 32;
    pub const LAST: Id = ID_HIGHEST + 33;
    pub const LOCATE: Id = ID_HIGHEST + 34;
    pub const BACK: Id = ID_HIGHEST + 35;
    pub const FORWARD: Id = ID_HIGHEST + 36;

    pub const BOOKMARK_ADD: Id = ID_HIGHEST + 40;
    pub const BOOKMARK_LIST: Id = ID_HIGHEST + 41;

    pub const SEARCH: Id = ID_HIGHEST + 50;
    pub const RULES: Id = ID_HIGHEST + 51;
    pub const TOC_BUILTIN: Id = ID_HIGHEST + 52;
    pub const TOC_MID: Id = ID_HIGHEST + 53;
    pub const TOC_RULES: Id = ID_HIGHEST + 54;

    pub const ABOUT: Id = ID_ABOUT;

    pub const RECENT_CLEAR: Id = ID_HIGHEST + 99;
    /// 最近打开的第 i 个文件：RECENT_BASE + i。
    pub const RECENT_BASE: Id = ID_HIGHEST + 100;
}

/// 行距菜单项与设置值（十分之一行）的对应关系。
pub const SPACINGS: [(Id, i32); 4] =
    [(ids::SPACING_10, 10), (ids::SPACING_12, 12), (ids::SPACING_15, 15), (ids::SPACING_20, 20)];

/// 章末标记菜单项与设置值的对应关系。
pub const CHAPTER_ENDS: [(Id, ChapterEnd); 3] = [
    (ids::CHAPTER_END_LINE, ChapterEnd::Line),
    (ids::CHAPTER_END_BLANK, ChapterEnd::BlankLines),
    (ids::CHAPTER_END_OFF, ChapterEnd::Off),
];

/// “最近打开”子菜单在“文件”菜单中的位置。
pub const RECENT_MENU_POS: usize = 1;
const RECENT_MENU_LABEL: &str = "最近打开(&R)";

pub fn build_menu_bar(recent: &[PathBuf]) -> MenuBar {
    let file = Menu::builder()
        .append_item(ids::OPEN, "打开(&O)...\tCtrl+O", "打开 txt 文件")
        .append_separator()
        .append_item(ids::CLOSE_BOOK, "关闭(&C)\tCtrl+W", "关闭当前文件")
        .append_separator()
        .append_item(ids::EXIT, "退出(&X)", "退出程序")
        .build();
    file.insert_submenu(RECENT_MENU_POS, build_recent_menu(recent), RECENT_MENU_LABEL, "最近打开的文件");

    let spacing = Menu::builder()
        .append_radio_item(ids::SPACING_10, "单倍(&1)", "单倍行距")
        .append_radio_item(ids::SPACING_12, "1.2 倍(&2)", "1.2 倍行距")
        .append_radio_item(ids::SPACING_15, "1.5 倍(&3)", "1.5 倍行距")
        .append_radio_item(ids::SPACING_20, "2 倍(&4)", "2 倍行距")
        .build();
    let view = Menu::builder()
        .append_check_item(ids::TOGGLE_TOC, "章节列表(&T)\tF9", "显示或隐藏章节列表")
        .append_separator()
        .append_check_item(ids::REFLOW, "整理排版(&R)\tCtrl+R", "标题单独成行、合并被硬截断的行、统一缩进")
        .append_check_item(ids::INDENT, "段首缩进(&I)", "整理排版时段首空两格")
        .append_check_item(ids::BLANK_LINE, "段间空行(&B)", "整理排版时段与段之间空一行")
        .append_separator()
        .append_item(ids::FONT, "字体(&F)...", "选择正文字体")
        .append_item(ids::FONT_BIGGER, "放大字号(&+)\tCtrl+=", "字号加 1")
        .append_item(ids::FONT_SMALLER, "缩小字号(&-)\tCtrl+-", "字号减 1")
        .build();
    view.append_submenu(spacing, "行距(&S)", "行距");
    let chapter_end = Menu::builder()
        .append_radio_item(ids::CHAPTER_END_LINE, "细线(&L)", "章末空一行后画一条浅色细线")
        .append_radio_item(ids::CHAPTER_END_BLANK, "三个空行(&B)", "章末空三行")
        .append_radio_item(ids::CHAPTER_END_OFF, "无(&N)", "章末不加标记")
        .build();
    view.append_submenu(chapter_end, "章末标记(&E)", "一章结束处的提醒");

    let go = Menu::builder()
        .append_item(ids::BACK, "后退(&B)\tAlt+Left", "回到跳转前的位置")
        .append_item(ids::FORWARD, "前进(&W)\tAlt+Right", "撤销后退")
        .append_separator()
        .append_item(ids::PREV, "上一章(&P)\tCtrl+PgUp", "跳到上一章")
        .append_item(ids::NEXT, "下一章(&N)\tCtrl+PgDn", "跳到下一章")
        .append_separator()
        .append_item(ids::FIRST, "第一章(&F)", "跳到开头")
        .append_item(ids::LAST, "最后一章(&L)", "跳到最后一章")
        .append_separator()
        .append_item(ids::LOCATE, "在章节列表中定位(&C)\tCtrl+L", "显示章节列表并选中当前章节")
        .build();

    let bookmarks = Menu::builder()
        .append_item(ids::BOOKMARK_ADD, "添加书签(&A)\tCtrl+D", "在当前位置添加书签")
        .append_item(ids::BOOKMARK_LIST, "书签列表(&L)...\tCtrl+B", "查看、跳转、删除本书的书签")
        .build();

    let toc = Menu::builder()
        .append_check_item(ids::TOC_BUILTIN, "内置规则(&B)", "识别“第…章/回/节/卷”和序章、番外等标题")
        .append_check_item(ids::TOC_MID, "识别段落中间的标题(&M)", "内置规则也认段落中间的标题，要求章号与前后章衔接")
        .append_separator()
        .append_item(ids::TOC_RULES, "自定义规则(&R)...\tCtrl+J", "用正则表达式添加或排除章节标题")
        .build();
    let tools = Menu::builder()
        .append_item(ids::SEARCH, "全文搜索(&F)...\tCtrl+F", "在全书中搜索文字或正则表达式")
        .append_item(ids::RULES, "替换规则(&R)...\tCtrl+H", "设置显示时替换的文字（不改文件）")
        .build();
    tools.append_submenu(toc, "章节识别(&C)", "章节标题的识别规则");

    let help = Menu::builder().append_item(ids::ABOUT, "关于(&A)", "关于本程序").build();

    MenuBar::builder()
        .append(file, "文件(&F)")
        .append(view, "视图(&V)")
        .append(go, "跳转(&G)")
        .append(bookmarks, "书签(&B)")
        .append(tools, "工具(&T)")
        .append(help, "帮助(&H)")
        .build()
}

fn build_recent_menu(recent: &[PathBuf]) -> Menu {
    let menu = Menu::builder().build();
    if recent.is_empty() {
        if let Some(item) = menu.append(ids::RECENT_BASE, "（无）", "", ItemKind::Normal) {
            item.enable(false);
        }
        return menu;
    }
    for (i, path) in recent.iter().enumerate() {
        let label = format!("&{} {}", (i + 1) % 10, path.display()).replace('\t', " ");
        menu.append(ids::RECENT_BASE + i as i32, &label, &path.display().to_string(), ItemKind::Normal);
    }
    menu.append_separator();
    menu.append(ids::RECENT_CLEAR, "清空列表(&C)", "清空最近打开列表", ItemKind::Normal);
    menu
}

/// 用新的列表替换“文件 → 最近打开”子菜单。
pub fn update_recent_menu(menu_bar: &MenuBar, recent: &[PathBuf]) {
    let Some(file) = menu_bar.get_menu(0) else { return };
    if let Some(old) = file.find_item_by_position(RECENT_MENU_POS) {
        file.delete_item(&old);
    }
    file.insert_submenu(RECENT_MENU_POS, build_recent_menu(recent), RECENT_MENU_LABEL, "最近打开的文件");
}
