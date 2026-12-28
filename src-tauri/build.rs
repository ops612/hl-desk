use std::{
    collections::BTreeSet,
    env, fs,
    path::{Path, PathBuf},
};

fn main() {
    // Before tauri_build: it copies the bundle's resources, voice-libs among them.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        stage_voice_libs();
    }
    tauri_build::build()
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
