//! The Windows side: Shell file operations (progress, conflicts, Recycle Bin), the native context menu, OLE
//! drag-out, clipboard, drives and type names. Everything returns plain `Result<_, String>` so the UI never has to
//! know about COM.

use super::{ClipFiles, DragOutcome, DriveInfo};
use crate::files::ops::{OpKind, OpRequest};
use std::{
    collections::HashMap,
    ffi::{c_void, OsStr},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicIsize, Ordering},
        Mutex, OnceLock,
    },
};
use windows::{
    core::{implement, w, Interface, HSTRING, PCSTR, PCWSTR},
    Win32::{
        Foundation::{BOOL, HWND, LPARAM, LRESULT, POINT, S_OK, WPARAM},
        Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW, FILE_ATTRIBUTE_NORMAL},
        System::{
            Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IDataObject, CLSCTX_ALL, COINIT_APARTMENTTHREADED},
            Diagnostics::Debug::{SetErrorMode, SEM_FAILCRITICALERRORS},
            Ole::{DoDragDrop, IDropSource, IDropSource_Impl, OleInitialize, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE},
            SystemServices::MK_LBUTTON,
        },
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_V},
            Shell::{
                DefSubclassProc, FileOperation, IContextMenu, IContextMenu2, IFileOperation, IShellFolder, IShellItem, RemoveWindowSubclass,
                SHBindToParent, SHCreateDataObject, SHCreateItemFromParsingName, SHGetFileInfoW, SHParseDisplayName, SetWindowSubclass,
                ShellExecuteExW, ShellExecuteW, CMF_EXTENDEDVERBS, CMF_NORMAL, CMINVOKECOMMANDINFO, FILEOPERATION_FLAGS, FOFX_RECYCLEONDELETE,
                FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_RENAMEONCOLLISION, SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW, SHGFI_TYPENAME,
                SHGFI_USEFILEATTRIBUTES, SHFILEINFOW,
            },
            WindowsAndMessaging::{
                CreatePopupMenu, DestroyMenu, GetCursorPos, GetForegroundWindow, SetForegroundWindow, TrackPopupMenuEx, SW_SHOWNORMAL, TPM_RETURNCMD,
                TPM_RIGHTBUTTON, WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM,
            },
        },
    },
};

type Res<T> = Result<T, String>;

fn err(e: windows::core::Error) -> String {
    e.message()
}

fn h(p: &Path) -> HSTRING {
    HSTRING::from(p.to_string_lossy().as_ref())
}

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn hwnd_of(raw: isize) -> HWND {
    HWND(raw as *mut c_void)
}

/// Initialises COM for the current thread and balances it on drop.
struct Com(bool);

impl Com {
    fn new() -> Com {
        // S_OK / S_FALSE both need a matching CoUninitialize; RPC_E_CHANGED_MODE (already set up differently) does not.
        Com(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

// ---- drives, paths, types ----------------------------------------------------------------------------------------

/// Whether the disk behind a drive letter hangs off USB, FireWire or a card reader (so it can be safely removed). Opens
/// the volume with no access rights at all: no admin prompt, and the disk itself isn't read.
fn is_external_bus(letter: char) -> bool {
    use windows::Win32::{
        Foundation::CloseHandle,
        Storage::FileSystem::{CreateFileW, BusType1394, BusTypeMmc, BusTypeSd, BusTypeUsb, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING},
        System::{
            Ioctl::{PropertyStandardQuery, StorageDeviceProperty, IOCTL_STORAGE_QUERY_PROPERTY, STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_QUERY},
            IO::DeviceIoControl,
        },
    };
    let name = wide(&format!("\\\\.\\{letter}:"));
    unsafe {
        let Ok(hnd) = CreateFileW(PCWSTR(name.as_ptr()), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), windows::Win32::Foundation::HANDLE::default()) else { return false };
        let query = STORAGE_PROPERTY_QUERY { PropertyId: StorageDeviceProperty, QueryType: PropertyStandardQuery, AdditionalParameters: [0] };
        let mut desc = STORAGE_DEVICE_DESCRIPTOR::default();
        let mut got = 0u32;
        let ok = DeviceIoControl(
            hnd,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(&query as *const _ as *const c_void),
            std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some(&mut desc as *mut _ as *mut c_void),
            std::mem::size_of::<STORAGE_DEVICE_DESCRIPTOR>() as u32,
            Some(&mut got),
            None,
        )
        .is_ok();
        let _ = CloseHandle(hnd);
        ok && [BusTypeUsb, BusType1394, BusTypeSd, BusTypeMmc].contains(&desc.BusType)
    }
}

/// Safely remove: Windows' own "Eject" from the drive's shell menu (flushes, dismounts and powers the device down,
/// with Windows' own "Safe to remove" note, or its "in use" message when something still has files open). Runs on its
/// own thread, so a busy device can't freeze Yile.
pub fn eject_drive(root: &Path) {
    let root = root.to_path_buf();
    on_own_thread(move || {
        // Yile's folder watcher lets go of the drive on its own thread, a moment after it's told to; ejecting right
        // away could find Yile itself still holding the drive.
        std::thread::sleep(std::time::Duration::from_millis(600));
        let _com = Com::new();
        unsafe {
            let pidls = parse_pidls(std::slice::from_ref(&root))?;
            let pidl = *pidls.0.first().ok_or("Couldn't find that drive.")?;
            let mut child = std::ptr::null_mut();
            let folder: IShellFolder = SHBindToParent(pidl, Some(&mut child)).map_err(err)?;
            let cm: IContextMenu = folder.GetUIObjectOf(HWND::default(), &[child as *const _], None).map_err(err)?;
            let menu = CreatePopupMenu().map_err(err)?;
            let _ = cm.QueryContextMenu(menu, 0, 1, 0x7FFF, CMF_NORMAL);
            let info = CMINVOKECOMMANDINFO { cbSize: std::mem::size_of::<CMINVOKECOMMANDINFO>() as u32, lpVerb: PCSTR(b"eject\0".as_ptr()), nShow: SW_SHOWNORMAL.0, ..Default::default() };
            let r = cm.InvokeCommand(&info);
            let _ = DestroyMenu(menu);
            r.map_err(|_| format!("Windows can't safely remove {} (it offers no Eject for it).", root.display()))
        }
    });
}

/// The taskbar Jump List (right-click Yile's taskbar button): a "Bookmarks" category with the sidebar's bookmarks.
/// Folders open in a new Yile window (`yile.exe <folder>`); bookmarked files open the way a double-click would.
/// Runs on its own thread (COM and the shell can be slow); failures are silent, the list is a convenience.
pub fn set_jump_list(items: Vec<(String, PathBuf, bool)>) {
    let _ = std::thread::Builder::new().name("yile-jumplist".into()).spawn(move || {
        let _com = Com::new();
        // Whatever goes wrong is noted in jumplist.log (next to settings.json), so a silent taskbar can be explained.
        let note = match unsafe { build_jump_list(&items) } {
            Ok(how) => format!("ok: {} bookmarks as {how}\n", items.len()),
            Err(e) => format!("failed: {e}\n"),
        };
        let _ = std::fs::write(crate::config::config_dir().join("jumplist.log"), note);
    });
}

unsafe fn build_jump_list(items: &[(String, PathBuf, bool)]) -> windows::core::Result<&'static str> {
    use windows::{
        core::{Interface, GUID, PROPVARIANT},
        Win32::{
            System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
            UI::Shell::{
                Common::{IObjectArray, IObjectCollection},
                DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW,
                PropertiesSystem::{IPropertyStore, PROPERTYKEY},
                ShellLink,
            },
        },
    };
    // PKEY_Title: the text the Jump List shows for a link.
    let title_key = PROPERTYKEY { fmtid: GUID::from_u128(0xF29F85E0_4FF9_1068_AB91_08002B27B3D9), pid: 2 };
    let exe = std::env::current_exe().map_err(|_| windows::core::Error::from_win32())?;
    let exe_w = wide(&exe.to_string_lossy());
    let list: ICustomDestinationList = CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
    let mut slots = 0u32;
    let _removed: IObjectArray = list.BeginList(&mut slots)?;
    let coll: IObjectCollection = CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
    for (name, path, is_file) in items {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let p = wide(&path.to_string_lossy());
        if *is_file {
            link.SetPath(PCWSTR(p.as_ptr()))?;
        } else {
            link.SetPath(PCWSTR(exe_w.as_ptr()))?;
            let args = wide(&format!("\"{}\"", path.to_string_lossy().trim_end_matches('\\')));
            link.SetArguments(PCWSTR(args.as_ptr()))?;
            // The ordinary folder icon (shell32 #4), so bookmarks look like folders, not like more Yiles.
            let icon = wide("%SystemRoot%\\System32\\shell32.dll");
            link.SetIconLocation(PCWSTR(icon.as_ptr()), 3)?;
        }
        let tip = wide(&path.to_string_lossy());
        link.SetDescription(PCWSTR(tip.as_ptr()))?;
        let store: IPropertyStore = link.cast()?;
        let title = PROPVARIANT::from(name.as_str());
        store.SetValue(&title_key, &title)?;
        store.Commit()?;
        coll.AddObject(&link)?;
    }
    let mut how = "nothing";
    if !items.is_empty() {
        let arr: IObjectArray = coll.cast()?;
        // A "Bookmarks" category is refused when "Show recently opened items in Jump Lists" is off in Windows'
        // Start settings (or after an entry was removed from the list by hand). Tasks are always shown, so fall back
        // to those.
        how = match list.AppendCategory(windows::core::w!("Bookmarks"), &arr) {
            Ok(()) => "the Bookmarks category",
            Err(_) => {
                list.AddUserTasks(&arr)?;
                "Tasks (Windows refused a custom category)"
            }
        };
    }
    list.CommitList()?;
    Ok(how)
}

/// Which drive letters exist (bit 0 = A:). Free to ask for: no drive is touched, so it can be polled often.
pub fn drive_mask() -> u64 {
    unsafe { GetLogicalDrives() as u64 }
}

/// How often free space and labels are refreshed when no drive came or went.
pub const DRIVES_REFRESH: std::time::Duration = std::time::Duration::from_secs(30);

pub fn list_drives() -> Vec<DriveInfo> {
    let mut out = Vec::new();
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS);
        let mask = GetLogicalDrives();
        for i in 0..26u32 {
            if mask & (1 << i) == 0 {
                continue;
            }
            let letter = (b'A' + i as u8) as char;
            let root = format!("{letter}:\\");
            let rw = wide(&root);
            let kind = GetDriveTypeW(PCWSTR(rw.as_ptr()));
            // 0 unknown, 1 no root, 4 network: never listed, never touched.
            if matches!(kind, 0 | 1 | 4) {
                continue;
            }
            let (mut free, mut total) = (0u64, 0u64);
            let _ = GetDiskFreeSpaceExW(PCWSTR(rw.as_ptr()), None, Some(&mut total), Some(&mut free));
            let mut label = [0u16; 261];
            let _ = GetVolumeInformationW(PCWSTR(rw.as_ptr()), Some(&mut label), None, None, None, None);
            let len = label.iter().position(|&c| c == 0).unwrap_or(0);
            // USB hard drives and SSDs call themselves fixed disks; their bus says otherwise.
            let removable = kind == 2 || (kind == 3 && is_external_bus(letter));
            out.push(DriveInfo { path: PathBuf::from(root), label: String::from_utf16_lossy(&label[..len]), total, free, removable, device: String::new(), mounted: true });
        }
    }
    out
}

pub fn is_network_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    if s.starts_with(r"\\?\UNC\") {
        return true;
    }
    if s.starts_with(r"\\?\") || s.starts_with(r"\\.\") {
        return false;
    }
    if s.starts_with(r"\\") {
        return true;
    }
    let b = s.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        let root = wide(&format!("{}:\\", b[0] as char));
        return unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } == 4;
    }
    false
}

