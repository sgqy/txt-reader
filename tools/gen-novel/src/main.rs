//! 生成带格式噪声的超长中文假小说，用来测试阅读器的章节识别和排版整理。
//!
//! 用法：
//!   cargo run -p gen-novel --release -- [--size-mb 50] [--seed 20261130] [--out 路径]
//!
//! 默认输出到仓库的 `testdata/novel-50mb.txt`，同时写出 `<同名>.truth.tsv`，
//! 逐行记录每个真实章节标题的字节偏移（含 BOM）、类型、编号、原样标题和噪声标记，
//! 供章节识别的准确率评估使用。
//!
//! 生成的噪声（按“换源”分段随机切换风格）：
//! - 章节标题：独占一行 / 接在上一段末尾 / 后面直接接正文 / 被分割线夹住 / 卷名与章名同行；
//!   中文数字、半角和全角阿拉伯数字、数字两侧带空格；分隔符为空格、全角空格、冒号、无分隔；
//!   输入错误：“弟”代“第”、“张”代“章”、“白”代“百”、章号重复或跳号。
//! - 段落：全角缩进 / 半角空格缩进 / Tab / 无缩进 / 混用；段间空行有无；按固定字数硬截断。
//! - 字符：半角全角标点混用、全角数字和字母、的地得等错别字、重复标点、多余空格、
//!   零宽空格、不间断空格、行尾空白、CRLF 与 LF 混用、偶发孤立 CR。
//! - 其他：分割线、作者的话、“本章完”、广告行、重复粘贴的段落、正文里像标题的陷阱句。

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Instant;

const DEFAULT_SEED: u64 = 20_261_130;
const DEFAULT_SIZE_MB: f64 = 50.0;

