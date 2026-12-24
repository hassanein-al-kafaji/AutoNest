//! Embeds the name and icon into the Windows executable with `windres`.

fn main() {
    println!("cargo:rerun-if-changed=assets/auto_nest.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let Ok(out) = std::env::var("OUT_DIR") else {
        return;
    };
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let ico = std::path::Path::new(&manifest).join("assets").join("auto_nest.ico");
    if !ico.exists() {
        return;
    }

    // windres expects escaped backslashes inside the quoted string.
    let ico_escaped = ico.display().to_string().replace('\\', "\\\\");
    let rc_path = std::path::Path::new(&out).join("icon.rc");
    let res_path = std::path::Path::new(&out).join("icon.res");
    let version = env!("CARGO_PKG_VERSION");
    let file_version = format!("{},0", version.replace('.', ","));
    let resources = format!(
        r#"1 ICON "{ico_escaped}"
1 VERSIONINFO
FILEVERSION {file_version}
PRODUCTVERSION {file_version}
FILEOS 0x40004
FILETYPE 1
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "FileDescription", "Auto Nest"
            VALUE "FileVersion", "{version}"
            VALUE "OriginalFilename", "AutoNest.exe"
            VALUE "ProductName", "Auto Nest"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
    );
    if std::fs::write(&rc_path, resources).is_err() {
        return;
    }

    let status = std::process::Command::new("windres")
        .arg(&rc_path)
        .arg("-O")
        .arg("coff")
        .arg("-o")
        .arg(&res_path)
        .status();

    match status {
        Ok(s) if s.success() => {
            println!("cargo:rustc-link-arg={}", res_path.display());
        }
        _ => {
            println!(
                "cargo:warning=windres not found; the executable will not embed the icon"
            );
        }
    }
}
