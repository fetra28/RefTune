//! Di Windows, menautkan libmpv dari `.libmpv/` dan menaruh DLL di sebelah binary.
//! Di Linux dan macOS, libmpv berasal dari paket sistem.
use std::{env, fs, path::PathBuf};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../.libmpv");
    let dll = dir.join("libmpv-2.dll");
    println!("cargo:rerun-if-changed={}", dll.display());
    println!("cargo:rustc-link-search=native={}", dir.display());
    // OUT_DIR ada di dalam target/<profil>/build/; binary uji berada di target/<profil>/deps.
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let build = out.ancestors().find(|p| p.ends_with("build")).unwrap();
    for dest in [build.with_file_name("libmpv-2.dll"), build.with_file_name("deps").join("libmpv-2.dll")] {
        // DLL yang sedang dipakai proses lain tidak dapat ditimpa; cukup bila ukurannya sudah sama.
        let size = |p| fs::metadata(p).map(|m| m.len()).ok();
        if size(&dll).is_none() || size(&dll) != size(&dest) {
            // Di build bersih folder `deps` belum tentu ada.
            fs::create_dir_all(dest.parent().unwrap()).unwrap();
            fs::copy(&dll, &dest).expect("libmpv tidak ditemukan; jalankan scripts/siapkan-libmpv.sh dari Git Bash");
        }
    }
}
