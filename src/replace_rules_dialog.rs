//! 替换规则子窗口（模态）。
//!
//! 规则按列表顺序作用在每个显示段落上，只影响显示，不改文件。段落被替换成空白时不显示。
//! 编辑单条规则时下方有测试框，输入文字即可看到替换结果或正则错误。

use std::rc::Rc;

use reader_core::{ReplaceRule, Replacer};
use wxdragon::dialogs::{Dialog, DialogStyle};
use wxdragon::prelude::*;

use crate::rule_list::{self, ListSpec};
use crate::sysfont;

const SPEC: ListSpec<ReplaceRule> = ListSpec {
    title: "替换规则",
    help: "规则按顺序作用在显示的每个段落上，不改动文件。段落被替换成空白时整段不显示，可以用来去掉广告行。",
    columns: &[("类型", 60), ("查找", 260), ("替换为", 180), ("说明", 180)],
    row: |r| {
        vec![
            if r.regex { "正则" } else { "文字" }.into(),
            r.pattern.clone(),
            r.replacement.clone(),
            r.note.clone(),
        ]
    },
    enabled: |r| r.enabled,
    toggle: |r| r.enabled = !r.enabled,
    new_item: ReplaceRule::default,
    edit: edit_rule,
    add_title: "添加替换规则",
    edit_title: "编辑替换规则",
};

/// 打开规则列表。点“确定”返回新的规则表，取消返回 `None`。
pub fn edit(parent: &Frame, rules: Vec<ReplaceRule>) -> Option<Vec<ReplaceRule>> {
    rule_list::edit_list(parent, SPEC, rules)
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

    let main = BoxSizer::builder(Orientation::Vertical).build();
    rule_list::labeled_row(&dialog, &main, "查找：", &pattern);
    rule_list::labeled_row(&dialog, &main, "替换为：", &replacement);
    rule_list::labeled_row(&dialog, &main, "说明：", &note);
    main.add(&regex, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 8);
    main.add(&enabled, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 8);
    rule_list::labeled_row(&dialog, &main, "测试文字：", &sample);
    main.add(&preview, 1, SizerFlag::Expand | SizerFlag::All, 8);
    let ok = rule_list::ok_cancel_row(&dialog, &main);
    dialog.set_sizer(main, true);

    let current = move || ReplaceRule {
        enabled: enabled.is_checked(),
        regex: regex.is_checked(),
        pattern: pattern.get_value(),
        replacement: replacement.get_value(),
        note: note.get_value(),
    };
    let update_preview = Rc::new(move || {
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
    });
    for control in [&pattern, &replacement, &sample] {
        let f = update_preview.clone();
        control.on_text_updated(move |_| f());
    }
    {
        let f = update_preview.clone();
        regex.on_toggled(move |_| f());
    }
    update_preview();

    ok.on_click(move |event| {
        // 规则无效时留在对话框里，不让默认处理关闭它。
        if let Err(e) = current().validate() {
            preview.set_label(&format!("不能保存：{e}"));
            event.event.skip(false);
        }
    });

    let accepted = dialog.show_modal() == ID_OK;
    let result = current();
    dialog.destroy();
    accepted.then_some(result)
}
