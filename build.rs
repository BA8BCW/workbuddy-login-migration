// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 BA8BCW
//
// Embed Windows version information and icon into the executables.
// If the Windows resource compiler is unavailable the build still succeeds.

fn main() {
    println!("cargo:rerun-if-changed=assets/workbuddy.ico");
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    {
        let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());
        let version4 = format!("{version}.0");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/workbuddy.ico");
        res.set("ProductName", "WorkBuddy Login Migration");
        res.set(
            "FileDescription",
            "WorkBuddy login migration, multi-account manager and local OpenAI-compatible proxy",
        );
        res.set("CompanyName", "BA8BCW");
        res.set("LegalCopyright", "Copyright (C) 2026 BA8BCW. GPL-3.0-or-later");
        res.set("ProductVersion", &version4);
        res.set("FileVersion", &version4);
        res.set("OriginalFilename", "workbuddy-migrate.exe");
        if let Err(err) = res.compile() {
            println!("cargo:warning=skipping Windows resource metadata: {err}");
        }
    }
}