pub fn type_name(ext: &str, is_dir: bool) -> String {
    if is_dir {
        return "File folder".into();
    }
    if ext.is_empty() {
        return "File".into();
    }
    static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(v) = cache.lock().unwrap().get(ext) {
        return v.clone();
    }
    let name = unsafe {
        let mut info = SHFILEINFOW::default();
        let dummy = wide(&format!("x.{ext}"));
        let r = SHGetFileInfoW(PCWSTR(dummy.as_ptr()), FILE_ATTRIBUTE_NORMAL, Some(&mut info), std::mem::size_of::<SHFILEINFOW>() as u32, SHGFI_TYPENAME | SHGFI_USEFILEATTRIBUTES);
        let len = info.szTypeName.iter().position(|&c| c == 0).unwrap_or(0);
        if r != 0 && len > 0 {
            String::from_utf16_lossy(&info.szTypeName[..len])
        } else {
            format!("{} File", ext.to_uppercase())
        }
    };
    cache.lock().unwrap().insert(ext.to_owned(), name.clone());
    name
}

// ---- opening things ----------------------------------------------------------------------------------------------

fn shell_execute(verb: PCWSTR, path: &Path) -> Res<()> {
    // Explorer starts a file with its own folder as the working directory; scripts rely on that.
    let dir = if path.is_dir() { Some(path) } else { path.parent() };
    let dir_h = dir.map(h);
    let dir_p = dir_h.as_ref().map(|d| PCWSTR(d.as_ptr())).unwrap_or(PCWSTR::null());
    let r = unsafe { ShellExecuteW(HWND::default(), verb, &h(path), PCWSTR::null(), dir_p, SW_SHOWNORMAL) };
    if r.0 as isize > 32 {
        Ok(())
    } else {
        Err(format!("Windows couldn't open {} (error {}).", path.display(), r.0 as isize))
    }
}

/// Starts a program or script with `args` (dropped files, or a link) on its command line, from its own folder, the
/// way Explorer runs an .exe or .bat that files are dropped onto. Scripts go through their file association (Python,
/// Git Bash, Lua...); .ps1 goes to PowerShell directly, as its association only opens it in Notepad.
pub fn launch_with(target: &Path, args: &[String]) -> Res<()> {
    let ext = target.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let line = crate::launch::command_line(args, &ext)?;
    let dir_h = target.parent().map(h);
    let dir_p = dir_h.as_ref().map(|d| PCWSTR(d.as_ptr())).unwrap_or(PCWSTR::null());
    let (file, params) = if ext == "ps1" {
        // What Explorer's own "Run with PowerShell" does: this process only, no profile.
        (HSTRING::from("powershell.exe"), HSTRING::from(format!("-NoProfile -ExecutionPolicy Bypass -File {} {line}", crate::launch::quote_arg(&target.to_string_lossy()))))
    } else {
        (h(target), HSTRING::from(line))
    };
    let r = unsafe { ShellExecuteW(HWND::default(), w!("open"), &file, &params, dir_p, SW_SHOWNORMAL) }.0 as isize;
    match r {
        r if r > 32 => Ok(()),
        // SE_ERR_NOASSOC / SE_ERR_ASSOCINCOMPLETE
        31 | 27 => Err(format!("No program is set up to run .{ext} files, so {} can't be started.", target.display())),
        r => Err(format!("Windows couldn't start {} (error {r}).", target.display())),
    }
}

/// Brings Yile's window to the front (restoring it first when minimized), for a path handed over by `yile --tab`
/// (Reynard, Niffler, Yarn). Windows only lets the program the user is in take the foreground, so this thread joins
/// that program's input for a moment: then SetForegroundWindow is allowed. winit's own Focus does it with a fake Alt
/// press instead, which lands in Firefox (its popup is open when its Folder button is clicked) and is unreliable; it
/// also skips a window that is still minimized. Safe to call from any thread.
pub fn raise_window() {
    #[link(name = "user32")]
    extern "system" {
        fn IsIconic(hwnd: isize) -> i32;
        fn ShowWindow(hwnd: isize, cmd: i32) -> i32;
        fn GetForegroundWindow() -> isize;
        fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
        fn AttachThreadInput(attach: u32, to: u32, on: i32) -> i32;
        fn SetForegroundWindow(hwnd: isize) -> i32;
        fn BringWindowToTop(hwnd: isize) -> i32;
        fn PeekMessageW(msg: *mut core::ffi::c_void, hwnd: isize, min: u32, max: u32, remove: u32) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    const SW_RESTORE: i32 = 9;
    const PM_NOREMOVE: u32 = 0;
    let hwnd = OUR_HWND.load(Ordering::Relaxed);
    if hwnd == 0 {
        return;
    }
    // SAFETY: plain Win32 calls on our own window handle; `msg` is big enough for a MSG.
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        let fg = GetForegroundWindow();
        if fg == hwnd {
            return;
        }
        // AttachThreadInput needs both threads to have a message queue; this call gives this one a queue.
        let mut msg = [0u64; 8];
        PeekMessageW(msg.as_mut_ptr().cast(), 0, 0, 0, PM_NOREMOVE);
        let me = GetCurrentThreadId();
        let fg_thread = if fg != 0 { GetWindowThreadProcessId(fg, std::ptr::null_mut()) } else { 0 };
        let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, 1) != 0;
        SetForegroundWindow(hwnd);
        BringWindowToTop(hwnd);
        if attached {
            AttachThreadInput(me, fg_thread, 0);
        }
    }
}

/// The main monitor's usable area (without the taskbar), in the logical points egui sizes windows in. Read before
/// the window exists, for "Start centered".
pub fn primary_work_area() -> Option<(f32, f32)> {
    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct MonitorInfo {
        size: u32,
        monitor: Rect,
        work: Rect,
        flags: u32,
    }
    #[link(name = "user32")]
    extern "system" {
        fn MonitorFromPoint(pt: Point, flags: u32) -> isize;
        fn GetMonitorInfoW(monitor: isize, info: *mut MonitorInfo) -> i32;
        fn IsProcessDPIAware() -> i32;
        fn GetDpiForSystem() -> u32;
    }
    const MONITOR_DEFAULTTOPRIMARY: u32 = 1;
    // SAFETY: plain Win32 calls; `info` is a MONITORINFO with its size set.
    unsafe {
        let monitor = MonitorFromPoint(Point { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MonitorInfo { size: std::mem::size_of::<MonitorInfo>() as u32, ..Default::default() };
        if monitor == 0 || GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        let (w, h) = ((info.work.right - info.work.left) as f32, (info.work.bottom - info.work.top) as f32);
        // Not DPI-aware yet (winit turns that on later), Windows answers in logical points already; if aware, in pixels.
        let scale = if IsProcessDPIAware() != 0 { GetDpiForSystem().max(96) as f32 / 96.0 } else { 1.0 };
        (w > 0.0 && h > 0.0).then(|| (w / scale, h / scale))
    }
}

/// Where a shortcut (.lnk) points, if that's a folder on a local drive: opening it then browses there in Yile
/// instead of starting a new Explorer or Yile window. Shortcuts to programs, files, network places or Control Panel
/// items give None and are opened as before.
pub fn shortcut_folder(path: &Path) -> Option<PathBuf> {
    let target = shortcut_target(path)?;
    (!is_network_path(&target) && target.is_dir()).then_some(target)
}

/// What a shortcut (.lnk) points to: a file or a folder. None for anything else, and for shortcuts to things that
/// aren't files (Control Panel, This PC...).
pub fn shortcut_target(path: &Path) -> Option<PathBuf> {
    use windows::Win32::{
        System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ},
        UI::Shell::{IShellLinkW, ShellLink},
    };
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
        return None;
    }
    let _com = Com::new();
    // SAFETY: COM calls on interfaces we created; `buf` is sized for the longest path Windows allows.
    let target = unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(&h(path), STGM_READ).ok()?;
        let mut buf = vec![0u16; 32768];
        link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
        // Empty: a shortcut to something that isn't a file at all (Control Panel, This PC...).
        (len > 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len])))?
    };
    Some(target)
}

pub fn open_path(path: &Path) -> Res<()> {
    shell_execute(w!("open"), path)
}

/// "Choose another app": the same Open With window Explorer shows. (The old ShellExecute "openas" verb fails on
/// Windows 10 and 11 with error 31, "no association".)
/// The "How do you want to open this file?" window. It returns at once: the window runs on a thread of its own.
pub fn open_with(path: &Path) -> Res<()> {
    let path = path.to_path_buf();
    on_own_thread(move || open_with_flags(&path, 0x1 | 0x4)); // OAIF_ALLOW_REGISTRATION | OAIF_EXEC
    Ok(())
}

/// Errors from the Open with windows (they run on their own threads), for the app to show.
static BACKGROUND_ERROR: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn take_background_error() -> Option<String> {
    BACKGROUND_ERROR.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// Windows' Open with windows belong to another program (OpenWith.exe) and the calls that show them only return once
/// they close. Made from Yile's window thread with Yile as their owner, the two waited on each other for good: the
/// dialog froze, Yile stopped drawing, and only Task Manager ended it. So they run on a thread of their own, owned by
/// nobody, and Yile's window carries on meanwhile.
fn on_own_thread(job: impl FnOnce() -> Res<()> + Send + 'static) {
    #[link(name = "user32")]
    extern "system" {
        fn AllowSetForegroundWindow(pid: u32) -> i32;
    }
    const ASFW_ANY: u32 = u32::MAX;
    // Without an owner the dialog must be allowed to come to the front by itself.
    // SAFETY: plain Win32 call.
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    let _ = std::thread::Builder::new().name("yile-open-with".into()).spawn(move || {
        if let Err(e) = job() {
            *BACKGROUND_ERROR.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
        }
    });
}

/// The undocumented interface behind Explorer's own Properties "Change…" button (Chromium uses it the same way to
/// open "Select a default app for .pdf files"). SHOpenWithDialog, whatever its flags, only got Windows 10/11's
/// "To change your default apps, go to Settings" box.
/// (In its own module only so its Windows-style method name can be allowed: the interface macro takes no other
/// attributes on the trait.)
mod open_with_launcher {
    #![allow(non_snake_case)]
    use windows::{core::PCWSTR, Win32::Foundation::HWND};

    #[windows::core::interface("6A283FE2-ECFA-4599-91C4-E80957137B26")]
    pub(super) unsafe trait IOpenWithLauncher: windows::core::IUnknown {
        pub(super) unsafe fn Launch(&self, parent: HWND, path: PCWSTR, flags: i32) -> windows::core::HRESULT;
    }
}
use open_with_launcher::IOpenWithLauncher;

/// The "Execute Unknown" class that hosts the picker: Windows names it in the registry; this is its usual value.
fn open_with_launcher_clsid() -> windows::core::GUID {
    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(key: isize, subkey: *const u16, value: *const u16, flags: u32, kind: *mut u32, data: *mut c_void, len: *mut u32) -> i32;
    }
    const HKEY_LOCAL_MACHINE: isize = 0x8000_0002_u32 as i32 as isize;
    const RRF_RT_REG_SZ: u32 = 0x2;
    let subkey = wide("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\OpenWith");
    let value = wide("OpenWithLauncher");
    let mut buf = [0u16; 64];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: the buffers outlive the call and `len` is the byte size of `buf`.
    let ok = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as *mut c_void, &mut len) } == 0;
    let parsed = ok
        .then(|| {
            let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
            let text: String = String::from_utf16_lossy(&buf[..end]).chars().filter(|c| c.is_ascii_hexdigit()).collect();
            (text.len() == 32).then(|| u128::from_str_radix(&text, 16).ok()).flatten()
        })
        .flatten();
    windows::core::GUID::from_u128(parsed.unwrap_or(0xe44e9428_bdbc_4987_a099_40dc8fd255e7))
}

/// Properties' "Change…": Windows' own "Select a default app for .jpg files" (Windows 11) / "How do you want to open
/// .jpg files from now on?" (Windows 10). Windows records the choice itself. Doesn't open the file.
pub fn change_default_app(path: &Path) -> Res<()> {
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    if ext.is_empty() {
        return Err("Files without an extension have no default app.".into());
    }
    let path = path.to_path_buf();
    // On a thread of its own and owned by nobody, like open_with (see on_own_thread).
    on_own_thread(move || {
        let _com = Com::new();
        let launched = unsafe {
            CoCreateInstance::<_, IOpenWithLauncher>(&open_with_launcher_clsid(), None, windows::Win32::System::Com::CLSCTX_LOCAL_SERVER).ok().map(|launcher| {
                let ext_w = wide(&ext);
                // 0x2004: the flags Chromium found to give exactly this dialog.
                launcher.Launch(hwnd_of(0), PCWSTR(ext_w.as_ptr()), 0x2004).is_ok()
            })
        };
        if launched == Some(true) {
            return Ok(());
        }
        // Not available (an older or trimmed Windows): the "How do you want to open this file?" picker, which also
        // opens the file once chosen.
        open_with_flags(&path, 0x1 | 0x4)
    });
    Ok(())
}

