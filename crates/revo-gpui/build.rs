//! Gives the Windows executable its icon, which the shell shows in the
//! taskbar, in Explorer and on shortcuts. Other platforms take it from the
//! package (desktop entry, app bundle).

fn main() {
    println!("cargo:rerun-if-changed=assets/app-icon/icon.ico");
    #[cfg(windows)]
    {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/app-icon/icon.ico");
        if let Err(error) = resource.compile() {
            println!("cargo:warning=the executable has no icon: {error}");
        }
    }
}
