//! 调试日志：设置环境变量 `TXT_READER_LOG=<文件路径>` 后，把翻页、滚动判断等写进该文件。
//! 未设置时什么也不做。界面程序没有控制台，排查交互问题时用它。

use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Instant;

static TARGET: OnceLock<Option<(PathBuf, Instant)>> = OnceLock::new();

pub fn write(args: std::fmt::Arguments) {
    let target = TARGET.get_or_init(|| std::env::var_os("TXT_READER_LOG").map(|p| (PathBuf::from(p), Instant::now())));
    let Some((path, started)) = target else { return };
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{:>9.3} {args}", started.elapsed().as_secs_f64());
    }
}

/// 用法同 `format!`。
macro_rules! dlog {
    ($($arg:tt)*) => {
        $crate::debuglog::write(format_args!($($arg)*))
    };
}
pub(crate) use dlog;
