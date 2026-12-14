// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Hand-written COM: IClassFactory, IExplorerCommand, IEnumExplorerCommand (implemented) and
//! IShellItemArray / IShellItem (consumed). No `windows` crate: the vtables are the documented layouts.

use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};

use crate::{menu_entries, MenuEntry};

#[allow(clippy::upper_case_acronyms)]
pub type HRESULT = i32;
pub const S_OK: HRESULT = 0;
pub const S_FALSE: HRESULT = 1;
pub const E_NOTIMPL: HRESULT = 0x8000_4001u32 as i32;
pub const E_NOINTERFACE: HRESULT = 0x8000_4002u32 as i32;
pub const E_POINTER: HRESULT = 0x8000_4003u32 as i32;
pub const E_FAIL: HRESULT = 0x8000_4005u32 as i32;
pub const E_OUTOFMEMORY: HRESULT = 0x8007_000Eu32 as i32;
pub const CLASS_E_NOAGGREGATION: HRESULT = 0x8004_0110u32 as i32;
pub const CLASS_E_CLASSNOTAVAILABLE: HRESULT = 0x8004_0111u32 as i32;

const ECS_ENABLED: u32 = 0;
const ECF_DEFAULT: u32 = 0;
const ECF_HASSUBCOMMANDS: u32 = 1;
const SIGDN_FILESYSPATH: u32 = 0x8005_8000;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Guid {
    pub d1: u32,
    pub d2: u16,
    pub d3: u16,
    pub d4: [u8; 8],
}

impl Guid {
    pub const fn new(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> Guid {
        Guid { d1, d2, d3, d4 }
    }
    /// Registry form: {XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}
    pub fn braced(&self) -> String {
        let d = &self.d4;
        format!(
            "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
            self.d1, self.d2, self.d3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]
        )
    }
}

pub const CLSID_BOUNCE_MENU: Guid = Guid::new(0x03C4_95D2, 0x4D09, 0x4D4B, [0xAB, 0xF0, 0xFA, 0x39, 0x5F, 0x95, 0x05, 0xD9]);
pub const CLSID_BOUNCE_OPEN: Guid = Guid::new(0x0464_E4A5, 0x0629, 0x47CC, [0xA5, 0xD5, 0x4D, 0xB3, 0xF0, 0x5D, 0x9D, 0x43]);
pub const CLSID_BOUNCE_TEST_OPEN: Guid = Guid::new(0xC73C_CF1C, 0x2373, 0x48D8, [0x9B, 0xB4, 0xB4, 0x8A, 0x02, 0x05, 0xD1, 0x87]);

pub const IID_IUNKNOWN: Guid = Guid::new(0, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
pub const IID_ICLASSFACTORY: Guid = Guid::new(1, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
pub const IID_IEXPLORERCOMMAND: Guid = Guid::new(0xa08c_e4d0, 0xfa25, 0x44ab, [0xb5, 0x7c, 0xc7, 0xb1, 0xc3, 0x23, 0xe0, 0xb9]);
pub const IID_IENUMEXPLORERCOMMAND: Guid = Guid::new(0xa888_26f8, 0x186f, 0x4987, [0xaa, 0xde, 0xea, 0x0c, 0xef, 0x8f, 0xbf, 0xe8]);

/// Live COM objects + LockServer count; DllCanUnloadNow says yes only at zero.
static OBJECTS: AtomicI32 = AtomicI32::new(0);
static LOCKS: AtomicI32 = AtomicI32::new(0);

#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemAlloc(cb: usize) -> *mut c_void;
    fn CoTaskMemFree(p: *mut c_void);
}

fn guard(f: impl FnOnce() -> HRESULT) -> HRESULT {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(E_FAIL)
}

unsafe fn co_str(s: &str, out: *mut *mut u16) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    let w: Vec<u16> = s.encode_utf16().chain(Some(0)).collect();
    let p = CoTaskMemAlloc(w.len() * 2) as *mut u16;
    if p.is_null() {
        *out = std::ptr::null_mut();
        return E_OUTOFMEMORY;
    }
    std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
    *out = p;
    S_OK
}

