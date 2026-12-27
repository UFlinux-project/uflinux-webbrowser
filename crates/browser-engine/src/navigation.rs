use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    Background,
    Foreground,
    Window,
    Private,
    Save,
}
impl Target {
    pub fn from_cef(value: u32) -> Option<Self> {
        Some(match value {
            CEF_WOD_NEW_BACKGROUND_TAB => Self::Background,
            CEF_WOD_NEW_FOREGROUND_TAB | CEF_WOD_NEW_POPUP => Self::Foreground,
            CEF_WOD_NEW_WINDOW => Self::Window,
            CEF_WOD_OFF_THE_RECORD => Self::Private,
            CEF_WOD_SAVE_TO_DISK => Self::Save,
            _ => return None,
        })
    }
}
pub struct Context {
    pub x: i32,
    pub y: i32,
    pub link: String,
    pub selection: String,
    pub image: String,
    pub editable: bool,
    pub flags: u32,
}
pub use cef_sys::{
    CM_EDITFLAG_CAN_COPY, CM_EDITFLAG_CAN_CUT, CM_EDITFLAG_CAN_PASTE, CM_EDITFLAG_CAN_REDO,
    CM_EDITFLAG_CAN_SELECT_ALL, CM_EDITFLAG_CAN_UNDO,
};

