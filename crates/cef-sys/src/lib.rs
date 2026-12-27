#![allow(
    non_upper_case_globals,
    non_camel_case_types,
    non_snake_case,
    unsafe_op_in_unsafe_fn,
    clippy::all
)]
include!(concat!(env!("OUT_DIR"), "/cef.rs"));
include!(concat!(env!("OUT_DIR"), "/version.rs"));

// Resolve only the entry points used by the engine. Keep the handle alive
// until process exit, including through deferred GTK texture destruction.
static LIBRARY: std::sync::OnceLock<Cef> = std::sync::OnceLock::new();

pub fn load() -> Result<(), libloading::Error> {
    if LIBRARY.get().is_none() {
        let dir = std::env::var_os("UFLINUX_CEF_RESOURCES")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| "/usr/lib/uflinux-webbrowser".into());
        let library = unsafe { Cef::new(dir.join("libcef.so"))? };
        let _ = LIBRARY.set(library);
    }
    Ok(())
}

pub fn cef() -> &'static Cef {
    LIBRARY
        .get()
        .expect("CEF must be loaded before invoking its API")
}
