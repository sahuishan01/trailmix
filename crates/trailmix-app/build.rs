//! On Windows, embeds the app icon and version info into `trailmix.exe` so Explorer, the
//! taskbar and the installer show it. A missing resource compiler only costs the icon.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/icon.ico")
            .set("ProductName", "Trailmix")
            .set("FileDescription", "Trailmix file manager");
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the Windows icon: {e}");
        }
    }
}
