//! Policy uses VA-API and V4L2 capabilities. Vulkan Video is diagnostic only.
mod policy;
pub use policy::{Document, Tab};
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
use std::collections::BTreeMap;
use std::process::Command;

#[derive(Default, Serialize, Deserialize, Clone, Debug)]
pub struct Policy {
    pub mode: u32,
    pub sites: BTreeMap<String, u32>,
    pub allow: Vec<String>,
    pub limits: BTreeMap<String, Vec<Value>>,
    pub v4l2: bool,
}

pub fn helper() -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("uflinux-codec-probe")))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| "/usr/lib/uflinux-webbrowser/uflinux-codec-probe".into())
}

pub fn vulkan_video() -> Value {
    Command::new(helper())
        .arg("--vulkan-video")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_slice(&o.stdout).ok())
        .unwrap_or(Value::Null)
}

pub fn cache_key(report: &Value) -> Option<&str> {
    report["devices"].as_array()?;
    report["fingerprint"]
        .as_str()
        .filter(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Native messaging framing used by the shared hardware helper.
pub fn request(cached: &Value) -> Vec<u8> {
    let msg =
        cache_key(cached).map_or_else(|| "\"probe\"".to_owned(), |id| format!("\"cache:{id}\""));
    let mut bytes = (msg.len() as u32).to_le_bytes().to_vec();
    bytes.extend(msg.as_bytes());
    bytes
}

pub fn response(bytes: &[u8], cached: Value) -> Option<Value> {
    let len = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
    if len != bytes.len() - 4 {
        return None;
    }
    let report: Value = serde_json::from_slice(&bytes[4..]).ok()?;
    if report["unchanged"] == true {
        cache_key(&cached)?;
        return Some(cached);
    }
    report["devices"].as_array()?;
    Some(report)
}

pub fn chromium_features(v4l2: bool) -> &'static str {
    // Chromium 160 disables AcceleratedVideoDecoder by default on V4L2-only
    // builds. PreferV4L2VideoAcceleration alone only selects the backend.
    if v4l2 {
        "AcceleratedVideoDecoder,AcceleratedVideoDecodeLinuxGL,PreferV4L2VideoAcceleration"
    } else {
        "AcceleratedVideoDecodeLinuxGL"
    }
}

impl Policy {
    pub fn from_devices(report: &Value) -> Self {
        let mut policy = Self::default();
        let devices = report["devices"].as_array().into_iter().flatten();
        let chosen = devices
            .filter(|d| {
                d["kind"] == "v4l2-mem2m"
                    || (cfg!(any(target_arch = "aarch64", target_arch = "x86_64"))
                        && d["kind"] == "vaapi")
            })
            .filter(|d| d["codecs"].as_object().is_some_and(|c| !c.is_empty()))
            .max_by_key(|d| {
                (
                    d["kind"] == "vaapi",
                    d["codecs"].as_object().map_or(0, |c| c.len()),
                )
            });
        if let Some(device) = chosen {
            policy.v4l2 = device["kind"] == "v4l2-mem2m";
            policy.allow = device["codecs"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect();
            for p in device["profiles"].as_array().into_iter().flatten() {
                if let Some(f) = p["family"].as_str() {
                    policy
                        .limits
                        .entry(f.to_owned())
                        .or_default()
                        .push(p.clone());
                }
            }
        } else {
            policy.allow = vec!["h264".into(), "vp9.0".into(), "vp9.2".into()];
        }
        for f in ["vp8", "theora"] {
            if !policy.allow.iter().any(|a| a == f) {
                policy.allow.push(f.into());
            }
        }
        policy
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fingerprint_cache_requires_framed_confirmation() {
        let cached = json!({"fingerprint":"0123456789abcdef","devices":[]});
        let message = request(&cached);
        assert_eq!(&message[4..], br#""cache:0123456789abcdef""#);
        let mut reply = br#"{"unchanged":true}"#.to_vec();
        let mut framed = (reply.len() as u32).to_le_bytes().to_vec();
        framed.append(&mut reply);
        assert_eq!(response(&framed, cached.clone()), Some(cached.clone()));
        assert!(response(&framed, Value::Null).is_none());
        framed.pop();
        assert!(response(&framed, cached).is_none());
        assert!(response(&[0, 0], Value::Null).is_none());
    }
    #[test]
    fn enable_linux_decoder_on_v4l2_only_builds() {
        let flags: Vec<_> = chromium_features(true).split(',').collect();
        assert!(flags.contains(&"AcceleratedVideoDecoder"));
        assert!(flags.contains(&"PreferV4L2VideoAcceleration"));
        assert!(!chromium_features(false).contains("PreferV4L2VideoAcceleration"));
    }

    #[test]
    fn active_backend_only() {
        let mut p = Policy::from_devices(&json!({"devices":[
            {"kind":"vaapi","codecs":{}},{"kind":"v4l2-mem2m","codecs":{"h264":["v4l2"]},"profiles":[{"family":"h264"}]}
        ]}));
        assert!(p.v4l2 && p.allow.contains(&"h264".to_string()));
        assert!(!p.allow.contains(&"av01".to_string()));
        p.sites.insert("https://example.org".into(), 2);
        assert!(!p.filtered("https://example.org"));
        assert!(p.filtered("https://other.test"));
        assert!(!p.filtered("file:///tmp/x"));
    }
}
