// Windows uses icon resource 1 in the executable for the window, taskbar,
// and Explorer. Task Manager shows `FileDescription` as the app name.
// Linux gets its icon from packaging/linux and macOS from the app bundle.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .set("FileDescription", "Arko Studio")
            .set("ProductName", "Arko Studio")
            .set("LegalCopyright", "Copyright © 2026 Luke Erickson")
            .compile()
            .expect("failed to embed the Windows icon");
    }
}
