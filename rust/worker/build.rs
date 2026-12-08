fn main() {
    println!("cargo:rerun-if-env-changed=SHERPA_SRC");
    println!("cargo:rerun-if-env-changed=SHERPA_LIB_DIR");
    let sherpa = std::env::var("SHERPA_SRC").unwrap_or_else(|_| "/tmp/opencode/sherpa-src".into());
    let libdir = std::env::var("SHERPA_LIB_DIR")
        .unwrap_or_else(|_| format!("{sherpa}/build/lib"));
    cc::Build::new()
        .file("src/pf_shim.c")
        .include(&sherpa)
        .warnings(false)
        .compile("pfshim");
    println!("cargo:rustc-link-search=native={libdir}");
    println!("cargo:rustc-link-lib=dylib=sherpa-onnx-c-api");
    println!("cargo:rustc-link-arg=-Wl,-rpath,{libdir}");
}