/// The name of the app that opens files of this type by default ("Photos", "Yuva"...).
pub fn default_app_name(ext: &str) -> Option<String> {
    #[link(name = "shlwapi")]
    extern "system" {
        fn AssocQueryStringW(flags: u32, kind: u32, assoc: *const u16, extra: *const u16, out: *mut u16, len: *mut u32) -> i32;
    }
    const ASSOCF_INIT_IGNOREUNKNOWN: u32 = 0x400;
    const ASSOCSTR_FRIENDLYAPPNAME: u32 = 4;
    if ext.is_empty() {
        return None;
    }
    let assoc = wide(&format!(".{ext}"));
    let mut buf = vec![0u16; 512];
    let mut len = buf.len() as u32;
    // SAFETY: the buffers outlive the call and `len` says how big `buf` is.
    let hr = unsafe { AssocQueryStringW(ASSOCF_INIT_IGNOREUNKNOWN, ASSOCSTR_FRIENDLYAPPNAME, assoc.as_ptr(), std::ptr::null(), buf.as_mut_ptr(), &mut len) };
    if hr != 0 {
        return None;
    }
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    let name = String::from_utf16_lossy(&buf[..end]).trim().to_owned();
    (!name.is_empty()).then_some(name)
}

fn open_with_flags(path: &Path, flags: u32) -> Res<()> {
    #[repr(C)]
    struct OpenAsInfo {
        file: *const u16,
        class: *const u16,
        flags: u32,
    }
    #[link(name = "shell32")]
    extern "system" {
        fn SHOpenWithDialog(hwnd: isize, info: *const OpenAsInfo) -> i32;
    }
    const CANCELLED: i32 = 0x8007_04C7_u32 as i32; // HRESULT_FROM_WIN32(ERROR_CANCELLED)

    let file = wide(&path.to_string_lossy());
    let info = OpenAsInfo { file: file.as_ptr(), class: std::ptr::null(), flags };
    let _com = Com::new();
    // SAFETY: `info` and the string it points to live until the call returns.
    // No owner window: see on_own_thread.
    let hr = unsafe { SHOpenWithDialog(0, &info) };
    if hr >= 0 || hr == CANCELLED {
        Ok(())
    } else {
        Err(format!("Windows couldn't show the Open with window for {} (0x{:08X}).", path.display(), hr as u32))
    }
}

pub fn show_properties(hwnd: isize, paths: &[PathBuf]) -> Res<()> {
    let Some(first) = paths.first() else { return Ok(()) };
    let file = h(first);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST,
        hwnd: hwnd_of(hwnd),
        lpVerb: w!("properties"),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(err)
}

pub fn terminal_here(dir: &Path) -> Res<()> {
    use std::process::Command;
    if Command::new("wt.exe").arg("-d").arg(dir).spawn().is_ok() {
        return Ok(());
    }
    // Windows' own cmd.exe by its full path, in a console of its own. ("start cmd.exe" looked in the folder being
    // opened first, so a cmd.exe lying in, say, Downloads would have run instead.)
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
    let root = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
    Command::new(root.join("System32").join("cmd.exe")).current_dir(dir).creation_flags(CREATE_NEW_CONSOLE).spawn().map(|_| ()).map_err(|e| e.to_string())
}

// ---- file operations ---------------------------------------------------------------------------------------------

/// Copy, move and delete through the Shell's IFileOperation: the same progress window, conflict prompts, long-path
/// handling and Recycle Bin as Explorer. Blocks until finished, so call it from a worker thread.
pub fn run_file_op(req: &OpRequest, hwnd: isize) -> Res<()> {
    if req.kind == OpKind::Restore {
        return restore_from_trash(&req.sources);
    }
    let _com = Com::new();
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(err)?;
        let same_dir = req.dest.as_deref().is_some_and(|d| req.sources.iter().all(|s| s.parent() == Some(d)));
        let flags: FILEOPERATION_FLAGS = match req.kind {
            OpKind::Trash => FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE,
            OpKind::Delete => FOF_NOCONFIRMATION,
            OpKind::Copy if same_dir => FOF_ALLOWUNDO | FOF_RENAMEONCOLLISION,
            _ => FOF_ALLOWUNDO,
        };
        op.SetOperationFlags(flags).map_err(err)?;
        if hwnd != 0 {
            let _ = op.SetOwnerWindow(hwnd_of(hwnd));
        }
        let dest: Option<IShellItem> = match (&req.dest, req.kind) {
            (Some(d), OpKind::Copy | OpKind::Move) => Some(SHCreateItemFromParsingName(&h(d), None).map_err(err)?),
            _ => None,
        };
        for src in &req.sources {
            let item: IShellItem = SHCreateItemFromParsingName(&h(src), None).map_err(err)?;
            match (req.kind, &dest) {
                (OpKind::Copy, Some(d)) => op.CopyItem(&item, d, PCWSTR::null(), None).map_err(err)?,
                (OpKind::Move, Some(d)) => op.MoveItem(&item, d, PCWSTR::null(), None).map_err(err)?,
                (OpKind::Trash | OpKind::Delete, _) => op.DeleteItem(&item, None).map_err(err)?,
                _ => return Err("Missing destination.".into()),
            }
        }
        op.PerformOperations().map_err(err)?;
    }
    Ok(())
}

// ---- copy engine helpers -----------------------------------------------------------------------------------------

/// `C:\very\long\path` -> `\\?\C:\very\long\path`, so paths past 260 characters work in the raw Win32 calls.
fn long_wide(p: &Path) -> Vec<u16> {
    let s = p.to_string_lossy();
    let b = s.as_bytes();
    let long = if b.len() >= 3 && b[1] == b':' && b[0].is_ascii_alphabetic() && !s.starts_with(r"\\") {
        format!(r"\\?\{}", s.replace('/', "\\"))
    } else {
        s.into_owned()
    };
    wide(&long)
}

/// Copies one file with CopyFileExW (keeps attributes, times and alternate streams; big files skip the cache so
/// they don't push everything else out of memory). `on_bytes(n)` hears about every chunk; false cancels.
pub fn copy_file_progress(src: &Path, dst: &Path, size: u64, on_bytes: &mut dyn FnMut(u64) -> bool) -> std::io::Result<()> {
    use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::{CopyFileExW, LPPROGRESS_ROUTINE_CALLBACK_REASON}};
    const COPY_FILE_FAIL_IF_EXISTS: u32 = 0x1;
    const COPY_FILE_NO_BUFFERING: u32 = 0x1000;
    const ERROR_REQUEST_ABORTED: u32 = 1235;
    struct Ctx<'a> {
        on_bytes: &'a mut dyn FnMut(u64) -> bool,
        last: i64,
    }
    unsafe extern "system" fn progress(
        _total: i64,
        transferred: i64,
        _stream_size: i64,
        _stream_done: i64,
        _stream: u32,
        _reason: LPPROGRESS_ROUTINE_CALLBACK_REASON,
        _from: HANDLE,
        _to: HANDLE,
        data: *const c_void,
    ) -> u32 {
        let ctx = &mut *(data as *mut Ctx);
        let delta = (transferred - ctx.last).max(0) as u64;
        ctx.last = transferred;
        // 0 = PROGRESS_CONTINUE, 1 = PROGRESS_CANCEL (the part file is deleted by Windows).
        if (ctx.on_bytes)(delta) {
            0
        } else {
            1
        }
    }
    let mut ctx = Ctx { on_bytes, last: 0 };
    let flags = COPY_FILE_FAIL_IF_EXISTS | if size >= 256 << 20 { COPY_FILE_NO_BUFFERING } else { 0 };
    let (from, to) = (long_wide(src), long_wide(dst));
    let result = unsafe { CopyFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), Some(progress), Some(&mut ctx as *mut Ctx as *const c_void), None, flags) };
    result.map_err(|e| {
        let code = (e.code().0 as u32) & 0xFFFF;
        if code == ERROR_REQUEST_ABORTED {
            std::io::Error::new(std::io::ErrorKind::Interrupted, "cancelled")
        } else {
            std::io::Error::from_raw_os_error(code as i32)
        }
    })
}

/// How many names (hard links) a file has.
pub fn hard_links(path: &Path) -> u64 {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION}};
    let Ok(f) = std::fs::File::open(path) else { return 1 };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: an open file's handle and a buffer of the right type.
    unsafe { GetFileInformationByHandle(HANDLE(f.as_raw_handle() as _), &mut info) }.map(|()| info.nNumberOfLinks as u64).unwrap_or(1)
}

/// Linux only (Windows asks with its own window, `change_default_app`).
pub fn set_default_app(_path: &Path, _app: &OpenWithApp) -> Res<()> {
    Err("Use Properties > Change… to set the default app.".into())
}

/// Free space (for this user) on the drive holding `path`.
pub fn free_space(path: &Path) -> Option<u64> {
    let mut free = 0u64;
    let dir = wide(&format!("{}\\", path.to_string_lossy().trim_end_matches('\\')));
    unsafe { GetDiskFreeSpaceExW(PCWSTR(dir.as_ptr()), Some(&mut free), None, None) }.is_ok().then_some(free)
}

/// Copy engine: gives a folder it made the attributes (hidden, read-only, system) and dates of the one it came from.
pub fn set_folder_like(dir: &Path, md: &std::fs::Metadata) {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::{SetFileAttributesW, FILE_FLAGS_AND_ATTRIBUTES};
    if let Ok(t) = md.modified() {
        let _ = set_folder_time(dir, t);
    }
    // Read-only, hidden, system: the ones that can be set this way and mean something on a folder.
    let attrs = md.file_attributes() & (0x1 | 0x2 | 0x4);
    if attrs != 0 {
        let p = long_wide(dir);
        let _ = unsafe { SetFileAttributesW(PCWSTR(p.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(attrs)) };
    }
}

pub fn set_folder_time(dir: &Path, t: std::time::SystemTime) -> std::io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000; // needed to open a folder
    let f = std::fs::OpenOptions::new().access_mode(FILE_WRITE_ATTRIBUTES).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(dir)?;
    f.set_times(std::fs::FileTimes::new().set_modified(t))
}

/// Whether the drive holding `path` is an SSD (no seek penalty). None when Windows won't say.
pub fn is_ssd(path: &Path) -> Option<bool> {
    use windows::Win32::{
        Foundation::CloseHandle,
        Storage::FileSystem::{CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING},
        System::{
            Ioctl::{PropertyStandardQuery, StorageDeviceSeekPenaltyProperty, DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_QUERY_PROPERTY, STORAGE_PROPERTY_QUERY},
            IO::DeviceIoControl,
        },
    };
    let key = crate::nav::drive_key(path);
    let letter = key.chars().next().filter(|c| c.is_ascii_alphabetic() && key.len() == 2)?;
    let name = wide(&format!("\\\\.\\{letter}:"));
    unsafe {
        let hnd = CreateFileW(PCWSTR(name.as_ptr()), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), windows::Win32::Foundation::HANDLE::default()).ok()?;
        let query = STORAGE_PROPERTY_QUERY { PropertyId: StorageDeviceSeekPenaltyProperty, QueryType: PropertyStandardQuery, AdditionalParameters: [0] };
        let mut desc = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
        let mut got = 0u32;
        let ok = DeviceIoControl(
            hnd,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(&query as *const _ as *const c_void),
            std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some(&mut desc as *mut _ as *mut c_void),
            std::mem::size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32,
            Some(&mut got),
            None,
        )
        .is_ok();
        let _ = CloseHandle(hnd);
        (ok && got as usize >= std::mem::size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>()).then_some(desc.IncursSeekPenalty.0 == 0)
    }
}

// ---- clipboard ---------------------------------------------------------------------------------------------------

