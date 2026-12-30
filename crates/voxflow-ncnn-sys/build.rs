use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn run_cmd(mut cmd: Command, step: &str) {
    let status = cmd
        .status()
        .unwrap_or_else(|e| panic!("failed to spawn {step}: {e}"));
    if !status.success() {
        panic!("{step} exited with status {status}");
    }
}

fn has_ninja() -> bool {
    Command::new("ninja")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn parallel_jobs() -> String {
    std::thread::available_parallelism()
        .map(|n| n.get().to_string())
        .unwrap_or_else(|_| "4".to_owned())
}

fn emit_ncnn_static_archives(lib_dir: &Path) {
    let ordered_archives = [
        "ncnn",
        "SPIRV",
        "MachineIndependent",
        "glslang",
        "OSDependent",
        "GenericCodeGen",
        "glslang-default-resource-limits",
    ];
    for name in ordered_archives {
        let candidate_a = lib_dir.join(format!("lib{name}.a"));
        let candidate_lib = lib_dir.join(format!("{name}.lib"));
        if candidate_a.exists() || candidate_lib.exists() {
            println!("cargo:rustc-link-lib=static={name}");
        }
    }
}

fn build_windows_mingw_ncnn(workspace_root: &Path, out_dir: &Path) -> (PathBuf, PathBuf) {
    let ncnn_src = workspace_root.join("third_party/ncnn-src");
    let build_dir = out_dir.join("ncnn-mingw-build");
    let install_dir = out_dir.join("ncnn-mingw-install");
    let installed_lib = install_dir.join("lib/libncnn.a");

    if !installed_lib.exists() {
        fs::create_dir_all(&build_dir).expect("create ncnn mingw build dir");
        let mut cfg = Command::new("cmake");
        cfg.arg("-S")
            .arg(&ncnn_src)
            .arg("-B")
            .arg(&build_dir)
            .arg("-DCMAKE_SYSTEM_NAME=Windows")
            .arg("-DCMAKE_SYSTEM_PROCESSOR=x86_64")
            .arg("-DCMAKE_C_COMPILER=x86_64-w64-mingw32-gcc-posix")
            .arg("-DCMAKE_CXX_COMPILER=x86_64-w64-mingw32-g++-posix")
            .arg("-DCMAKE_RC_COMPILER=x86_64-w64-mingw32-windres")
            .arg("-DCMAKE_BUILD_TYPE=Release")
            .arg(format!("-DCMAKE_INSTALL_PREFIX={}", install_dir.display()))
            .arg("-DNCNN_VULKAN=ON")
            .arg("-DNCNN_SIMPLEVK=ON")
            .arg("-DNCNN_RUNTIME_CPU=ON")
            .arg("-DNCNN_OPENMP=ON")
            .arg("-DNCNN_THREADS=ON")
            .arg("-DNCNN_SHARED_LIB=OFF")
            .arg("-DNCNN_BUILD_TOOLS=OFF")
            .arg("-DNCNN_BUILD_EXAMPLES=OFF")
            .arg("-DNCNN_BUILD_BENCHMARK=OFF")
            .arg("-DNCNN_BUILD_TESTS=OFF")
            .arg("-DNCNN_PIXEL=OFF")
            .arg("-DNCNN_PIXEL_ROTATE=OFF")
            .arg("-DNCNN_PIXEL_AFFINE=OFF")
            .arg("-DNCNN_PIXEL_DRAWING=OFF");
        if has_ninja() {
            cfg.arg("-G").arg("Ninja");
        }
        run_cmd(cfg, "cmake configure ncnn-src (x86_64-pc-windows-gnu)");

        let mut build = Command::new("cmake");
        build
            .arg("--build")
            .arg(&build_dir)
            .arg("--target")
            .arg("install")
            .arg("-j")
            .arg(parallel_jobs());
        run_cmd(build, "cmake build/install ncnn-src (x86_64-pc-windows-gnu)");
    }

    (install_dir.join("include/ncnn"), install_dir.join("lib"))
}

fn build_local_ncnn_native(workspace_root: &Path, out_dir: &Path) -> (PathBuf, PathBuf) {
    let ncnn_src = workspace_root.join("third_party/ncnn-src");
    let build_dir = out_dir.join("ncnn-native-build");
    let install_dir = out_dir.join("ncnn-native-install");
    let installed_lib = install_dir.join("lib/libncnn.a");

    if !installed_lib.exists() {
        fs::create_dir_all(&build_dir).expect("create ncnn native build dir");
        let mut cfg = Command::new("cmake");
        cfg.arg("-S")
            .arg(&ncnn_src)
            .arg("-B")
            .arg(&build_dir)
            .arg("-DCMAKE_BUILD_TYPE=Release")
            .arg(format!("-DCMAKE_INSTALL_PREFIX={}", install_dir.display()))
            .arg("-DNCNN_VULKAN=ON")
            .arg("-DNCNN_SIMPLEVK=ON")
            .arg("-DNCNN_RUNTIME_CPU=ON")
            .arg("-DNCNN_OPENMP=ON")
            .arg("-DNCNN_THREADS=ON")
            .arg("-DNCNN_SHARED_LIB=OFF")
            .arg("-DNCNN_BUILD_TOOLS=OFF")
            .arg("-DNCNN_BUILD_EXAMPLES=OFF")
            .arg("-DNCNN_BUILD_BENCHMARK=OFF")
            .arg("-DNCNN_BUILD_TESTS=OFF");
        if has_ninja() {
            cfg.arg("-G").arg("Ninja");
        }
        run_cmd(cfg, "cmake configure ncnn-src (native)");

        let mut build = Command::new("cmake");
        build
            .arg("--build")
            .arg(&build_dir)
            .arg("--target")
            .arg("install")
            .arg("-j")
            .arg(parallel_jobs());
        run_cmd(build, "cmake build/install ncnn-src (native)");
    }

    (install_dir.join("include/ncnn"), install_dir.join("lib"))
}

fn macos_osx_arch(target_arch: &str) -> &'static str {
    match target_arch {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        other => panic!("unsupported macOS target_arch: {other}"),
    }
}

