fn main() {
    slint_build::compile("ui/app.slint").expect("Failed to compile the SmartEQ interface");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=icons/icon.ico");
        winresource::WindowsResource::new()
            .set_icon("icons/icon.ico")
            .set("ProductName", "SmartEQPresetSwitcher")
            .compile()
            .expect("Failed to compile the Windows application icon");
    }
}
