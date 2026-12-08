use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    tauri_build::build();
    // dyld resolves @rpath/libonnxruntime*.dylib against this package's
    // OUT_DIR. sherpa-rs-sys drops the real files in target/<profile> and
    // target/<profile>/deps, which are not on that rpath, so `cargo test`
    // aborts at load time unless we copy them next to the rpath.
    stage_sherpa_dylibs();
}

fn stage_sherpa_dylibs() {
    let Ok(out_dir) = std::env::var("OUT_DIR") else {
        return;
    };
    let out_dir = PathBuf::from(out_dir);
    let Some(profile_dir) = profile_dir(&out_dir) else {
        return;
    };
    for src_dir in [profile_dir.to_path_buf(), profile_dir.join("deps")] {
        let Ok(entries) = fs::read_dir(&src_dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let src = entry.path();
            if src.extension().and_then(|ext| ext.to_str()) != Some("dylib") {
                continue;
            }
            let Some(name) = src.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            // Only the sherpa/onnxruntime libs are loaded via @rpath. Copying
            // every dylib in target/ is hundreds of megabytes per OUT_DIR.
            if !name.starts_with("libonnxruntime") && !name.starts_with("libsherpa-onnx") {
                continue;
            }
            let dst = out_dir.join(name);
            if dst.exists() {
                continue;
            }
            let _ = fs::copy(&src, &dst);
        }
    }
}

/// `OUT_DIR` is `target/<profile>/build/<pkg>/<hash>/out` (or the flat
/// `<pkg>-<hash>` form). The profile directory is the parent of `build`.
fn profile_dir(out_dir: &Path) -> Option<&Path> {
    out_dir
        .ancestors()
        .find(|path| path.file_name() == Some("build".as_ref()))?
        .parent()
}
