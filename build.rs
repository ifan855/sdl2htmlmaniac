fn main() {
    println!("cargo:rerun-if-env-changed=MPV_LIB_DIR");
    if std::env::var("CARGO_FEATURE_MEDIA_MPV").is_err() {
        return;
    }
    // Probe for libmpv so the build succeeds even on systems without it.
    let found = if let Ok(dir) = std::env::var("MPV_LIB_DIR") {
        let path = std::path::Path::new(&dir);
        path.join("libmpv.so").exists()
            || path.join("libmpv.dylib").exists()
            || path.join("mpv.dll").exists()
            || path.join("libmpv.a").exists()
    } else {
        std::process::Command::new("ldconfig")
            .args(["-p"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains("libmpv.so"))
            .unwrap_or(false)
            || std::path::Path::new("/usr/local/lib/libmpv.dylib").exists()
            || std::path::Path::new("/opt/homebrew/lib/libmpv.dylib").exists()
    };
    if found {
        if let Ok(dir) = std::env::var("MPV_LIB_DIR") {
            println!("cargo:rustc-link-search=native={dir}");
        }
        println!("cargo:rustc-link-lib=mpv");
        println!("cargo:rustc-cfg=has_mpv");
    }
}
