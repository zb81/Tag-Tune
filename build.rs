fn main() {
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rerun-if-changed=assets/TagTune.ico");

        let version = std::env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/TagTune.ico");
        resource.set("ProductName", "Tag Tune");
        resource.set("FileDescription", "Tag Tune audio tag editor");
        resource.set("CompanyName", "Zhu Bei");
        resource.set("ProductVersion", &version);
        resource.set("FileVersion", &version);
        resource.set("LegalCopyright", "Copyright (c) 2026 Zhu Bei");
        if let Err(err) = resource.compile() {
            panic!("failed to compile Windows resources: {err}");
        }
    }
}
