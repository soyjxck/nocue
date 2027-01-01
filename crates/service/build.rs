// SPDX-License-Identifier: GPL-3.0-or-later
//! Gives the program file the name and version that Explorer and the Task Manager show.

fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    println!("cargo::rerun-if-changed=build.rs");
    let mut about = winresource::WindowsResource::new();
    about.set("ProductName", "noCUE").set("FileDescription", "noCUE service").set("OriginalFilename", "nocue-service.exe");
    about.set("LegalCopyright", "The noCUE contributors. GPL-3.0-or-later.");
    about.compile().expect("the resource compiler of the Windows SDK is needed");
}
