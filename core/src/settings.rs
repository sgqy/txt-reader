//! 设置与阅读进度，保存在 exe 同目录的 `<exe 名>.toml`。
//!
//! 选 TOML：人能直接读和改（字体、窗口大小等），serde 支持好，
//! 书目进度量不大（最多保留 [`MAX_BOOKS`] 本），整文件重写的成本可以忽略。
//! 写入时先写临时文件再改名，避免写到一半崩溃留下坏文件；
//! 读到坏文件时改名为 `.broken` 保留，再用默认值，不覆盖用户手改的内容。

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const MAX_RECENT: usize = 10;
pub const MAX_BOOKS: usize = 200;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub window: WindowSettings,
    pub view: ViewSettings,
    /// 最近打开的文件，最新的在前。
    pub recent: Vec<PathBuf>,
    /// 每本书的阅读进度。
    pub books: Vec<BookProgress>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowSettings {
    /// 未最大化时的位置和大小；`None` 表示由系统决定位置。
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
    pub toc_visible: bool,
    /// 章节列表宽度（像素）。
    pub toc_width: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewSettings {
    /// 字体名；空字符串表示系统默认。
    pub font_face: String,
    /// 字号（磅）。
    pub font_size: i32,
    /// 行距，以十分之一行为单位：10 = 单倍，15 = 1.5 倍。
    pub line_spacing: i32,
    /// 整理排版（标题独立成行、合并硬截断的行、统一缩进）。
    pub reflow: bool,
    /// 整理排版时段首缩进两个全角空格。
    pub indent: bool,
    /// 整理排版时段间空一行。
    pub blank_line: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookProgress {
    pub path: PathBuf,
    /// 阅读位置：解码后文本的字节偏移。
    pub offset: usize,
    /// 文件大小，用来提示文件是否被改过。
    #[serde(default)]
    pub file_size: u64,
    /// 当前章节标题（只用于显示）。
    #[serde(default)]
    pub chapter: String,
    /// 全书进度 0..1（只用于显示）。
    #[serde(default)]
    pub progress: f64,
    /// 最后阅读时间（Unix 秒）。
    #[serde(default)]
    pub last_read: u64,
}

impl Default for WindowSettings {
    fn default() -> Self {
        WindowSettings { x: None, y: None, width: 1100, height: 760, maximized: false, toc_visible: true, toc_width: 260 }
    }
}

impl Default for ViewSettings {
    fn default() -> Self {
        ViewSettings {
            // 雅黑在任何语言版本的 Windows 上都有，并且是简体中文字形。
            // 其他系统用系统默认字体（由 fontconfig 按语言挑选）。
            font_face: if cfg!(windows) { "Microsoft YaHei UI".into() } else { String::new() },
            font_size: 13,
            line_spacing: 15,
            reflow: true,
            indent: true,
            blank_line: false,
        }
    }
}

#[derive(Debug)]
pub enum SettingsError {
    Io(std::io::Error),
    Parse(toml::de::Error),
    Serialize(toml::ser::Error),
}

impl std::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SettingsError::Io(e) => write!(f, "{e}"),
            SettingsError::Parse(e) => write!(f, "格式错误：{e}"),
            SettingsError::Serialize(e) => write!(f, "序列化失败：{e}"),
        }
    }
}

impl std::error::Error for SettingsError {}

/// exe 同目录下的设置文件路径：`txt-reader.exe` → `txt-reader.toml`。
pub fn path_next_to_exe() -> Option<PathBuf> {
    std::env::current_exe().ok().map(|exe| exe.with_extension("toml"))
}

