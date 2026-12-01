//! Builds the vendored stable-diffusion.cpp (`vendor/stable-diffusion.cpp`, see `vendor/REVISION`
//! and `vendor/PATCHES.md`) with CMake through `native/` into one shared library per graphics
//! backend, and copies each into `sd/` beside the executable (`target/<profile>/sd/`), which the
//! package ships (`[backend] assets`). Nothing is downloaded and no installed library is consulted.
//!
//! - macOS: Metal (`libccsd-metal.dylib`).
//! - Linux: CUDA when `nvcc` is on PATH (`libccsd-cuda.so`, with the CUDA runtime and cuBLAS
//!   libraries beside it, so only NVIDIA's driver is needed on the machine) and Vulkan when `glslc`
//!   is (`libccsd-vulkan.so`). A library whose driver a machine lacks does not load there; the
//!   backend tries CUDA, then Vulkan.
//!
//! `CCSD_BACKENDS` (comma-separated: metal, cuda, vulkan) overrides the choice.
//!
//! The Rust code does not link the engine: it opens the library at run time (`src/engine/sdcpp.rs`).
//!
//! ONNX Runtime (the cut-outs' runtime, `ort` with `load-dynamic`) is shipped the same way: its
//! shared library is copied into `ort/` beside the executable (`target/<profile>/ort/`), which the
//! package ships, and `src/cutout.rs` opens it at run time. It is taken from
//! `vendor/onnxruntime/<target triple>/lib/` (Microsoft's release archive for that platform,
//! unpacked there by whoever builds: version 1.22 or newer), or from the folder `CC_ORT_LIB_DIR`
//! names. `ort` itself downloads nothing (no `download-binaries`). Without the library the
//! plugin builds, says so here as a warning, and a cut-out answers that its runtime is missing.

use std::path::{Path, PathBuf};

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into()));
    println!("cargo:rerun-if-changed=native");
    println!("cargo:rerun-if-changed=vendor/REVISION");
    println!("cargo:rerun-if-changed=vendor/PATCHES.md");
    println!("cargo:rerun-if-env-changed=CCSD_BACKENDS");
    println!("cargo:rerun-if-env-changed=SDKROOT");
    println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
    println!("cargo:rerun-if-env-changed=CC_ORT_LIB_DIR");
    println!("cargo:rerun-if-changed=vendor/onnxruntime");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "macos" && std::env::var_os("MACOSX_DEPLOYMENT_TARGET").is_none() {
        // The objects must load on every supported macOS, not only the newest SDK's.
        // SAFETY: build scripts are single-threaded; nothing else reads the environment yet.
        unsafe { std::env::set_var("MACOSX_DEPLOYMENT_TARGET", "14.0") };
    }

    let backends: Vec<String> = match std::env::var("CCSD_BACKENDS") {
        Ok(list) => list.split(',').map(|name| name.trim().to_owned()).filter(|name| !name.is_empty() && name != "none").collect(),
        Err(_) if target_os == "macos" => vec!["metal".to_owned()],
        Err(_) => {
            let mut found = Vec::new();
            if which("nvcc") {
                found.push("cuda".to_owned());
            }
            if which("glslc") {
                found.push("vulkan".to_owned());
            }
            if found.is_empty() {
                panic!("no graphics backend can be built here: the CUDA compiler (nvcc) and the Vulkan shader compiler (glslc) are both missing; install one, or set CCSD_BACKENDS=none to build without pictures");
            }
            found
        }
    };

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    // target/<profile>/build/<package>-<hash>/out -> target/<profile>
    let profile_dir = out_dir.ancestors().nth(3).map(Path::to_path_buf).expect("the target directory above OUT_DIR");
    let shipped = profile_dir.join("sd");
    let _ = std::fs::remove_dir_all(&shipped);
    std::fs::create_dir_all(&shipped).expect("create target/<profile>/sd");

    ship_onnxruntime(&manifest, &profile_dir, &target_os);

    for backend in &backends {
        let library = build_backend(&manifest, &out_dir, backend);
        let extension = if target_os == "macos" { "dylib" } else { "so" };
        let target = shipped.join(format!("libccsd-{backend}.{extension}"));
        std::fs::copy(&library, &target).unwrap_or_else(|error| panic!("copy {} to {}: {error}", library.display(), target.display()));
        if backend == "cuda" {
            copy_cuda_runtime(&shipped);
        }
    }
}

