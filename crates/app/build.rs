// SPDX-License-Identifier: GPL-3.0-or-later

fn main() {
    // Slint's own widgets are not used, so their style only matters for menus and text selection.
    let config = slint_build::CompilerConfiguration::new().with_edition((1, 19)).with_style("fluent".into());
    // The tests look for controls by the names that screen readers use.
    let config = config.with_debug_info(std::env::var("PROFILE").is_ok_and(|profile| profile == "debug"));
    slint_build::compile_with_config("ui/app.slint", config).expect("the .slint files must compile");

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
