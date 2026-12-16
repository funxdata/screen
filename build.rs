fn main() {
    // Windows 平台：把多尺寸 ICO 嵌入可执行文件资源（资源管理器/快捷方式/任务栏使用）。
    #[cfg(target_os = "windows")]
    {
        extern crate winres;

        let mut res = winres::WindowsResource::new();
        res.set_icon("icons/screen.ico");
        res.compile().expect("Failed to compile Windows resource");
    }

    // 图标文件缺失时提前报错，避免打包成功但图标为空。
    println!("cargo:rerun-if-changed=icons/screen.ico");
    println!("cargo:rerun-if-changed=icons/screen_64.rgba");
}
