fn main() {
    // libcef is opened lazily. Export only the versioned renderer callback.
    println!("cargo:rustc-link-arg=-Wl,--export-dynamic-symbol=uflinux_media_v1");
    println!("cargo:rustc-link-arg=-Wl,-u,uflinux_media_v1");
}
