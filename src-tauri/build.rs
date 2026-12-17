fn main() {
    // 图标在编译期被嵌入可执行文件（exe 资源 + 默认窗口/任务栏图标），
    // 显式声明监听，避免只更换图标时 cargo 复用旧二进制导致图标不更新。
    for icon in [
        "icons/icon.ico",
        "icons/icon.icns",
        "icons/icon.png",
        "icons/32x32.png",
        "icons/64x64.png",
        "icons/128x128.png",
        "icons/128x128@2x.png",
    ] {
        println!("cargo:rerun-if-changed={icon}");
    }

    tauri_build::build()
}