unsafe fn from_wide(p: *const u16) -> String {
    let mut n = 0;
    while *p.add(n) != 0 {
        n += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
}

// ------------------------------------------------------------------ consumed: IShellItemArray

type QiFn = unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HRESULT;
type RefFn = unsafe extern "system" fn(*mut c_void) -> u32;

#[repr(C)]
struct ShellItemArrayVtbl {
    qi: QiFn,
    add_ref: RefFn,
    release: RefFn,
    bind_to_handler: usize,
    get_property_store: usize,
    get_property_description_list: usize,
    get_attributes: usize,
    get_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
    get_item_at: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT,
    enum_items: usize,
}

#[repr(C)]
struct ShellItemVtbl {
    qi: QiFn,
    add_ref: RefFn,
    release: RefFn,
    bind_to_handler: usize,
    get_parent: usize,
    get_display_name: unsafe extern "system" fn(*mut c_void, u32, *mut *mut u16) -> HRESULT,
    get_attributes: usize,
    compare: usize,
}

/// File-system paths of every item in the array, in selection order. Virtual items are skipped.
pub unsafe fn item_paths(psia: *mut c_void) -> Vec<String> {
    let mut out = Vec::new();
    if psia.is_null() {
        return out;
    }
    let vt = &**(psia as *mut *const ShellItemArrayVtbl);
    let mut n = 0u32;
    if (vt.get_count)(psia, &mut n) != S_OK {
        return out;
    }
    out.reserve(n as usize);
    for i in 0..n {
        let mut item: *mut c_void = std::ptr::null_mut();
        if (vt.get_item_at)(psia, i, &mut item) != S_OK || item.is_null() {
            continue;
        }
        let iv = &**(item as *mut *const ShellItemVtbl);
        let mut s: *mut u16 = std::ptr::null_mut();
        if (iv.get_display_name)(item, SIGDN_FILESYSPATH, &mut s) == S_OK && !s.is_null() {
            out.push(from_wide(s));
            CoTaskMemFree(s as *mut c_void);
        }
        (iv.release)(item);
    }
    out
}

// ------------------------------------------------------------------ IExplorerCommand

#[repr(C)]
struct ExplorerCommandVtbl {
    qi: QiFn,
    add_ref: RefFn,
    release: RefFn,
    get_title: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut u16) -> HRESULT,
    get_icon: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut u16) -> HRESULT,
    get_tool_tip: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut u16) -> HRESULT,
    get_canonical_name: unsafe extern "system" fn(*mut c_void, *mut Guid) -> HRESULT,
    get_state: unsafe extern "system" fn(*mut c_void, *mut c_void, i32, *mut u32) -> HRESULT,
    invoke: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> HRESULT,
    get_flags: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
    enum_sub_commands: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

enum Kind {
    Root,
    Leaf(MenuEntry),
}

#[repr(C)]
struct Command {
    vtbl: &'static ExplorerCommandVtbl,
    refs: AtomicU32,
    kind: Kind,
}

static COMMAND_VTBL: ExplorerCommandVtbl = ExplorerCommandVtbl {
    qi: cmd_qi,
    add_ref: cmd_add_ref,
    release: cmd_release,
    get_title: cmd_get_title,
    get_icon: cmd_get_icon,
    get_tool_tip: cmd_get_tool_tip,
    get_canonical_name: cmd_get_canonical_name,
    get_state: cmd_get_state,
    invoke: cmd_invoke,
    get_flags: cmd_get_flags,
    enum_sub_commands: cmd_enum_sub_commands,
};

fn new_command(kind: Kind) -> *mut c_void {
    OBJECTS.fetch_add(1, Ordering::SeqCst);
    Box::into_raw(Box::new(Command { vtbl: &COMMAND_VTBL, refs: AtomicU32::new(1), kind })) as *mut c_void
}

unsafe extern "system" fn cmd_qi(this: *mut c_void, riid: *const Guid, ppv: *mut *mut c_void) -> HRESULT {
    guard(|| {
        if ppv.is_null() || riid.is_null() {
            return E_POINTER;
        }
        if *riid == IID_IUNKNOWN || *riid == IID_IEXPLORERCOMMAND {
            cmd_add_ref(this);
            *ppv = this;
            S_OK
        } else {
            *ppv = std::ptr::null_mut();
            E_NOINTERFACE
        }
    })
}

