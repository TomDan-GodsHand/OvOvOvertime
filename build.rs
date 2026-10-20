//! 构建脚本：给 Windows exe 嵌入图标资源。
//!
//! 图标资源只影响 exe 在资源管理器/任务栏里显示的文件图标；
//! 嵌入失败（例如机器上找不到 rc.exe）不阻断构建，只打一条 warning。

fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    match embed_resource::compile("assets/app.rc", embed_resource::NONE).manifest_optional() {
        Ok(()) => {}
        Err(err) => println!("cargo:warning=嵌入 exe 图标失败（不影响程序运行）：{err}"),
    }
}
