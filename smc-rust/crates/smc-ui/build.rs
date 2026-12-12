fn main() {
    slint_build::compile("ui/app.slint").expect("ui/app.slint");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("../../../assets/smc.ico");
        r.set("ProductName", "SMC - Super Mega Clip").set("FileDescription", "SMC").set("OriginalFilename", "SMC.exe");
        r.compile().expect("icon and version of the program");
    }
}