pub fn clipboard_set(paths: &[PathBuf], cut: bool) -> Res<()> {
    use clipboard_win::{formats, Clipboard, Setter};
    let _c = Clipboard::new_attempts(10).map_err(|e| e.to_string())?;
    clipboard_win::raw::empty().map_err(|e| e.to_string())?;
    let list: Vec<String> = paths.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    formats::FileList.write_clipboard(&list).map_err(|e| e.to_string())?;
    if let Some(fmt) = clipboard_win::register_format("Preferred DropEffect") {
        let effect: u32 = if cut { 2 } else { 5 };
        let _ = clipboard_win::raw::set_without_clear(fmt.get(), &effect.to_le_bytes());
    }
    Ok(())
}

pub fn clipboard_get() -> Option<ClipFiles> {
    use clipboard_win::{formats, Clipboard, Getter};
    let _c = Clipboard::new_attempts(10).ok()?;
    let mut list: Vec<String> = Vec::new();
    formats::FileList.read_clipboard(&mut list).ok()?;
    let mut cut = false;
    if let Some(fmt) = clipboard_win::register_format("Preferred DropEffect") {
        if clipboard_win::is_format_avail(fmt.get()) {
            let mut buf = Vec::new();
            if clipboard_win::raw::get_vec(fmt.get(), &mut buf).is_ok() && buf.len() >= 4 {
                cut = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) & 2 != 0;
            }
        }
    }
    let paths: Vec<PathBuf> = list.into_iter().map(PathBuf::from).collect();
    (!paths.is_empty()).then_some(ClipFiles { paths, cut })
}

pub fn clipboard_has_files() -> bool {
    clipboard_win::is_format_avail(15) // CF_HDROP
}

pub fn clipboard_clear() {
    if let Ok(_c) = clipboard_win::Clipboard::new_attempts(5) {
        let _ = clipboard_win::raw::empty();
    }
}

// ---- keyboard ----------------------------------------------------------------------------------------------------

static OUR_HWND: AtomicIsize = AtomicIsize::new(0);
static V_WAS_DOWN: AtomicBool = AtomicBool::new(false);

/// egui doesn't report Ctrl+V when the clipboard holds files rather than text, so watch the keys directly. Only
/// counts while our window is the foreground one.
pub fn paste_key_edge() -> bool {
    unsafe {
        let ours = OUR_HWND.load(Ordering::Relaxed);
        if ours == 0 || GetForegroundWindow().0 as isize != ours {
            V_WAS_DOWN.store(false, Ordering::Relaxed);
            return false;
        }
        let down = GetAsyncKeyState(VK_CONTROL.0 as i32) < 0 && GetAsyncKeyState(VK_V.0 as i32) < 0;
        let was = V_WAS_DOWN.swap(down, Ordering::Relaxed);
        down && !was
    }
}

pub fn window_hwnd(frame: &eframe::Frame) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let id = frame.window_handle().ok().and_then(|h| match h.as_raw() {
        RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
        _ => None,
    });
    let id = id.unwrap_or(0);
    OUR_HWND.store(id, Ordering::Relaxed);
    id
}

// ---- dialogs -----------------------------------------------------------------------------------------------------

/// Find this process's window titled `title` (a dialog) and make Yile's window its owner, like a normal dialog: it
/// stays above Yile, minimises with it and can't get lost behind it. True when it is owned (now or already).
pub fn adopt_dialog(title: &str) -> bool {
    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(callback: unsafe extern "system" fn(isize, isize) -> i32, lparam: isize) -> i32;
        fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
        fn GetWindowTextW(hwnd: isize, buffer: *mut u16, max: i32) -> i32;
        fn GetWindow(hwnd: isize, command: u32) -> isize;
        fn SetWindowLongPtrW(hwnd: isize, index: i32, value: isize) -> isize;
    }
    const GW_OWNER: u32 = 4;
    const GWLP_HWNDPARENT: i32 = -8;

    struct Search {
        pid: u32,
        title: Vec<u16>,
        main: isize,
        found: Option<isize>,
    }

    unsafe extern "system" fn visit(hwnd: isize, lparam: isize) -> i32 {
        let search = &mut *(lparam as *mut Search);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != search.pid || hwnd == search.main {
            return 1;
        }
        let mut buffer = [0u16; 256];
        let len = GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32).max(0) as usize;
        if buffer[..len.min(buffer.len())] == search.title[..] {
            search.found = Some(hwnd);
            return 0;
        }
        1
    }

    let main = OUR_HWND.load(Ordering::Relaxed);
    if main == 0 {
        return false;
    }
    let mut search = Search { pid: std::process::id(), title: title.encode_utf16().collect(), main, found: None };
    // SAFETY: plain Win32 calls on this process's windows; `search` outlives the EnumWindows call using it.
    unsafe {
        EnumWindows(visit, &mut search as *mut Search as isize);
        let Some(dialog) = search.found else {
            return false;
        };
        if GetWindow(dialog, GW_OWNER) != main {
            // For a top-level window this sets the owner, not a parent.
            SetWindowLongPtrW(dialog, GWLP_HWNDPARENT, main);
        }
    }
    true
}

// ---- choosing a picture -----------------------------------------------------------------------------------------

/// The standard Open window, filtered to pictures. Blocks until closed, so call it from a worker thread; it is owned
/// by Yile's window (which it keeps disabled meanwhile). `Ok(None)` = cancelled.
pub fn pick_picture(title: &str, start_dir: Option<&Path>) -> Res<Option<PathBuf>> {
    #[repr(C)]
    struct OpenFileNameW {
        struct_size: u32,
        owner: isize,
        instance: isize,
        filter: *const u16,
        custom_filter: *mut u16,
        max_custom_filter: u32,
        filter_index: u32,
        file: *mut u16,
        max_file: u32,
        file_title: *mut u16,
        max_file_title: u32,
        initial_dir: *const u16,
        title: *const u16,
        flags: u32,
        file_offset: u16,
        file_extension: u16,
        def_ext: *const u16,
        cust_data: isize,
        hook: *mut c_void,
        template_name: *const u16,
        reserved_ptr: *mut c_void,
        reserved: u32,
        flags_ex: u32,
    }
    #[link(name = "comdlg32")]
    extern "system" {
        fn GetOpenFileNameW(ofn: *mut OpenFileNameW) -> i32;
        fn CommDlgExtendedError() -> u32;
    }
    const OFN_HIDEREADONLY: u32 = 0x4;
    const OFN_NOCHANGEDIR: u32 = 0x8;
    const OFN_PATHMUSTEXIST: u32 = 0x800;
    const OFN_FILEMUSTEXIST: u32 = 0x1000;
    const OFN_EXPLORER: u32 = 0x80000;

    // "name\0pattern\0name\0pattern\0\0"
    let patterns: Vec<String> = crate::foldericons::PICTURE_EXTS.iter().map(|e| format!("*.{e}")).collect();
    let filter_text = format!("Pictures ({})\0{}\0All files\0*.*\0\0", patterns.join(", "), patterns.join(";"));
    let filter: Vec<u16> = filter_text.encode_utf16().collect();
    let title_w = wide(title);
    let start = start_dir.map(|d| wide(&d.to_string_lossy()));
    let mut file = vec![0u16; 32_768];
    let mut ofn = OpenFileNameW {
        struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
        owner: OUR_HWND.load(Ordering::Relaxed),
        instance: 0,
        filter: filter.as_ptr(),
        custom_filter: std::ptr::null_mut(),
        max_custom_filter: 0,
        filter_index: 1,
        file: file.as_mut_ptr(),
        max_file: file.len() as u32,
        file_title: std::ptr::null_mut(),
        max_file_title: 0,
        initial_dir: start.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
        title: title_w.as_ptr(),
        flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR,
        file_offset: 0,
        file_extension: 0,
        def_ext: std::ptr::null(),
        cust_data: 0,
        hook: std::ptr::null_mut(),
        template_name: std::ptr::null(),
        reserved_ptr: std::ptr::null_mut(),
        reserved: 0,
        flags_ex: 0,
    };
    let _com = Com::new();
    // SAFETY: every pointer in `ofn` points at a buffer that lives until the call returns.
    let ok = unsafe { GetOpenFileNameW(&mut ofn) };
    if ok != 0 {
        let len = file.iter().position(|&c| c == 0).unwrap_or(file.len());
        return Ok(Some(PathBuf::from(String::from_utf16_lossy(&file[..len]))));
    }
    // Zero from CommDlgExtendedError means the person cancelled.
    match unsafe { CommDlgExtendedError() } {
        0 => Ok(None),
        code => Err(format!("Windows couldn't show the Open window (error 0x{code:04X}).")),
    }
}

// ---- fonts -------------------------------------------------------------------------------------------------------

/// Use Segoe UI (what Explorer uses) plus system fallbacks for CJK, so file names in any script render.
pub fn install_fonts(ctx: &eframe::egui::Context) {
    use eframe::egui::{FontData, FontDefinitions, FontFamily};
    let mut fonts = FontDefinitions::default();
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let dir = Path::new(&windir).join("Fonts");
    // Segoe UI is the main font: the fallbacks are lined up on its baseline (see fontfix.rs).
    let main = std::fs::read(dir.join("segoeui.ttf")).ok();
    let mut add = |key: &str, file: &str, first: bool| {
        if let Ok(bytes) = std::fs::read(dir.join(file)) {
            let shift = match (&main, first) {
                (Some(main), false) => crate::fontfix::baseline_shift(main, 0, &bytes, 0).unwrap_or(0.0),
                _ => 0.0,
            };
            let mut data = FontData::from_owned(bytes);
            data.tweak.y_offset_factor = shift;
            fonts.font_data.insert(key.to_owned(), std::sync::Arc::new(data));
            if let Some(fam) = fonts.families.get_mut(&FontFamily::Proportional) {
                if first {
                    fam.insert(0, key.to_owned());
                } else {
                    fam.push(key.to_owned());
                }
            }
        }
    };
    add("segoe", "segoeui.ttf", true);
    add("segoe-symbols", "seguisym.ttf", false);
    add("jp", "YuGothR.ttc", false);
    add("zh", "msyh.ttc", false);
    add("ko", "malgun.ttf", false);
    ctx.set_fonts(fonts);
}

// ---- native context menu -----------------------------------------------------------------------------------------

struct Pidls(Vec<*mut windows::Win32::UI::Shell::Common::ITEMIDLIST>);

impl Drop for Pidls {
    fn drop(&mut self) {
        for p in &self.0 {
            unsafe { CoTaskMemFree(Some(*p as *const c_void)) };
        }
    }
}

fn parse_pidls(paths: &[PathBuf]) -> Res<Pidls> {
    let mut list = Pidls(Vec::new());
    for p in paths {
        let mut pidl = std::ptr::null_mut();
        unsafe { SHParseDisplayName(&h(p), None, &mut pidl, 0, None) }.map_err(err)?;
        list.0.push(pidl);
    }
    Ok(list)
}

unsafe extern "system" fn menu_subclass(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, data: usize) -> LRESULT {
    if matches!(msg, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM) && data != 0 {
        let cm = &*(data as *const IContextMenu2);
        let mut result = LRESULT(0);
        let _ = cm.HandleMenuMsg2_compat(msg, wp, lp, &mut result);
        return result;
    }
    DefSubclassProc(hwnd, msg, wp, lp)
}

trait HandleCompat {
    unsafe fn HandleMenuMsg2_compat(&self, msg: u32, wp: WPARAM, lp: LPARAM, out: &mut LRESULT) -> windows::core::Result<()>;
}

impl HandleCompat for IContextMenu2 {
    unsafe fn HandleMenuMsg2_compat(&self, msg: u32, wp: WPARAM, lp: LPARAM, out: &mut LRESULT) -> windows::core::Result<()> {
        *out = LRESULT(0);
        self.HandleMenuMsg(msg, wp, lp)
    }
}

