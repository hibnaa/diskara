//! Icon, version information and manifest of the Windows executable.
fn main() {
    println!("cargo::rerun-if-changed=../../assets/diskara.ico");
    println!("cargo::rerun-if-changed=diskara.manifest");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("../../assets/diskara.ico")
            .set_manifest_file("diskara.manifest")
            .set("ProductName", "Diskara")
            .set("FileDescription", "Diskara")
            .set("LegalCopyright", "Apache-2.0");
        r.compile().expect("resource compiler of the Windows SDK");
    }
}
