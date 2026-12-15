# Vendored xatlas

- Upstream: https://github.com/jpcy/xatlas
- Commit: f700c7790aaa030e794b52ba7791a05c085faf0c (2022-07-26)
- License: MIT (see `LICENSE`)
- Files: `xatlas.cpp`, `xatlas.h`, `xatlas_c.h`, unmodified.

Built by `crates/mf-uv/build.rs` with the `cc` crate, with `XATLAS_C_API=1` and `NDEBUG`. (Upstream's `XA_MULTITHREADED=0` path does not compile at this commit; the default multithreaded build is used, and a test checks that its output is deterministic.)
The Rust side declares the C API by hand in `src/xatlas.rs` (no bindgen, so no libclang is needed to build).
