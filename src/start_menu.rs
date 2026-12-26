//! Per-user Windows Start menu registration without a helper process or elevation.

use std::ffi::{c_void, OsStr};
use std::io;
use std::marker::PhantomData;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr::{null_mut, NonNull};

// Keep this stable across updates and executable moves; it groups the window
// and Start menu shortcut under the same taskbar identity.
const APP_ID: &str = "Waywardfucker.VoiceMixer";
const APP_NAME: &str = "Voice Mixer";

/// Call once on the main thread before creating any windows. Shortcut I/O
/// runs in a separate STA and is best effort; it never prevents startup.
pub(crate) fn init() {
    let app_id = wide(OsStr::new(APP_ID));
    if let Err(err) = check(unsafe { SetCurrentProcessExplicitAppUserModelID(app_id.as_ptr()) }) {
        eprintln!("Voice Mixer: could not set the Windows app ID: {err}");
    }

    if let Err(err) = std::thread::Builder::new()
        .name("start-menu".into())
        .spawn(move || {
            if let Err(err) = ensure_shortcut(&app_id) {
                eprintln!("Voice Mixer: could not register the Start menu shortcut: {err}");
            }
        })
    {
        eprintln!("Voice Mixer: could not start the Start menu worker: {err}");
    }
}

/// Shell links in the Startup folder pass their show command through
/// STARTUPINFO. The app treats this minimized launch request as a tray start,
/// so the shortcut needs no application-specific arguments.
pub(crate) fn launch_hidden() -> bool {
    let mut info = StartupInfoW::default();
    info.cb = std::mem::size_of::<StartupInfoW>() as u32;
    unsafe { GetStartupInfoW(&mut info) };
    info.flags & STARTF_USESHOWWINDOW != 0 && info.show_window == SW_SHOWMINNOACTIVE as u16
}

fn ensure_shortcut(app_id: &[u16]) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let shortcut = known_folder(&FOLDERID_PROGRAMS)?.join(format!("{APP_NAME}.lnk"));
    save_shortcut(&shortcut, &exe, app_id, "", SW_SHOWNORMAL)
}

pub(crate) fn startup_path() -> io::Result<PathBuf> {
    Ok(known_folder(&FOLDERID_STARTUP)?.join(format!("{APP_NAME}.lnk")))
}

// Never replace or remove a shortcut belonging to another installation.
pub(crate) fn startup_owned(shortcut: &Path, exe: &Path) -> io::Result<bool> {
    let _apartment = Apartment::enter()?;
    if !shortcut.try_exists()? {
        return Ok(false);
    }
    let link = Com::<ShellLinkVtable>::shell_link()?;
    let persist = link.query::<PersistFileVtable>(&IID_PERSIST_FILE)?;
    let path = wide(shortcut.as_os_str());
    check(unsafe { (persist.vtable().load)(persist.ptr.as_ptr(), path.as_ptr(), 0) })?;
    let has_app_id = link
        .query::<PropertyStoreVtable>(&IID_PROPERTY_STORE)?
        .has_app_id(&wide(OsStr::new(APP_ID)));
    let resolves_to = link.resolves_to(exe);
    #[cfg(test)]
    if !has_app_id || !resolves_to {
        eprintln!(
            "shortcut ownership: app_id={has_app_id}, resolves_to={resolves_to}, target={}",
            exe.display()
        );
    }
    Ok(has_app_id && resolves_to)
}

/// Whether the shortcut belongs to Voice Mixer, even if its executable moved.
pub(crate) fn startup_belongs(shortcut: &Path) -> io::Result<bool> {
    let _apartment = Apartment::enter()?;
    if !shortcut.try_exists()? {
        return Ok(false);
    }
    let link = Com::<ShellLinkVtable>::shell_link()?;
    let persist = link.query::<PersistFileVtable>(&IID_PERSIST_FILE)?;
    let path = wide(shortcut.as_os_str());
    check(unsafe { (persist.vtable().load)(persist.ptr.as_ptr(), path.as_ptr(), 0) })?;
    Ok(link
        .query::<PropertyStoreVtable>(&IID_PROPERTY_STORE)?
        .has_app_id(&wide(OsStr::new(APP_ID))))
}

