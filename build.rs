//! 给 Windows 版嵌入应用程序清单。
//!
//! 没有清单时 wxWidgets 会弹警告，控件也会退回旧版（非系统主题）外观。
//! embed-manifest 的默认清单包含：Common Controls v6、每显示器 DPI 感知 v2、
//! UTF-8 活动代码页、长路径支持、以调用者权限运行。

fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        embed_manifest::embed_manifest(embed_manifest::new_manifest("txt-reader")).expect("嵌入 Windows 清单失败");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
