//! 替换规则：只影响显示，不改文件。
//!
//! 规则按顺序作用在每个显示段落（标题、正文段、分割线）上，前一条的结果交给后一条。
//! 段落被替换成空白时整段不显示，可以用来删广告行。
//! 正则语法是 Rust `regex` crate 的语法（不支持回溯引用和环视）；替换文本里可以用 `$1`、`${name}`，
//! 普通文本规则的替换内容按字面处理。

use std::borrow::Cow;

use regex::{NoExpand, Regex};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReplaceRule {
    pub enabled: bool,
    /// 按正则表达式匹配；否则按普通文本匹配。
    pub regex: bool,
    pub pattern: String,
    pub replacement: String,
    /// 说明，只用于显示。
    pub note: String,
}

impl Default for ReplaceRule {
    fn default() -> Self {
        ReplaceRule { enabled: true, regex: false, pattern: String::new(), replacement: String::new(), note: String::new() }
    }
}

impl ReplaceRule {
    /// 检查规则能否编译。空的查找内容也算错误。
    pub fn validate(&self) -> Result<(), String> {
        compile_rule(self).map(|_| ())
    }
}

#[derive(Debug)]
enum Replacement {
    /// 正则替换，支持 `$1` 这类引用。
    Expand(String),
    /// 普通文本，按字面替换。
    Literal(String),
}

/// 编译好的规则表。
#[derive(Debug, Default)]
pub struct Replacer {
    rules: Vec<(Regex, Replacement)>,
}

/// 编译失败的规则：在规则表中的序号和错误说明。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleError {
    pub index: usize,
    pub message: String,
}

fn compile_rule(rule: &ReplaceRule) -> Result<(Regex, Replacement), String> {
    if rule.pattern.is_empty() {
        return Err("查找内容为空".into());
    }
    if rule.regex {
        let re = Regex::new(&rule.pattern).map_err(|e| e.to_string())?;
        Ok((re, Replacement::Expand(rule.replacement.clone())))
    } else {
        let re = Regex::new(&regex::escape(&rule.pattern)).map_err(|e| e.to_string())?;
        Ok((re, Replacement::Literal(rule.replacement.clone())))
    }
}

impl Replacer {
    /// 编译启用的规则。编不过的规则跳过，并在第二个返回值里报告。
    pub fn compile(rules: &[ReplaceRule]) -> (Replacer, Vec<RuleError>) {
        let mut compiled = Vec::new();
        let mut errors = Vec::new();
        for (index, rule) in rules.iter().enumerate().filter(|(_, r)| r.enabled) {
            match compile_rule(rule) {
                Ok(c) => compiled.push(c),
                Err(message) => errors.push(RuleError { index, message }),
            }
        }
        (Replacer { rules: compiled }, errors)
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// 依次应用所有规则。没有命中时不分配内存。
    pub fn apply<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let mut current = Cow::Borrowed(text);
        for (re, replacement) in &self.rules {
            let replaced = match replacement {
                Replacement::Expand(rep) => re.replace_all(&current, rep.as_str()),
                Replacement::Literal(rep) => re.replace_all(&current, NoExpand(rep)),
            };
            if let Cow::Owned(s) = replaced {
                current = Cow::Owned(s);
            }
        }
        current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(pattern: &str, replacement: &str, regex: bool) -> ReplaceRule {
        ReplaceRule { pattern: pattern.into(), replacement: replacement.into(), regex, ..Default::default() }
    }

    #[test]
    fn literal_and_regex_rules_apply_in_order() {
        let rules = [
            rule("林凡", "张三", false),
            rule(r"第(\d+)次", "第 $1 次", true),
            rule("$1", "美元", false), // 普通文本里的 $1 按字面处理
        ];
        let (r, errors) = Replacer::compile(&rules);
        assert!(errors.is_empty());
        assert_eq!(r.apply("林凡第3次来，花了$1。"), "张三第 3 次来，花了美元。");
    }

    #[test]
    fn untouched_text_is_borrowed() {
        let (r, _) = Replacer::compile(&[rule("不存在", "x", false)]);
        assert!(matches!(r.apply("正文"), Cow::Borrowed(_)));
    }

    #[test]
    fn disabled_and_invalid_rules() {
        let mut off = rule("正文", "x", false);
        off.enabled = false;
        let rules = [off, rule("(", "x", true), rule("", "x", false), rule("文", "字", false)];
        let (r, errors) = Replacer::compile(&rules);
        assert_eq!(errors.iter().map(|e| e.index).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(r.apply("正文"), "正字");
        assert!(rules[1].validate().is_err());
    }
}
