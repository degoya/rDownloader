use std::{env, path::PathBuf};

include!("../../resources/build/windows_version.rs");

fn main() {
    println!("cargo:rerun-if-changed=windows-resource.rc");
    println!("cargo:rerun-if-changed=../../resources/windows-long-path.manifest");
    println!("cargo:rerun-if-changed=../../resources/rdownloader.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // LOAD_LIBRARY_SEARCH_SYSTEM32 (RD-1590-11, after rMail's RM-030-006): the loader takes
        // the DLLs the program is linked against from System32 alone, never from the folder it
        // lies in. Here and not in .cargo/config.toml, whose rustflags an exported RUSTFLAGS
        // replaces; the packaging reads it back from the built file (scripts/lib/pe_imports.py).
        if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
        }
        write_version_resource(
            "rDownloader Click'n'Load Capture Agent",
            "rdownloader-capture",
            "rdownloader-capture.exe",
        );
        embed_resource::compile("windows-resource.rc", embed_resource::NONE)
            .manifest_required()
            .expect("failed to compile Windows resources");
    }
}
