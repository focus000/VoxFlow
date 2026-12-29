use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=csrc/linux_desktop_bridge.h");
    println!("cargo:rerun-if-changed=csrc/wlr_layer_shell_protocol.h");
    println!("cargo:rerun-if-changed=csrc/linux_desktop_bridge.c");
    println!("cargo:rerun-if-changed=csrc/linux_bluez_bean.h");
    println!("cargo:rerun-if-changed=csrc/linux_bluez_bean.c");
    println!("cargo:rerun-if-changed=../../../include/voxflow.h");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "linux" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let repo_include = manifest_dir.join("../../../include");

    let pkgs = [
        "wayland-client",
        "gtk+-3.0",
        "gdk-x11-3.0",
        "pangocairo",
        "cairo",
        "gio-2.0",
        "x11",
        "xfixes",
        "xext",
        "xtst",
    ];

    let mut probed_libs = Vec::with_capacity(pkgs.len() + 1);
    for pkg in pkgs {
        let lib = pkg_config::Config::new()
            .cargo_metadata(false)
            .probe(pkg)
            .unwrap_or_else(|err| panic!("missing required Linux pkg-config dependency {pkg}: {err}"));
        probed_libs.push(lib);
    }

    let has_gio_unix = match pkg_config::Config::new()
        .cargo_metadata(false)
        .probe("gio-unix-2.0")
    {
        Ok(lib) => {
            probed_libs.push(lib);
            true
        }
        Err(_) => false,
    };

    let mut build = cc::Build::new();
    build
        .file("csrc/linux_desktop_bridge.c")
        .file("csrc/linux_bluez_bean.c")
        .include("csrc")
        .include(&repo_include)
        .std("gnu11")
        .flag("-Wall")
        .flag("-Wextra")
        .flag("-Werror")
        .flag("-Wno-deprecated-declarations");

    if has_gio_unix {
        build.define("VF_HAVE_GIO_UNIX", "1");
    }

    for lib in &probed_libs {
        for inc in &lib.include_paths {
            build.include(inc);
        }
    }

    build.compile("voxflow_linux_desktop_bridge");

    for lib in &probed_libs {
        for path in &lib.link_paths {
            println!("cargo:rustc-link-search=native={}", path.display());
        }
        for name in &lib.libs {
            println!("cargo:rustc-link-lib={name}");
        }
    }
}