/// The real Explorer context menu (7-Zip, Git, "Send to", "Open with"...) for the given items, shown at the pointer.
pub fn native_menu(hwnd: isize, paths: &[PathBuf], extended: bool) -> Res<()> {
    let _com = Com::new();
    if paths.is_empty() {
        return Ok(());
    }
    unsafe {
        let pidls = parse_pidls(paths)?;
        let mut children: Vec<*const windows::Win32::UI::Shell::Common::ITEMIDLIST> = Vec::new();
        let mut folder: Option<IShellFolder> = None;
        for pidl in &pidls.0 {
            let mut child = std::ptr::null_mut();
            let f: IShellFolder = SHBindToParent(*pidl, Some(&mut child)).map_err(err)?;
            if folder.is_none() {
                folder = Some(f);
            }
            children.push(child);
        }
        let folder = folder.ok_or("No items.")?;
        let wnd = hwnd_of(hwnd);
        let cm: IContextMenu = folder.GetUIObjectOf(wnd, &children, None).map_err(err)?;
        let menu = CreatePopupMenu().map_err(err)?;
        let flags = CMF_NORMAL | if extended { CMF_EXTENDEDVERBS } else { 0 };
        cm.QueryContextMenu(menu, 0, 1, 0x7FFF, flags).map_err(err)?;
        let cm2: Option<IContextMenu2> = cm.cast().ok();
        let data = cm2.as_ref().map(|c| c as *const IContextMenu2 as usize).unwrap_or(0);
        let _ = SetWindowSubclass(wnd, Some(menu_subclass), 1, data);
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(wnd);
        let cmd = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, pt.x, pt.y, wnd, None);
        let _ = RemoveWindowSubclass(wnd, Some(menu_subclass), 1);
        if cmd.0 > 0 {
            let info = CMINVOKECOMMANDINFO {
                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFO>() as u32,
                hwnd: wnd,
                lpVerb: PCSTR((cmd.0 - 1) as usize as *const u8),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            cm.InvokeCommand(&info).map_err(err)?;
        }
        let _ = DestroyMenu(menu);
    }
    Ok(())
}

// ---- drag out to other applications ------------------------------------------------------------------------------

#[implement(IDropSource)]
struct DropSource;

/// Is the primary mouse button really held right now? OLE's key state can lag behind just after the window was
/// brought back, which ended a fresh drag on the spot.
fn primary_button_down() -> bool {
    use windows::Win32::UI::{Input::KeyboardAndMouse::{VK_LBUTTON, VK_RBUTTON}, WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON}};
    unsafe {
        let key = if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_RBUTTON } else { VK_LBUTTON };
        (GetAsyncKeyState(key.0 as i32) as u16 & 0x8000) != 0
    }
}

/// The drag label as a bitmap for the shell's drag image: white text on an accent pill, with a transparent margin
/// so it sits below-right of the cursor (where the in-window label sits).
fn drag_label_image(label: &str, accent: [u8; 3]) -> Option<windows::Win32::UI::Shell::SHDRAGIMAGE> {
    use windows::Win32::{
        Foundation::{COLORREF, RECT, SIZE},
        Graphics::Gdi::{
            CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW, GdiFlush, GetDC, GetDeviceCaps, ReleaseDC,
            SelectObject, SetBkMode, SetTextColor, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, DT_CALCRECT,
            DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, FW_SEMIBOLD, HDC, HGDIOBJ, LOGPIXELSY, TRANSPARENT,
        },
        UI::Shell::SHDRAGIMAGE,
    };
    if label.is_empty() {
        return None;
    }
    unsafe {
        let screen = GetDC(HWND::default());
        let dpi = GetDeviceCaps(screen, LOGPIXELSY).max(96);
        ReleaseDC(HWND::default(), screen);
        let scale = dpi as f32 / 96.0;
        let px = |v: f32| (v * scale).round() as i32;

        let dc = CreateCompatibleDC(HDC::default());
        if dc.is_invalid() {
            return None;
        }
        let font = CreateFontW(-px(14.0), 0, 0, 0, FW_SEMIBOLD.0 as i32, 0, 0, 0, 1, 0, 0, ANTIALIASED_QUALITY.0 as u32, 0, w!("Segoe UI"));
        let old_font = SelectObject(dc, HGDIOBJ::from(font));
        let mut text: Vec<u16> = label.chars().take(80).collect::<String>().encode_utf16().collect();
        let mut measure = RECT::default();
        DrawTextW(dc, &mut text, &mut measure, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
        let (pad_x, pad_y, margin) = (px(10.0), px(6.0), px(16.0));
        let pill_w = (measure.right - measure.left) + pad_x * 2;
        let pill_h = (measure.bottom - measure.top) + pad_y * 2;
        let (w, h) = (margin + pill_w, margin + pill_h);

        let mut info = BITMAPINFO::default();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            // Negative: rows from the top down.
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, windows::Win32::Foundation::HANDLE::default(), 0) else {
            SelectObject(dc, old_font);
            let _ = DeleteObject(HGDIOBJ::from(font));
            let _ = DeleteDC(dc);
            return None;
        };
        if bits.is_null() {
            let _ = DeleteObject(HGDIOBJ::from(bitmap));
            SelectObject(dc, old_font);
            let _ = DeleteObject(HGDIOBJ::from(font));
            let _ = DeleteDC(dc);
            return None;
        }
        let old_bitmap = SelectObject(dc, HGDIOBJ::from(bitmap));
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);

        // The pill with rounded corners (BGRA, opaque), everything else fully transparent.
        let radius = px(6.0) as f32;
        let inside = |x: i32, y: i32| -> bool {
            let (lx, ly) = ((x - margin) as f32 + 0.5, (y - margin) as f32 + 0.5);
            if lx < 0.0 || ly < 0.0 || lx > pill_w as f32 || ly > pill_h as f32 {
                return false;
            }
            let cx = lx.clamp(radius, pill_w as f32 - radius);
            let cy = ly.clamp(radius, pill_h as f32 - radius);
            (lx - cx).powi(2) + (ly - cy).powi(2) <= radius * radius
        };
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                if inside(x, y) {
                    pixels[i] = accent[2];
                    pixels[i + 1] = accent[1];
                    pixels[i + 2] = accent[0];
                    pixels[i + 3] = 255;
                } else {
                    pixels[i..i + 4].copy_from_slice(&[0, 0, 0, 0]);
                }
            }
        }
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00FF_FFFF));
        let mut where_ = RECT { left: margin + pad_x, top: margin + pad_y, right: w - pad_x, bottom: h - pad_y };
        DrawTextW(dc, &mut text, &mut where_, DT_LEFT | DT_SINGLELINE | DT_NOPREFIX);
        let _ = GdiFlush();
        // GDI text clears the alpha byte of the pixels it touches: make the pill opaque again.
        for y in 0..h {
            for x in 0..w {
                if inside(x, y) {
                    pixels[((y * w + x) * 4 + 3) as usize] = 255;
                }
            }
        }
        SelectObject(dc, old_bitmap);
        SelectObject(dc, old_font);
        let _ = DeleteObject(HGDIOBJ::from(font));
        let _ = DeleteDC(dc);
        Some(SHDRAGIMAGE { sizeDragImage: SIZE { cx: w, cy: h }, ptOffset: POINT { x: 0, y: 0 }, hbmpDragImage: bitmap, crColorKey: COLORREF(0xFFFF_FFFF) })
    }
}

impl IDropSource_Impl for DropSource_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS) -> windows::core::HRESULT {
        // Right-click toggles copy / move (see the toggle module below).
        toggle::query(keys.0);
        if escape.as_bool() {
            windows::Win32::Foundation::DRAGDROP_S_CANCEL
        } else if keys.0 & MK_LBUTTON.0 == 0 && !primary_button_down() {
            windows::Win32::Foundation::DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }

    fn GiveFeedback(&self, effect: DROPEFFECT) -> windows::core::HRESULT {
        // Remember what the target would do on its own.
        toggle::feedback(effect.0);
        windows::Win32::Foundation::DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// How a right-click during a drag-out toggles copy / move: 0 off, 1 thread state, 2 key injection.
pub fn set_drag_toggle(mode: u8) {
    toggle::MODE.store(mode, std::sync::atomic::Ordering::Relaxed);
}

// Right-click copy/move toggle while dragging out (the same as Yuva's).
//
// The drop source cannot choose the effect itself: Explorer picks it from the Ctrl/Shift state it is handed
// (Ctrl = copy, Shift = move). So a right-click "flips" what the target would do by faking the opposite modifier:
//   natural copy         -> forced move (Shift)
//   natural move/unknown -> forced copy (Ctrl)
// A second right-click returns to the target's own choice.
// Mode 1 edits this thread's keyboard-state table; mode 2 holds down a real key.
mod toggle {
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering::Relaxed};

    #[link(name = "user32")]
    extern "system" {
        fn GetKeyboardState(state: *mut u8) -> i32;
        fn SetKeyboardState(state: *const u8) -> i32;
        fn GetAsyncKeyState(vk: i32) -> i16;
        fn keybd_event(vk: u8, scan: u8, flags: u32, extra: usize);
    }

    pub(super) static MODE: AtomicU8 = AtomicU8::new(1);

    const MK_RBUTTON_BIT: u32 = 0x0002;
    const EFFECT_COPY: u32 = 1;
    const KEYEVENTF_KEYUP: u32 = 0x0002;
    const VK_SHIFT: u8 = 0x10;
    const VK_CONTROL: u8 = 0x11;
    const SHIFT_KEYS: [u8; 3] = [0x10, 0xA0, 0xA1];
    const CTRL_KEYS: [u8; 3] = [0x11, 0xA2, 0xA3];

    static RBUTTON_WAS_DOWN: AtomicBool = AtomicBool::new(false);
    static LAST_EFFECT: AtomicU32 = AtomicU32::new(0);
    // 0 = none, 1 = force copy (Ctrl), 2 = force move (Shift).
    static FORCE: AtomicU32 = AtomicU32::new(0);
    // Which key mode 2 is holding down: 0 = none, 1 = Ctrl, 2 = Shift.
    static INJECTED: AtomicU32 = AtomicU32::new(0);
    static EDITED: AtomicBool = AtomicBool::new(false);

    /// Right-clicked inside Yile already: flips as soon as a target says what it would do on its own.
    static FLIP_FIRST: AtomicBool = AtomicBool::new(false);

    /// Reset before a drag starts; `end` after it finished. `flipped`: a right-click inside the window goes along.
    pub(super) fn begin(flipped: bool) {
        FLIP_FIRST.store(flipped, Relaxed);
        RBUTTON_WAS_DOWN.store(false, Relaxed);
        LAST_EFFECT.store(0, Relaxed);
        FORCE.store(0, Relaxed);
        INJECTED.store(0, Relaxed);
        EDITED.store(false, Relaxed);
    }

    pub(super) fn end() {
        FORCE.store(0, Relaxed);
        RBUTTON_WAS_DOWN.store(false, Relaxed);
        release();
    }

    /// What the target chose on its own (only while we are not forcing).
    pub(super) fn feedback(effect: u32) {
        if FORCE.load(Relaxed) == 0 {
            LAST_EFFECT.store(effect & 3, Relaxed);
        }
    }

    /// Called on every QueryContinueDrag with the current button state.
    pub(super) fn query(keys: u32) {
        let mode = MODE.load(Relaxed);
        if mode == 0 {
            return;
        }
        let down = keys & MK_RBUTTON_BIT != 0;
        let was_down = RBUTTON_WAS_DOWN.swap(down, Relaxed);
        let first = LAST_EFFECT.load(Relaxed) != 0 && FLIP_FIRST.swap(false, Relaxed);
        if (down && !was_down) != first {
            let next = if FORCE.load(Relaxed) != 0 {
                0
            } else if LAST_EFFECT.load(Relaxed) == EFFECT_COPY {
                2
            } else {
                1
            };
            FORCE.store(next, Relaxed);
        }
        match FORCE.load(Relaxed) {
            1 => apply(mode, true, false),
            2 => apply(mode, false, true),
            _ => release(),
        }
    }

    fn async_down(vk: u8) -> bool {
        // SAFETY: plain Win32 query.
        unsafe { GetAsyncKeyState(vk as i32) < 0 }
    }

    fn set_bits(state: &mut [u8; 256], keys: &[u8; 3], on: bool) {
        for &vk in keys {
            if on {
                state[vk as usize] |= 0x80;
            } else {
                state[vk as usize] &= !0x80;
            }
        }
    }

    fn apply(mode: u8, want_ctrl: bool, want_shift: bool) {
        if mode == 1 {
            // Mode 1: edit this thread's keyboard-state table.
            let mut state = [0u8; 256];
            // SAFETY: the buffer is the 256 bytes these calls expect.
            unsafe {
                if GetKeyboardState(state.as_mut_ptr()) != 0 {
                    set_bits(&mut state, &CTRL_KEYS, want_ctrl);
                    set_bits(&mut state, &SHIFT_KEYS, want_shift);
                    SetKeyboardState(state.as_ptr());
                    EDITED.store(true, Relaxed);
                }
            }
            return;
        }
        // Mode 2: hold down a real Ctrl or Shift key.
        let (code, vk, other) = if want_ctrl { (1, VK_CONTROL, VK_SHIFT) } else { (2, VK_SHIFT, VK_CONTROL) };
        if INJECTED.load(Relaxed) == code {
            return;
        }
        release_injected();
        // Never fight a key that is physically held (Ctrl+Shift would make Explorer create a shortcut).
        if async_down(other) || async_down(vk) {
            return;
        }
        // SAFETY: plain Win32 call.
        unsafe { keybd_event(vk, 0, 0, 0) };
        INJECTED.store(code, Relaxed);
    }

    fn release_injected() {
        let vk = match INJECTED.swap(0, Relaxed) {
            1 => VK_CONTROL,
            2 => VK_SHIFT,
            _ => return,
        };
        // SAFETY: plain Win32 call.
        unsafe { keybd_event(vk, 0, KEYEVENTF_KEYUP, 0) };
    }

    /// Undo whatever we did to the keyboard state.
    fn release() {
        release_injected();
        if EDITED.swap(false, Relaxed) {
            let mut state = [0u8; 256];
            // SAFETY: the buffer is the 256 bytes these calls expect.
            unsafe {
                if GetKeyboardState(state.as_mut_ptr()) != 0 {
                    set_bits(&mut state, &CTRL_KEYS, false);
                    set_bits(&mut state, &SHIFT_KEYS, false);
                    // Put back what is really held down.
                    for keys in [&CTRL_KEYS, &SHIFT_KEYS] {
                        for &vk in keys.iter() {
                            if async_down(vk) {
                                state[vk as usize] |= 0x80;
                            }
                        }
                    }
                    SetKeyboardState(state.as_ptr());
                }
            }
        }
    }
}

/// Starts a real OLE drag of `paths` (Explorer, browsers, chat apps... can accept the drop). Blocks until it ends.
pub fn native_drag(_hwnd: isize, paths: &[PathBuf], label: &str, accent: [u8; 3], flipped: bool) -> Res<DragOutcome> {
    unsafe {
        let _ = OleInitialize(None);
        let pidls = parse_pidls(paths)?;
        // Parent folder + child IDs is the form Explorer expects; it lets the target tell "same drive" from "other
        // drive", so a plain drag moves and Ctrl/Shift pick copy/move like in Explorer.
        let mut children: Vec<*const windows::Win32::UI::Shell::Common::ITEMIDLIST> = Vec::new();
        for pidl in &pidls.0 {
            let mut child = std::ptr::null_mut();
            let _folder: IShellFolder = SHBindToParent(*pidl, Some(&mut child)).map_err(err)?;
            children.push(child);
        }
        let parent = parse_pidls(&[paths[0].parent().map(Path::to_path_buf).unwrap_or_default()])?;
        let data: IDataObject = SHCreateDataObject(Some(parent.0[0] as *const _), Some(&children), None::<&IDataObject>).map_err(err)?;
        let source: IDropSource = DropSource.into();
        // The "2 items" label that follows the cursor inside Yile can't leave the window, so outside it Windows
        // carries the same label as its own drag image (shown over Explorer, the desktop and other apps that
        // support drag images), next to the cursor like Explorer's.
        if let Some(img) = drag_label_image(label, accent) {
            let helper: Option<windows::Win32::UI::Shell::IDragSourceHelper> =
                CoCreateInstance(&windows::Win32::UI::Shell::CLSID_DragDropHelper, None, CLSCTX_ALL).ok();
            // On success the helper owns the bitmap; otherwise it's ours to free.
            if !helper.is_some_and(|helper| helper.InitializeFromBitmap(&img, &data).is_ok()) {
                let _ = windows::Win32::Graphics::Gdi::DeleteObject(windows::Win32::Graphics::Gdi::HGDIOBJ::from(img.hbmpDragImage));
            }
        }
        let mut effect = DROPEFFECT(0);
        OWN_DRAG.store(true, Ordering::Relaxed);
        toggle::begin(flipped);
        let hr = DoDragDrop(&data, &source, DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK, &mut effect);
        OWN_DRAG.store(false, Ordering::Relaxed);
        toggle::end();
        if hr == windows::Win32::Foundation::DRAGDROP_S_DROP {
            Ok(if effect == DROPEFFECT_MOVE {
                DragOutcome::Moved
            } else if effect == DROPEFFECT_LINK {
                DragOutcome::Linked
            } else if effect == DROPEFFECT_COPY {
                DragOutcome::Copied
            } else {
                DragOutcome::Cancelled
            })
        } else {
            Ok(DragOutcome::Cancelled)
        }
    }
}

// ---- drops from other applications -------------------------------------------------------------------------------

use super::{ExtDragInfo, ExtEvent};
use windows::Win32::{
    Foundation::POINTL,
    Graphics::Gdi::ScreenToClient,
    System::{
        Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL},
        Ole::{IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, CF_HDROP},
        SystemServices::{MK_CONTROL, MK_SHIFT, MODIFIERKEYS_FLAGS},
    },
    UI::Shell::{DragQueryFileW, HDROP},
};

