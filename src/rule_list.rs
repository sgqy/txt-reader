//! 规则列表子窗口（模态），替换规则和章节规则共用：添加、编辑、删除、上移、下移、启用/停用。
//! 各类规则通过 [`ListSpec`] 提供列、每行文字和单条规则的编辑窗口。

use std::cell::RefCell;
use std::rc::Rc;

use wxdragon::dialogs::{Dialog, DialogStyle};
use wxdragon::prelude::*;
use wxdragon::widgets::list_ctrl::{ListColumnFormat, ListItemState};

use crate::sysfont;

pub struct ListSpec<T> {
    pub title: &'static str,
    pub help: &'static str,
    /// “启用”之后的各列：标题和宽度。
    pub columns: &'static [(&'static str, i32)],
    /// 一行里“启用”之后各列的文字。
    pub row: fn(&T) -> Vec<String>,
    pub enabled: fn(&T) -> bool,
    pub toggle: fn(&mut T),
    pub new_item: fn() -> T,
    /// 编辑一条规则（模态）。第三个参数是窗口标题，取消时返回 `None`。
    pub edit: fn(&Dialog, T, &str) -> Option<T>,
    pub add_title: &'static str,
    pub edit_title: &'static str,
}

impl<T> Clone for ListSpec<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for ListSpec<T> {}

/// 打开规则列表。点“确定”返回新的规则表，取消返回 `None`。
pub fn edit_list<T: Clone + 'static>(parent: &dyn WxWidget, spec: ListSpec<T>, items: Vec<T>) -> Option<Vec<T>> {
    let dialog = Dialog::builder(parent, spec.title)
        .with_style(DialogStyle::DefaultDialogStyle | DialogStyle::ResizeBorder)
        .with_size(840, 480)
        .build();
    sysfont::set_ui_font(&dialog);

    let help = StaticText::builder(&dialog).with_label(spec.help).build();
    let list = ListCtrl::builder(&dialog).with_style(ListCtrlStyle::Report | ListCtrlStyle::SingleSel).build();
    list.insert_column(0, "启用", ListColumnFormat::Left, 50);
    for (i, (title, width)) in spec.columns.iter().enumerate() {
        list.insert_column(i as i64 + 1, title, ListColumnFormat::Left, *width);
    }
    let add = Button::builder(&dialog).with_label("添加…").build();
    let modify = Button::builder(&dialog).with_label("编辑…").build();
    let remove = Button::builder(&dialog).with_label("删除").build();
    let up = Button::builder(&dialog).with_label("上移").build();
    let down = Button::builder(&dialog).with_label("下移").build();
    let toggle = Button::builder(&dialog).with_label("启用/停用").build();
    let ok = Button::builder(&dialog).with_id(ID_OK).with_label("确定").build();
    let cancel = Button::builder(&dialog).with_id(ID_CANCEL).with_label("取消").build();

    let side = BoxSizer::builder(Orientation::Vertical).build();
    for b in [&add, &modify, &remove, &up, &down, &toggle] {
        side.add(b, 0, SizerFlag::Expand | SizerFlag::Bottom, 6);
    }
    let middle = BoxSizer::builder(Orientation::Horizontal).build();
    middle.add(&list, 1, SizerFlag::Expand | SizerFlag::Right, 8);
    middle.add_sizer(&side, 0, SizerFlag::All, 0);
    let bottom = BoxSizer::builder(Orientation::Horizontal).build();
    bottom.add_stretch_spacer(1);
    bottom.add(&ok, 0, SizerFlag::Right, 6);
    bottom.add(&cancel, 0, SizerFlag::All, 0);
    let main = BoxSizer::builder(Orientation::Vertical).build();
    main.add(&help, 0, SizerFlag::Expand | SizerFlag::All, 8);
    main.add_sizer(&middle, 1, SizerFlag::Expand | SizerFlag::Left | SizerFlag::Right, 8);
    main.add_sizer(&bottom, 0, SizerFlag::Expand | SizerFlag::All, 8);
    dialog.set_sizer(main, true);

    let items = Rc::new(RefCell::new(items));
    fill(&list, spec, &items.borrow(), None);
    let selected = |list: &ListCtrl| usize::try_from(list.get_first_selected_item()).ok();

    {
        let items = items.clone();
        add.on_click(move |_| {
            if let Some(item) = (spec.edit)(&dialog, (spec.new_item)(), spec.add_title) {
                items.borrow_mut().push(item);
                let last = items.borrow().len() - 1;
                fill(&list, spec, &items.borrow(), Some(last));
            }
        });
    }
    let modify_selected = {
        let items = items.clone();
        Rc::new(move || {
            let Some(i) = selected(&list) else { return };
            let current = items.borrow()[i].clone();
            if let Some(item) = (spec.edit)(&dialog, current, spec.edit_title) {
                items.borrow_mut()[i] = item;
                fill(&list, spec, &items.borrow(), Some(i));
            }
        })
    };
    {
        let f = modify_selected.clone();
        modify.on_click(move |_| f());
    }
    list.on_item_activated(move |_| modify_selected());
    {
        let items = items.clone();
        remove.on_click(move |_| {
            let Some(i) = selected(&list) else { return };
            items.borrow_mut().remove(i);
            let len = items.borrow().len();
            fill(&list, spec, &items.borrow(), (len > 0).then(|| i.min(len - 1)));
        });
    }
    for (button, delta) in [(&up, -1isize), (&down, 1)] {
        let items = items.clone();
        button.on_click(move |_| {
            let Some(i) = selected(&list) else { return };
            let j = i as isize + delta;
            if j < 0 || j as usize >= items.borrow().len() {
                return;
            }
            items.borrow_mut().swap(i, j as usize);
            fill(&list, spec, &items.borrow(), Some(j as usize));
        });
    }
    {
        let items = items.clone();
        toggle.on_click(move |_| {
            let Some(i) = selected(&list) else { return };
            (spec.toggle)(&mut items.borrow_mut()[i]);
            fill(&list, spec, &items.borrow(), Some(i));
        });
    }

    let accepted = dialog.show_modal() == ID_OK;
    dialog.destroy();
    accepted.then(|| items.borrow().clone())
}

