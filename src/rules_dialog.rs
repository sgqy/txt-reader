//! 替换规则子窗口（模态）。
//!
//! 规则按列表顺序作用在每个显示段落上，只影响显示，不改文件。段落被替换成空白时不显示。
//! 编辑单条规则时下方有测试框，输入文字即可看到替换结果或正则错误。

use std::cell::RefCell;
use std::rc::Rc;

use reader_core::{ReplaceRule, Replacer};
use wxdragon::dialogs::{Dialog, DialogStyle};
use wxdragon::prelude::*;
use wxdragon::widgets::list_ctrl::{ListColumnFormat, ListItemState};

use crate::sysfont;

const HELP: &str = "规则按顺序作用在显示的每个段落上，不改动文件。段落被替换成空白时整段不显示，可以用来去掉广告行。";

/// 打开规则列表。点“确定”返回新的规则表，取消返回 `None`。
pub fn edit(parent: &Frame, rules: Vec<ReplaceRule>) -> Option<Vec<ReplaceRule>> {
    let dialog = Dialog::builder(parent, "替换规则")
        .with_style(DialogStyle::DefaultDialogStyle | DialogStyle::ResizeBorder)
        .with_size(820, 480)
        .build();
    sysfont::set_ui_font(&dialog);

    let help = StaticText::builder(&dialog).with_label(HELP).build();
    let list = ListCtrl::builder(&dialog).with_style(ListCtrlStyle::Report | ListCtrlStyle::SingleSel).build();
    for (i, (title, width)) in [("启用", 50), ("类型", 60), ("查找", 260), ("替换为", 180), ("说明", 180)].into_iter().enumerate() {
        list.insert_column(i as i64, title, ListColumnFormat::Left, width);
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

    let rules = Rc::new(RefCell::new(rules));
    fill(&list, &rules.borrow(), None);

    let selected = move |list: &ListCtrl| usize::try_from(list.get_first_selected_item()).ok();

    {
        let (rules, list, dlg) = (rules.clone(), list, dialog);
        add.on_click(move |_| {
            if let Some(rule) = edit_rule(&dlg, ReplaceRule::default(), "添加替换规则") {
                rules.borrow_mut().push(rule);
                let last = rules.borrow().len() - 1;
                fill(&list, &rules.borrow(), Some(last));
            }
        });
    }
    let modify_selected = {
        let (rules, list, dlg) = (rules.clone(), list, dialog);
        Rc::new(move || {
            let Some(i) = selected(&list) else { return };
            let current = rules.borrow()[i].clone();
            if let Some(rule) = edit_rule(&dlg, current, "编辑替换规则") {
                rules.borrow_mut()[i] = rule;
                fill(&list, &rules.borrow(), Some(i));
            }
        })
    };
    {
        let f = modify_selected.clone();
        modify.on_click(move |_| f());
    }
    {
        let f = modify_selected;
        list.on_item_activated(move |_| f());
    }
    {
        let (rules, list) = (rules.clone(), list);
        remove.on_click(move |_| {
            let Some(i) = selected(&list) else { return };
            rules.borrow_mut().remove(i);
            let len = rules.borrow().len();
            fill(&list, &rules.borrow(), (len > 0).then(|| i.min(len - 1)));
        });
    }
    for (button, delta) in [(&up, -1isize), (&down, 1)] {
        let (rules, list) = (rules.clone(), list);
        button.on_click(move |_| {
            let Some(i) = selected(&list) else { return };
            let j = i as isize + delta;
            if j < 0 || j as usize >= rules.borrow().len() {
                return;
            }
            rules.borrow_mut().swap(i, j as usize);
            fill(&list, &rules.borrow(), Some(j as usize));
        });
    }
    {
        let (rules, list) = (rules.clone(), list);
        toggle.on_click(move |_| {
            let Some(i) = selected(&list) else { return };
            {
                let mut r = rules.borrow_mut();
                r[i].enabled = !r[i].enabled;
            }
            fill(&list, &rules.borrow(), Some(i));
        });
    }

    let accepted = dialog.show_modal() == ID_OK;
    dialog.destroy();
    accepted.then(|| rules.borrow().clone())
}

fn fill(list: &ListCtrl, rules: &[ReplaceRule], select: Option<usize>) {
    list.delete_all_items();
    for (i, r) in rules.iter().enumerate() {
        let row = i as i64;
        list.insert_item(row, if r.enabled { "✓" } else { "" }, None);
        list.set_item_text_by_column(row, 1, if r.regex { "正则" } else { "文字" });
        list.set_item_text_by_column(row, 2, &r.pattern);
        list.set_item_text_by_column(row, 3, &r.replacement);
        list.set_item_text_by_column(row, 4, &r.note);
    }
    if let Some(i) = select.filter(|&i| i < rules.len()) {
        let state = ListItemState::Selected | ListItemState::Focused;
        list.set_item_state(i as i64, state, state);
        list.ensure_visible(i as i64);
    }
}

/// 编辑一条规则（模态）。点“确定”且规则有效时返回它。
fn edit_rule(parent: &Dialog, rule: ReplaceRule, title: &str) -> Option<ReplaceRule> {
    let dialog = Dialog::builder(parent, title)
        .with_style(DialogStyle::DefaultDialogStyle | DialogStyle::ResizeBorder)
        .with_size(560, 380)
        .build();
    sysfont::set_ui_font(&dialog);

    let pattern = TextCtrl::builder(&dialog).with_value(&rule.pattern).build();
    let replacement = TextCtrl::builder(&dialog).with_value(&rule.replacement).build();
    let note = TextCtrl::builder(&dialog).with_value(&rule.note).build();
    let regex = CheckBox::builder(&dialog).with_label("正则表达式（替换内容可用 $1、${name} 引用分组）").with_value(rule.regex).build();
    let enabled = CheckBox::builder(&dialog).with_label("启用").with_value(rule.enabled).build();
    let sample = TextCtrl::builder(&dialog).with_value("最新章节请到某某书屋阅读。林凡推开了房门。").build();
    let preview = StaticText::builder(&dialog).with_label("").build();
    let ok = Button::builder(&dialog).with_id(ID_OK).with_label("确定").build();
    let cancel = Button::builder(&dialog).with_id(ID_CANCEL).with_label("取消").build();

    let main = BoxSizer::builder(Orientation::Vertical).build();
    for (label, control) in [("查找：", &pattern), ("替换为：", &replacement), ("说明：", &note)] {
        let row = BoxSizer::builder(Orientation::Horizontal).build();
        let text = StaticText::builder(&dialog).with_label(label).build();
        row.add(&text, 0, SizerFlag::AlignCenterVertical | SizerFlag::Right, 6);
        row.add(control, 1, SizerFlag::AlignCenterVertical, 0);
        main.add_sizer(&row, 0, SizerFlag::Expand | SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 8);
    }
    main.add(&regex, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 8);
    main.add(&enabled, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 8);
    let test_label = StaticText::builder(&dialog).with_label("测试文字：").build();
    main.add(&test_label, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 8);
    main.add(&sample, 0, SizerFlag::Expand | SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 8);
    main.add(&preview, 1, SizerFlag::Expand | SizerFlag::All, 8);
    let bottom = BoxSizer::builder(Orientation::Horizontal).build();
    bottom.add_stretch_spacer(1);
    bottom.add(&ok, 0, SizerFlag::Right, 6);
    bottom.add(&cancel, 0, SizerFlag::All, 0);
    main.add_sizer(&bottom, 0, SizerFlag::Expand | SizerFlag::All, 8);
    dialog.set_sizer(main, true);

    let current = {
        move || ReplaceRule {
            enabled: enabled.is_checked(),
            regex: regex.is_checked(),
            pattern: pattern.get_value(),
            replacement: replacement.get_value(),
            note: note.get_value(),
        }
    };
    let update_preview = {
        let (current, sample, preview) = (current, sample, preview);
        Rc::new(move || {
            let rule = ReplaceRule { enabled: true, ..current() };
            let text = match rule.validate() {
                Err(e) if rule.pattern.is_empty() => format!("（{e}）"),
                Err(e) => format!("规则有误：{e}"),
                Ok(()) => {
                    let (replacer, _) = Replacer::compile(&[rule]);
                    let result = replacer.apply(&sample.get_value()).into_owned();
                    if result.is_empty() { "结果：（整段删除）".to_string() } else { format!("结果：{result}") }
                }
            };
            preview.set_label(&text);
        })
    };
    for control in [&pattern, &replacement, &sample] {
        let f = update_preview.clone();
        control.on_text_updated(move |_| f());
    }
    {
        let f = update_preview.clone();
        regex.on_toggled(move |_| f());
    }
    update_preview();

    {
        let (current, preview) = (current, preview);
        ok.on_click(move |event| {
            // 规则无效时留在对话框里，不让默认处理关闭它。
            if let Err(e) = current().validate() {
                preview.set_label(&format!("不能保存：{e}"));
                event.event.skip(false);
            }
        });
    }

    let accepted = dialog.show_modal() == ID_OK;
    let result = current();
    dialog.destroy();
    accepted.then_some(result)
}