pub(crate) fn save_startup(shortcut: &Path, exe: &Path) -> io::Result<()> {
    if shortcut.try_exists()? && !startup_belongs(shortcut)? {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "ярлык занят другой установкой",
        ));
    }
    save_shortcut(
        shortcut,
        exe,
        &wide(OsStr::new(APP_ID)),
        "--minimized",
        SW_SHOWMINNOACTIVE,
    )
}

fn save_shortcut(
    shortcut: &Path,
    exe: &Path,
    app_id: &[u16],
    arguments: &str,
    show_cmd: i32,
) -> io::Result<()> {
    let exe_dir = exe
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no executable directory"))?;
    let exe_path = wide(exe.as_os_str());
    let working_dir = wide(exe_dir.as_os_str());
    let description = wide(OsStr::new(APP_NAME));
    let _apartment = Apartment::enter()?;
    std::fs::create_dir_all(
        shortcut
            .parent()
            .ok_or_else(|| io::Error::other("no shortcut directory"))?,
    )?;
    let args = wide(OsStr::new(arguments));
    let shortcut_path = wide(shortcut.as_os_str());

    // Don't rewrite an unchanged shortcut on every launch. Loading in read
    // mode and querying the raw target avoids asking the Shell to resolve it.
    if shortcut.is_file() {
        let link = Com::<ShellLinkVtable>::shell_link()?;
        let persist = link.query::<PersistFileVtable>(&IID_PERSIST_FILE)?;
        if check(unsafe {
            (persist.vtable().load)(persist.ptr.as_ptr(), shortcut_path.as_ptr(), 0)
        })
        .is_ok()
            && link.matches_shortcut(&exe_path, &working_dir, &args, show_cmd)
            && link
                .query::<PropertyStoreVtable>(&IID_PROPERTY_STORE)?
                .has_app_id(app_id)
        {
            return Ok(());
        }
    }

    // Start with a fresh Shell Link so a stale link cannot carry over old
    // launch arguments or other settings. Resource index 0 is the exe icon.
    let link = Com::<ShellLinkVtable>::shell_link()?;
    let persist = link.query::<PersistFileVtable>(&IID_PERSIST_FILE)?;
    let props = link.query::<PropertyStoreVtable>(&IID_PROPERTY_STORE)?;
    let v = link.vtable();
    let app_id_value = PropVariant {
        vt: VT_LPWSTR,
        reserved: [0; 3],
        data: PropVariantData {
            string: app_id.as_ptr().cast_mut(),
        },
    };
    // The input PROPVARIANT borrows app_id; SetValue copies it. Only variants
    // returned by GetValue are owned and must be cleared by the caller.
    unsafe {
        check((v.set_path)(link.ptr.as_ptr(), exe_path.as_ptr()))?;
        check((v.set_working_directory)(
            link.ptr.as_ptr(),
            working_dir.as_ptr(),
        ))?;
        check((v.set_arguments)(link.ptr.as_ptr(), args.as_ptr()))?;
        check((v.set_show_cmd)(link.ptr.as_ptr(), show_cmd))?;
        check((v.set_description)(link.ptr.as_ptr(), description.as_ptr()))?;
        check((v.set_icon_location)(
            link.ptr.as_ptr(),
            exe_path.as_ptr(),
            0,
        ))?;
        check((props.vtable().set_value)(
            props.ptr.as_ptr(),
            &PKEY_APP_ID,
            &app_id_value,
        ))?;
        check((props.vtable().commit)(props.ptr.as_ptr()))?;
        check((persist.vtable().save)(
            persist.ptr.as_ptr(),
            shortcut_path.as_ptr(),
            1,
        ))
    }
}

