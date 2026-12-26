use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let uia_cpp = manifest_dir.join("cpp/uia_helper.cpp");
    println!("cargo:rerun-if-changed={}", uia_cpp.display());
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir
            .join("../../../ui/tokens/win32-tokens.json")
            .display()
    );

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let obj_path = out_dir.join("uia_helper.o");
    let lib_path = out_dir.join("libvoxflow_win_uia.a");

    let status = Command::new("x86_64-w64-mingw32-g++-posix")
        .arg("-std=c++17")
        .arg("-O2")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-Werror")
        .arg("-fno-exceptions")
        .arg("-fno-rtti")
        .arg("-DUNICODE")
        .arg("-D_UNICODE")
        .arg("-DWIN32_LEAN_AND_MEAN")
        .arg("-DNOMINMAX")
        .arg("-c")
        .arg(&uia_cpp)
        .arg("-o")
        .arg(&obj_path)
        .status()
        .expect("spawn x86_64-w64-mingw32-g++-posix for uia_helper.cpp");
    if !status.success() {
        panic!("compiling uia_helper.cpp failed with {status}");
    }

    let ar_status = Command::new("x86_64-w64-mingw32-ar")
        .arg("rcs")
        .arg(&lib_path)
        .arg(&obj_path)
        .status()
        .expect("spawn x86_64-w64-mingw32-ar");
    if !ar_status.success() {
        panic!("archiving libvoxflow_win_uia.a failed with {ar_status}");
    }

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=voxflow_win_uia");
    for sys_lib in [
        "user32", "gdi32", "dwmapi", "shell32", "advapi32", "ole32", "oleaut32", "uuid", "kernel32",
    ] {
        println!("cargo:rustc-link-lib=dylib={sys_lib}");
    }
}
