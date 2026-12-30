use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR").expect("Cargo sets CARGO_MANIFEST_DIR for build scripts"),
    );
    let icon_path = manifest_dir.join("assets").join("minitrans.ico");
    let output_dir =
        PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR for build scripts"));
    let resource_script_path = output_dir.join("minitrans.rc");
    let resource_path = output_dir.join("minitrans.res");

    println!("cargo:rerun-if-changed={}", icon_path.display());
    println!("cargo:rerun-if-env-changed=WINDRES");

    let icon_path = icon_path
        .to_str()
        .expect("MiniTrans resource path must be valid UTF-8")
        .replace('\\', "\\\\");
    let resource_script = format!(
        r#"#include <windows.h>

1 ICON "{icon_path}"

VS_VERSION_INFO VERSIONINFO
 FILEVERSION 1,1,1,0
 PRODUCTVERSION 1,1,1,0
 FILEFLAGSMASK 0x3fL
 FILEFLAGS 0
 FILEOS VOS_NT_WINDOWS32
 FILETYPE VFT_APP
 FILESUBTYPE VFT2_UNKNOWN
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "CompanyName", "MiniTrans\0"
            VALUE "FileDescription", "MiniTrans\0"
            VALUE "FileVersion", "1.1.1\0"
            VALUE "InternalName", "minitrans-gpui\0"
            VALUE "OriginalFilename", "minitrans-gpui.exe\0"
            VALUE "ProductName", "MiniTrans\0"
            VALUE "ProductVersion", "1.1.1\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
    );

    fs::write(&resource_script_path, resource_script)
        .expect("failed to write MiniTrans Windows resource script");

    let windres = env::var_os("WINDRES").unwrap_or_else(|| "windres".into());
    let status = Command::new(windres)
        .args(["-J", "rc", "-O", "res", "-i"])
        .arg(&resource_script_path)
        .arg("-o")
        .arg(&resource_path)
        .status()
        .expect("failed to start windres; install MinGW binutils or set WINDRES");

    if !status.success() {
        panic!("windres failed to compile MiniTrans Windows resources");
    }

    println!("cargo:rustc-link-arg-bins={}", resource_path.display());
}
