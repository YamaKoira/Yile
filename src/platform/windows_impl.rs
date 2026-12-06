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
            out.push(DriveInfo { path: PathBuf::from(root), label: String::from_utf16_lossy(&label[..len]), total, free, removable: kind == 2 });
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
    let r = unsafe { ShellExecuteW(HWND::default(), verb, &h(path), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    if r.0 as isize > 32 {
        Ok(())
    } else {
        Err(format!("Windows couldn't open {} (error {}).", path.display(), r.0 as isize))
    }
}

pub fn open_path(path: &Path) -> Res<()> {
    shell_execute(w!("open"), path)
}

pub fn open_with(path: &Path) -> Res<()> {
    shell_execute(w!("openas"), path)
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
    Command::new("cmd.exe").args(["/c", "start", "cmd.exe"]).current_dir(dir).spawn().map(|_| ()).map_err(|e| e.to_string())
}

// ---- file operations ---------------------------------------------------------------------------------------------

/// Copy, move and delete through the Shell's IFileOperation: the same progress window, conflict prompts, long-path
/// handling and Recycle Bin as Explorer. Blocks until finished, so call it from a worker thread.
pub fn run_file_op(req: &OpRequest, hwnd: isize) -> Res<()> {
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

// ---- fonts -------------------------------------------------------------------------------------------------------

/// Use Segoe UI (what Explorer uses) plus system fallbacks for CJK, so file names in any script render.
pub fn install_fonts(ctx: &eframe::egui::Context) {
    use eframe::egui::{FontData, FontDefinitions, FontFamily};
    let mut fonts = FontDefinitions::default();
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let dir = Path::new(&windir).join("Fonts");
    let mut add = |key: &str, file: &str, first: bool| {
        if let Ok(bytes) = std::fs::read(dir.join(file)) {
            fonts.font_data.insert(key.to_owned(), FontData::from_owned(bytes));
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

impl IDropSource_Impl for DropSource_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS) -> windows::core::HRESULT {
        if escape.as_bool() {
            windows::Win32::Foundation::DRAGDROP_S_CANCEL
        } else if keys.0 & MK_LBUTTON.0 == 0 {
            windows::Win32::Foundation::DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }

    fn GiveFeedback(&self, _effect: DROPEFFECT) -> windows::core::HRESULT {
        windows::Win32::Foundation::DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Starts a real OLE drag of `paths` (Explorer, browsers, chat apps... can accept the drop). Blocks until it ends.
pub fn native_drag(_hwnd: isize, paths: &[PathBuf]) -> Res<DragOutcome> {
    unsafe {
        let _ = OleInitialize(None);
        let pidls = parse_pidls(paths)?;
        let abs: Vec<*const windows::Win32::UI::Shell::Common::ITEMIDLIST> = pidls.0.iter().map(|p| *p as *const _).collect();
        let data: IDataObject = SHCreateDataObject(None, Some(&abs), None::<&IDataObject>).map_err(err)?;
        let source: IDropSource = DropSource.into();
        let mut effect = DROPEFFECT(0);
        let hr = DoDragDrop(&data, &source, DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK, &mut effect);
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