#[cfg(test)]
#[test]
fn startup_link_uses_minimized_argument() -> io::Result<()> {
    let dir = std::env::temp_dir().join(format!("voice-mixer-link-test-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let shortcut = dir.join("Voice Mixer.lnk");
    let result = (|| {
        let exe = std::env::current_exe()?;
        let working_dir = exe.parent().unwrap();
        save_startup(&shortcut, &exe)?;
        assert!(startup_owned(&shortcut, &exe)?);
        let _apartment = Apartment::enter()?;
        let link = Com::<ShellLinkVtable>::shell_link()?;
        let file = link.query::<PersistFileVtable>(&IID_PERSIST_FILE)?;
        let path = wide(shortcut.as_os_str());
        check(unsafe { (file.vtable().load)(file.ptr.as_ptr(), path.as_ptr(), 0) })?;
        assert!(link.matches_shortcut(
            &wide(exe.as_os_str()),
            &wide(working_dir.as_os_str()),
            &wide(OsStr::new("--minimized")),
            SW_SHOWMINNOACTIVE,
        ));
        assert!(!link.matches_shortcut(
            &wide(exe.as_os_str()),
            &wide(working_dir.as_os_str()),
            &wide(OsStr::new("")),
            SW_SHOWNORMAL,
        ));
        Ok(())
    })();
    let cleanup = std::fs::remove_dir_all(dir);
    result.and(cleanup)
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

fn known_folder(id: &Guid) -> io::Result<PathBuf> {
    let mut path = null_mut();
    // KF_FLAG_DONT_VERIFY lets create_dir_all handle a missing folder.
    let result = check(unsafe { SHGetKnownFolderPath(id, 0x4000, null_mut(), &mut path) });
    let programs = result.and_then(|()| {
        if path.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Windows folder unavailable",
            ));
        }
        Ok(PathBuf::from(std::ffi::OsString::from_wide(unsafe {
            wide_slice(path)
        })))
    });
    // The Shell can allocate the path even when returning an error.
    unsafe { CoTaskMemFree(path.cast()) };
    programs
}

/// `value` must point to a readable, NUL-terminated UTF-16 string and stay
/// alive throughout use of the returned slice.
unsafe fn wide_slice<'a>(value: *const u16) -> &'a [u16] {
    let mut len = 0;
    while unsafe { *value.add(len) } != 0 {
        len += 1;
    }
    unsafe { std::slice::from_raw_parts(value, len) }
}

// Minimal Win32 bindings, in SDK vtable order. Unused entries are pointer
// slots. HRESULT failures do not use GetLastError.
type HResult = i32;

fn check(hr: HResult) -> io::Result<()> {
    if hr < 0 {
        Err(io::Error::other(format!("HRESULT 0x{:08X}", hr as u32)))
    } else {
        Ok(())
    }
}

struct Apartment;

