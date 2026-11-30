# TXT 阅读器

打开几十 MB 以上 txt 小说的桌面阅读器。用 Rust 编写，界面是 wxWidgets 原生控件，外观跟随 Windows 系统风格。

主窗口只有标题栏、菜单栏、只读文本框、可隐藏的章节列表和状态栏。以后的复杂功能（搜索、书签、设置面板等）放进子窗口。

![打开 50 MB 测试小说](docs/screenshot.png)

## 构建

需要 Rust 1.88 以上（用到了 edition 2024 和 let 链）。Windows 上还要 Visual Studio 的 C++ 工具。

wxdragon（Rust 的 wxWidgets 绑定）在首次构建时下载 wxWidgets 源码，用 CMake 和 Ninja 编译，再用 bindgen 生成 FFI。这三样要能找到：

| 变量 | 作用 |
|---|---|
| `CMAKE` | `cmake` 可执行文件 |
| `CMAKE_PROGRAM_PATH` | Ninja 所在目录 |
| `LIBCLANG_PATH` | `libclang.dll` 或 `libclang.so` 所在目录 |

PATH 上已经有 CMake、Ninja 和 libclang 时，什么都不用设。否则把 [.cargo/config.example.toml](.cargo/config.example.toml) 复制成 `.cargo/config.toml`，按本机路径修改。这个文件不进版本库。示例里的写法借用 Visual Studio 自带的 CMake 和 Ninja，libclang 用 uv 装到用户目录，不需要管理员权限：

```powershell
uv pip install --target $env:LOCALAPPDATA\libclang libclang
```

Linux 上先装依赖（Ubuntu）：

```sh
sudo apt-get install cmake ninja-build libclang-dev pkg-config libgtk-3-dev libpng-dev libjpeg-dev libgl1-mesa-dev libglu1-mesa-dev libxkbcommon-dev libexpat1-dev libtiff-dev
```

构建和运行：

```powershell
cargo run --release -p txt-reader -- testdata\novel-50mb.txt
```

第一次构建要编译 wxWidgets，debug 和 release 各要十几分钟，之后是增量构建。

## 测试数据

`tools/gen-novel` 生成格式混乱的中文假小说，默认 50 MiB，写到 `testdata/`：

```powershell
cargo run --release -p gen-novel
```

可选参数：`--size-mb <大小>`、`--seed <种子>`、`--out <路径>`。同一个种子生成的文件完全相同。

生成的文件模拟由多个来源拼接的盗版 txt，每隔几十到几百章换一种排版：

- 章节标题：独占一行、接在上一段句末、后面直接接正文、被分割线夹住、卷名和章名同一行。
- 章号：中文数字、半角和全角阿拉伯数字、数字两侧带空格、补零。
- 标题输入错误：“弟”代“第”、“张”代“章”、“白”代“百”，以及章号重复和跳号。
- 段落：全角缩进、空格缩进、Tab、无缩进混用；段间空行有无；按固定字数硬截断。
- 字符：半角全角标点混用、全角数字、的地得等错别字、重复标点、零宽空格、不间断空格、行尾空白、CRLF 与 LF 混用。
- 其他：分割线、作者的话、“本章完”、重复粘贴的段落，以及“第三回合，……”这类像标题的正文句子。

同时生成 `novel-50mb.truth.tsv`，逐行记录每个真实标题的字节偏移和原文。`core/tests/testdata_novel.rs` 用它检查章节识别：

```powershell
cargo test -p reader-core --release -- --nocapture
```

当前结果：3773 个标题全部识别，误识别 0 个，67 个带错字的标题全部识别。读文件、解码加建目录约 120 ms。

用 `inspect` 示例可以查看任意 txt 的识别结果，包括编码、每段的起止偏移、所属目录条目和识别出的硬截断宽度：

```powershell
cargo run --release -p reader-core --example inspect -- testdata\novel-50mb.txt 0 20
```

## 使用

打开文件有三种方式：菜单“文件 → 打开”（Ctrl+O）、把 txt 拖进窗口、命令行参数。启动时自动打开上次读的书，并回到上次的位置。

文本框里的按键：

| 按键 | 作用 |
|---|---|
| ↓、↑ | 滚动一行 |
| PgDn、空格 | 向下翻一页 |
| PgUp、Shift+空格 | 向上翻一页 |
| Home、End | 本章开头、结尾 |
| Ctrl+PgDn、Ctrl+PgUp | 下一章、上一章 |
| Alt+←、Alt+→ | 后退、前进 |
| Ctrl+L | 在章节列表中定位当前章 |
| F9 | 显示或隐藏章节列表 |
| Ctrl+R | 整理排版开关 |
| Ctrl+=、Ctrl+- | 放大、缩小字号 |
| Ctrl+F | 全文搜索 |
| Ctrl+H | 替换规则 |
| Ctrl+D | 在当前位置添加书签 |
| Ctrl+B | 书签列表 |

在章尾继续向下翻（滚轮、PgDn、空格、↓），会接到下一章开头。在章首继续向上翻，会接到上一章结尾。自动翻章后 0.4 秒内不再自动翻章，按住 PgDn 或快速滚动时不会连跳好几章。

