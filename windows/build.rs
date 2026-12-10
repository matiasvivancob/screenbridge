// Embeds the app icon (resource id 1): Explorer, the installer, the tray and the viewer windows use it.
fn main() {
    version();
    embed_resource::compile("assets/screenbridge.rc", embed_resource::NONE).manifest_optional().unwrap();
}

/// SB_VERSION for update.rs: the release being built by the updater (SB_RELEASE_VERSION), else VERSION + "-dev".
fn version() {
    println!("cargo:rerun-if-env-changed=SB_RELEASE_VERSION");
    println!("cargo:rerun-if-changed=../VERSION");
    let v = std::env::var("SB_RELEASE_VERSION").unwrap_or_else(|_| format!("{}-dev", std::fs::read_to_string("../VERSION").unwrap().trim()));
    println!("cargo:rustc-env=SB_VERSION={v}");
}
