fn main() {
    // Embeds assets/yile.ico into yile.exe so Explorer and the taskbar show the icon. If the Windows resource
    // compiler isn't available this only warns; the app still builds (the window icon is set at runtime anyway).
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/yile.ico");
        // Shown in Explorer: right-click yile.exe > Properties > Details.
        let version = env!("CARGO_PKG_VERSION");
        res.set("ProductName", "Yile");
        res.set("FileDescription", "Yile file manager");
        res.set("ProductVersion", version);
        res.set("FileVersion", version);
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the exe icon: {e}");
        }
    }
}
