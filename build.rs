// Puts the icon into the Windows program files, so Explorer, the Start menu and the
// taskbar show it. Other systems take their icon from elsewhere: macOS from the app
// bundle that packaging/macos/package.sh builds.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .compile()
            .expect("the icon could not be added to the program");
    }
}