impl Settings {
    /// 读取设置。文件不存在时返回默认值；文件损坏时把它改名为 `.broken` 后返回默认值和错误。
    pub fn load(path: &Path) -> (Settings, Option<SettingsError>) {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Settings::default(), None),
            Err(e) => return (Settings::default(), Some(SettingsError::Io(e))),
        };
        match toml::from_str::<Settings>(&text) {
            Ok(mut s) => {
                s.sanitize();
                (s, None)
            }
            Err(e) => {
                let _ = std::fs::rename(path, path.with_extension("toml.broken"));
                (Settings::default(), Some(SettingsError::Parse(e)))
            }
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), SettingsError> {
        let text = toml::to_string_pretty(self).map_err(SettingsError::Serialize)?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text).map_err(SettingsError::Io)?;
        std::fs::rename(&tmp, path).map_err(SettingsError::Io)
    }

    /// 修正手改设置时可能出现的离谱值。
    fn sanitize(&mut self) {
        let v = &mut self.view;
        v.font_size = v.font_size.clamp(6, 72);
        v.line_spacing = v.line_spacing.clamp(10, 30);
        let w = &mut self.window;
        w.width = w.width.max(400);
        w.height = w.height.max(300);
        w.toc_width = w.toc_width.clamp(80, 2000);
        self.recent.truncate(MAX_RECENT);
    }

    pub fn book(&self, path: &Path) -> Option<&BookProgress> {
        self.books.iter().find(|b| same_path(&b.path, path))
    }

    /// 记录阅读进度，并把这本书移到最前。
    pub fn update_book(&mut self, progress: BookProgress) {
        self.books.retain(|b| !same_path(&b.path, &progress.path));
        self.books.insert(0, BookProgress { last_read: unix_now(), ..progress });
        self.books.truncate(MAX_BOOKS);
    }

    pub fn push_recent(&mut self, path: &Path) {
        self.recent.retain(|p| !same_path(p, path));
        self.recent.insert(0, path.to_path_buf());
        self.recent.truncate(MAX_RECENT);
    }

    pub fn remove_recent(&mut self, path: &Path) {
        self.recent.retain(|p| !same_path(p, path));
    }
}

/// Windows 路径不区分大小写。
fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("reader-core-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn round_trip_and_missing_file() {
        let path = temp_path("round_trip.toml");
        let _ = std::fs::remove_file(&path);
        let (s, err) = Settings::load(&path);
        assert!(err.is_none());
        assert_eq!(s, Settings::default());

        let mut s = Settings::default();
        s.view.font_size = 16;
        s.push_recent(Path::new(r"C:\书\小说.txt"));
        s.update_book(BookProgress {
            path: r"C:\书\小说.txt".into(),
            offset: 12345,
            file_size: 99,
            chapter: "第一章 初入江湖".into(),
            progress: 0.25,
            last_read: 0,
        });
        s.save(&path).unwrap();
        let (loaded, err) = Settings::load(&path);
        assert!(err.is_none());
        assert_eq!(loaded.view.font_size, 16);
        assert_eq!(loaded.book(Path::new(r"c:\书\小说.txt")).unwrap().offset, 12345);
        assert_eq!(loaded.recent.len(), 1);
    }

    #[test]
    fn broken_file_is_kept_aside() {
        let path = temp_path("broken.toml");
        std::fs::write(&path, "this is = = not toml").unwrap();
        let (s, err) = Settings::load(&path);
        assert!(matches!(err, Some(SettingsError::Parse(_))));
        assert_eq!(s, Settings::default());
        assert!(path.with_extension("toml.broken").exists());
        assert!(!path.exists());
    }

    #[test]
    fn partial_file_uses_defaults_for_missing_keys() {
        let path = temp_path("partial.toml");
        std::fs::write(&path, "[view]\nfont_size = 200\n").unwrap();
        let (s, err) = Settings::load(&path);
        assert!(err.is_none());
        assert_eq!(s.view.font_size, 72);
        assert_eq!(s.view.line_spacing, ViewSettings::default().line_spacing);
        assert_eq!(s.window, WindowSettings::default());
    }

    #[test]
    fn recent_is_deduplicated_and_capped() {
        let mut s = Settings::default();
        for i in 0..15 {
            s.push_recent(Path::new(&format!("C:/{i}.txt")));
        }
        s.push_recent(Path::new("C:/3.txt"));
        assert_eq!(s.recent.len(), MAX_RECENT);
        assert_eq!(s.recent[0], Path::new("C:/3.txt"));
        assert_eq!(s.recent.iter().filter(|p| p.as_path() == Path::new("C:/3.txt")).count(), 1);
    }
}