pub struct SaveRequest {
    pub id: u32,
    pub suggested: String,
    pub source: String,
    pub site: String,
    pub get: bool,
    pub(crate) callback: Ref<cef_before_download_callback_t>,
}
impl SaveRequest {
    pub fn save(self, path: &Path) {
        unsafe {
            call!(
                self.callback.0,
                cont,
                &Wide::new(&path.to_string_lossy()).raw(),
                0
            )
        }
    }
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum DownloadState {
    Running,
    Paused,
    Complete,
    Cancelled,
    Interrupted(i32),
}
impl DownloadState {
    pub fn active(self) -> bool {
        matches!(self, Self::Running | Self::Paused)
    }
}
pub struct Transfer {
    pub id: u32,
    pub path: String,
    pub name: String,
    pub mime: String,
    pub received: i64,
    pub total: i64,
    pub speed: i64,
    pub state: DownloadState,
    pub(crate) callback: Option<Ref<cef_download_item_callback_t>>,
}
impl Transfer {
    pub fn cancel(&self) {
        if let Some(cb) = &self.callback {
            unsafe { call!(cb.0, cancel) }
        }
    }
    pub fn pause_resume(&self) {
        let Some(cb) = &self.callback else { return };
        unsafe {
            match self.state {
                DownloadState::Paused => call!(cb.0, resume),
                DownloadState::Running => call!(cb.0, pause),
                _ => {}
            }
        }
    }
}

#[derive(Default, Clone)]
pub struct Connection {
    pub url: String,
    pub secure: bool,
    pub mixed: bool,
    pub error: bool,
    pub protocol: &'static str,
    pub certificate: Option<Certificate>,
}
#[derive(Clone)]
pub struct Certificate {
    pub subject: String,
    pub issuer: String,
    pub serial: String,
    pub start: i64,
    pub end: i64,
    pub fingerprint: String,
    pub chain: Vec<String>,
}
pub(super) unsafe fn binary(raw: *mut cef_binary_value_t) -> Vec<u8> {
    let b = Ref(raw);
    if b.0.is_null() {
        return Vec::new();
    }
    let n = call!(raw, get_size);
    if n > 32 * 1024 * 1024 {
        return Vec::new();
    }
    let mut bytes = vec![0u8; n];
    let len = call!(raw, get_data, bytes.as_mut_ptr().cast(), n, 0);
    bytes.truncate(len);
    bytes
}
fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}
fn sha256(bytes: &[u8]) -> String {
    let mut hash = glib::Checksum::new(glib::ChecksumType::Sha256).unwrap();
    hash.update(bytes);
    hex(&hash.digest())
}
pub(super) unsafe fn certificate(raw: *mut cef_x509_certificate_t) -> Option<Certificate> {
    let c = Ref(raw);
    if c.0.is_null() {
        return None;
    }
    let principal = |p: *mut cef_x509_cert_principal_t| {
        let p = Ref(p);
        if p.0.is_null() {
            String::new()
        } else {
            take(call!(p.0, get_display_name))
        }
    };
    let mut n = call!(raw, get_issuer_chain_size);
    let mut chain = Vec::new();
    if n > 0 && n <= 64 {
        let mut values = vec![null_mut(); n];
        call!(
            raw,
            get_derencoded_issuer_chain,
            &mut n,
            values.as_mut_ptr()
        );
        chain = values
            .into_iter()
            .take(n)
            .map(|p| sha256(&binary(p)))
            .collect();
    }
    Some(Certificate {
        subject: principal(call!(raw, get_subject)),
        issuer: principal(call!(raw, get_issuer)),
        serial: hex(&binary(call!(raw, get_serial_number))),
        start: call!(raw, get_valid_start).val / 1_000_000 - 11644473600,
        end: call!(raw, get_valid_expiry).val / 1_000_000 - 11644473600,
        fingerprint: sha256(&binary(call!(raw, get_derencoded))),
        chain,
    })
}
impl View {
    pub fn id(&self) -> u64 {
        self.0.id
    }
    pub fn connection(&self, details: bool) -> Connection {
        let mut result = Connection::default();
        self.0.host(|h| unsafe {
            let entry = Ref(call!(h, get_visible_navigation_entry));
            if entry.0.is_null() || call!(entry.0, is_valid) == 0 {
                return;
            }
            result.url = take(call!(entry.0, get_url));
            let s = Ref(call!(entry.0, get_sslstatus));
            if s.0.is_null() || !result.url.starts_with("https://") {
                return;
            }
            result.protocol = match call!(s.0, get_sslversion) {
                SSL_CONNECTION_VERSION_TLS1 => "TLS 1.0",
                SSL_CONNECTION_VERSION_TLS1_1 => "TLS 1.1",
                SSL_CONNECTION_VERSION_TLS1_2 => "TLS 1.2",
                SSL_CONNECTION_VERSION_TLS1_3 => "TLS 1.3",
                SSL_CONNECTION_VERSION_QUIC => "QUIC",
                _ => "",
            };
            result.mixed = call!(s.0, get_content_status) != SSL_CONTENT_NORMAL_CONTENT;
            result.error = call!(s.0, get_cert_status)
                & !(CERT_STATUS_IS_EV | CERT_STATUS_REV_CHECKING_ENABLED)
                != 0;
            let cert = call!(s.0, get_x509_certificate);
            result.secure = !cert.is_null()
                && call!(s.0, is_secure_connection) != 0
                && !result.mixed
                && !result.error;
            if details {
                result.certificate = certificate(cert)
            } else {
                drop(Ref(cert))
            }
        });
        result
    }
    pub fn download(&self, url: &str) {
        self.0
            .download_methods
            .borrow_mut()
            .insert(url.into(), true);
        self.0
            .host(|h| unsafe { call!(h, start_download, &Wide::new(url).raw()) })
    }
    pub fn edit(&self, command: u32) {
        self.browser(|b| unsafe {
            let f = Ref(call!(b, get_focused_frame));
            if f.0.is_null() {
                return;
            }
            match command {
                CM_EDITFLAG_CAN_UNDO => call!(f.0, undo),
                CM_EDITFLAG_CAN_REDO => call!(f.0, redo),
                CM_EDITFLAG_CAN_COPY => call!(f.0, copy),
                CM_EDITFLAG_CAN_CUT => call!(f.0, cut),
                CM_EDITFLAG_CAN_PASTE => call!(f.0, paste),
                CM_EDITFLAG_CAN_SELECT_ALL => call!(f.0, select_all),
                _ => {}
            }
        })
    }
    pub fn exit_fullscreen(&self) {
        self.0.host(|h| unsafe {
            if call!(h, is_fullscreen) != 0 {
                call!(h, exit_fullscreen, 0)
            }
        })
    }
    pub fn copy_image(&self, url: &str) {
        self.image(url, false)
    }
    pub(super) fn image(&self, url: &str, icon: bool) {
        self.0.host(|h| unsafe {
            let cb = handler(
                cef_download_image_callback_t {
                    on_download_image_finished: Some(if icon { icon_loaded } else { image_loaded }),
                    ..Default::default()
                },
                self.id(),
            );
            call!(
                h,
                download_image,
                &Wide::new(url).raw(),
                icon.into(),
                if icon { 32 } else { 0 },
                0,
                cb
            )
        })
    }
}
unsafe extern "C" fn icon_loaded(
    p: *mut cef_download_image_callback_t,
    _: *const cef_string_t,
    _: i32,
    i: *mut cef_image_t,
) {
    image_result(p, i, true)
}
unsafe extern "C" fn image_loaded(
    p: *mut cef_download_image_callback_t,
    _: *const cef_string_t,
    _: i32,
    i: *mut cef_image_t,
) {
    image_result(p, i, false)
}
unsafe fn image_result(p: *mut cef_download_image_callback_t, i: *mut cef_image_t, icon: bool) {
    let _image = Ref(i);
    let Some(v) = VIEWS.with_borrow(|m| m.get(&id(p))?.upgrade()) else {
        return;
    };
    if !i.is_null() {
        let (mut w, mut h) = (0, 0);
        let data = binary(call!(i, get_as_png, 1., 1, &mut w, &mut h));
        let bytes = glib::Bytes::from_owned(data);
        if icon {
            v.event(Event::Icon(gtk::gio::BytesIcon::new(&bytes)));
            return;
        }
        if let Ok(tex) = gtk::gdk::Texture::from_bytes(&bytes) {
            v.widget.clipboard().set_texture(&tex);
            return;
        }
    }
    if !icon {
        v.event(Event::ImageError)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dispositions() {
        assert_eq!(Target::from_cef(CEF_WOD_CURRENT_TAB), None);
        assert_eq!(
            Target::from_cef(CEF_WOD_NEW_BACKGROUND_TAB),
            Some(Target::Background)
        );
        assert_eq!(Target::from_cef(CEF_WOD_NEW_WINDOW), Some(Target::Window));
        assert_eq!(Target::from_cef(CEF_WOD_SAVE_TO_DISK), Some(Target::Save));
    }
}