unsafe extern "system" fn cmd_add_ref(this: *mut c_void) -> u32 {
    (*(this as *mut Command)).refs.fetch_add(1, Ordering::SeqCst) + 1
}

unsafe extern "system" fn cmd_release(this: *mut c_void) -> u32 {
    let n = (*(this as *mut Command)).refs.fetch_sub(1, Ordering::SeqCst) - 1;
    if n == 0 {
        drop(Box::from_raw(this as *mut Command));
        OBJECTS.fetch_sub(1, Ordering::SeqCst);
    }
    n
}

unsafe extern "system" fn cmd_get_title(this: *mut c_void, _psia: *mut c_void, out: *mut *mut u16) -> HRESULT {
    guard(|| match &(*(this as *mut Command)).kind {
        Kind::Root => co_str("BOUNCE", out),
        Kind::Leaf(e) => co_str(&e.title, out),
    })
}

unsafe extern "system" fn cmd_get_icon(_this: *mut c_void, _psia: *mut c_void, out: *mut *mut u16) -> HRESULT {
    guard(|| {
        let app = crate::app_path();
        if app.is_file() {
            co_str(&format!("{},0", app.display()), out)
        } else {
            if !out.is_null() {
                *out = std::ptr::null_mut();
            }
            E_NOTIMPL
        }
    })
}

unsafe extern "system" fn cmd_get_tool_tip(_this: *mut c_void, _psia: *mut c_void, out: *mut *mut u16) -> HRESULT {
    if !out.is_null() {
        *out = std::ptr::null_mut();
    }
    E_NOTIMPL
}

unsafe extern "system" fn cmd_get_canonical_name(_this: *mut c_void, out: *mut Guid) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    *out = CLSID_BOUNCE_MENU;
    S_OK
}

unsafe extern "system" fn cmd_get_state(_this: *mut c_void, _psia: *mut c_void, _slow: i32, state: *mut u32) -> HRESULT {
    if state.is_null() {
        return E_POINTER;
    }
    *state = ECS_ENABLED;
    S_OK
}

unsafe extern "system" fn cmd_invoke(this: *mut c_void, psia: *mut c_void, _pbc: *mut c_void) -> HRESULT {
    guard(|| {
        let verb = match &(*(this as *mut Command)).kind {
            Kind::Root => "open".to_string(),
            Kind::Leaf(e) => e.verb.clone(),
        };
        // Read the whole selection on Explorer's thread (the array is an STA object), then hand it off
        // as one batch. Never one process per file.
        let paths = item_paths(psia);
        if paths.is_empty() {
            return S_OK;
        }
        match crate::hand_off(&verb, paths) {
            Ok(_) => S_OK,
            Err(_) => E_FAIL,
        }
    })
}

unsafe extern "system" fn cmd_get_flags(this: *mut c_void, flags: *mut u32) -> HRESULT {
    if flags.is_null() {
        return E_POINTER;
    }
    *flags = match (*(this as *mut Command)).kind {
        Kind::Root => ECF_HASSUBCOMMANDS,
        Kind::Leaf(_) => ECF_DEFAULT,
    };
    S_OK
}

unsafe extern "system" fn cmd_enum_sub_commands(this: *mut c_void, out: *mut *mut c_void) -> HRESULT {
    guard(|| {
        if out.is_null() {
            return E_POINTER;
        }
        *out = std::ptr::null_mut();
        match (*(this as *mut Command)).kind {
            Kind::Root => {
                *out = new_enum(menu_entries(), 0);
                S_OK
            }
            Kind::Leaf(_) => E_NOTIMPL,
        }
    })
}

// ------------------------------------------------------------------ IEnumExplorerCommand

#[repr(C)]
struct EnumVtbl {
    qi: QiFn,
    add_ref: RefFn,
    release: RefFn,
    next: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut u32) -> HRESULT,
    skip: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
    reset: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    clone: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct Enum {
    vtbl: &'static EnumVtbl,
    refs: AtomicU32,
    items: Vec<MenuEntry>,
    pos: std::sync::atomic::AtomicUsize,
}