impl Apartment {
    fn enter() -> io::Result<Self> {
        check(unsafe { CoInitializeEx(null_mut(), 0x2) })?; // COINIT_APARTMENTTHREADED
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct Com<V> {
    ptr: NonNull<c_void>,
    table: PhantomData<V>,
}

impl<V> Com<V> {
    fn vtable(&self) -> &V {
        // SAFETY: constructors accept only successful, non-null COM interfaces,
        // which keep their vtable alive while this reference is held.
        unsafe { &**self.ptr.as_ptr().cast::<*const V>() }
    }

    fn query<T>(&self, iid: &Guid) -> io::Result<Com<T>> {
        let mut ptr = null_mut();
        check(unsafe { (self.unknown().query_interface)(self.ptr.as_ptr(), iid, &mut ptr) })?;
        let ptr = NonNull::new(ptr)
            .ok_or_else(|| io::Error::other("COM returned a null interface pointer"))?;
        Ok(Com {
            ptr,
            table: PhantomData,
        })
    }

    fn unknown(&self) -> &UnknownVtable {
        // SAFETY: the COM interface pointer is owned until Release in Drop.
        unsafe { &**self.ptr.as_ptr().cast::<*const UnknownVtable>() }
    }
}

impl<V> Drop for Com<V> {
    fn drop(&mut self) {
        // SAFETY: this object owns the COM reference released by this call.
        unsafe { (self.unknown().release)(self.ptr.as_ptr()) };
    }
}

impl Com<ShellLinkVtable> {
    fn shell_link() -> io::Result<Self> {
        let mut ptr = null_mut();
        check(unsafe {
            CoCreateInstance(
                &CLSID_SHELL_LINK,
                null_mut(),
                1,
                &IID_SHELL_LINK_W,
                &mut ptr,
            )
        })?; // CLSCTX_INPROC_SERVER
        let ptr = NonNull::new(ptr)
            .ok_or_else(|| io::Error::other("COM returned a null shell link pointer"))?;
        Ok(Self {
            ptr,
            table: PhantomData,
        })
    }

    fn has_target(&self, expected: &[u16]) -> bool {
        let mut actual = vec![0; expected.len().max(260)];
        check(unsafe {
            (self.vtable().get_path)(
                self.ptr.as_ptr(),
                actual.as_mut_ptr(),
                actual.len() as i32,
                null_mut(),
                4,
            )
        })
        .is_ok()
            && actual.starts_with(expected)
    }

    fn resolves_to(&self, expected: &Path) -> bool {
        let v = self.vtable();
        let mut actual = vec![0; 32_768];
        unsafe {
            check((v.resolve)(
                self.ptr.as_ptr(),
                null_mut(),
                SLR_NO_UI | SLR_NOUPDATE,
            ))
            .is_ok()
                && check((v.get_path)(
                    self.ptr.as_ptr(),
                    actual.as_mut_ptr(),
                    actual.len() as i32,
                    null_mut(),
                    4,
                ))
                .is_ok()
                && PathBuf::from(std::ffi::OsString::from_wide(wide_slice(actual.as_ptr())))
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&expected.to_string_lossy())
        }
    }

    fn matches_shortcut(
        &self,
        target: &[u16],
        working_dir: &[u16],
        args: &[u16],
        show_cmd: i32,
    ) -> bool {
        let v = self.vtable();
        let mut actual = vec![0; target.len().max(working_dir.len()).max(args.len()).max(260)];
        let mut icon_index = 0;
        self.has_target(target)
            && unsafe {
                check((v.get_icon_location)(
                    self.ptr.as_ptr(),
                    actual.as_mut_ptr(),
                    actual.len() as i32,
                    &mut icon_index,
                ))
                .is_ok()
                    && actual.starts_with(target)
                    && icon_index == 0
                    && {
                        actual.fill(0);
                        check((v.get_working_directory)(
                            self.ptr.as_ptr(),
                            actual.as_mut_ptr(),
                            actual.len() as i32,
                        ))
                        .is_ok()
                    }
                    && actual.starts_with(working_dir)
                    && {
                        actual.fill(0);
                        check((v.get_arguments)(
                            self.ptr.as_ptr(),
                            actual.as_mut_ptr(),
                            actual.len() as i32,
                        ))
                        .is_ok()
                    }
                    && actual.starts_with(args)
                    && {
                        let mut actual_show_cmd = 0;
                        check((v.get_show_cmd)(self.ptr.as_ptr(), &mut actual_show_cmd)).is_ok()
                            && actual_show_cmd == show_cmd
                    }
            }
    }
}

impl Com<PropertyStoreVtable> {
    fn has_app_id(&self, expected: &[u16]) -> bool {
        let mut value = PropVariant {
            vt: 0, // VT_EMPTY
            reserved: [0; 3],
            data: PropVariantData { width: [0; 2] },
        };
        unsafe {
            let matched = check((self.vtable().get_value)(
                self.ptr.as_ptr(),
                &PKEY_APP_ID,
                &mut value,
            ))
            .is_ok()
                && value.vt == VT_LPWSTR
                && !value.data.string.is_null()
                && wide_slice(value.data.string) == &expected[..expected.len() - 1];
            PropVariantClear(&mut value);
            matched
        }
    }
}

#[repr(C)]
struct UnknownVtable {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HResult,
    _add_ref: *const c_void,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct ShellLinkVtable {
    _unknown: UnknownVtable,
    get_path: unsafe extern "system" fn(*mut c_void, *mut u16, i32, *mut c_void, u32) -> HResult,
    _get_id_list: *const c_void,
    _set_id_list: *const c_void,
    _get_description: *const c_void,
    set_description: unsafe extern "system" fn(*mut c_void, *const u16) -> HResult,
    get_working_directory: unsafe extern "system" fn(*mut c_void, *mut u16, i32) -> HResult,
    set_working_directory: unsafe extern "system" fn(*mut c_void, *const u16) -> HResult,
    get_arguments: unsafe extern "system" fn(*mut c_void, *mut u16, i32) -> HResult,
    set_arguments: unsafe extern "system" fn(*mut c_void, *const u16) -> HResult,
    _get_hotkey: *const c_void,
    _set_hotkey: *const c_void,
    get_show_cmd: unsafe extern "system" fn(*mut c_void, *mut i32) -> HResult,
    set_show_cmd: unsafe extern "system" fn(*mut c_void, i32) -> HResult,
    get_icon_location: unsafe extern "system" fn(*mut c_void, *mut u16, i32, *mut i32) -> HResult,
    set_icon_location: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> HResult,
    _set_relative_path: *const c_void,
    resolve: unsafe extern "system" fn(*mut c_void, *mut c_void, u32) -> HResult,
    set_path: unsafe extern "system" fn(*mut c_void, *const u16) -> HResult,
}

#[repr(C)]
#[derive(Default)]
struct StartupInfoW {
    cb: u32,
    reserved: *mut u16,
    desktop: *mut u16,
    title: *mut u16,
    x: u32,
    y: u32,
    x_size: u32,
    y_size: u32,
    x_count_chars: u32,
    y_count_chars: u32,
    fill_attribute: u32,
    flags: u32,
    show_window: u16,
    reserved2_size: u16,
    reserved2: *mut u8,
    std_input: isize,
    std_output: isize,
    std_error: isize,
}

#[repr(C)]
struct PersistFileVtable {
    _unknown: UnknownVtable,
    _get_class_id: *const c_void,
    _is_dirty: *const c_void,
    load: unsafe extern "system" fn(*mut c_void, *const u16, u32) -> HResult,
    save: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> HResult,
}

#[repr(C)]
struct PropertyStoreVtable {
    _unknown: UnknownVtable,
    _get_count: *const c_void,
    _get_at: *const c_void,
    get_value:
        unsafe extern "system" fn(*mut c_void, *const PropertyKey, *mut PropVariant) -> HResult,
    set_value:
        unsafe extern "system" fn(*mut c_void, *const PropertyKey, *const PropVariant) -> HResult,
    commit: unsafe extern "system" fn(*mut c_void) -> HResult,
}

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

#[repr(C)]
struct PropertyKey {
    fmtid: Guid,
    pid: u32,
}

#[repr(C)]
union PropVariantData {
    string: *mut u16,
    width: [usize; 2], // room and alignment for counted-array PROPVARIANT members
}

#[repr(C, align(8))]
struct PropVariant {
    vt: u16,
    reserved: [u16; 3],
    data: PropVariantData,
}

const VT_LPWSTR: u16 = 31;
const STARTF_USESHOWWINDOW: u32 = 0x0001;
const SW_SHOWMINNOACTIVE: i32 = 7;
const SW_SHOWNORMAL: i32 = 1;
const SLR_NO_UI: u32 = 0x0001;
const SLR_NOUPDATE: u32 = 0x0008;
const FOLDERID_STARTUP: Guid = Guid(
    0xb97d20bb,
    0xf46a,
    0x4c97,
    [0xba, 0x10, 0x5e, 0x36, 0x08, 0x43, 0x08, 0x54],
);
const FOLDERID_PROGRAMS: Guid = Guid(
    0xa77f5d77,
    0x2e2b,
    0x44c3,
    [0xa6, 0xa2, 0xab, 0xa6, 0x01, 0x05, 0x4a, 0x51],
);
const CLSID_SHELL_LINK: Guid = Guid(0x00021401, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
const IID_SHELL_LINK_W: Guid = Guid(0x000214f9, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
const IID_PERSIST_FILE: Guid = Guid(0x0000010b, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
const IID_PROPERTY_STORE: Guid = Guid(
    0x886d8eeb,
    0x8cf2,
    0x4446,
    [0x8d, 0x02, 0xcd, 0xba, 0x1d, 0xbd, 0xcf, 0x99],
);
const PKEY_APP_ID: PropertyKey = PropertyKey {
    fmtid: Guid(
        0x9f4c2855,
        0x9f79,
        0x4b39,
        [0xa8, 0xd0, 0xe1, 0xd4, 0x2d, 0xe1, 0xd5, 0xf3],
    ),
    pid: 5,
};

#[link(name = "shell32")]
extern "system" {
    fn SetCurrentProcessExplicitAppUserModelID(app_id: *const u16) -> HResult;
    fn SHGetKnownFolderPath(
        id: *const Guid,
        flags: u32,
        token: *mut c_void,
        path: *mut *mut u16,
    ) -> HResult;
}

#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, coinit: u32) -> HResult;
    fn CoUninitialize();
    fn CoTaskMemFree(ptr: *mut c_void);
    fn CoCreateInstance(
        clsid: *const Guid,
        outer: *mut c_void,
        context: u32,
        iid: *const Guid,
        result: *mut *mut c_void,
    ) -> HResult;
    fn PropVariantClear(value: *mut PropVariant) -> HResult;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetStartupInfoW(info: *mut StartupInfoW);
}