#[derive(Default)]
struct Ext {
    events: Vec<ExtEvent>,
    copy: bool,
    /// The pointer is over a program that would be started with the files: answer Copy, never Move.
    launch: bool,
    accept: bool,
    paths: Vec<PathBuf>,
    is_url: bool,
}

static EXT: Mutex<Ext> = Mutex::new(Ext { events: Vec::new(), copy: false, launch: false, accept: false, paths: Vec::new(), is_url: false });
static EXT_HWND: AtomicIsize = AtomicIsize::new(0);
static EXT_WAKE: OnceLock<crate::files::scan::Wake> = OnceLock::new();

fn reg_format(name: PCWSTR) -> u16 {
    unsafe { windows::Win32::System::DataExchange::RegisterClipboardFormatW(name) as u16 }
}

fn has_format(data: &IDataObject, cf: u16) -> bool {
    let fmt = FORMATETC { cfFormat: cf, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
    unsafe { data.QueryGetData(&fmt) }.is_ok()
}

unsafe fn hdrop_paths(data: &IDataObject) -> Vec<PathBuf> {
    let fmt = FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
    let Ok(mut stg) = data.GetData(&fmt) else { return Vec::new() };
    let hdrop = HDROP(stg.u.hGlobal.0);
    let n = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
    let mut out = Vec::new();
    for i in 0..n {
        let len = DragQueryFileW(hdrop, i, None);
        let mut buf = vec![0u16; len as usize + 1];
        DragQueryFileW(hdrop, i, Some(&mut buf));
        out.push(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])));
    }
    ReleaseStgMedium(&mut stg);
    out
}