static ENUM_VTBL: EnumVtbl = EnumVtbl { qi: enum_qi, add_ref: enum_add_ref, release: enum_release, next: enum_next, skip: enum_skip, reset: enum_reset, clone: enum_clone };

fn new_enum(items: Vec<MenuEntry>, pos: usize) -> *mut c_void {
    OBJECTS.fetch_add(1, Ordering::SeqCst);
    Box::into_raw(Box::new(Enum { vtbl: &ENUM_VTBL, refs: AtomicU32::new(1), items, pos: pos.into() })) as *mut c_void
}

unsafe extern "system" fn enum_qi(this: *mut c_void, riid: *const Guid, ppv: *mut *mut c_void) -> HRESULT {
    guard(|| {
        if ppv.is_null() || riid.is_null() {
            return E_POINTER;
        }
        if *riid == IID_IUNKNOWN || *riid == IID_IENUMEXPLORERCOMMAND {
            enum_add_ref(this);
            *ppv = this;
            S_OK
        } else {
            *ppv = std::ptr::null_mut();
            E_NOINTERFACE
        }
    })
}

unsafe extern "system" fn enum_add_ref(this: *mut c_void) -> u32 {
    (*(this as *mut Enum)).refs.fetch_add(1, Ordering::SeqCst) + 1
}

unsafe extern "system" fn enum_release(this: *mut c_void) -> u32 {
    let n = (*(this as *mut Enum)).refs.fetch_sub(1, Ordering::SeqCst) - 1;
    if n == 0 {
        drop(Box::from_raw(this as *mut Enum));
        OBJECTS.fetch_sub(1, Ordering::SeqCst);
    }
    n
}

unsafe extern "system" fn enum_next(this: *mut c_void, celt: u32, out: *mut *mut c_void, fetched: *mut u32) -> HRESULT {
    guard(|| {
        if out.is_null() {
            return E_POINTER;
        }
        let e = &*(this as *mut Enum);
        let mut got = 0u32;
        while got < celt {
            let i = e.pos.load(Ordering::SeqCst);
            if i >= e.items.len() {
                break;
            }
            e.pos.store(i + 1, Ordering::SeqCst);
            *out.add(got as usize) = new_command(Kind::Leaf(e.items[i].clone()));
            got += 1;
        }
        if !fetched.is_null() {
            *fetched = got;
        }
        if got == celt {
            S_OK
        } else {
            S_FALSE
        }
    })
}

unsafe extern "system" fn enum_skip(this: *mut c_void, celt: u32) -> HRESULT {
    let e = &*(this as *mut Enum);
    let i = e.pos.load(Ordering::SeqCst).saturating_add(celt as usize);
    e.pos.store(i.min(e.items.len()), Ordering::SeqCst);
    if i <= e.items.len() {
        S_OK
    } else {
        S_FALSE
    }
}

unsafe extern "system" fn enum_reset(this: *mut c_void) -> HRESULT {
    (*(this as *mut Enum)).pos.store(0, Ordering::SeqCst);
    S_OK
}

unsafe extern "system" fn enum_clone(this: *mut c_void, out: *mut *mut c_void) -> HRESULT {
    guard(|| {
        if out.is_null() {
            return E_POINTER;
        }
        let e = &*(this as *mut Enum);
        *out = new_enum(e.items.clone(), e.pos.load(Ordering::SeqCst));
        S_OK
    })
}

// ------------------------------------------------------------------ IClassFactory

#[repr(C)]
struct FactoryVtbl {
    qi: QiFn,
    add_ref: RefFn,
    release: RefFn,
    create_instance: unsafe extern "system" fn(*mut c_void, *mut c_void, *const Guid, *mut *mut c_void) -> HRESULT,
    lock_server: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT,
}

#[repr(C)]
struct Factory {
    vtbl: &'static FactoryVtbl,
    refs: AtomicU32,
    clsid: Guid,
}