fn build_macos_ncnn(workspace_root: &Path, out_dir: &Path, osx_arch: &str) -> (PathBuf, PathBuf) {
    let ncnn_src = workspace_root.join("third_party/ncnn-src");
    let build_dir = out_dir.join(format!("ncnn-macos-{osx_arch}-build"));
    let install_dir = out_dir.join(format!("ncnn-macos-{osx_arch}-install"));
    let installed_lib = install_dir.join("lib/libncnn.a");

    if !installed_lib.exists() {
        fs::create_dir_all(&build_dir).expect("create ncnn macos build dir");
        let mut cfg = Command::new("cmake");
        cfg.arg("-S")
            .arg(&ncnn_src)
            .arg("-B")
            .arg(&build_dir)
            .arg("-DCMAKE_BUILD_TYPE=Release")
            .arg("-DCMAKE_POLICY_VERSION_MINIMUM=3.5")
            .arg(format!("-DCMAKE_OSX_ARCHITECTURES={osx_arch}"))
            .arg(format!("-DCMAKE_SYSTEM_PROCESSOR={osx_arch}"))
            .arg("-DCMAKE_OSX_DEPLOYMENT_TARGET=15.0")
            .arg(format!("-DCMAKE_INSTALL_PREFIX={}", install_dir.display()))
            .arg("-DNCNN_VULKAN=OFF")
            .arg("-DNCNN_OPENMP=ON")
            .arg("-DNCNN_SIMPLEOMP=ON")
            .arg("-DNCNN_THREADS=ON")
            .arg("-DNCNN_RUNTIME_CPU=ON")
            .arg("-DNCNN_SHARED_LIB=OFF")
            .arg("-DNCNN_BUILD_TOOLS=OFF")
            .arg("-DNCNN_BUILD_EXAMPLES=OFF")
            .arg("-DNCNN_BUILD_BENCHMARK=OFF")
            .arg("-DNCNN_BUILD_TESTS=OFF")
            .arg("-DNCNN_PIXEL=OFF")
            .arg("-DNCNN_PIXEL_ROTATE=OFF")
            .arg("-DNCNN_PIXEL_AFFINE=OFF")
            .arg("-DNCNN_PIXEL_DRAWING=OFF");
        if has_ninja() {
            cfg.arg("-G").arg("Ninja");
        }
        run_cmd(cfg, &format!("cmake configure ncnn-src (macos {osx_arch})"));

        let mut build = Command::new("cmake");
        build
            .arg("--build")
            .arg(&build_dir)
            .arg("--target")
            .arg("install")
            .arg("-j")
            .arg(parallel_jobs());
        run_cmd(
            build,
            &format!("cmake build/install ncnn-src (macos {osx_arch})"),
        );
    }

    (install_dir.join("include/ncnn"), install_dir.join("lib"))
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf();

    let bridge_dir = workspace_root.join("cpp/voxflow_ncnn_bridge");
    println!("cargo:rerun-if-changed={}", bridge_dir.join("CMakeLists.txt").display());
    println!(
        "cargo:rerun-if-changed={}",
        bridge_dir.join("include/voxflow_ncnn_bridge.h").display()
    );
    for src in [
        "src/bridge_internal.h",
        "src/qwen_shared.h",
        "src/qwen35_layers.h",
        "src/error_state.cpp",
        "src/fbank_rfft.cpp",
        "src/hw_probe.cpp",
        "src/vad_runner.cpp",
        "src/asr_runner.cpp",
        "src/qwen35_layers.cpp",
        "src/qwen3_asr_runner.cpp",
        "src/slm_runner.cpp",
    ] {
        println!("cargo:rerun-if-changed={}", bridge_dir.join(src).display());
    }

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    if target_os == "ios" {
        return;
    }

    let (ncnn_include_dir, ncnn_lib_dir) = if target_os == "macos" {
        let osx_arch = macos_osx_arch(&target_arch);
        build_macos_ncnn(&workspace_root, &out_dir, osx_arch)
    } else if target_os == "linux" && target_arch == "x86_64" {
        let prebuilt = workspace_root.join("third_party/ncnn-ubuntu-2404");
        if prebuilt.join("lib/libncnn.a").exists() {
            (prebuilt.join("include/ncnn"), prebuilt.join("lib"))
        } else {
            build_local_ncnn_native(&workspace_root, &out_dir)
        }
    } else if target_os == "windows" && target_env == "gnu" {
        build_windows_mingw_ncnn(&workspace_root, &out_dir)
    } else {
        build_local_ncnn_native(&workspace_root, &out_dir)
    };

    let bridge_build_dir = out_dir.join("bridge-build");
    fs::create_dir_all(&bridge_build_dir).expect("create bridge-build dir");

    let mut cfg = Command::new("cmake");
    cfg.arg("-S")
        .arg(&bridge_dir)
        .arg("-B")
        .arg(&bridge_build_dir)
        .arg("-DCMAKE_BUILD_TYPE=Release")
        .arg(format!("-DVOXFLOW_ROOT_DIR={}", workspace_root.display()))
        .arg(format!("-DNCNN_INCLUDE_DIR={}", ncnn_include_dir.display()));

    if let Some(parent_inc) = ncnn_include_dir.parent() {
        cfg.arg(format!("-DNCNN_EXTRA_INCLUDE_DIR={}", parent_inc.display()));
    }

    if target_os == "macos" {
        let osx_arch = macos_osx_arch(&target_arch);
        cfg.arg(format!("-DCMAKE_OSX_ARCHITECTURES={osx_arch}"))
            .arg(format!("-DCMAKE_SYSTEM_PROCESSOR={osx_arch}"))
            .arg("-DCMAKE_OSX_DEPLOYMENT_TARGET=15.0");
    } else if target_os == "windows" && target_env == "gnu" {
        cfg.arg("-DCMAKE_SYSTEM_NAME=Windows")
            .arg("-DCMAKE_SYSTEM_PROCESSOR=x86_64")
            .arg("-DCMAKE_C_COMPILER=x86_64-w64-mingw32-gcc-posix")
            .arg("-DCMAKE_CXX_COMPILER=x86_64-w64-mingw32-g++-posix")
            .arg("-DCMAKE_RC_COMPILER=x86_64-w64-mingw32-windres");
    }

    if has_ninja() {
        cfg.arg("-G").arg("Ninja");
    }
    run_cmd(cfg, "cmake configure voxflow_ncnn_bridge");

    let mut build = Command::new("cmake");
    build
        .arg("--build")
        .arg(&bridge_build_dir)
        .arg("-j")
        .arg(parallel_jobs());
    run_cmd(build, "cmake build voxflow_ncnn_bridge");

    let bridge_lib_dir = bridge_build_dir.join("lib");
    println!("cargo:rustc-link-search=native={}", bridge_lib_dir.display());
    println!("cargo:rustc-link-search=native={}", ncnn_lib_dir.display());

    println!("cargo:rustc-link-lib=static=voxflow_ncnn_bridge");
    emit_ncnn_static_archives(&ncnn_lib_dir);

    if target_os == "macos" {
        println!("cargo:rustc-link-lib=dylib=c++");
    } else if target_os == "linux" {
        println!("cargo:rustc-link-lib=dylib=stdc++");
        println!("cargo:rustc-link-lib=dylib=gomp");
        println!("cargo:rustc-link-lib=dylib=pthread");
        println!("cargo:rustc-link-lib=dylib=dl");
        println!("cargo:rustc-link-lib=dylib=m");
    } else if target_os == "windows" && target_env == "gnu" {
        println!("cargo:rustc-link-lib=stdc++");
        println!("cargo:rustc-link-lib=gomp");
        println!("cargo:rustc-link-lib=pthread");
    }
}