/// A web link from a browser drag (several formats are tried).
unsafe fn url_text(data: &IDataObject) -> Option<String> {
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    let candidates: [(u16, bool); 3] = [(reg_format(w!("UniformResourceLocatorW")), true), (13, true), (reg_format(w!("UniformResourceLocator")), false)];
    for (cf, wide_text) in candidates {
        let fmt = FORMATETC { cfFormat: cf, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
        let Ok(mut stg) = data.GetData(&fmt) else { continue };
        let hg = stg.u.hGlobal;
        let ptr = GlobalLock(hg);
        let mut text = None;
        if !ptr.is_null() {
            text = Some(if wide_text {
                let p = ptr as *const u16;
                let mut n = 0;
                while *p.add(n) != 0 && n < 8192 {
                    n += 1;
                }
                String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
            } else {
                let p = ptr as *const u8;
                let mut n = 0;
                while *p.add(n) != 0 && n < 8192 {
                    n += 1;
                }
                String::from_utf8_lossy(std::slice::from_raw_parts(p, n)).into_owned()
            });
            let _ = GlobalUnlock(hg);
        }
        ReleaseStgMedium(&mut stg);
        if let Some(t) = text {
            let t = t.lines().next().unwrap_or("").trim().to_owned();
            if t.starts_with("http://") || t.starts_with("https://") {
                return Some(t);
            }
        }
    }
    None
}

/// The page a link was dragged from: browsers put it in the "SourceURL:" line of their "HTML Format" data.
unsafe fn drag_source_page(data: &IDataObject) -> Option<String> {
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    let fmt = FORMATETC { cfFormat: reg_format(w!("HTML Format")), ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
    let mut stg = data.GetData(&fmt).ok()?;
    let hg = stg.u.hGlobal;
    let ptr = GlobalLock(hg) as *const u8;
    let mut out = None;
    if !ptr.is_null() {
        // The header is near the start; no need to read a whole page.
        let len = GlobalSize(hg).min(4096);
        let bytes = std::slice::from_raw_parts(ptr, len);
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(len);
        out = crate::urldrop::source_url_from_cf_html(&String::from_utf8_lossy(&bytes[..end]));
        let _ = GlobalUnlock(hg);
    }
    ReleaseStgMedium(&mut stg);
    out
}

/// Files offered as "virtual files": a list of names (FileGroupDescriptorW) and each file's bytes (FileContents),
/// handed over on request. Firefox and Chrome do this for a dragged picture (the picture they already have, so nothing
/// is downloaded again, and sites that only serve their files to the browser work), as do Outlook and others. Written
/// into a private folder like `stage`. A browser link comes this way as a lone .url shortcut: that one is left to the
/// link download instead (None).
unsafe fn virtual_files(data: &IDataObject) -> Option<Vec<PathBuf>> {
    use windows::Win32::System::Com::TYMED_ISTREAM;
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows::Win32::UI::Shell::{FD_FILESIZE, FILEDESCRIPTORW, FILEGROUPDESCRIPTORW};
    let fmt = FORMATETC { cfFormat: reg_format(w!("FileGroupDescriptorW")), ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
    let mut stg = data.GetData(&fmt).ok()?;
    let hg = stg.u.hGlobal;
    let group = GlobalLock(hg) as *const FILEGROUPDESCRIPTORW;
    // (name, is a folder, size if known)
    let mut items: Vec<(String, bool, Option<usize>)> = Vec::new();
    if !group.is_null() {
        let n = std::ptr::read_unaligned(std::ptr::addr_of!((*group).cItems)) as usize;
        let first = std::ptr::addr_of!((*group).fgd) as *const FILEDESCRIPTORW;
        for i in 0..n.min(1000) {
            let d: FILEDESCRIPTORW = std::ptr::read_unaligned(first.add(i));
            let name_buf = d.cFileName;
            let len = name_buf.iter().position(|&c| c == 0).unwrap_or(name_buf.len());
            let name = String::from_utf16_lossy(&name_buf[..len]);
            let flags = d.dwFlags;
            let size = (flags & FD_FILESIZE.0 as u32 != 0).then(|| ((d.nFileSizeHigh as u64) << 32 | d.nFileSizeLow as u64) as usize);
            items.push((name, d.dwFileAttributes & 0x10 != 0, size));
        }
        let _ = GlobalUnlock(hg);
    }
    ReleaseStgMedium(&mut stg);
    if items.is_empty() || items.iter().all(|(n, dir, _)| !dir && n.to_ascii_lowercase().ends_with(".url")) {
        return None;
    }
    let dir = std::env::temp_dir().join(format!("yile-drop-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)));
    std::fs::create_dir_all(&dir).ok()?;
    let contents = reg_format(w!("FileContents"));
    let mut out: Vec<PathBuf> = Vec::new();
    for (i, (name, is_dir, size)) in items.iter().enumerate() {
        // Names can include sub-folders ("album\01.jpg"); keep them inside the staging folder.
        let rel: PathBuf = name.split(['\\', '/']).filter(|s| !s.is_empty() && *s != "." && *s != "..").map(crate::urldrop::safe_name).collect();
        let Some(top) = rel.components().next().map(|c| dir.join(c.as_os_str())) else { continue };
        let path = dir.join(&rel);
        if *is_dir {
            let _ = std::fs::create_dir_all(&path);
        } else {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let fmt = FORMATETC { cfFormat: contents, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: i as i32, tymed: (TYMED_HGLOBAL.0 | TYMED_ISTREAM.0) as u32 };
            let Ok(mut stg) = data.GetData(&fmt) else { continue };
            let mut bytes: Vec<u8> = Vec::new();
            if stg.tymed == TYMED_HGLOBAL.0 as u32 {
                let hg = stg.u.hGlobal;
                let ptr = GlobalLock(hg) as *const u8;
                if !ptr.is_null() {
                    let total = GlobalSize(hg);
                    let len = size.map_or(total, |s| s.min(total));
                    bytes.extend_from_slice(std::slice::from_raw_parts(ptr, len));
                    let _ = GlobalUnlock(hg);
                }
            } else if stg.tymed == TYMED_ISTREAM.0 as u32 {
                let stream: &Option<windows::Win32::System::Com::IStream> = &stg.u.pstm;
                if let Some(stream) = stream.as_ref() {
                    let mut buf = vec![0u8; 256 * 1024];
                    loop {
                        let mut got = 0u32;
                        let hr = stream.Read(buf.as_mut_ptr().cast(), buf.len() as u32, Some(&mut got));
                        if hr.is_err() || got == 0 {
                            break;
                        }
                        bytes.extend_from_slice(&buf[..got as usize]);
                    }
                }
            }
            ReleaseStgMedium(&mut stg);
            if std::fs::write(&path, &bytes).is_err() {
                continue;
            }
        }
        if !out.contains(&top) {
            out.push(top);
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Copies files into a private folder inside the drop callback, while the source still has them available.
fn stage(paths: &[PathBuf]) -> Option<Vec<PathBuf>> {
    let dir = std::env::temp_dir().join(format!("yile-drop-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)));
    std::fs::create_dir_all(&dir).ok()?;
    let mut out = Vec::new();
    for p in paths {
        out.push(crate::files::ops::copy_item(p, &dir).ok()?);
    }
    Some(out)
}

fn wake_ui() {
    if let Some(w) = EXT_WAKE.get() {
        w();
    }
}

fn client_px(pt: &POINTL) -> (f32, f32) {
    let mut p = POINT { x: pt.x, y: pt.y };
    unsafe {
        let _ = ScreenToClient(hwnd_of(EXT_HWND.load(Ordering::Relaxed)), &mut p);
    }
    (p.x as f32, p.y as f32)
}

fn pick_effect(keys: MODIFIERKEYS_FLAGS) -> DROPEFFECT {
    let st = EXT.lock().unwrap();
    if !st.accept {
        DROPEFFECT(0)
    } else if st.launch || st.is_url || keys.0 & MK_CONTROL.0 != 0 {
        DROPEFFECT_COPY
    } else if keys.0 & MK_SHIFT.0 != 0 {
        DROPEFFECT_MOVE
    } else if st.copy {
        DROPEFFECT_COPY
    } else {
        DROPEFFECT_MOVE
    }
}

fn info(paths: Vec<PathBuf>, pt: &POINTL, keys: MODIFIERKEYS_FLAGS, is_url: bool, staged: bool) -> ExtDragInfo {
    ExtDragInfo { paths, client_px: client_px(pt), ctrl: keys.0 & MK_CONTROL.0 != 0, shift: keys.0 & MK_SHIFT.0 != 0, is_url, staged, referer: None }
}

#[implement(IDropTarget)]
struct ExtTarget;

/// Yile's own drag out of the window is running (Windows' drag loop; Yile's frames are paused meanwhile).
static OWN_DRAG: AtomicBool = AtomicBool::new(false);

thread_local! {
    static DROP_HELPER: std::cell::OnceCell<Option<windows::Win32::UI::Shell::IDropTargetHelper>> = const { std::cell::OnceCell::new() };
}

/// While Yile's own drag comes back over the window, Yile can't redraw (Windows' drag loop holds the thread), so its
/// "2 items" label would vanish. Letting the shell draw the drag image over Yile too keeps the label with the cursor.
/// Drags from other apps keep Yile's own label only (no doubled picture).
fn with_helper(f: impl FnOnce(&windows::Win32::UI::Shell::IDropTargetHelper)) {
    if !OWN_DRAG.load(Ordering::Relaxed) {
        return;
    }
    DROP_HELPER.with(|cell| {
        let helper = cell.get_or_init(|| unsafe { CoCreateInstance(&windows::Win32::UI::Shell::CLSID_DragDropHelper, None, CLSCTX_ALL).ok() });
        if let Some(h) = helper {
            f(h);
        }
    });
}

impl IDropTarget_Impl for ExtTarget_Impl {
    fn DragEnter(&self, data: Option<&IDataObject>, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        let (mut paths, mut is_url, mut accept) = (Vec::new(), false, false);
        if let Some(d) = data {
            let has_files = has_format(d, CF_HDROP.0);
            // Real files (Explorer...) can be read now. Sources that only produce their files during the drop
            // (7-Zip, browsers) are left untouched until then, because asking early makes them extract twice.
            let real = has_format(d, reg_format(w!("Shell IDList Array")));
            if has_files && real {
                paths = unsafe { hdrop_paths(d) };
            }
            is_url = !has_files && unsafe { url_text(d) }.is_some();
            // Virtual files only (Outlook attachments...): accepted too; a browser picture also has its link.
            accept = has_files || is_url || has_format(d, reg_format(w!("FileGroupDescriptorW")));
        }
        {
            let mut st = EXT.lock().unwrap();
            st.paths = paths.clone();
            st.is_url = is_url;
            st.accept = accept;
        }
        EXT.lock().unwrap().events.push(ExtEvent::Hover(info(paths, pt, keys, is_url, false)));
        unsafe { *effect = pick_effect(keys) };
        if let Some(d) = data {
            let p = POINT { x: pt.x, y: pt.y };
            let eff = unsafe { *effect };
            with_helper(|h| unsafe {
                let _ = h.DragEnter(hwnd_of(EXT_HWND.load(Ordering::Relaxed)), d, &p, eff);
            });
        }
        wake_ui();
        Ok(())
    }

    fn DragOver(&self, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        {
            let mut st = EXT.lock().unwrap();
            let (paths, is_url) = (st.paths.clone(), st.is_url);
            let fresh = info(paths, pt, keys, is_url, false);
            match st.events.last_mut() {
                Some(ExtEvent::Hover(last)) => *last = fresh,
                _ => st.events.push(ExtEvent::Hover(fresh)),
            }
        }
        unsafe { *effect = pick_effect(keys) };
        let p = POINT { x: pt.x, y: pt.y };
        let eff = unsafe { *effect };
        with_helper(|h| unsafe {
            let _ = h.DragOver(&p, eff);
        });
        wake_ui();
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        with_helper(|h| unsafe {
            let _ = h.DragLeave();
        });
        let mut st = EXT.lock().unwrap();
        st.paths.clear();
        st.accept = false;
        st.events.push(ExtEvent::Left);
        drop(st);
        wake_ui();
        Ok(())
    }

    fn Drop(&self, data: Option<&IDataObject>, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        let mut eff = pick_effect(keys);
        if let Some(d) = data {
            let has_files = has_format(d, CF_HDROP.0);
            if has_files {
                let real = has_format(d, reg_format(w!("Shell IDList Array")));
                let paths = unsafe { hdrop_paths(d) };
                if !paths.is_empty() {
                    let (paths, staged) = if real { (paths, false) } else { stage(&paths).map(|s| (s, true)).unwrap_or((paths, false)) };
                    if staged {
                        eff = DROPEFFECT_COPY;
                    }
                    EXT.lock().unwrap().events.push(ExtEvent::Dropped(info(paths, pt, keys, false, staged)));
                }
            } else if let Some(files) = unsafe { virtual_files(d) } {
                // A picture dragged from a browser (its own copy of it), or other virtual files.
                eff = DROPEFFECT_COPY;
                EXT.lock().unwrap().events.push(ExtEvent::Dropped(info(files, pt, keys, false, true)));
            } else if let Some(url) = unsafe { url_text(d) } {
                eff = DROPEFFECT_COPY;
                let mut i = info(Vec::new(), pt, keys, true, false);
                i.referer = unsafe { drag_source_page(d) };
                EXT.lock().unwrap().events.push(ExtEvent::DroppedUrl(i, url));
            }
        }
        {
            let mut st = EXT.lock().unwrap();
            st.paths.clear();
            st.accept = false;
            st.launch = false;
        }
        unsafe { *effect = eff };
        if let Some(d) = data {
            let p = POINT { x: pt.x, y: pt.y };
            with_helper(|h| unsafe {
                let _ = h.Drop(d, &p, eff);
            });
        }
        wake_ui();
        Ok(())
    }
}

/// Replaces winit's own file-drop handler with one that reports the pointer position and the effect, so files can be
/// dropped onto a specific folder inside Yile and Shift/Ctrl pick move/copy.
pub fn ext_drag_install(hwnd: isize, wake: crate::files::scan::Wake) {
    if hwnd == 0 {
        return;
    }
    let _ = EXT_WAKE.set(wake);
    EXT_HWND.store(hwnd, Ordering::Relaxed);
    unsafe {
        let _ = OleInitialize(None);
        let _ = RevokeDragDrop(hwnd_of(hwnd));
        let target: IDropTarget = ExtTarget.into();
        let _ = RegisterDragDrop(hwnd_of(hwnd), &target);
    }
}

pub fn ext_drag_take() -> Vec<ExtEvent> {
    std::mem::take(&mut EXT.lock().unwrap().events)
}

/// What the UI wants a plain drop (no Shift/Ctrl) to do for the folder currently under the pointer.
pub fn ext_drag_set_effect(copy: bool) {
    let mut st = EXT.lock().unwrap();
    st.copy = copy;
    st.launch = false;
}

/// The pointer is over a program or script that would be started with the dropped files.
pub fn ext_drag_set_launch(on: bool) {
    EXT.lock().unwrap().launch = on;
}

// ---- files still being written ------------------------------------------------------------------------------------

/// Something has the file open for writing right now (a copy still arriving, a download): asking to open it while
/// refusing other writers fails with a sharing violation then. The check holds the file for a moment only, and lets
/// it be moved or deleted meanwhile.
pub fn being_written(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_DELETE: u32 = 4;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    match std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE).open(path) {
        Ok(_) => false,
        Err(e) => e.raw_os_error() == Some(ERROR_SHARING_VIOLATION),
    }
}

// ---- hidden folders, shell thumbnails ----------------------------------------------------------------------------

pub fn hide_path(path: &Path) {
    use windows::Win32::Storage::FileSystem::{SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN};
    let _ = unsafe { SetFileAttributesW(&h(path), FILE_ATTRIBUTE_HIDDEN) };
}

/// The Shell's own icon/thumbnail for a file (used for .exe icons).
pub fn shell_thumbnail(path: &Path, px: u32) -> Option<image::RgbaImage> {
    use windows::Win32::{
        Foundation::SIZE,
        Graphics::Gdi::{DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ},
        UI::Shell::{IShellItemImageFactory, SIIGBF_BIGGERSIZEOK},
    };
    let _com = Com::new();
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&h(path), None).ok()?;
        let factory: IShellItemImageFactory = item.cast().ok()?;
        let hbm = factory.GetImage(SIZE { cx: px as i32, cy: px as i32 }, SIIGBF_BIGGERSIZEOK).ok()?;
        let mut bmp = BITMAP::default();
        GetObjectW(HGDIOBJ(hbm.0), std::mem::size_of::<BITMAP>() as i32, Some(&mut bmp as *mut BITMAP as *mut c_void));
        let (w, hgt) = (bmp.bmWidth, bmp.bmHeight);
        if w <= 0 || hgt <= 0 {
            let _ = DeleteObject(HGDIOBJ(hbm.0));
            return None;
        }
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -hgt, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * hgt * 4) as usize];
        let dc = GetDC(None);
        let lines = GetDIBits(dc, hbm, 0, hgt as u32, Some(buf.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        let _ = DeleteObject(HGDIOBJ(hbm.0));
        if lines == 0 {
            return None;
        }
        let has_alpha = buf.chunks_exact(4).any(|p| p[3] != 0);
        for p in buf.chunks_exact_mut(4) {
            let (b, g, r, a) = (p[0], p[1], p[2], if has_alpha { p[3] } else { 255 });
            let un = |c: u8| if a > 0 && a < 255 { ((c as u32 * 255) / a as u32).min(255) as u8 } else { c };
            p[0] = un(r);
            p[1] = un(g);
            p[2] = un(b);
            p[3] = a;
        }
        image::RgbaImage::from_raw(w as u32, hgt as u32, buf)
    }
}

// ---- "Open with": the apps Windows has registered for a file type ------------------------------------------------

use super::OpenWithApp;
use windows::Win32::UI::Shell::{IAssocHandler, IEnumAssocHandlers, ASSOC_FILTER_RECOMMENDED};

fn handlers(ext: &str) -> Vec<(OpenWithApp, IAssocHandler)> {
    let mut out = Vec::new();
    unsafe {
        let Ok(en) = windows::Win32::UI::Shell::SHAssocEnumHandlers(&HSTRING::from(format!(".{ext}")), ASSOC_FILTER_RECOMMENDED) else { return out };
        let en: IEnumAssocHandlers = en;
        loop {
            let mut arr: [Option<IAssocHandler>; 1] = [None];
            let mut got = 0u32;
            if en.Next(&mut arr, Some(&mut got)).is_err() || got == 0 {
                break;
            }
            if let Some(hd) = arr[0].take() {
                let name = hd.GetUIName().ok().and_then(|p| {
                    let s = p.to_string().ok();
                    CoTaskMemFree(Some(p.0 as *const c_void));
                    s
                });
                let id = hd.GetName().ok().and_then(|p| {
                    let s = p.to_string().ok();
                    CoTaskMemFree(Some(p.0 as *const c_void));
                    s
                });
                if let (Some(name), Some(id)) = (name, id) {
                    if !out.iter().any(|(a, _): &(OpenWithApp, IAssocHandler)| a.id == id) {
                        out.push((OpenWithApp { name, id }, hd));
                    }
                }
            }
        }
    }
    out
}

pub fn open_with_apps(ext: &str) -> Vec<OpenWithApp> {
    static CACHE: OnceLock<Mutex<HashMap<String, Vec<OpenWithApp>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(v) = cache.lock().unwrap().get(ext) {
        return v.clone();
    }
    let _com = Com::new();
    let list: Vec<OpenWithApp> = handlers(ext).into_iter().map(|(a, _)| a).filter(|a| !a.id.to_lowercase().contains("yile")).collect();
    cache.lock().unwrap().insert(ext.to_owned(), list.clone());
    list
}

unsafe fn invoke_handler(handler: &IAssocHandler, path: &Path) -> Res<()> {
    // Same canonical form Explorer uses: the parent folder plus the item as a child of it.
    let pidls = parse_pidls(&[path.to_path_buf()])?;
    let mut child = std::ptr::null_mut();
    let _folder: IShellFolder = SHBindToParent(pidls.0[0], Some(&mut child)).map_err(err)?;
    let parent = parse_pidls(&[path.parent().map(Path::to_path_buf).unwrap_or_default()])?;
    let children = [child as *const windows::Win32::UI::Shell::Common::ITEMIDLIST];
    let data: IDataObject = SHCreateDataObject(Some(parent.0[0] as *const _), Some(&children), None::<&IDataObject>).map_err(err)?;
    let invoker = handler.CreateInvoker(&data).map_err(err)?;
    invoker.Invoke().map_err(err)
}

pub fn open_with_app(path: &Path, app: &OpenWithApp) -> Res<()> {
    let _com = Com::new();
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let first = handlers(&ext).into_iter().find(|(a, _)| a.id == app.id);
    let shell_err = match first {
        Some((_, handler)) => match unsafe { invoke_handler(&handler, path) } {
            Ok(()) => return Ok(()),
            Err(e) => e,
        },
        None => "That app is no longer registered for this file type.".to_owned(),
    };
    // Fall back to starting the program itself with the file (works for classic apps, including ones found through
    // "App Paths"), in the file's own folder like Explorer does.
    let dir = path.parent().map(h);
    let dir_p = dir.as_ref().map(|d| PCWSTR(d.as_ptr())).unwrap_or(PCWSTR::null());
    let params = HSTRING::from(format!("\"{}\"", path.display()));
    let r = unsafe { ShellExecuteW(HWND::default(), w!("open"), &HSTRING::from(app.id.as_str()), &params, dir_p, SW_SHOWNORMAL) };
    if r.0 as isize > 32 {
        Ok(())
    } else {
        Err(format!("Couldn't open the file with {}: {shell_err}", app.name))
    }
}

// ---- undo support: put things back from the Recycle Bin ----------------------------------------------------------

/// Finds the given items (by original folder and name) in the Recycle Bin and runs its "undelete" verb on them. Of
/// several with the same name from the same folder, only the one deleted last (older ones stay in the bin).
pub fn restore_from_trash(paths: &[PathBuf]) -> Res<()> {
    use windows::Win32::UI::Shell::{
        Common::{ITEMIDLIST, SHELLDETAILS},
        IEnumIDList, IShellFolder2, SHGetDesktopFolder, SHGetSpecialFolderLocation, StrRetToBufW,
    };
    let _com = Com::new();
    unsafe {
        let bin_pidl = SHGetSpecialFolderLocation(HWND::default(), 10).map_err(err)?; // CSIDL_BITBUCKET
        let desktop: IShellFolder = SHGetDesktopFolder().map_err(err)?;
        let bin: IShellFolder2 = desktop.BindToObject(bin_pidl, None).map_err(err)?;
        let mut en: Option<IEnumIDList> = None;
        let _ = bin.EnumObjects(HWND::default(), 0xE0, &mut en); // folders | non-folders | hidden
        let en = en.ok_or("The Recycle Bin couldn't be read.")?;
        let text = |pidl: *const ITEMIDLIST, col: u32| -> String {
            let mut sd = SHELLDETAILS::default();
            if bin.GetDetailsOf(pidl, col, &mut sd).is_err() {
                return String::new();
            }
            let mut buf = [0u16; 520];
            let mut strret = std::ptr::read_unaligned(std::ptr::addr_of!(sd.str));
            if StrRetToBufW(&mut strret, Some(pidl), &mut buf).is_err() {
                return String::new();
            }
            let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
            String::from_utf16_lossy(&buf[..n])
        };
        // When it was deleted, and what kind of file it is (the name shown may leave the extension out).
        let deleted_key = windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0x9B174B33_40FF_11D2_A27E_00C04FC30871), pid: 3 };
        let deleted_at = |pidl: *const ITEMIDLIST| -> f64 { bin.GetDetailsEx(pidl, &deleted_key).ok().and_then(|v| f64::try_from(&v).ok()).unwrap_or(0.0) };
        let extension = |pidl: *const ITEMIDLIST| -> Option<String> {
            let mut strret = windows::Win32::UI::Shell::Common::STRRET::default();
            bin.GetDisplayNameOf(pidl, windows::Win32::UI::Shell::SHGDN_FORPARSING, &mut strret).ok()?;
            let mut buf = [0u16; 1024];
            StrRetToBufW(&mut strret, Some(pidl), &mut buf).ok()?;
            let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
            Path::new(&String::from_utf16_lossy(&buf[..n])).extension().map(|e| e.to_string_lossy().to_lowercase())
        };
        let mut best: Vec<Option<(f64, *const ITEMIDLIST)>> = vec![None; paths.len()];
        let mut owned: Vec<*mut ITEMIDLIST> = Vec::new();
        loop {
            let mut arr = [std::ptr::null_mut::<ITEMIDLIST>(); 1];
            let mut got = 0u32;
            if en.Next(&mut arr, Some(&mut got)).0 != 0 || got == 0 {
                break;
            }
            let pidl = arr[0];
            owned.push(pidl);
            let name = text(pidl, 0).to_lowercase();
            let loc = text(pidl, 1).trim_end_matches('\\').to_lowercase();
            for (p, best) in paths.iter().zip(best.iter_mut()) {
                let parent = p.parent().map(|d| d.to_string_lossy().trim_end_matches('\\').to_lowercase()).unwrap_or_default();
                let file = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
                let stem = p.file_stem().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
                let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase());
                if parent == loc && (name == file || (name == stem && extension(pidl) == ext)) {
                    let when = deleted_at(pidl);
                    if best.is_none_or(|(b, _)| when >= b) {
                        *best = Some((when, pidl as *const ITEMIDLIST));
                    }
                }
            }
        }
        let mut matched: Vec<*const ITEMIDLIST> = best.into_iter().flatten().map(|(_, p)| p).collect();
        matched.dedup();
        let result = if matched.is_empty() {
            Err("Couldn't find those items in the Recycle Bin.".to_owned())
        } else {
            let cm: IContextMenu = bin.GetUIObjectOf(HWND::default(), &matched, None).map_err(err)?;
            let info = CMINVOKECOMMANDINFO {
                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFO>() as u32,
                lpVerb: PCSTR(b"undelete\0".as_ptr()),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            cm.InvokeCommand(&info).map_err(err)
        };
        for p in owned {
            CoTaskMemFree(Some(p as *const c_void));
        }
        CoTaskMemFree(Some(bin_pidl as *const c_void));
        result
    }
}

// ---- file attributes (Properties window) -------------------------------------------------------------------------

/// (read-only, hidden)
pub fn file_attrs(path: &Path) -> (bool, bool) {
    use windows::Win32::Storage::FileSystem::{GetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_READONLY};
    let a = unsafe { GetFileAttributesW(&h(path)) };
    (a != u32::MAX && a & FILE_ATTRIBUTE_READONLY.0 != 0, a != u32::MAX && a & FILE_ATTRIBUTE_HIDDEN.0 != 0)
}

pub fn set_file_attrs(path: &Path, readonly: Option<bool>, hidden: Option<bool>) -> Result<(), String> {
    use windows::Win32::Storage::FileSystem::{GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_READONLY, FILE_FLAGS_AND_ATTRIBUTES};
    unsafe {
        let mut a = GetFileAttributesW(&h(path));
        if a == u32::MAX {
            return Err(format!("Couldn't read the attributes of {}", path.display()));
        }
        for (flag, want) in [(FILE_ATTRIBUTE_READONLY.0, readonly), (FILE_ATTRIBUTE_HIDDEN.0, hidden)] {
            match want {
                Some(true) => a |= flag,
                Some(false) => a &= !flag,
                None => {}
            }
        }
        SetFileAttributesW(&h(path), FILE_FLAGS_AND_ATTRIBUTES(a)).map_err(err)
    }
}

// ---- after a drag out: let egui know the button came up --------------------------------------------------------

/// Windows runs a drag out of Yile inside its own modal loop (DoDragDrop), and that loop swallows the
/// left-button release: neither winit nor egui ever sees it. egui then keeps believing the button is held,
/// so the next drag can't start until one click resets it (the same fix as Yuva's).
///
/// A button-up alone isn't enough: after dropping on another app the pointer is outside Yile's window, and
/// egui ignores button events while the pointer is outside. So first a mouse move to a point inside the
/// window (`x`, `y` in client pixels), then the button-up. Windows reports the real pointer position again
/// with the next real mouse move.
pub fn release_stuck_left_button(hwnd: isize, x: i32, y: i32) {
    #[link(name = "user32")]
    extern "system" {
        fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
    }
    const WM_MOUSEMOVE: u32 = 0x0200;
    const WM_LBUTTONUP: u32 = 0x0202;
    if hwnd == 0 {
        return;
    }
    let lparam = ((((y as i16) as u16 as u32) << 16) | ((x as i16) as u16 as u32)) as i32 as isize;
    // SAFETY: plain Win32 calls with this process's own window handle.
    unsafe {
        PostMessageW(hwnd, WM_MOUSEMOVE, 0, lparam);
        PostMessageW(hwnd, WM_LBUTTONUP, 0, lparam);
    }
}

// ---- Linux-only features (nothing to do on Windows) --------------------------------------------------------------

/// Linux only: mounting drives.
pub fn mount_drive(_device: &str, _wake: crate::files::scan::Wake) {}

/// Linux only: unmounting drives.
pub fn unmount_drive(_device: &str, _wake: crate::files::scan::Wake) {}

/// Linux only.
pub fn take_mount_result() -> Option<Result<PathBuf, String>> {
    None
}

/// Linux only: Windows has its own "Choose another app" dialog (`open_with`).
pub fn all_apps() -> Vec<super::OpenWithApp> {
    Vec::new()
}

/// Linux only (Wayland positions).
#[allow(dead_code)]
pub fn set_native_ppp(_ppp: f32) {}
