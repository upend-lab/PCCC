fn main() {
    println!("cargo:rerun-if-env-changed=PCCV_APP_VERSION");
    let raw = std::env::var("PCCV_APP_VERSION").unwrap_or_default();
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let version = if trimmed.is_empty() {
        env!("CARGO_PKG_VERSION")
    } else {
        trimmed
    };
    println!("cargo:rustc-env=APP_VERSION={version}");
}
