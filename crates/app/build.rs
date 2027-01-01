// SPDX-License-Identifier: GPL-3.0-or-later

fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    // What Explorer and Task Manager show, and what Windows needs to know before the program starts. The versions come from Cargo.
    println!("cargo:rerun-if-changed=assets/noCUE.ico");
    println!("cargo:rerun-if-changed=app.manifest");
    winresource::WindowsResource::new()
        .set("ProductName", "noCUE")
        .set("FileDescription", "noCUE")
        .set("InternalName", "noCUE")
        .set("OriginalFilename", "noCUE.exe")
        .set("LegalCopyright", "Free software under the GNU GPL, version 3 or later")
        .set_language(0x0809)
        .set_icon("assets/noCUE.ico")
        .set_manifest_file("app.manifest")
        .compile()
        .expect("the Windows SDK must be installed, for its resource compiler");
}
