use std::{env, path::PathBuf};
fn main() {
    println!("cargo:rerun-if-env-changed=CEF_ROOT");
    let root = PathBuf::from(
        env::var_os("CEF_ROOT").expect("Set CEF_ROOT to the built CEF SDK containing include/capi"),
    );
    println!("cargo:rerun-if-changed={}", root.join("include").display());
    println!(
        "cargo:native_media={}",
        root.join("include/uflinux_media_v1.h").is_file()
    );
    let header =
        std::fs::read_to_string(root.join("include/capi/cef_render_handler_capi.h")).unwrap();
    // Require the complete UFLinux OSR contract before sharing any buffers.
    let deferred = [
        "on_accelerated_paint2",
        "use_software_paint",
        "on_frame_demand",
    ]
    .iter()
    .all(|name| header.contains(name));
    let version = if deferred { 999999 } else { 16000 };
    println!("cargo:deferred={deferred}");
    let hdr = deferred
        && std::fs::read_to_string(root.join("include/internal/cef_types_color.h"))
            .is_ok_and(|s| s.contains("CEF_COLOR_TYPE_RGBA_F16"));
    println!("cargo:hdr={hdr}");
    std::fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("version.rs"),
        format!("pub const API:i32={version}; pub const HASH:&[u8]=CEF_API_HASH_{version};"),
    )
    .unwrap();
    bindgen::Builder::default()
        .header_contents(
            "browser.h",
            r#"
#include "include/cef_api_hash.h"
#include "include/cef_version_info.h"
#include "include/capi/cef_app_capi.h"
#include "include/capi/cef_client_capi.h"
#include "include/capi/cef_browser_capi.h"
#include "include/capi/cef_request_context_capi.h"
"#,
        )
        .clang_arg(format!("-I{}", root.display()))
        .clang_arg(format!("-I{}", root.join("..").display()))
        .clang_arg(format!("-DCEF_API_VERSION={version}"))
        .allowlist_type("cef_.*")
        .allowlist_var("CEF_.*")
        .allowlist_function("cef_(api_hash|v8_context_get_current_context|v8_value_create_function|process_message_create|browser_host_create_browser|dictionary_value_create|do_message_loop_work|execute_process|initialize|request_context_create_context|shutdown|string_list_(alloc|append|free|size|value)|string_userfree_utf16_free|string_utf16_clear)")
        .dynamic_library_name("Cef")
        .dynamic_link_require_all(true)
        .prepend_enum_name(false)
        .generate_comments(false)
        .layout_tests(false)
        .derive_default(true)
        .generate()
        .expect("CEF 160 C bindings")
        .write_to_file(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("cef.rs"))
        .unwrap();
}