“视图 → 整理排版”打开时（默认打开），显示前会做这些处理，不改动原文件：

- 章节标题单独成行，和同一行的正文分开。
- 识别硬截断宽度，把截断的行接回原段落。
- 段首统一缩进两个全角空格，去掉多余空行、行首行尾空白和零宽字符。

关掉后按原样显示，只统一换行符。

### 全文搜索

“工具 → 全文搜索”（Ctrl+F）打开搜索窗口。输入文字后按回车，结果列出章节和前后文。选中一条，主窗口就跳过去并选中匹配的文字。主窗口里有选中文字时，打开搜索窗口会自动填进去。

- 可以按正则表达式搜索，可以区分大小写。正则语法是 Rust `regex` crate 的语法，不支持回溯引用和环视。
- 搜索的是显示出来的文字：硬截断的行已经接回原段落，替换规则也已生效。原文里被换行切开的词也能搜到。
- 搜索在后台进行，50 MB 的书约 0.3～0.7 秒。结果超过 5 万处时只列出前 5 万处。

### 替换规则

“工具 → 替换规则”（Ctrl+H）编辑替换规则。规则只影响显示，不改动文件，对所有书生效。

- 规则按列表顺序作用在每个显示段落上（标题、正文段、分割线），前一条的结果交给后一条。
- 段落被替换成空白时整段不显示，可以用来去掉广告行，例如正则 `^最新章节.*$` 替换为空。
- 普通文本规则按字面替换。正则规则的替换内容里可以用 `$1`、`${name}` 引用分组。
- 编辑规则时，下方的测试框会实时显示替换结果，正则写错时显示错误。

### 前进后退和书签

跳转会记入前进后退：点章节列表、搜索结果、书签，以及“跳转 → 第一章/最后一章”。翻页和滚动不算跳转。在搜索结果或章节列表里连着跳多次，只记一次，后退直接回到开始跳转之前的位置。前进后退只在内存里，换书时清空。

书签保存在设置文件里。Ctrl+D 在当前首行添加书签，记下章节和这一处的一小段正文。“书签列表”（Ctrl+B）里选中即跳转，也可以编辑备注、删除。

## 数据文件

设置和阅读进度保存在 exe 同目录、与 exe 同名的 `.toml` 文件里，例如 `txt-reader.toml`。用 TOML 是因为字体、窗口大小这类设置可以直接手改。

文件内容分五部分：

- `[window]`：窗口位置和大小、是否最大化、章节列表是否显示及宽度。
- `[view]`：字体、字号、行距（10 为单倍，15 为 1.5 倍）、排版选项。
- `recent`：最近打开的 10 个文件。
- `[[replace_rules]]`：替换规则，每条有 `enabled`、`regex`、`pattern`、`replacement`、`note`。
- `[[books]]`：每本书的阅读位置（解码后文本的字节偏移）和 `[[books.bookmarks]]` 书签。最多保留 200 本，有书签的书不会被挤掉。

写入时先写临时文件再改名，写到一半退出也不会留下坏文件。文件损坏时，程序把它改名为 `.toml.broken` 留存，然后用默认设置启动。

## 设计

### 只显示一段

文本框一次只装一段文字，通常是一章。界面的响应速度只取决于单段长度，与文件大小无关。

用 50 MiB 测试小说、release 构建实测：

| 项目 | 结果 |
|---|---|
| 从启动到显示正文 | 约 0.5 s，其中读文件和建目录 139 ms |
| 切换一章 | 10～43 ms |
| 内存 | 工作集 79 MB，专用 60 MB |

段的划分规则：

- 每个目录条目从自己的位置开始一段。
- 不到 300 字节的条目（例如单独一行的卷名）和下一条合成一段。
- 超过 256 KiB 的段在换行处切开。没有识别出任何标题的文件，也按这个长度切成“第 N 部分”。

### 章节识别

只识别“第…章/回/节/卷/部/集/篇”和少数固定标题（序章、楔子、番外、后记等）。候选标题按位置分强弱：

- 强候选：在行首，没有错字。
- 弱候选：接在上一段句末之后，或带“弟/张/白”错字。

弱候选只有章号和前一章或后一章衔接上时才收录。强候选只剔除孤立的离群值，例如第 1200 章附近出现的“第三回”。标题里出现句号、引号或句中感叹号时，按正文处理。

### 位置

阅读位置统一用解码后文本的 UTF-8 字节偏移，排版前后都不变。排版时记录“显示位置 ↔ 原文偏移”的锚点，切换排版选项、改字号后都能回到同一行。

### 编码

依次检查 BOM、无 BOM 的 UTF-16、UTF-8，最后用 chardetng 猜测 GBK、Big5 等旧编码。UTF-8 文件只有结尾截断或个别坏字节时，仍按 UTF-8 打开，坏字节显示为 �。

### 文本框

文本框是 wxWidgets 的 `wxTextCtrl`。wx 没有“首个可见字符”“是否滚到底”这类接口，[src/textbox.rs](src/textbox.rs) 直接调用原生控件：Windows 上它是 RichEdit，发 Win32 消息；Linux 上它是 GtkScrolledWindow 里的 GtkTextView，读写纵向的 GtkAdjustment。

