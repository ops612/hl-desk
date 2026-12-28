use std::{
    collections::BTreeSet,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    // Before tauri_build: it copies the bundle's resources, voice-libs among them.
    match env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("windows") => stage_voice_libs(),
        Ok("macos") => link_macos(),
        _ => {}
    }
    tauri_build::build()
}

/// macOS, both as Handy does (github.com/cjpais/Handy, MIT):
/// - cpal links two CoreAudio functions that only macOS 14.2 and later have; a weak link lets the
///   app start on older ones.
/// - The voice engine asks for newer Metal features with `@available`. Built for an older macOS than
///   the SDK's, that calls clang's own runtime, which rustc does not link.
fn link_macos() {
    println!("cargo:rustc-link-arg=-Wl,-weak_framework,CoreAudio");
    let output = Command::new("clang").arg("--print-resource-dir").output().expect("run clang");
    let dir = PathBuf::from(String::from_utf8(output.stdout).expect("clang's folder").trim()).join("lib/darwin");
    assert!(dir.join("libclang_rt.osx.a").exists(), "libclang_rt.osx.a is not in {}", dir.display());
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=static=clang_rt.osx");
}

/// Windows: puts the voice engine's DLLs (transcribe, ggml and one ggml-cpu-* per processor
/// generation) into voice-libs/, which tauri.windows.conf.json installs next to the app. The app
/// links to transcribe.dll, so without them it would not start. HL_VC_REDIST (set in CI) adds the
/// Visual C++ runtime they need, for PCs that lack a recent one.
fn stage_voice_libs() {
    let dest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("voice-libs");
    let _ = fs::remove_dir_all(&dest);
    fs::create_dir_all(&dest).expect("create voice-libs");
    let mut from = BTreeSet::new();
    for key in ["DEP_TRANSCRIBE_CPP_RUNTIME_DIR", "DEP_TRANSCRIBE_CPP_MODULE_DIR"] {
        println!("cargo:rerun-if-env-changed={key}");
        from.extend(env::var_os(key).map(PathBuf::from));
    }
    let engine = from.iter().map(|dir| copy_dlls(dir, &dest, |_| true)).sum::<usize>();
    assert!(engine > 3, "the voice engine's DLLs were not found in {from:?}");

    // The version for processors with AVX and F16C but no AVX2, which the crate leaves out on
    // Windows (scripts/ivybridge.py, run in CI). Without it they get the much slower sandybridge.
    println!("cargo:rerun-if-env-changed=HL_VOICE_EXTRA");
    if let Some(dir) = env::var_os("HL_VOICE_EXTRA") {
        assert_eq!(copy_dlls(Path::new(&dir), &dest, |name| name.starts_with("ggml-cpu-")), 1, "HL_VOICE_EXTRA");
    }

    println!("cargo:rerun-if-env-changed=HL_VC_REDIST");
    if let Some(dir) = env::var_os("HL_VC_REDIST") {
        let runtime = |name: &str| name.starts_with("msvcp140") || name.starts_with("vcruntime140") || name.starts_with("vcomp140");
        let copied: usize = env::split_paths(&dir).map(|d| copy_dlls(&d, &dest, runtime)).sum();
        assert!(copied > 1 && dest.join("vcruntime140.dll").exists(), "no Visual C++ runtime in HL_VC_REDIST");
    }
}

fn copy_dlls(dir: &Path, dest: &Path, wanted: impl Fn(&str) -> bool) -> usize {
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut copied = 0;
    for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display())).flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if name.ends_with(".dll") && wanted(&name) {
            fs::copy(entry.path(), dest.join(&name)).unwrap_or_else(|e| panic!("copy {name}: {e}"));
            copied += 1;
        }
    }
    copied
}
