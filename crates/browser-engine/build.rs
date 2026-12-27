fn main() {
    println!("cargo:rustc-check-cfg=cfg(native_media)");
    if std::env::var("DEP_CEF_NATIVE_MEDIA").as_deref() == Ok("true") {
        println!("cargo:rustc-cfg=native_media");
    }
    println!("cargo:rustc-check-cfg=cfg(hdr_paint)");
    if std::env::var("DEP_CEF_HDR").as_deref() == Ok("true") {
        println!("cargo:rustc-cfg=hdr_paint");
    }
    println!("cargo:rustc-check-cfg=cfg(deferred_paint)");
    if std::env::var("DEP_CEF_DEFERRED").as_deref() == Ok("true") {
        println!("cargo:rustc-cfg=deferred_paint");
    }
}