Windows 上还处理了几处 RichEdit 的行为：

- 关掉自动字体绑定。开着时，RichEdit 按系统区域设置给汉字另选字体，日文系统上同一段文字会混用两种字形。
- 判断“滚到底”前先看滚动条是否已禁用。内容不足一屏时 RichEdit 只把滚动条变灰，不更新范围，读到的是上一章的旧值。
- 滚轮和翻页键由程序自己滚动，不交给 RichEdit。RichEdit 的平滑滚动有动画，翻到下一章时没播完的滚动量会带过去。

wxDragon 在调用事件处理函数前，会把事件设为“继续交给原生控件”。自己处理完的事件必须调用 `skip(false)`。

### 中文字形

汉字由中日韩共用，同一个字在各地字体里的写法不同，例如“令”“骨”“户”。系统没给出语言时，字体回退常落到日文字体上，简体字就显示成日文字形。[src/sysfont.rs](src/sysfont.rs) 分两部分处理：正文字体和界面字体。

正文字体：

- Windows：默认是微软雅黑，并关掉 RichEdit 的自动字体绑定（见上一节）。
- Linux：设置里字体留空时，向 fontconfig 查询简体中文（`lang=zh-cn`）用的无衬线字体，确认它能显示汉字后作为默认字体。

界面字体与正文字体无关，字号沿用系统界面字号：

- Windows：章节列表、状态栏和各个子窗口用微软雅黑 UI（Microsoft YaHei UI）。菜单栏由系统按系统菜单字体绘制，wxWidgets 没有按程序修改的接口，所以不变。
- Linux：启动时把 GTK 的 `gtk-font-name` 换成上面查到的简体中文字体，字号不变。菜单、对话框、列表全部跟着变。

在 `C.UTF-8` 区域设置、装了 Noto Sans CJK 的系统上实测：不处理时，渲染结果与指定 Noto Sans CJK JP 逐像素相同；设置 `PANGO_LANGUAGE=zh-cn` 也没有效果。处理后正文用 Noto Sans CJK SC，GTK 界面字体从 `Sans 10` 变为 `Noto Sans CJK SC 10`。

### 调试日志

界面程序没有控制台。排查翻页、滚动问题时，设置环境变量 `TXT_READER_LOG` 指向一个文件，程序会把每次翻页、按键和滚轮的判断依据写进去：

```powershell
$env:TXT_READER_LOG = "$env:TEMP\txt-reader.log"; cargo run --release -p txt-reader
```

## 发布

版本号只写在根目录 `Cargo.toml` 的 `[workspace.package]` 里，三个 crate 都继承它，“关于”对话框显示的也是它。

发布流程在 GitHub Actions 上手动触发：网页上选 Actions → 发布 → Run workflow，或者：

```powershell
gh workflow run release.yml
```

流程构建 Windows x64 和 Linux x64 两个版本，以 `v<版本号>` 为 tag 发布，标记为最新版，不写说明。同一个版本号再发一次，会先删掉旧的 release 和 tag 再重建。所以发新版前要先改版本号。

Linux 版固定在 `ubuntu-24.04` 上构建。Linux 程序只能在 glibc 不低于构建机的系统上运行，24.04 的 glibc 是 2.39，所以发布版能在 Ubuntu 24.04、Debian 13 及更新的系统上运行。`ubuntu-latest` 已是 26.04，要求 glibc 2.43。

缓存用 Swatinem/rust-cache，按运行器镜像区分。wxWidgets 的源码和编译结果放在 `.wx` 目录，作为额外目录一起缓存，命中缓存时不用重新编译 wxWidgets。

## 目录结构

| 路径 | 内容 |
|---|---|
| `src/` | 界面：主窗口 `reader.rs`、菜单 `menu.rs`、原生文本框滚动控制 `textbox.rs`、中文字体 `sysfont.rs`、调试日志 `debuglog.rs` |
| `src/` 子窗口 | 全文搜索 `search_window.rs`、书签 `bookmark_window.rs`、替换规则 `rules_dialog.rs` |
| `core/` | 与界面无关的部分：解码、章节识别、分段、排版、替换规则、全文搜索、前进后退、设置与书签读写，可以单独测试。`examples/inspect.rs` 查看识别结果 |
| `tools/gen-novel/` | 测试小说生成器 |
| `.github/workflows/release.yml` | 发布流程 |
| `testdata/` | 生成的测试数据，不进版本库 |

## 已知限制

- 整个文件读进内存。1 GB 的 txt 要占用约 1 GB 内存。
- 滚动查询和控制直接调用原生控件，目前只实现了 Windows 和 Linux（GTK）。在其他平台上编译会直接报错。
- Linux 上“行距”设置不生效：wxGTK 的文本框不支持按段设置行距。
- Windows 上菜单栏用系统菜单字体。系统是日文等区域设置时，菜单里的简体字是日文字形。
- 文件打开后被修改，保存的阅读位置可能偏移。程序会把位置收拢到合法的字符边界，但不会自动校正到原来的段落。