fn fill<T>(list: &ListCtrl, spec: ListSpec<T>, items: &[T], select: Option<usize>) {
    list.delete_all_items();
    for (i, item) in items.iter().enumerate() {
        let row = i as i64;
        list.insert_item(row, if (spec.enabled)(item) { "✓" } else { "" }, None);
        for (col, text) in (spec.row)(item).iter().enumerate() {
            list.set_item_text_by_column(row, col as i32 + 1, text);
        }
    }
    if let Some(i) = select.filter(|&i| i < items.len()) {
        let state = ListItemState::Selected | ListItemState::Focused;
        list.set_item_state(i as i64, state, state);
        list.ensure_visible(i as i64);
    }
}

/// 编辑窗口里“标签 + 输入框”的一行。
pub fn labeled_row<W: WxWidget>(dialog: &Dialog, sizer: &BoxSizer, label: &str, control: &W) {
    let row = BoxSizer::builder(Orientation::Horizontal).build();
    let text = StaticText::builder(dialog).with_label(label).build();
    row.add(&text, 0, SizerFlag::AlignCenterVertical | SizerFlag::Right, 6);
    row.add(control, 1, SizerFlag::AlignCenterVertical, 0);
    sizer.add_sizer(&row, 0, SizerFlag::Expand | SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 8);
}

/// 编辑窗口底部的“确定 / 取消”。返回“确定”按钮，供调用方在保存前校验。
pub fn ok_cancel_row(dialog: &Dialog, sizer: &BoxSizer) -> Button {
    let ok = Button::builder(dialog).with_id(ID_OK).with_label("确定").build();
    let cancel = Button::builder(dialog).with_id(ID_CANCEL).with_label("取消").build();
    let bottom = BoxSizer::builder(Orientation::Horizontal).build();
    bottom.add_stretch_spacer(1);
    bottom.add(&ok, 0, SizerFlag::Right, 6);
    bottom.add(&cancel, 0, SizerFlag::All, 0);
    sizer.add_sizer(&bottom, 0, SizerFlag::Expand | SizerFlag::All, 8);
    ok
}
