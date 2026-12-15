//! Builds the vendored xatlas (MIT) with its C API. No bindgen: the API is declared by hand in src/xatlas.rs.

fn main() {
    println!("cargo:rerun-if-changed=vendor/xatlas/xatlas.cpp");
    println!("cargo:rerun-if-changed=vendor/xatlas/xatlas.h");
    println!("cargo:rerun-if-changed=vendor/xatlas/xatlas_c.h");
    let mut b = cc::Build::new();
    b.cpp(true)
        .file("vendor/xatlas/xatlas.cpp")
        .include("vendor/xatlas")
        .define("XATLAS_C_API", "1")
        // Asserts compiled out. (Upstream's XA_MULTITHREADED=0 path does not compile;
        // the default multithreaded build is used and tested for deterministic output.)
        .define("NDEBUG", None)
        .opt_level(2)
        .warnings(false);
    if b.get_compiler().is_like_msvc() {
        b.flag("/std:c++14").flag("/EHsc");
    } else {
        b.flag("-std=c++11");
    }
    b.compile("xatlas");
}