/// ONNX Runtime's shared library (and its versioned names) into `<profile>/ort/`, from
/// `CC_ORT_LIB_DIR` or `vendor/onnxruntime/<target>/lib/`. Missing: a warning, an empty folder.
fn ship_onnxruntime(manifest: &Path, profile_dir: &Path, target_os: &str) {
    let shipped = profile_dir.join("ort");
    let _ = std::fs::remove_dir_all(&shipped);
    std::fs::create_dir_all(&shipped).expect("create target/<profile>/ort");
    let target = std::env::var("TARGET").unwrap_or_default();
    let dir = std::env::var_os("CC_ORT_LIB_DIR").map(PathBuf::from).unwrap_or_else(|| manifest.join("vendor").join("onnxruntime").join(&target).join("lib"));
    let (prefix, extension) = if target_os == "macos" { ("libonnxruntime", ".dylib") } else { ("libonnxruntime", ".so") };
    let mut copied = 0;
    for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // libonnxruntime.dylib, libonnxruntime.1.22.0.dylib; libonnxruntime.so, libonnxruntime.so.1, libonnxruntime.so.1.22.0
        let fits = name.starts_with(prefix) && (name.ends_with(extension) || name.contains(&format!("{extension}.")));
        if !fits || name.contains("providers") {
            continue;
        }
        // A link is copied as the file it names, under its own name.
        let from = std::fs::canonicalize(entry.path()).unwrap_or_else(|_| entry.path());
        std::fs::copy(&from, shipped.join(&name)).unwrap_or_else(|error| panic!("copy {} into {}: {error}", from.display(), shipped.display()));
        copied += 1;
    }
    if copied == 0 {
        println!(
            "cargo:warning=ONNX Runtime is not in {}: cut-outs will say their runtime is missing. Unpack Microsoft's onnxruntime release (1.22 or newer) for {target} there, or set CC_ORT_LIB_DIR.",
            dir.display()
        );
    }
}

/// Configure and build `native/` for one backend; the path of the shared library it made.
fn build_backend(manifest: &Path, out_dir: &Path, backend: &str) -> PathBuf {
    let mut config = cmake::Config::new(manifest.join("native"));
    config.out_dir(out_dir.join(format!("ccsd-{backend}"))).profile("Release").build_target("ccsd").define("CCSD_BACKEND", backend);
    if which("ninja") {
        config.generator("Ninja");
    }
    // Source paths baked into the library (`__FILE__` in asserts) are written relative to this
    // folder, so no path of the building computer ships.
    let remap = format!("-ffile-prefix-map={}=.", manifest.display());
    config.cflag(&remap).cxxflag(&remap).define("CMAKE_OBJC_FLAGS", &remap).define("CMAKE_OBJCXX_FLAGS", &remap);
    if let Ok(sdk) = std::env::var("SDKROOT") {
        config.define("CMAKE_OSX_SYSROOT", sdk);
    }
    if let Ok(target) = std::env::var("MACOSX_DEPLOYMENT_TARGET") {
        config.define("CMAKE_OSX_DEPLOYMENT_TARGET", target);
    }
    let out = config.build();
    let build = out.join("build");
    find_library(&build).unwrap_or_else(|| panic!("the {backend} build produced no libccsd under {}", build.display()))
}

/// `libccsd.dylib` or `libccsd.so` somewhere under `dir`.
fn find_library(dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut folders = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != "CMakeFiles" {
                folders.push(path);
            }
        } else if name == "libccsd.dylib" || name == "libccsd.so" {
            return Some(path);
        }
    }
    folders.iter().find_map(|folder| find_library(folder))
}

/// The CUDA runtime and cuBLAS libraries under the names the engine loads them by
/// (`lib….so.<major>`), beside it (its RPATH is `$ORIGIN`).
fn copy_cuda_runtime(shipped: &Path) {
    let Some(nvcc) = locate("nvcc") else { return };
    let nvcc = std::fs::canonicalize(&nvcc).unwrap_or(nvcc);
    let Some(lib64) = nvcc.parent().and_then(Path::parent).map(|root| root.join("lib64")) else { return };
    let version = std::process::Command::new(&nvcc).arg("--version").output().map(|out| String::from_utf8_lossy(&out.stdout).into_owned()).unwrap_or_default();
    let Some(major) = version.split("release ").nth(1).and_then(|rest| rest.split('.').next()).map(str::to_owned) else { return };
    for name in ["libcudart", "libcublas", "libcublasLt"] {
        let file = format!("{name}.so.{major}");
        let from = lib64.join(&file);
        let from = std::fs::canonicalize(&from).unwrap_or(from);
        if let Err(error) = std::fs::copy(&from, shipped.join(&file)) {
            panic!("copy {} beside the CUDA engine: {error}", from.display());
        }
    }
}

fn locate(program: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|dir| dir.join(program)).find(|path| path.is_file()))
}

fn which(program: &str) -> bool {
    locate(program).is_some()
}
