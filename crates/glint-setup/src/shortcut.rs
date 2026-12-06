//! Start-menu shortcut, through the shell's `IShellLinkW` (COM).
//!
//! `windows-sys` has no COM interfaces, so the two vtables used here are
//! declared by hand, in the order of `ShObjIdl_core.h` and `ObjIdl.h`.

use std::ffi::c_void;
use std::io;
use std::path::Path;
use std::ptr::null_mut;

use glint_win::{wide, wide_path};
use windows_sys::core::{GUID, HRESULT, PCWSTR};
use windows_sys::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};

const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
const IID_ISHELL_LINK_W: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
const IID_IPERSIST_FILE: GUID = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);

type Method<A> = unsafe extern "system" fn(*mut c_void, A) -> HRESULT;
type Unused = usize;

// Vtables mirror the C layout: most slots exist only to keep the offsets right.
#[allow(dead_code)]
#[repr(C)]
struct IUnknownVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[allow(dead_code)]
#[repr(C)]
struct IShellLinkWVtbl {
    base: IUnknownVtbl,
    get_path: Unused,
    get_id_list: Unused,
    set_id_list: Unused,
    get_description: Unused,
    set_description: Method<PCWSTR>,
    get_working_directory: Unused,
    set_working_directory: Method<PCWSTR>,
    get_arguments: Unused,
    set_arguments: Method<PCWSTR>,
    get_hotkey: Unused,
    set_hotkey: Unused,
    get_show_cmd: Unused,
    set_show_cmd: Unused,
    get_icon_location: Unused,
    set_icon_location: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT,
    set_relative_path: Unused,
    resolve: Unused,
    set_path: Method<PCWSTR>,
}

#[allow(dead_code)]
#[repr(C)]
struct IPersistFileVtbl {
    base: IUnknownVtbl,
    get_class_id: Unused,
    is_dirty: Unused,
    load: Unused,
    save: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT,
}

/// A COM interface pointer, released on drop.
struct Com<V> {
    ptr: *mut c_void,
    _vtbl: std::marker::PhantomData<V>,
}

impl<V> Com<V> {
    fn vtbl(&self) -> &V {
        // SAFETY: a COM object starts with a pointer to its vtable, whose
        // layout `V` describes.
        unsafe { &**(self.ptr as *const *const V) }
    }

    fn unknown(&self) -> &IUnknownVtbl {
        // SAFETY: every vtable starts with IUnknown's three methods.
        unsafe { &**(self.ptr as *const *const IUnknownVtbl) }
    }

    fn query<W>(&self, iid: &GUID) -> io::Result<Com<W>> {
        let mut out = null_mut();
        // SAFETY: valid interface pointer, IID and out-parameter.
        hr(unsafe { (self.unknown().query_interface)(self.ptr, iid, &mut out) })?;
        Ok(Com { ptr: out, _vtbl: std::marker::PhantomData })
    }
}

impl<V> Drop for Com<V> {
    fn drop(&mut self) {
        // SAFETY: we own one reference.
        unsafe { (self.unknown().release)(self.ptr) };
    }
}

fn hr(code: HRESULT) -> io::Result<()> {
    if code >= 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code))
    }
}

/// What the shortcut points to.
pub struct Shortcut<'a> {
    pub target: &'a Path,
    pub arguments: &'a str,
    pub description: &'a str,
}

/// Writes `link` (a `.lnk` path). Call from a thread that may initialize COM.
pub fn create(link: &Path, s: &Shortcut<'_>) -> io::Result<()> {
    // SAFETY: balanced by CoUninitialize below when it succeeded.
    let init = unsafe { CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED as u32) };
    let result = write(link, s);
    if init >= 0 {
        // SAFETY: matches the successful CoInitializeEx.
        unsafe { CoUninitialize() };
    }
    result
}

fn write(link: &Path, s: &Shortcut<'_>) -> io::Result<()> {
    let mut ptr = null_mut();
    // SAFETY: valid CLSID/IID and out-parameter.
    hr(unsafe { CoCreateInstance(&CLSID_SHELL_LINK, null_mut(), CLSCTX_INPROC_SERVER, &IID_ISHELL_LINK_W, &mut ptr) })?;
    let shell_link: Com<IShellLinkWVtbl> = Com { ptr, _vtbl: std::marker::PhantomData };
    let v = shell_link.vtbl();
    let target = wide_path(s.target);
    let dir = wide_path(s.target.parent().unwrap_or(s.target));
    let args = wide(s.arguments);
    let desc = wide(s.description);
    // SAFETY: valid interface; NUL-terminated strings that outlive each call.
    unsafe {
        hr((v.set_path)(shell_link.ptr, target.as_ptr()))?;
        hr((v.set_arguments)(shell_link.ptr, args.as_ptr()))?;
        hr((v.set_working_directory)(shell_link.ptr, dir.as_ptr()))?;
        hr((v.set_description)(shell_link.ptr, desc.as_ptr()))?;
        hr((v.set_icon_location)(shell_link.ptr, target.as_ptr(), 0))?;
    }
    let file: Com<IPersistFileVtbl> = shell_link.query(&IID_IPERSIST_FILE)?;
    let path = wide_path(link);
    // SAFETY: valid interface and NUL-terminated path; TRUE: remember it.
    hr(unsafe { (file.vtbl().save)(file.ptr, path.as_ptr(), 1) })
}
