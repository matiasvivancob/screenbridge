fn main() {
    // SB_VERSION for update.rs: the release being built by the updater, else VERSION + "-dev".
    println!("cargo:rerun-if-env-changed=SB_RELEASE_VERSION");
    println!("cargo:rerun-if-changed=../VERSION");
    let v = std::env::var("SB_RELEASE_VERSION").unwrap_or_else(|_| format!("{}-dev", std::fs::read_to_string("../VERSION").unwrap().trim()));
    println!("cargo:rustc-env=SB_VERSION={v}");
    println!("cargo:rerun-if-changed=src/decode.c");
    cc::Build::new().file("src/decode.c").include("/usr/include/ffmpeg") /* Fedora */.compile("decode");
    println!("cargo:rustc-link-lib=avcodec");
    println!("cargo:rustc-link-lib=avutil");
    // Ship the build's SDL next to the app: Bazzite's 3.4.0 divides by zero when a 0.75-scale monitor goes to 1.
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let sdl = "/usr/lib64/libSDL3.so.0";
    println!("cargo:rerun-if-changed={sdl}");
    std::fs::copy(sdl, out.ancestors().find(|p| p.ends_with("build")).unwrap().with_file_name("libSDL3.so.0")).unwrap();
    println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN");
}
