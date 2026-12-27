//! CEF C API. A method borrows self, all other CefRefPtr parameters
//! transfer one reference. Handler structs are immutable after publication.
use cef_sys::*;
use std::sync::atomic::{AtomicUsize, Ordering::*};
#[repr(C)]
struct Handler<T> {
    raw: T,
    refs: AtomicUsize,
    id: u64,
}
type Base = *mut cef_base_ref_counted_t;
unsafe extern "C" fn add<T>(p: Base) {
    (*p.cast::<Handler<T>>()).refs.fetch_add(1, Relaxed);
}
unsafe extern "C" fn release<T>(p: Base) -> i32 {
    let p = p.cast::<Handler<T>>();
    if (*p).refs.fetch_sub(1, AcqRel) == 1 {
        drop(Box::from_raw(p));
        1
    } else {
        0
    }
}
unsafe extern "C" fn one<T>(p: Base) -> i32 {
    ((*p.cast::<Handler<T>>()).refs.load(Acquire) == 1).into()
}
unsafe extern "C" fn any(_: Base) -> i32 {
    1
}
pub unsafe fn id<T>(p: *mut T) -> u64 {
    (*p.cast::<Handler<T>>()).id
}
/// Only for CEF structs with cef_base_ref_counted_t at offset zero.
pub unsafe fn handler<T>(raw: T, id: u64) -> *mut T {
    let p = Box::into_raw(Box::new(Handler {
        raw,
        refs: AtomicUsize::new(1),
        id,
    }));
    *p.cast::<cef_base_ref_counted_t>() = cef_base_ref_counted_t {
        size: size_of::<T>(),
        add_ref: Some(add::<T>),
        release: Some(release::<T>),
        has_one_ref: Some(one::<T>),
        has_at_least_one_ref: Some(any),
    };
    p.cast()
}
macro_rules! call { ($obj:expr, $method:ident $(,$arg:expr)*)=>{{let ptr=$obj; ((*ptr).$method.unwrap())(ptr $(,$arg)*)}} }
pub struct Ref<T>(pub *mut T);
impl<T> Ref<T> {
    pub unsafe fn give(&self) -> *mut T {
        if !self.0.is_null() {
            call!(self.0.cast::<cef_base_ref_counted_t>(), add_ref)
        }
        self.0
    }
}
impl<T> Drop for Ref<T> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                call!(self.0.cast::<cef_base_ref_counted_t>(), release);
            }
        }
    }
}
pub struct Wide(Vec<u16>);
impl Wide {
    pub fn new(s: &str) -> Self {
        Self(s.encode_utf16().collect())
    }
    pub fn raw(&self) -> cef_string_t {
        cef_string_t {
            str_: self.0.as_ptr().cast_mut(),
            length: self.0.len(),
            dtor: None,
        }
    }
}
pub unsafe fn read(s: *const cef_string_t) -> String {
    if s.is_null() || (*s).length == 0 {
        return String::new();
    }
    String::from_utf16_lossy(std::slice::from_raw_parts((*s).str_, (*s).length))
}
pub unsafe fn take(s: cef_string_userfree_t) -> String {
    let value = read(s);
    if !s.is_null() {
        cef().cef_string_userfree_utf16_free(s);
    }
    value
}
