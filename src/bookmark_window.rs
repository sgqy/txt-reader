//! 书签子窗口（非模态）：列出本书书签，选中即跳转；可添加当前位置、编辑备注、删除。
//! 书签保存在设置文件里，按位置排序。

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use reader_core::Bookmark;
use wxdragon::dialogs::{Dialog, DialogStyle};
use wxdragon::prelude::*;
use wxdragon::widgets::list_ctrl::{ListColumnFormat, ListItemState};

use crate::reader::{JumpKind, with_reader};
use crate::sysfont;

pub struct BookmarkWindow {
    dialog: Dialog,
    list: ListCtrl,
    items: RefCell<Vec<Bookmark>>,
    /// 重建列表期间置位，忽略由此产生的选中事件。
    refreshing: Cell<bool>,
}

impl BookmarkWindow {
    pub fn new(parent: &Frame) -> Rc<BookmarkWindow> {
        let dialog = Dialog::builder(parent, "书签")
            .with_style(DialogStyle::DefaultDialogStyle | DialogStyle::ResizeBorder)
            .with_size(720, 420)
            .build();
        sysfont::set_ui_font(&dialog);

        let list = ListCtrl::builder(&dialog).with_style(ListCtrlStyle::Report | ListCtrlStyle::SingleSel).build();
        list.insert_column(0, "章节", ListColumnFormat::Left, 220);
        list.insert_column(1, "摘录", ListColumnFormat::Left, 320);
        list.insert_column(2, "备注", ListColumnFormat::Left, 220);
        let add = Button::builder(&dialog).with_label("添加当前位置").build();
        let note = Button::builder(&dialog).with_label("编辑备注…").build();
        let delete = Button::builder(&dialog).with_label("删除").build();

        let buttons = BoxSizer::builder(Orientation::Horizontal).build();
        buttons.add(&add, 0, SizerFlag::Right, 6);
        buttons.add(&note, 0, SizerFlag::Right, 6);
        buttons.add(&delete, 0, SizerFlag::All, 0);
        let main = BoxSizer::builder(Orientation::Vertical).build();
        main.add(&list, 1, SizerFlag::Expand | SizerFlag::All, 8);
        main.add_sizer(&buttons, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Bottom, 8);
        dialog.set_sizer(main, true);

        let window = Rc::new(BookmarkWindow { dialog, list, items: RefCell::new(Vec::new()), refreshing: Cell::new(false) });
        let weak: Weak<BookmarkWindow> = Rc::downgrade(&window);

        add.on_click(|_| {
            with_reader(|r| r.add_bookmark_here());
        });
        let w = weak.clone();
        note.on_click(move |_| {
            if let Some(w) = w.upgrade() {
                w.edit_note();
            }
        });
        let w = weak.clone();
        delete.on_click(move |_| {
            if let Some(w) = w.upgrade() {
                w.delete_selected();
            }
        });
        let w = weak.clone();
        window.list.on_item_selected(move |event| {
            if let Some(w) = w.upgrade() {
                w.jump_to(event.get_item_index());
            }
        });
        let w = weak.clone();
        window.dialog.on_close(move |event| {
            if let Some(w) = w.upgrade() {
                w.dialog.show(false);
            }
            event.skip(false);
        });
        let w = weak;
        window.dialog.on_char_hook(move |event| {
            if let Some(w) = w.upgrade() {
                event.skip(!crate::reader::hide_on_escape(&w.dialog, &event));
            }
        });
        window
    }

    pub fn present(&self) {
        self.refresh();
        self.dialog.show(true);
        self.dialog.raise();
        self.list.set_focus();
    }

    /// 从设置里重新读取当前书的书签。
    pub fn refresh(&self) {
        let items = with_reader(|r| r.bookmarks()).unwrap_or_default();
        let selected = self.list.get_first_selected_item();
        self.refreshing.set(true);
        self.list.delete_all_items();
        for (i, b) in items.iter().enumerate() {
            let row = i as i64;
            self.list.insert_item(row, &b.chapter, None);
            self.list.set_item_text_by_column(row, 1, &b.excerpt);
            self.list.set_item_text_by_column(row, 2, &b.note);
        }
        if selected >= 0 && (selected as usize) < items.len() {
            let state = ListItemState::Selected | ListItemState::Focused;
            self.list.set_item_state(selected as i64, state, state);
        }
        self.refreshing.set(false);
        *self.items.borrow_mut() = items;
    }

    fn selected(&self) -> Option<usize> {
        usize::try_from(self.list.get_first_selected_item()).ok().filter(|&i| i < self.items.borrow().len())
    }

    fn jump_to(&self, index: i32) {
        if self.refreshing.get() {
            return;
        }
        let offset = usize::try_from(index).ok().and_then(|i| self.items.borrow().get(i).map(|b| b.offset));
        if let Some(offset) = offset {
            with_reader(|r| r.jump(offset, JumpKind::Bookmark, None));
        }
    }

    fn edit_note(&self) {
        let Some(index) = self.selected() else { return };
        let current = self.items.borrow()[index].note.clone();
        let dialog = TextEntryDialog::builder(&self.dialog, "书签备注：", "编辑备注").with_default_value(&current).build();
        if dialog.show_modal() != ID_OK {
            return;
        }
        let note = dialog.get_value().unwrap_or_default();
        with_reader(|r| {
            r.edit_bookmarks(|list| match list.get_mut(index) {
                Some(b) if b.note != note => {
                    b.note = note;
                    true
                }
                _ => false,
            })
        });
        self.refresh();
    }

    fn delete_selected(&self) {
        let Some(index) = self.selected() else { return };
        with_reader(|r| {
            r.edit_bookmarks(|list| {
                if index < list.len() {
                    list.remove(index);
                    true
                } else {
                    false
                }
            })
        });
        self.refresh();
    }
}
