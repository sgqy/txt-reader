//! 章节规则子窗口（模态）：自定义识别章节标题的正则规则。
//!
//! 规则可以匹配段落中间的文字；匹配到的文字当作章标题、卷标题，或标记为“不是标题”，
//! 排除内置规则的误判。编辑单条规则时可以在当前打开的书里试用，看匹配数和前几个标题。

use std::time::Instant;

use reader_core::{RuleKind, TocRule};
use wxdragon::dialogs::{Dialog, DialogStyle};
use wxdragon::prelude::*;

use crate::reader::with_reader;
use crate::rule_list::{self, ListSpec};
use crate::sysfont;

const KINDS: [(RuleKind, &str); 3] =
    [(RuleKind::Chapter, "章节标题"), (RuleKind::Volume, "卷标题"), (RuleKind::Exclude, "不是标题（排除）")];

fn kind_label(kind: RuleKind) -> &'static str {
    KINDS.iter().find(|(k, _)| *k == kind).map_or("", |(_, label)| label)
}

const SPEC: ListSpec<TocRule> = ListSpec {
    title: "章节规则",
    help: "自定义规则与内置识别一起使用：匹配到的文字作为章节或卷的标题（可以在段落中间），或排除内置识别的误判。改完后目录会重新生成。",
    columns: &[("类型", 130), ("正则", 380), ("说明", 200)],
    row: |r| vec![kind_label(r.kind).into(), r.pattern.clone(), r.note.clone()],
    enabled: |r| r.enabled,
    toggle: |r| r.enabled = !r.enabled,
    new_item: TocRule::default,
    edit: edit_rule,
    add_title: "添加章节规则",
    edit_title: "编辑章节规则",
};

const RULE_HELP: &str = "正则按多行模式匹配：^、$ 匹配行首、行尾。用 (?P<title>…) 分组取出标题文字，没有这个分组时取整个匹配。\n\
例：(?P<title>第\\d+章 \\S+) 能识别段落中间的“第12章 风起”；^※.+※$ 识别单独一行、两边带 ※ 的标题。";

/// 打开规则列表。点“确定”返回新的规则表，取消返回 `None`。
pub fn edit(parent: &Frame, rules: Vec<TocRule>) -> Option<Vec<TocRule>> {
    rule_list::edit_list(parent, SPEC, rules)
}

fn edit_rule(parent: &Dialog, rule: TocRule, title: &str) -> Option<TocRule> {
    let dialog = Dialog::builder(parent, title)
        .with_style(DialogStyle::DefaultDialogStyle | DialogStyle::ResizeBorder)
        .with_size(640, 460)
        .build();
    sysfont::set_ui_font(&dialog);

    let pattern = TextCtrl::builder(&dialog).with_value(&rule.pattern).build();
    let kind = Choice::builder(&dialog)
        .with_choices(KINDS.iter().map(|(_, label)| label.to_string()).collect())
        .with_selection(KINDS.iter().position(|(k, _)| *k == rule.kind).map(|i| i as u32))
        .build();
    let note = TextCtrl::builder(&dialog).with_value(&rule.note).build();
    let enabled = CheckBox::builder(&dialog).with_label("启用").with_value(rule.enabled).build();
    let help = StaticText::builder(&dialog).with_label(RULE_HELP).build();
    let try_it = Button::builder(&dialog).with_label("在当前书中试用").build();
    let result = StaticText::builder(&dialog).with_label("").build();

    let main = BoxSizer::builder(Orientation::Vertical).build();
    rule_list::labeled_row(&dialog, &main, "正则：", &pattern);
    rule_list::labeled_row(&dialog, &main, "类型：", &kind);
    rule_list::labeled_row(&dialog, &main, "说明：", &note);
    main.add(&enabled, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 8);
    main.add(&help, 0, SizerFlag::Expand | SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 8);
    main.add(&try_it, 0, SizerFlag::Left | SizerFlag::Right | SizerFlag::Top, 8);
    main.add(&result, 1, SizerFlag::Expand | SizerFlag::All, 8);
    let ok = rule_list::ok_cancel_row(&dialog, &main);
    dialog.set_sizer(main, true);
    help.wrap(600);

    let current = move || TocRule {
        enabled: enabled.is_checked(),
        kind: kind.get_selection().and_then(|i| KINDS.get(i as usize)).map_or(RuleKind::Chapter, |(k, _)| *k),
        pattern: pattern.get_value(),
        note: note.get_value(),
    };

    try_it.on_click(move |_| {
        let rule = current();
        let Some(ctx) = with_reader(|r| r.render_context()).flatten() else {
            result.set_label("没有打开的书，无法试用。");
            return;
        };
        let started = Instant::now();
        let text = match rule.preview(&ctx.book.text, 8) {
            Err(e) => format!("正则有误：{e}"),
            Ok((0, _)) => "没有匹配。".to_string(),
            Ok((count, samples)) => {
                format!("匹配 {count} 处（用时 {:.2} 秒）。前几处：\n{}", started.elapsed().as_secs_f64(), samples.join("\n"))
            }
        };
        result.set_label(&text);
    });

    ok.on_click(move |event| {
        if let Err(e) = current().compile() {
            result.set_label(&format!("不能保存：{e}"));
            event.event.skip(false);
        }
    });

    let accepted = dialog.show_modal() == ID_OK;
    let rule = current();
    dialog.destroy();
    accepted.then_some(rule)
}