static FACTORY_VTBL: FactoryVtbl = FactoryVtbl { qi: fac_qi, add_ref: fac_add_ref, release: fac_release, create_instance: fac_create_instance, lock_server: fac_lock_server };

unsafe extern "system" fn fac_qi(this: *mut c_void, riid: *const Guid, ppv: *mut *mut c_void) -> HRESULT {
    guard(|| {
        if ppv.is_null() || riid.is_null() {
            return E_POINTER;
        }
        if *riid == IID_IUNKNOWN || *riid == IID_ICLASSFACTORY {
            fac_add_ref(this);
            *ppv = this;
            S_OK
        } else {
            *ppv = std::ptr::null_mut();
            E_NOINTERFACE
        }
    })
}

unsafe extern "system" fn fac_add_ref(this: *mut c_void) -> u32 {
    (*(this as *mut Factory)).refs.fetch_add(1, Ordering::SeqCst) + 1
}

unsafe extern "system" fn fac_release(this: *mut c_void) -> u32 {
    let n = (*(this as *mut Factory)).refs.fetch_sub(1, Ordering::SeqCst) - 1;
    if n == 0 {
        drop(Box::from_raw(this as *mut Factory));
        OBJECTS.fetch_sub(1, Ordering::SeqCst);
    }
    n
}

unsafe extern "system" fn fac_create_instance(this: *mut c_void, outer: *mut c_void, riid: *const Guid, ppv: *mut *mut c_void) -> HRESULT {
    guard(|| {
        if ppv.is_null() || riid.is_null() {
            return E_POINTER;
        }
        *ppv = std::ptr::null_mut();
        if !outer.is_null() {
            return CLASS_E_NOAGGREGATION;
        }
        let clsid = (*(this as *mut Factory)).clsid;
        let kind = if clsid == CLSID_BOUNCE_MENU {
            Kind::Root
        } else {
            Kind::Leaf(MenuEntry { verb: "open".into(), title: "Convert with BOUNCE".into() })
        };
        let obj = new_command(kind);
        let hr = cmd_qi(obj, riid, ppv);
        cmd_release(obj);
        hr
    })
}

unsafe extern "system" fn fac_lock_server(_this: *mut c_void, lock: i32) -> HRESULT {
    if lock != 0 {
        LOCKS.fetch_add(1, Ordering::SeqCst);
    } else {
        LOCKS.fetch_sub(1, Ordering::SeqCst);
    }
    S_OK
}

// ------------------------------------------------------------------ DLL exports

#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(rclsid: *const Guid, riid: *const Guid, ppv: *mut *mut c_void) -> HRESULT {
    guard(|| {
        if ppv.is_null() || rclsid.is_null() || riid.is_null() {
            return E_POINTER;
        }
        *ppv = std::ptr::null_mut();
        let clsid = *rclsid;
        if clsid != CLSID_BOUNCE_MENU && clsid != CLSID_BOUNCE_OPEN && clsid != CLSID_BOUNCE_TEST_OPEN {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        OBJECTS.fetch_add(1, Ordering::SeqCst);
        let f = Box::into_raw(Box::new(Factory { vtbl: &FACTORY_VTBL, refs: AtomicU32::new(1), clsid })) as *mut c_void;
        let hr = fac_qi(f, riid, ppv);
        fac_release(f);
        hr
    })
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if OBJECTS.load(Ordering::SeqCst) == 0 && LOCKS.load(Ordering::SeqCst) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

/// regsvr32: per-user (HKCU) classic-menu registration of the flat "Convert with BOUNCE" verb plus the
/// cascading class (used by the sparse package). Needs no admin.
#[no_mangle]
pub extern "system" fn DllRegisterServer() -> HRESULT {
    guard(|| match crate::reg::register_product() {
        Ok(()) => S_OK,
        Err(_) => E_FAIL,
    })
}

#[no_mangle]
pub extern "system" fn DllUnregisterServer() -> HRESULT {
    guard(|| match crate::reg::unregister_product() {
        Ok(()) => S_OK,
        Err(_) => E_FAIL,
    })
}

/// Live object count (tests assert every object is released).
pub fn live_objects() -> i32 {
    OBJECTS.load(Ordering::SeqCst)
}