fn main() {
    let args = match Args::parse() {
        Ok(a) => a,
        Err(msg) => {
            eprintln!("{msg}\n\n用法：gen-novel [--size-mb 50] [--seed N] [--out 路径]");
            std::process::exit(2);
        }
    };
    let started = Instant::now();
    let mut novel = Novel::new(args.seed);
    novel.generate((args.size_mb * 1024.0 * 1024.0) as usize);

    if let Some(dir) = args.out.parent() {
        std::fs::create_dir_all(dir).expect("创建输出目录失败");
    }
    let truth_path = args.out.with_extension("truth.tsv");
    std::fs::write(&args.out, novel.out.as_bytes()).expect("写入小说文件失败");
    std::fs::write(&truth_path, novel.truth.as_bytes()).expect("写入标注文件失败");

    let s = &novel.stats;
    let shown = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()).display().to_string();
    println!("输出：{}", shown(&args.out).trim_start_matches(r"\\?\"));
    println!("标注：{}", shown(&truth_path).trim_start_matches(r"\\?\"));
    println!(
        "大小 {:.2} MiB，约 {} 万字；{} 卷，{} 章（另有特殊章节 {} 个）；用时 {:.2?}",
        novel.out.len() as f64 / 1024.0 / 1024.0,
        novel.out.chars().count() / 10_000,
        s.volumes,
        s.chapters,
        s.specials,
        started.elapsed()
    );
    println!(
        "标题噪声：同行接上段 {}，同行接正文 {}，错字标题 {}，跳号 {}，重号 {}；正文陷阱句 {}",
        s.inline_after, s.inline_before, s.typo_titles, s.skipped, s.duplicated, s.traps
    );
}

struct Args {
    size_mb: f64,
    seed: u64,
    out: PathBuf,
}

impl Args {
    fn parse() -> Result<Self, String> {
        let mut args = Args {
            size_mb: DEFAULT_SIZE_MB,
            seed: DEFAULT_SEED,
            out: PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/novel-50mb.txt")),
        };
        let mut it = std::env::args().skip(1);
        while let Some(flag) = it.next() {
            let mut value = || it.next().ok_or_else(|| format!("{flag} 缺少参数值"));
            match flag.as_str() {
                "--size-mb" => args.size_mb = value()?.parse().map_err(|e| format!("--size-mb：{e}"))?,
                "--seed" => args.seed = value()?.parse().map_err(|e| format!("--seed：{e}"))?,
                "--out" => args.out = PathBuf::from(value()?),
                other => return Err(format!("未知参数：{other}")),
            }
        }
        if args.size_mb.is_nan() || args.size_mb <= 0.0 {
            return Err("--size-mb 必须大于 0".into());
        }
        Ok(args)
    }
}

// ---------------------------------------------------------------------------
// 随机数：SplitMix64，固定种子即可复现，不依赖外部 crate。

struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    /// 闭区间 [lo, hi]。
    fn range(&mut self, lo: usize, hi: usize) -> usize {
        lo + self.below(hi - lo + 1)
    }

    fn chance(&mut self, p: f64) -> bool {
        ((self.next_u64() >> 11) as f64 / (1u64 << 53) as f64) < p
    }

    fn pick<T: Copy>(&mut self, xs: &[T]) -> T {
        xs[self.below(xs.len())]
    }

    fn weighted(&mut self, weights: &[u32]) -> usize {
        let total: u32 = weights.iter().sum();
        let mut r = self.below(total as usize) as u32;
        for (i, &w) in weights.iter().enumerate() {
            if r < w {
                return i;
            }
            r -= w;
        }
        weights.len() - 1
    }
}

// ---------------------------------------------------------------------------
// 词库

const SURNAMES: &[&str] = &[
    "林", "叶", "萧", "苏", "楚", "秦", "陆", "沈", "顾", "江", "韩", "柳", "云", "白", "墨", "方", "唐", "宁",
    "慕容", "上官", "欧阳", "司徒", "独孤",
];
const GIVEN: &[&str] = &[
    "尘", "凡", "枫", "雪", "瑶", "轩", "羽", "辰", "寒", "霜", "青", "玄", "灵", "月", "星", "澜", "舟", "川",
    "远", "熙", "若", "婉", "清", "逸", "夜", "风", "岚", "瑾", "昭", "衡",
];
const PLACE_HEAD: &[&str] = &[
    "青云", "落霞", "天元", "紫霄", "玄冥", "万剑", "碧水", "苍梧", "赤焰", "北冥", "太虚", "九幽", "星河", "风雷",
    "云梦", "寒山", "白鹿", "黑石",
];
const PLACE_TAIL: &[&str] = &[
    "山", "镇", "城", "宗", "谷", "峰", "阁", "殿", "门", "海", "原", "林", "关", "渡", "坊市", "书院",
];
const ITEMS: &[&str] = &[
    "长剑", "玉佩", "丹药", "古卷", "令牌", "灵石", "铜镜", "符箓", "酒壶", "木匣", "残图", "青铜鼎", "骨笛",
    "戒指", "油纸伞", "竹简", "罗盘", "银针",
];
const TIMES: &[&str] = &[
    "清晨", "傍晚", "深夜", "正午时分", "第二天一早", "三日之后", "夜色渐深", "天刚蒙蒙亮", "不知过了多久",
    "片刻之后", "半个时辰后", "月上中天", "黄昏时分", "就在此时", "转眼间",
];
const SCENES: &[&str] = &[
    "山风呼啸而过", "细雨淅淅沥沥地落下", "天边泛起一抹鱼肚白", "远处传来几声犬吠", "街上行人渐渐稀少",
    "林间雾气弥漫", "湖面泛起层层涟漪", "乌云压城，雷声隐隐", "残阳如血，染红了半边天",
    "月光洒在青石板路上", "大殿之中一片寂静", "空气中弥漫着淡淡的药香", "寒风卷起地上的落叶",
    "一只白鹤掠过云端", "檐角的铜铃叮当作响",
];
const ADVERBS: &[&str] = &[
    "缓缓", "猛地", "轻轻", "默默", "飞快地", "小心翼翼地", "不动声色地", "毫不犹豫地", "下意识地",
    "若有所思地", "冷冷地", "淡淡地",
];
const ACTIONS: &[&str] = &[
    "推开了房门", "握紧了手中的{I}", "抬头望向远方", "皱起了眉头", "收起了{I}", "运转起体内的灵力",
    "后退了半步", "将{I}放在桌上", "看了{N2}一眼", "深吸了一口气", "转身离去", "拂袖而去", "盘膝坐下",
    "取出一枚{I}", "点了点头", "摇了摇头", "露出一丝苦笑", "沉默了许久", "在原地站了很久",
    "把{I}递给了{N2}",
];
const SAYS: &[&str] = &[
    "说道", "笑道", "冷笑道", "沉声道", "低声说", "淡淡道", "喝道", "问道", "叹了口气道", "忍不住开口道",
];
const SPEECHES: &[&str] = &[
    "你终于来了", "此事恐怕没那么简单", "我等这一天已经很久了", "走，去{P}看看", "不可能，这绝对不可能",
    "你到底是什么人", "多谢前辈指点", "今日之事，我记下了", "小心，有埋伏", "这{I}似乎有些古怪",
    "三天之后，{P}见", "放心吧，我心里有数", "师父说过，不可轻易出手", "哼，不自量力", "原来如此",
    "你还是太嫩了些", "这就是你的全部实力吗", "跟我来", "{N2}，你在做什么", "{NUM}块灵石，一块都不能少",
];
const THOUGHTS: &[&str] = &[
    "难道是他？", "看来得加快速度了", "这件事必须查个水落石出", "不对，这里面一定有问题",
    "此人修为深不可测", "{P}恐怕要出大事了", "这{I}究竟是什么来历",
];
const FIGHTS: &[&str] = &[
    "只见{N}身形一闪，已到了对方身后", "剑光如虹，直刺{N2}的眉心", "两股力量轰然相撞，激起漫天尘土",
    "{N}一掌拍出，掌风呼啸", "{N2}闷哼一声，倒飞出去数丈之远", "四周的树木被拦腰斩断",
    "地面裂开一道深深的沟壑", "{N}脚下一点，整个人如同大鹏一般腾空而起",
];
const DESCRIPTIONS: &[&str] = &[
    "{N}今年不过十六七岁，眉目清秀，一身青衫洗得发白", "{P}位于群山之间，终年云雾缭绕",
    "那{I}通体乌黑，表面刻满了古怪的符文", "据说{P}的宗主已经闭关三百年了",
    "人群中议论纷纷，不少人都向{N}投来异样的目光", "{N2}的脸色顿时变得十分难看",
    "{N}足足等了{NUM}个时辰", "这已经是{N}第{CNUM}次来到{P}了", "队伍中一共有{NUM}个人",
    "客栈里坐满了来自各地的修士，说话声、碰杯声混成一片",
    "{N}在{P}住了{NUM}年，对这里的一草一木都再熟悉不过", "据传{I}出世的那一天，{P}上空异象频生",
];
const SHORTS: &[&str] = &["轰！", "什么？！", "砰——", "嗤啦！", "……", "咔嚓。", "嗯。", "好！", "走！", "啊——"];
/// 正文里像章节标题的句子，识别器不应把它们当成标题。
const TRAPS: &[&str] = &[
    "{N}翻开古卷，第三章的内容让他大吃一惊。",
    "第三回合，{N}终于抓住了破绽。",
    "第二节课是{N2}讲的符箓课，{N}听得昏昏欲睡。",
    "{N}想起师父讲过的第七章心法，心中一动。",
    "第一百零八式剑招，{N}只练成了一半。",
];
const TITLE_VERBS: &[&str] = &[
    "初入", "夜探", "血战", "再遇", "智取", "突破", "激战", "重逢", "夺宝", "破阵", "惊变", "归来", "离别",
    "闯关", "驰援", "围困", "论道", "问剑",
];
const TITLE_NOUNS: &[&str] = &[
    "江湖", "古墓", "宗门", "秘境", "迷雾", "剑冢", "雷池", "王城", "故人", "宝藏", "魔窟", "天劫", "大阵",
    "藏经阁", "拍卖会", "试炼", "血月", "暗流",
];
const IDIOMS: &[&str] = &[
    "风起云涌", "卧虎藏龙", "一鸣惊人", "柳暗花明", "暗流涌动", "不速之客", "山雨欲来", "绝处逢生",
    "峰回路转", "势如破竹", "大功告成", "物是人非", "危机四伏", "满载而归", "真相大白", "以一敌百",
];
const TITLE_SUFFIXES: &[&str] = &["（求订阅）", "【加更】", "(上)", "(下)", "（二合一）", "（求月票！）", "[大章]"];
const SEPARATOR_LINES: &[&str] = &[
    "＊＊＊", "* * *", "------", "------------------------------", "==========", "＝＝＝＝＝＝",
    "※※※※※", "◆◇◆◇◆", "☆★☆★☆", "~~~~~~~~", "·······", "…………", "——————", "#############",
];
const NOTES: &[&str] = &[
    "PS：今天两更，求推荐票！",
    "ps:感谢书友“{N}”的打赏，今晚加更~",
    "【作者有话说】：卡文了，这章写了三遍，大家见谅。",
    "（本章完）",
    "（未完待续。）",
    "本章完",
    "求月票！求推荐！！！",
    "最新章节请到某某书屋阅读，更新快无弹窗。",
    "PS：明天上架，希望大家多多支持😭",
    "【公告】下周开始恢复每天三更。",
];
/// (正确字, 常见误写)
const TYPOS: &[(char, char)] = &[
    ('的', '地'), ('地', '的'), ('得', '的'), ('在', '再'), ('再', '在'), ('做', '作'), ('已', '己'),
    ('哪', '那'), ('像', '象'), ('账', '帐'), ('即', '既'), ('辩', '辨'),
];

// ---------------------------------------------------------------------------
// 排版风格：模拟整本书由不同来源拼接，每隔若干章换一次。

#[derive(Clone, Copy, PartialEq)]
enum Indent {
    FullWidth,
    Spaces4,
    Spaces2,
    Tab,
    None,
    Mixed,
}

#[derive(Clone, Copy)]
struct Style {
    indent: Indent,
    blank_line: bool,
    wrap: Option<usize>,
    crlf: bool,
    halfwidth: f64,
    typo: f64,
    corner_quotes: bool,
}

#[derive(Default)]
struct Stats {
    volumes: usize,
    chapters: usize,
    specials: usize,
    inline_after: usize,
    inline_before: usize,
    typo_titles: usize,
    skipped: usize,
    duplicated: usize,
    traps: usize,
}

/// 标题和正文首段的排列方式。
#[derive(Clone, Copy, PartialEq)]
enum Layout {
    OwnLine,
    InlineAfter,
    InlineBefore,
    InlineBoth,
    Framed,
}

struct Novel {
    rng: Rng,
    out: String,
    truth: String,
    cast: Vec<String>,
    places: Vec<String>,
    style: Style,
    chapter_no: u32,
    volume_no: u32,
    stats: Stats,
}

impl Novel {
    fn new(seed: u64) -> Self {
        let mut rng = Rng(seed);
        let mut cast = Vec::new();
        while cast.len() < 40 {
            let name = format!("{}{}{}", rng.pick(SURNAMES), rng.pick(GIVEN), if rng.chance(0.5) { rng.pick(GIVEN) } else { "" });
            if !cast.contains(&name) {
                cast.push(name);
            }
        }
        let mut places = Vec::new();
        while places.len() < 30 {
            let p = format!("{}{}", rng.pick(PLACE_HEAD), rng.pick(PLACE_TAIL));
            if !places.contains(&p) {
                places.push(p);
            }
        }
        let mut truth = String::new();
        truth.push_str("# byte_offset\tkind\tnumber\ttitle\tflags\n");
        let mut novel = Novel {
            rng,
            out: String::new(),
            truth,
            cast,
            places,
            style: Style {
                indent: Indent::FullWidth,
                blank_line: false,
                wrap: None,
                crlf: true,
                halfwidth: 0.0,
                typo: 0.0,
                corner_quotes: false,
            },
            chapter_no: 0,
            volume_no: 0,
            stats: Stats::default(),
        };
        novel.style = novel.random_style();
        novel
    }

    fn random_style(&mut self) -> Style {
        let r = &mut self.rng;
        Style {
            indent: [Indent::FullWidth, Indent::Spaces4, Indent::Spaces2, Indent::Tab, Indent::None, Indent::Mixed]
                [r.weighted(&[40, 15, 5, 5, 20, 15])],
            blank_line: r.chance(0.4),
            wrap: if r.chance(0.3) { Some(r.range(28, 42)) } else { None },
            crlf: r.chance(0.7),
            halfwidth: [0.0, 0.02, 0.15, 0.6][r.weighted(&[50, 25, 15, 10])],
            typo: [0.0005, 0.002, 0.006][r.weighted(&[50, 35, 15])],
            corner_quotes: r.chance(0.1),
        }
    }

    // ---------------- 主流程

    fn generate(&mut self, target_bytes: usize) {
        self.out.push('\u{FEFF}');
        self.front_matter();
        let opening = if self.rng.chance(0.5) { "楔子" } else { "序章" };
        let opening_title = format!("{opening} {}", self.rng.pick(IDIOMS));
        self.special(&opening_title, 6);

        let mut until_style_change = self.rng.range(40, 300);
        let mut until_volume = 0;
        let mut written_announcement = false;
        while self.out.len() < target_bytes {
            if until_style_change == 0 {
                self.style = self.random_style();
                until_style_change = self.rng.range(40, 300);
            }
            until_style_change -= 1;

            let mut volume_prefix = None;
            if until_volume == 0 {
                until_volume = self.rng.range(80, 400);
                volume_prefix = self.volume_heading();
            }
            until_volume -= 1;

            if !written_announcement && self.chapter_no >= 30 {
                written_announcement = true;
                self.special("上架感言", 2);
            }
            if self.rng.chance(0.002) {
                // 请假条：不带章号，夹在正文里，不算章节。
                self.paragraph_line("请假一天，今天家里有事，明天补上，抱歉了各位。");
            }
            self.chapter(volume_prefix);
        }

        let ending = format!("尾声 {}", self.rng.pick(IDIOMS));
        self.special(&ending, 3);
        self.paragraph_line("（全书完）");
        self.special("完本感言", 1);
        for i in 1..=2 {
            let extra = format!("番外{} {}", to_cn(i, false), self.rng.pick(IDIOMS));
            self.special(&extra, 4);
        }
    }

    fn front_matter(&mut self) {
        let title = format!("{}{}", self.rng.pick(PLACE_HEAD), self.rng.pick(&["传", "录", "记", "仙途", "剑歌"]));
        let author = format!("{}{}", self.rng.pick(GIVEN), self.rng.pick(&["不语", "无眠", "听雨", "醉了"]));
        self.raw_line(&format!("《{title}》"));
        self.raw_line(&format!("作者：{author}"));
        self.raw_line("");
        self.raw_line("内容简介：");
        for _ in 0..3 {
            let p = self.paragraph();
            self.paragraph_line(&p);
        }
        self.raw_line("");
        self.raw_line("------章节内容开始-------");
        self.raw_line("");
    }

    /// 写一个卷标题。小概率返回卷名而不单独成行，让它和下一章标题挤在同一行。
    fn volume_heading(&mut self) -> Option<String> {
        self.volume_no += 1;
        self.stats.volumes += 1;
        let name = format!("{}{}", self.rng.pick(TITLE_VERBS), self.rng.pick(TITLE_NOUNS));
        let text = format!("第{}卷 {}", to_cn(self.volume_no, false), name);
        if self.rng.chance(0.1) {
            return Some(text);
        }
        self.blank_lines(1);
        let offset = self.out.len();
        self.raw_line(&text);
        self.record(offset, "volume", self.volume_no, &text, "");
        self.blank_lines(1);
        None
    }

    fn special(&mut self, title: &str, paragraphs: usize) {
        self.stats.specials += 1;
        self.blank_lines(1);
        let offset = self.out.len();
        self.raw_line(title);
        self.record(offset, "special", 0, title, "");
        for _ in 0..paragraphs {
            let p = self.paragraph();
            self.paragraph_line(&p);
        }
    }

    fn chapter(&mut self, volume_prefix: Option<String>) {
        let mut flags: Vec<&str> = Vec::new();
        if self.rng.chance(0.003) && self.chapter_no > 0 {
            flags.push("dup-number");
            self.stats.duplicated += 1;
        } else if self.rng.chance(0.003) {
            self.chapter_no += 2;
            flags.push("skipped-number");
            self.stats.skipped += 1;
        } else {
            self.chapter_no += 1;
        }
        self.stats.chapters += 1;
        let no = self.chapter_no;
        let (heading, typo) = self.heading_text(no);
        if typo {
            flags.push("typo");
            self.stats.typo_titles += 1;
        }

        // 只有上一段以句末标点结束时，标题才可能直接接在后面（真实文本也是这样粘连的）。
        let mut layout = [Layout::OwnLine, Layout::InlineAfter, Layout::InlineBefore, Layout::InlineBoth, Layout::Framed]
            [self.rng.weighted(&[75, 8, 9, 3, 5])];
        if volume_prefix.is_some() && matches!(layout, Layout::InlineAfter | Layout::InlineBoth) {
            layout = Layout::OwnLine;
        }

        let first_para = self.paragraph();
        match layout {
            Layout::InlineAfter | Layout::InlineBoth if self.trim_trailing_newlines() => {
                self.stats.inline_after += 1;
                flags.push("inline-after");
                if self.rng.chance(0.3) {
                    self.out.push(self.rng.pick(&[' ', '　']));
                }
            }
            Layout::Framed => {
                let sep = self.rng.pick(SEPARATOR_LINES);
                self.blank_lines(1);
                self.raw_line(sep);
                flags.push("framed");
            }
            _ => {
                if self.rng.chance(0.5) {
                    let n = self.rng.range(1, 2);
                    self.blank_lines(n);
                }
                if self.rng.chance(0.3) {
                    let indent = self.indent_str();
                    self.out.push_str(indent);
                    flags.push("indented");
                }
            }
        }

        let mut line = String::new();
        if let Some(vol) = &volume_prefix {
            let offset = self.out.len();
            self.record(offset, "volume", self.volume_no, vol, "same-line");
            line.push_str(vol);
            line.push(self.rng.pick(&[' ', '　']));
            flags.push("after-volume");
        }
        let offset = self.out.len() + line.len();
        line.push_str(&heading);
        self.record(offset, "chapter", no, &heading, &flags.join(","));

        match layout {
            Layout::InlineBefore | Layout::InlineBoth => {
                self.stats.inline_before += 1;
                line.push_str(self.rng.pick(&["　　", "  ", " ", "　", "    "]));
                line.push_str(&first_para);
                self.emit_wrapped(&line);
            }
            Layout::Framed => {
                self.raw_line(&line);
                let sep = self.rng.pick(SEPARATOR_LINES);
                self.raw_line(sep);
                self.paragraph_line(&first_para);
            }
            _ => {
                self.raw_line(&line);
                if self.rng.chance(0.3) {
                    self.blank_lines(1);
                }
                self.paragraph_line(&first_para);
            }
        }

        let target_chars = self.rng.range(2200, 6500);
        let mut written = 0;
        let mut last_para = first_para;
        while written < target_chars {
            if self.rng.chance(0.015) {
                let sep = self.rng.pick(SEPARATOR_LINES);
                self.blank_lines(1);
                self.raw_line(sep);
                self.blank_lines(1);
                continue;
            }
            let p = if self.rng.chance(0.003) {
                last_para.clone() // 重复粘贴
            } else if self.rng.chance(0.004) {
                self.stats.traps += 1;
                let t = self.rng.pick(TRAPS);
                self.fill(t)
            } else {
                self.paragraph()
            };
            written += p.chars().count();
            self.paragraph_line(&p);
            last_para = p;
        }
        if self.rng.chance(0.15) {
            let note = self.rng.pick(NOTES);
            let note = self.fill(note);
            if self.rng.chance(0.5) {
                self.blank_lines(1);
            }
            self.raw_line(&note);
        }
    }

    /// 生成章节标题文本，返回 (标题, 是否含输入错误)。
    fn heading_text(&mut self, no: u32) -> (String, bool) {
        let number = match self.rng.weighted(&[62, 25, 6, 4, 3]) {
            0 => to_cn(no, self.rng.chance(0.1)),
            1 => no.to_string(),
            2 => fullwidth_digits(no),
            3 => format!(" {no} "),
            _ => format!("{no:04}"),
        };
        let mut typo = false;
        let di = if self.rng.chance(0.006) {
            typo = true;
            "弟"
        } else {
            "第"
        };
        let zhang = if self.rng.chance(0.006) {
            typo = true;
            "张"
        } else {
            "章"
        };
        let number = if number.contains('百') && self.rng.chance(0.01) {
            typo = true;
            number.replace('百', "白")
        } else {
            number
        };
        let title = self.chapter_title();
        if title.is_empty() {
            return (format!("{di}{number}{zhang}"), typo);
        }
        let sep = self.rng.pick(&[" ", " ", " ", "　", "　", "", "：", ":", "、", "  ", " - "]);
        let suffix = if self.rng.chance(0.08) { self.rng.pick(TITLE_SUFFIXES) } else { "" };
        (format!("{di}{number}{zhang}{sep}{title}{suffix}"), typo)
    }

    fn chapter_title(&mut self) -> String {
        let t = match self.rng.weighted(&[3, 35, 30, 15, 12, 5]) {
            0 => String::new(),
            1 => format!("{}{}", self.rng.pick(TITLE_VERBS), self.rng.pick(TITLE_NOUNS)),
            2 => self.rng.pick(IDIOMS).to_string(),
            3 => format!("{}之{}", self.place(), self.rng.pick(&["变", "战", "约", "秘", "危", "行"])),
            4 => format!("{}的{}", self.name(), self.rng.pick(&["秘密", "抉择", "剑", "过去", "愤怒", "底牌"])),
            _ => format!("{}，{}", self.rng.pick(IDIOMS), self.rng.pick(IDIOMS)),
        };
        if !t.is_empty() && self.rng.chance(0.05) {
            format!("{t}{}", self.rng.pick(&["！", "？", "!", "?", "！！"]))
        } else {
            t
        }
    }

    // ---------------- 内容

    fn name(&mut self) -> String {
        // 前几个角色出场多，像主角团。
        let i = if self.rng.chance(0.6) { self.rng.below(4) } else { self.rng.below(self.cast.len()) };
        self.cast[i].clone()
    }

    fn place(&mut self) -> String {
        let i = self.rng.below(self.places.len());
        self.places[i].clone()
    }

    fn number_text(&mut self) -> String {
        let n = self.rng.pick(&[2u32, 3, 5, 7, 10, 12, 30, 50, 100, 108, 300, 1000]);
        match self.rng.weighted(&[55, 30, 15]) {
            0 => to_cn(n, false),
            1 => n.to_string(),
            _ => fullwidth_digits(n),
        }
    }

    /// 替换模板里的 {N} {N2} {P} {I} {NUM} {CNUM}。
    fn fill(&mut self, template: &str) -> String {
        let mut out = String::with_capacity(template.len() + 16);
        let mut rest = template;
        while let Some(start) = rest.find('{') {
            out.push_str(&rest[..start]);
            let end = start + rest[start..].find('}').expect("模板占位符缺少 }");
            let value = match &rest[start + 1..end] {
                "N" => self.name(),
                "N2" => {
                    let i = self.rng.below(self.cast.len());
                    self.cast[i].clone()
                }
                "P" => self.place(),
                "I" => self.rng.pick(ITEMS).to_string(),
                "NUM" => self.number_text(),
                "CNUM" => to_cn(self.rng.range(2, 12) as u32, false),
                other => panic!("未知占位符 {other}"),
            };
            out.push_str(&value);
            rest = &rest[end + 1..];
        }
        out.push_str(rest);
        out
    }

    fn sentence(&mut self) -> String {
        let s = match self.rng.weighted(&[30, 15, 15, 10]) {
            0 => {
                let t = format!("{{N}}{}{}", self.rng.pick(ADVERBS), self.rng.pick(ACTIONS));
                if self.rng.chance(0.4) {
                    format!("{t}，{}", self.rng.pick(ACTIONS))
                } else {
                    t
                }
            }
            1 => format!("{}，{}", self.rng.pick(TIMES), self.rng.pick(SCENES)),
            2 => self.rng.pick(DESCRIPTIONS).to_string(),
            _ => self.rng.pick(FIGHTS).to_string(),
        };
        let end = self.rng.pick(&["。", "。", "。", "。", "！", "……"]);
        let s = self.fill(&s);
        format!("{s}{end}")
    }

    fn quote(&mut self, speech: &str) -> String {
        if self.style.corner_quotes {
            format!("「{speech}」")
        } else {
            format!("“{speech}”")
        }
    }

    fn paragraph(&mut self) -> String {
        let raw = match self.rng.weighted(&[40, 25, 6, 8, 8, 8]) {
            0 => {
                let n = self.rng.range(1, 4);
                (0..n).map(|_| self.sentence()).collect::<String>()
            }
            1 => {
                let speech = self.rng.pick(SPEECHES);
                let speech = self.fill(speech);
                let speech = format!("{speech}{}", self.rng.pick(&["。", "！", "？", "……", ""]));
                let who = self.name();
                let say = self.rng.pick(SAYS);
                let q = self.quote(&speech);
                if self.rng.chance(0.5) { format!("{who}{say}：{q}") } else { format!("{q}{who}{say}。") }
            }
            2 => self.rng.pick(SHORTS).to_string(),
            3 => {
                let t = self.rng.pick(THOUGHTS);
                let t = self.fill(t);
                let who = self.name();
                let q = self.quote(&t);
                format!("{who}心中暗道：{q}")
            }
            4 => {
                let n = self.rng.range(2, 4);
                (0..n)
                    .map(|_| {
                        let f = self.rng.pick(FIGHTS);
                        format!("{}！", self.fill(f))
                    })
                    .collect()
            }
            _ => {
                let n = self.rng.range(5, 9);
                (0..n).map(|_| self.sentence()).collect::<String>()
            }
        };
        self.noisify(&raw)
    }

    /// 按当前风格加入字符级噪声。
    fn noisify(&mut self, s: &str) -> String {
        let style = self.style;
        let mut out = String::with_capacity(s.len() + 8);
        for c in s.chars() {
            let mut c = c;
            if style.typo > 0.0
                && let Some(&(_, wrong)) = TYPOS.iter().find(|(right, _)| *right == c)
                && self.rng.chance(style.typo * 20.0)
            {
                c = wrong;
            }
            let half = style.halfwidth > 0.0 && self.rng.chance(style.halfwidth);
            match c {
                '，' if half => out.push_str(if self.rng.chance(0.5) { ", " } else { "," }),
                '。' if half => out.push('.'),
                '！' if half => out.push('!'),
                '？' if half => out.push('?'),
                '：' if half => out.push(':'),
                '；' if half => out.push(';'),
                '“' | '”' if half => out.push('"'),
                '…' if half => out.push_str("..."),
                _ => out.push(c),
            }
            if matches!(c, '。' | '，' | '！' | '？') && self.rng.chance(style.typo * 2.0) {
                out.push(c); // 重复标点
            }
            if is_cjk(c) {
                if self.rng.chance(style.typo * 0.3) {
                    out.push(c); // 重复字
                }
                if self.rng.chance(0.0008) {
                    out.push(self.rng.pick(&[' ', '　', ' ']));
                }
                if self.rng.chance(0.0001) {
                    out.push('\u{200B}');
                }
            }
            if c == 'V' && self.rng.chance(0.5) {
                out.pop();
                out.push('Ｖ');
            }
        }
        out
    }

    // ---------------- 输出

    fn indent_str(&mut self) -> &'static str {
        let indent = if self.style.indent == Indent::Mixed {
            self.rng.pick(&[Indent::FullWidth, Indent::Spaces4, Indent::None, Indent::Spaces2, Indent::Tab])
        } else {
            self.style.indent
        };
        match indent {
            Indent::FullWidth => {
                if self.rng.chance(0.01) {
                    "\u{3000}\u{00A0}"
                } else {
                    "　　"
                }
            }
            Indent::Spaces4 => "    ",
            Indent::Spaces2 => "  ",
            Indent::Tab => "\t",
            Indent::None | Indent::Mixed => "",
        }
    }

    fn newline(&mut self) {
        if self.rng.chance(0.03) {
            self.out.push_str(self.rng.pick(&[" ", "  ", "　", "\t"]));
        }
        let eol = if self.rng.chance(0.0003) {
            "\r"
        } else if self.style.crlf != self.rng.chance(0.01) {
            "\r\n"
        } else {
            "\n"
        };
        self.out.push_str(eol);
    }

    fn raw_line(&mut self, text: &str) {
        self.out.push_str(text);
        self.newline();
    }

    fn blank_lines(&mut self, n: usize) {
        for _ in 0..n {
            self.newline();
        }
    }

    /// 写一个正文段落：缩进、按需硬截断、段间空行。
    fn paragraph_line(&mut self, text: &str) {
        let indent = self.indent_str();
        let line = format!("{indent}{text}");
        self.emit_wrapped(&line);
        if self.style.blank_line {
            if self.rng.chance(0.05) {
                self.out.push_str(self.rng.pick(&["　　", "    ", " "]));
            }
            self.newline();
        }
    }

    fn emit_wrapped(&mut self, line: &str) {
        match self.style.wrap {
            Some(width) => {
                let chars: Vec<char> = line.chars().collect();
                for chunk in chars.chunks(width) {
                    self.out.extend(chunk);
                    self.newline();
                }
            }
            None => self.raw_line(line),
        }
    }

    /// 去掉末尾换行，让下一个标题接在上一段后面。末尾不是句末标点时放弃并返回 false。
    fn trim_trailing_newlines(&mut self) -> bool {
        let trimmed_len = self.out.trim_end_matches(['\r', '\n', ' ', '\t', '　']).len();
        let tail = &self.out[..trimmed_len];
        let ok = tail.ends_with(['。', '！', '？', '…', '”', '」', '）', '!', '.', '?', '"']);
        if ok {
            self.out.truncate(trimmed_len);
        }
        ok
    }

    fn record(&mut self, offset: usize, kind: &str, number: u32, title: &str, flags: &str) {
        let _ = writeln!(self.truth, "{offset}\t{kind}\t{number}\t{title}\t{flags}");
    }
}

fn is_cjk(c: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&c)
}

