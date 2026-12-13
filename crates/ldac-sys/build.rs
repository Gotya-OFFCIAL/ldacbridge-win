//! Builds AOSP libldac (Sony, Apache-2.0) from `third_party/libldac`.
//!
//! As in libldac's CMakeLists, only `src/ldaclib.c`, `src/ldacBT.c` and
//! `abr/src/ldacBT_abr.c` are compiled: the other .c files are included by
//! them with static linkage. MSVC needs the small `third_party/msvc` shims
//! for `<unistd.h>` and GCC `__attribute__`.

use std::env;
use std::path::{Path, PathBuf};

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let ldac = manifest.join("../../third_party/libldac");
    let ldac = std::path::absolute(&ldac).unwrap();
    assert!(ldac.join("src/ldaclib.c").exists(), "libldac missing at {}", ldac.display());

    let mut build = cc::Build::new();
    build
        .file(ldac.join("src/ldaclib.c"))
        .file(ldac.join("src/ldacBT.c"))
        .file(ldac.join("abr/src/ldacBT_abr.c"))
        .include(ldac.join("inc"))
        .include(ldac.join("src"))
        .include(ldac.join("abr/inc"))
        .warnings(false);

    if build.get_compiler().is_like_msvc() {
        let compat = manifest.join("../../third_party/msvc");
        let shim = compat.join("ldac_compat.h");
        assert!(shim.exists(), "MSVC compat header missing at {}", shim.display());
        build
            .include(&compat)
            .flag("/W3")
            .flag(format!("/FI{}", shim.display()));
        build.cargo_warnings(false);
        rerun(&compat);
    }
    build.compile("ldac");

    rerun(&ldac.join("src"));
    rerun(&ldac.join("inc"));
    rerun(&ldac.join("abr"));
    println!("cargo:include={}", ldac.join("inc").display());
}

fn rerun(dir: &Path) {
    println!("cargo:rerun-if-changed={}", dir.display());
}
