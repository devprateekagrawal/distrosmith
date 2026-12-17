fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");

    // Embeds the icon and app name in the .exe, so Explorer and the taskbar show them.
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico")
            .set("ProductName", "DistroSmith")
            .set("FileDescription", "DistroSmith");
        res.compile().expect("failed to embed Windows resources");
    }
}