fn fullwidth_digits(n: u32) -> String {
    n.to_string()
        .chars()
        .map(|d| char::from_u32('０' as u32 + d.to_digit(10).unwrap_or(0)).unwrap_or(d))
        .collect()
}

/// 阿拉伯数字转中文数字（支持到 99999）。`liang` 为真时千位、百位的 2 写成“两”。
fn to_cn(n: u32, liang: bool) -> String {
    const DIGITS: [char; 10] = ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
    if n == 0 {
        return "零".into();
    }
    let mut rest = n;
    let mut s = String::new();
    let mut started = false;
    let mut pending_zero = false;
    for (unit, ch) in [(10_000, '万'), (1000, '千'), (100, '百'), (10, '十')] {
        let d = (rest / unit) as usize;
        rest %= unit;
        if d > 0 {
            if pending_zero {
                s.push('零');
                pending_zero = false;
            }
            // 十几写作“十二”而不是“一十二”。
            if !(unit == 10 && d == 1 && !started) {
                s.push(if liang && d == 2 && unit >= 100 { '两' } else { DIGITS[d] });
            }
            s.push(ch);
            started = true;
        } else if started {
            pending_zero = true;
        }
    }
    if rest > 0 {
        if pending_zero {
            s.push('零');
        }
        s.push(DIGITS[rest as usize]);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::to_cn;

    #[test]
    fn chinese_numerals() {
        assert_eq!(to_cn(1, false), "一");
        assert_eq!(to_cn(10, false), "十");
        assert_eq!(to_cn(12, false), "十二");
        assert_eq!(to_cn(20, false), "二十");
        assert_eq!(to_cn(105, false), "一百零五");
        assert_eq!(to_cn(110, false), "一百一十");
        assert_eq!(to_cn(1005, false), "一千零五");
        assert_eq!(to_cn(1010, false), "一千零一十");
        assert_eq!(to_cn(2203, true), "两千两百零三");
        assert_eq!(to_cn(4321, false), "四千三百二十一");
    }
}
