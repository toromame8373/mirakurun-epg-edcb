// タスクトレイ (通知領域) 常駐。外部クレートなしでWin32 APIを直接呼ぶ。
// 右クリックメニュー: 今すぐ取得 / 設定 / 最終取得・結果 /
// Windows起動時に自動開始 (チェック表示) / ログを開く / 終了。
// 設定画面でもスタートアップ登録を切り替えられる。

#![allow(non_snake_case, dead_code)]

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::detect;
use crate::{exe_dir, load_config, log_line, now_jst_string, run_once, save_config, set_log_path, Args, Config};

type HWND = *mut c_void;
type HICON = *mut c_void;
type HMENU = *mut c_void;
type HINSTANCE = *mut c_void;
type WPARAM = usize;
type LPARAM = isize;
type LRESULT = isize;

const WM_DESTROY: u32 = 0x0002;
const WM_CLOSE: u32 = 0x0010;
const WM_COMMAND: u32 = 0x0111;
const WM_TIMER: u32 = 0x0113;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_LBUTTONDBLCLK: u32 = 0x0203;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_APP: u32 = 0x8000;
const WM_TRAYICON: u32 = WM_APP + 1;
const WM_FETCH_DONE: u32 = WM_APP + 2;

const WS_OVERLAPPED: u32 = 0x00000000;
const WS_CAPTION: u32 = 0x00C00000;
const WS_SYSMENU: u32 = 0x00080000;
const WS_CHILD: u32 = 0x40000000;
const WS_VISIBLE: u32 = 0x10000000;
const WS_TABSTOP: u32 = 0x00010000;
const WS_BORDER: u32 = 0x00800000;
const ES_AUTOHSCROLL: u32 = 0x0080;
const BS_PUSHBUTTON: u32 = 0x00000000;
const BS_AUTOCHECKBOX: u32 = 0x00000003;
const BM_GETCHECK: u32 = 0x00F0;
const BM_SETCHECK: u32 = 0x00F1;
const BST_CHECKED: usize = 1;
const WM_SETFONT: u32 = 0x0030;
const DEFAULT_GUI_FONT: i32 = 17;
const IDC_ARROW: usize = 32512;
const SW_SHOW: i32 = 5;
const SW_HIDE: i32 = 0;
const MF_STRING: u32 = 0x00000000;
const MF_SEPARATOR: u32 = 0x00000800;
const MF_GRAYED: u32 = 0x00000001;
const MF_CHECKED: u32 = 0x00000008;
const TPM_RIGHTBUTTON: u32 = 0x0002;
const TPM_BOTTOMALIGN: u32 = 0x0020;
const NIM_ADD: u32 = 0x00000000;
const NIM_MODIFY: u32 = 0x00000001;
const NIM_DELETE: u32 = 0x00000002;
const NIF_MESSAGE: u32 = 0x00000001;
const NIF_ICON: u32 = 0x00000002;
const NIF_TIP: u32 = 0x00000004;
const NIF_INFO: u32 = 0x00000010;
const NIIF_INFO: u32 = 0x00000001;
const NIIF_ERROR: u32 = 0x00000003;
const MB_OK: u32 = 0x00000000;
const MB_ICONINFORMATION: u32 = 0x00000040;
const MB_ICONERROR: u32 = 0x00000010;
const ERROR_ALREADY_EXISTS: u32 = 183;
const HKEY_CURRENT_USER: usize = 0x80000001;
const KEY_QUERY_VALUE: u32 = 0x0001;
const KEY_SET_VALUE: u32 = 0x0002;
const REG_SZ: u32 = 1;
const TH32CS_SNAPPROCESS: u32 = 0x00000002;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const INVALID_HANDLE_VALUE: isize = -1;
const BIF_RETURNONLYFSDIRS: u32 = 0x00000001;
const BIF_NEWDIALOGSTYLE: u32 = 0x00000040;
const COINIT_APARTMENTTHREADED: u32 = 0x2;

const ID_FETCH_NOW: usize = 1001;
const ID_SETTINGS: usize = 1002;
const ID_STARTUP: usize = 1003;
const ID_OPEN_LOG: usize = 1004;
const ID_EXIT: usize = 1005;
const ID_SAVE: usize = 2001;
const ID_CANCEL: usize = 2002;
const ID_BROWSE: usize = 2003;
const ID_AUTODETECT: usize = 2004;
const TIMER_ID: usize = 1;

#[repr(C)]
struct WNDCLASSW {
    style: u32,
    lpfnWndProc: Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>,
    cbClsExtra: i32,
    cbWndExtra: i32,
    hInstance: HINSTANCE,
    hIcon: HICON,
    hCursor: *mut c_void,
    hbrBackground: *mut c_void,
    lpszMenuName: *const u16,
    lpszClassName: *const u16,
}
#[repr(C)]
struct MSG {
    hwnd: HWND,
    message: u32,
    wParam: WPARAM,
    lParam: LPARAM,
    time: u32,
    pt: POINT,
    lPrivate: u32,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct POINT {
    x: i32,
    y: i32,
}
#[repr(C)]
struct NOTIFYICONDATAW {
    cbSize: u32,
    hWnd: HWND,
    uID: u32,
    uFlags: u32,
    uCallbackMessage: u32,
    hIcon: HICON,
    szTip: [u16; 128],
    dwState: u32,
    dwStateMask: u32,
    szInfo: [u16; 256],
    uTimeout: u32,
    szInfoTitle: [u16; 64],
    dwInfoFlags: u32,
    guidItem: [u8; 16],
    hBalloonIcon: HICON,
}
#[repr(C)]
struct ICONINFO {
    fIcon: i32,
    xHotspot: u32,
    yHotspot: u32,
    hbmMask: *mut c_void,
    hbmColor: *mut c_void,
}
#[repr(C)]
struct PROCESSENTRY32W {
    dwSize: u32,
    cntUsage: u32,
    th32ProcessID: u32,
    th32DefaultHeapID: usize,
    th32ModuleID: u32,
    cntThreads: u32,
    th32ParentProcessID: u32,
    pcPriClassBase: i32,
    dwFlags: u32,
    szExeFile: [u16; 260],
}
#[repr(C)]
struct BROWSEINFOW {
    hwndOwner: HWND,
    pidlRoot: *mut c_void,
    pszDisplayName: *mut u16,
    lpszTitle: *const u16,
    ulFlags: u32,
    lpfn: Option<unsafe extern "system" fn(HWND, u32, LPARAM, LPARAM) -> i32>,
    lParam: LPARAM,
    iImage: i32,
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(wc: *const WNDCLASSW) -> u16;
    fn CreateWindowExW(
        ex: u32, class: *const u16, name: *const u16, style: u32,
        x: i32, y: i32, w: i32, h: i32, parent: HWND, menu: HMENU,
        inst: HINSTANCE, param: *mut c_void,
    ) -> HWND;
    fn DefWindowProcW(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT;
    fn GetMessageW(msg: *mut MSG, hwnd: HWND, min: u32, max: u32) -> i32;
    fn TranslateMessage(msg: *const MSG) -> i32;
    fn DispatchMessageW(msg: *const MSG) -> LRESULT;
    fn PostQuitMessage(code: i32);
    fn PostMessageW(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> i32;
    fn DestroyWindow(hwnd: HWND) -> i32;
    fn ShowWindow(hwnd: HWND, cmd: i32) -> i32;
    fn UpdateWindow(hwnd: HWND) -> i32;
    fn SetForegroundWindow(hwnd: HWND) -> i32;
    fn LoadCursorW(inst: HINSTANCE, name: usize) -> *mut c_void;
    fn CreatePopupMenu() -> HMENU;
    fn AppendMenuW(menu: HMENU, flags: u32, id: usize, text: *const u16) -> i32;
    fn TrackPopupMenu(menu: HMENU, flags: u32, x: i32, y: i32, reserved: i32, hwnd: HWND, rect: *const c_void) -> i32;
    fn DestroyMenu(menu: HMENU) -> i32;
    fn GetCursorPos(pt: *mut POINT) -> i32;
    fn SetTimer(hwnd: HWND, id: usize, ms: u32, proc_: Option<unsafe extern "system" fn(HWND, u32, usize, u32)>) -> usize;
    fn KillTimer(hwnd: HWND, id: usize) -> i32;
    fn SendMessageW(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT;
    fn GetWindowTextW(hwnd: HWND, buf: *mut u16, max: i32) -> i32;
    fn SetWindowTextW(hwnd: HWND, text: *const u16) -> i32;
    fn MessageBoxW(hwnd: HWND, text: *const u16, caption: *const u16, ty: u32) -> i32;
    fn RegisterWindowMessageW(name: *const u16) -> u32;
    fn CreateIconIndirect(info: *mut ICONINFO) -> HICON;
    fn DestroyIcon(icon: HICON) -> i32;
}
#[link(name = "gdi32")]
extern "system" {
    fn CreateBitmap(w: i32, h: i32, planes: u32, bpp: u32, bits: *const c_void) -> *mut c_void;
    fn DeleteObject(obj: *mut c_void) -> i32;
    fn GetStockObject(index: i32) -> *mut c_void;
}
#[link(name = "shell32")]
extern "system" {
    fn Shell_NotifyIconW(msg: u32, data: *mut NOTIFYICONDATAW) -> i32;
    fn ShellExecuteW(hwnd: HWND, op: *const u16, file: *const u16, params: *const u16, dir: *const u16, show: i32) -> isize;
    fn SHBrowseForFolderW(bi: *mut BROWSEINFOW) -> *mut c_void;
    fn SHGetPathFromIDListW(pidl: *const c_void, path: *mut u16) -> i32;
}
#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, coinit: u32) -> i32;
    fn CoTaskMemFree(pv: *mut c_void);
}
#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> HINSTANCE;
    fn FreeConsole() -> i32;
    fn CreateMutexW(attrs: *mut c_void, initial: i32, name: *const u16) -> *mut c_void;
    fn GetLastError() -> u32;
    fn CloseHandle(h: *mut c_void) -> i32;
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut c_void;
    fn Process32FirstW(snap: *mut c_void, entry: *mut PROCESSENTRY32W) -> i32;
    fn Process32NextW(snap: *mut c_void, entry: *mut PROCESSENTRY32W) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
    fn QueryFullProcessImageNameW(proc_: *mut c_void, flags: u32, buf: *mut u16, size: *mut u32) -> i32;
}
#[link(name = "advapi32")]
extern "system" {
    fn RegOpenKeyExW(key: usize, sub: *const u16, opts: u32, access: u32, result: *mut usize) -> i32;
    fn RegCreateKeyExW(key: usize, sub: *const u16, reserved: u32, class: *mut u16, opts: u32, access: u32, attrs: *mut c_void, result: *mut usize, disp: *mut u32) -> i32;
    fn RegQueryValueExW(key: usize, name: *const u16, reserved: *mut u32, ty: *mut u32, data: *mut u8, size: *mut u32) -> i32;
    fn RegSetValueExW(key: usize, name: *const u16, reserved: u32, ty: u32, data: *const u8, size: u32) -> i32;
    fn RegDeleteValueW(key: usize, name: *const u16) -> i32;
    fn RegCloseKey(key: usize) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

#[derive(Clone, Copy, PartialEq)]
enum IconState {
    Idle,
    Fetching,
    Success,
    Failure,
}

struct State {
    hwnd: usize,
    settings_hwnd: usize,
    config_path: PathBuf,
    cfg: Config,
    fetching: bool,
    last_time: String,
    last_result: String,
    next_due: Instant,
    first_success_notified: bool,
    icon_state: IconState,
    taskbar_created_msg: u32,
    // 設定画面のコントロール
    ctl_url: usize,
    ctl_edcb: usize,
    ctl_interval: usize,
    ctl_retry: usize,
    ctl_fetch_on_start: usize,
    ctl_startup: usize,
}
static STATE: OnceLock<Mutex<Option<State>>> = OnceLock::new();
fn state() -> &'static Mutex<Option<State>> {
    STATE.get_or_init(|| Mutex::new(None))
}

// ---------- スタートアップ登録 (HKCU Runキー) ----------
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE: &str = "mirakurun-epg-edcb";

pub(crate) fn startup_registered() -> bool {
    unsafe {
        let mut key: usize = 0;
        if RegOpenKeyExW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), 0, KEY_QUERY_VALUE, &mut key) != 0 {
            return false;
        }
        let mut ty: u32 = 0;
        let mut size: u32 = 0;
        let r = RegQueryValueExW(key, wide(RUN_VALUE).as_ptr(), std::ptr::null_mut(), &mut ty, std::ptr::null_mut(), &mut size);
        RegCloseKey(key);
        r == 0 && size > 0
    }
}

pub(crate) fn set_startup_registered(on: bool) -> Result<(), String> {
    unsafe {
        let mut key: usize = 0;
        let r = RegCreateKeyExW(
            HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), 0, std::ptr::null_mut(), 0,
            KEY_SET_VALUE | KEY_QUERY_VALUE, std::ptr::null_mut(), &mut key, std::ptr::null_mut(),
        );
        if r != 0 {
            return Err(format!("レジストリを開けません (code={})", r));
        }
        let result = if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let cmd = format!("\"{}\" --tray", exe.display());
            let w = wide(&cmd);
            let bytes = std::slice::from_raw_parts(w.as_ptr() as *const u8, w.len() * 2);
            let r = RegSetValueExW(key, wide(RUN_VALUE).as_ptr(), 0, REG_SZ, bytes.as_ptr(), bytes.len() as u32);
            if r == 0 { Ok(()) } else { Err(format!("スタートアップ登録失敗 (code={})", r)) }
        } else {
            let r = RegDeleteValueW(key, wide(RUN_VALUE).as_ptr());
            if r == 0 || r == 2 { Ok(()) } else { Err(format!("スタートアップ登録削除失敗 (code={})", r)) }
        };
        RegCloseKey(key);
        result
    }
}

// ---------- プロセス実行パス (自動検出用) ----------
pub(crate) fn process_image_folders(exe_names: &[&str]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap as isize == INVALID_HANDLE_VALUE || snap.is_null() {
            return out;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut entry);
        while ok != 0 {
            let name = from_wide(&entry.szExeFile);
            if exe_names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                let proc_ = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
                if !proc_.is_null() {
                    let mut buf = [0u16; 1024];
                    let mut size: u32 = buf.len() as u32;
                    if QueryFullProcessImageNameW(proc_, 0, buf.as_mut_ptr(), &mut size) != 0 {
                        if let Some(dir) = PathBuf::from(from_wide(&buf)).parent() {
                            let dir = dir.to_path_buf();
                            if !out.contains(&dir) {
                                out.push(dir);
                            }
                        }
                    }
                    CloseHandle(proc_);
                }
            }
            ok = Process32NextW(snap, &mut entry);
        }
        CloseHandle(snap);
    }
    out
}

// ---------- アイコン生成 (状態で色が変わる) ----------
fn make_icon(state: IconState) -> HICON {
    // BGRA
    let color: [u8; 4] = match state {
        IconState::Idle => [0xC8, 0x7A, 0x2E, 0xFF],    // 青
        IconState::Fetching => [0x2E, 0xB8, 0xE6, 0xFF], // 黄
        IconState::Success => [0x4C, 0xB0, 0x3C, 0xFF],  // 緑
        IconState::Failure => [0x3C, 0x3C, 0xD6, 0xFF],  // 赤
    };
    let (w, h) = (32usize, 32usize);
    let mut bits = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let dx = x as i32 - 16;
            let dy = y as i32 - 16;
            let i = (y * w + x) * 4;
            if dx * dx + dy * dy <= 14 * 14 {
                bits[i..i + 4].copy_from_slice(&color);
                // 中央に白い四角 (番組表っぽく)
                if (10..22).contains(&x) && (11..21).contains(&y) && y % 4 != 3 {
                    bits[i..i + 4].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
                }
            }
        }
    }
    unsafe {
        let color_bmp = CreateBitmap(w as i32, h as i32, 1, 32, bits.as_ptr() as *const c_void);
        let mask_bits = vec![0u8; w * h / 8];
        let mask_bmp = CreateBitmap(w as i32, h as i32, 1, 1, mask_bits.as_ptr() as *const c_void);
        let mut info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&mut info);
        DeleteObject(color_bmp);
        DeleteObject(mask_bmp);
        icon
    }
}

fn notify_data(hwnd: HWND, icon_state: IconState, tip: &str) -> NOTIFYICONDATAW {
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = 1;
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    data.uCallbackMessage = WM_TRAYICON;
    data.hIcon = make_icon(icon_state);
    let tip_w: Vec<u16> = tip.encode_utf16().take(127).collect();
    data.szTip[..tip_w.len()].copy_from_slice(&tip_w);
    data
}

fn tray_add(hwnd: HWND, icon_state: IconState, tip: &str) {
    let mut data = notify_data(hwnd, icon_state, tip);
    unsafe {
        Shell_NotifyIconW(NIM_ADD, &mut data);
        if !data.hIcon.is_null() {
            DestroyIcon(data.hIcon);
        }
    }
}
fn tray_modify(hwnd: HWND, icon_state: IconState, tip: &str) {
    let mut data = notify_data(hwnd, icon_state, tip);
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &mut data);
        if !data.hIcon.is_null() {
            DestroyIcon(data.hIcon);
        }
    }
}
fn tray_balloon(hwnd: HWND, title: &str, text: &str, error: bool) {
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = 1;
    data.uFlags = NIF_INFO;
    let t: Vec<u16> = title.encode_utf16().take(63).collect();
    data.szInfoTitle[..t.len()].copy_from_slice(&t);
    let b: Vec<u16> = text.encode_utf16().take(255).collect();
    data.szInfo[..b.len()].copy_from_slice(&b);
    data.dwInfoFlags = if error { NIIF_ERROR } else { NIIF_INFO };
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &mut data);
    }
}
fn tray_delete(hwnd: HWND) {
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = 1;
    unsafe {
        Shell_NotifyIconW(NIM_DELETE, &mut data);
    }
}

fn current_tip(st: &State) -> String {
    if st.fetching {
        "mirakurun-epg-edcb: EPG取得中...".to_string()
    } else if st.last_time.is_empty() {
        "mirakurun-epg-edcb: 待機中".to_string()
    } else {
        format!("mirakurun-epg-edcb\n最終取得 {} {}", st.last_time, st.last_result)
    }
}

fn refresh_icon() {
    let guard = state().lock().unwrap();
    if let Some(st) = guard.as_ref() {
        if st.hwnd != 0 {
            tray_modify(st.hwnd as HWND, st.icon_state, &current_tip(st));
        }
    }
}

// ---------- EPG取得 (スレッド) ----------
fn start_fetch() {
    let (hwnd, config_path) = {
        let mut guard = state().lock().unwrap();
        let Some(st) = guard.as_mut() else { return };
        if st.fetching {
            return;
        }
        st.fetching = true;
        st.icon_state = IconState::Fetching;
        (st.hwnd, st.config_path.clone())
    };
    refresh_icon();
    std::thread::spawn(move || {
        let args = Args {
            tray: false,
            config: Some(config_path),
            dry_run: false,
            from_files: None,
            out_dir: None,
            chset_dir: None,
            now_sec: None,
            no_reload: false,
        };
        let result = run_once(&args);
        let (summary, ok) = match &result {
            Ok(s) => (s.clone(), true),
            Err(e) => (format!("失敗: {}", e), false),
        };
        log_line(&summary);
        let mut balloon: Option<(String, bool)> = None;
        {
            let mut guard = state().lock().unwrap();
            if let Some(st) = guard.as_mut() {
                st.fetching = false;
                st.last_time = now_jst_string();
                st.last_result = summary.clone();
                if ok {
                    st.icon_state = IconState::Success;
                    st.next_due = Instant::now()
                        + Duration::from_secs_f64(st.cfg.interval_hours * 3600.0);
                    if !st.first_success_notified {
                        st.first_success_notified = true;
                        balloon = Some((format!("EPG取得成功\n{}", summary), false));
                    }
                } else {
                    st.icon_state = IconState::Failure;
                    st.next_due = Instant::now()
                        + Duration::from_secs(st.cfg.retry_minutes as u64 * 60);
                    balloon = Some((format!("EPG取得失敗\n{}", summary), true));
                }
            }
        }
        refresh_icon();
        if let Some((text, error)) = balloon {
            tray_balloon(hwnd as HWND, "mirakurun-epg-edcb", &text, error);
        }
    });
}

// ---------- フォルダ選択 ----------
fn choose_folder(owner: HWND, title: &str) -> Option<PathBuf> {
    unsafe {
        CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED);
        let mut display = [0u16; 260];
        let title_w = wide(title);
        let mut bi = BROWSEINFOW {
            hwndOwner: owner,
            pidlRoot: std::ptr::null_mut(),
            pszDisplayName: display.as_mut_ptr(),
            lpszTitle: title_w.as_ptr(),
            ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
            lpfn: None,
            lParam: 0,
            iImage: 0,
        };
        let pidl = SHBrowseForFolderW(&mut bi);
        if pidl.is_null() {
            return None;
        }
        let mut path = [0u16; 1024];
        let ok = SHGetPathFromIDListW(pidl, path.as_mut_ptr());
        CoTaskMemFree(pidl);
        if ok == 0 {
            None
        } else {
            Some(PathBuf::from(from_wide(&path)))
        }
    }
}

// ---------- 設定画面 ----------
fn create_control(
    class: &str, text: &str, style: u32, x: i32, y: i32, w: i32, h: i32,
    parent: HWND, id: usize,
) -> HWND {
    unsafe {
        let hwnd = CreateWindowExW(
            0, wide(class).as_ptr(), wide(text).as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            x, y, w, h, parent, id as HMENU,
            GetModuleHandleW(std::ptr::null()), std::ptr::null_mut(),
        );
        SendMessageW(hwnd, WM_SETFONT, GetStockObject(DEFAULT_GUI_FONT) as usize, 1);
        hwnd
    }
}

fn open_settings() {
    let (parent, cfg) = {
        let guard = state().lock().unwrap();
        let Some(st) = guard.as_ref() else { return };
        if st.settings_hwnd != 0 {
            unsafe {
                ShowWindow(st.settings_hwnd as HWND, SW_SHOW);
                SetForegroundWindow(st.settings_hwnd as HWND);
            }
            return;
        }
        (st.hwnd as HWND, st.cfg.clone())
    };
    unsafe {
        let class = wide("MirakurunEpgSettings");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(settings_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: GetModuleHandleW(std::ptr::null()),
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: (5 + 1) as *mut c_void, // COLOR_WINDOW+1
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            0, class.as_ptr(), wide("mirakurun-epg-edcb 設定").as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
            200, 200, 560, 430, parent, std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()), std::ptr::null_mut(),
        );
        if hwnd.is_null() {
            return;
        }
        let label = |text: &str, y: i32| create_control("STATIC", text, 0, 16, y, 150, 22, hwnd, 0);
        label("Mirakurun URL", 18);
        let ctl_url = create_control("EDIT", &cfg.mirakurun_url, WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL, 170, 16, 360, 24, hwnd, 0);
        label("EDCBフォルダ", 56);
        let ctl_edcb = create_control("EDIT", &cfg.edcb_folder, WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL, 170, 54, 280, 24, hwnd, 0);
        create_control("BUTTON", "参照...", BS_PUSHBUTTON | WS_TABSTOP, 458, 54, 72, 24, hwnd, ID_BROWSE);
        label("取得間隔 (時間)", 94);
        let ctl_interval = create_control("EDIT", &format!("{}", cfg.interval_hours), WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL, 170, 92, 80, 24, hwnd, 0);
        label("失敗時リトライ (分)", 132);
        let ctl_retry = create_control("EDIT", &cfg.retry_minutes.to_string(), WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL, 170, 130, 80, 24, hwnd, 0);
        let ctl_fetch = create_control("BUTTON", "起動時にEPG取得する", BS_AUTOCHECKBOX | WS_TABSTOP, 170, 168, 240, 24, hwnd, 0);
        SendMessageW(ctl_fetch, BM_SETCHECK, if cfg.fetch_on_start { BST_CHECKED } else { 0 }, 0);
        let ctl_startup = create_control("BUTTON", "Windows起動時に自動開始する", BS_AUTOCHECKBOX | WS_TABSTOP, 170, 200, 280, 24, hwnd, 0);
        SendMessageW(ctl_startup, BM_SETCHECK, if startup_registered() { BST_CHECKED } else { 0 }, 0);
        create_control("STATIC", "※スタートアップ登録は「保存」で反映されます", 0, 170, 228, 340, 22, hwnd, 0);
        create_control("BUTTON", "自動検出", BS_PUSHBUTTON | WS_TABSTOP, 16, 330, 110, 30, hwnd, ID_AUTODETECT);
        create_control("BUTTON", "保存", BS_PUSHBUTTON | WS_TABSTOP, 340, 330, 90, 30, hwnd, ID_SAVE);
        create_control("BUTTON", "キャンセル", BS_PUSHBUTTON | WS_TABSTOP, 440, 330, 90, 30, hwnd, ID_CANCEL);
        {
            let mut guard = state().lock().unwrap();
            if let Some(st) = guard.as_mut() {
                st.settings_hwnd = hwnd as usize;
                st.ctl_url = ctl_url as usize;
                st.ctl_edcb = ctl_edcb as usize;
                st.ctl_interval = ctl_interval as usize;
                st.ctl_retry = ctl_retry as usize;
                st.ctl_fetch_on_start = ctl_fetch as usize;
                st.ctl_startup = ctl_startup as usize;
            }
        }
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
        SetForegroundWindow(hwnd);
    }
}

fn control_text(hwnd: usize) -> String {
    let mut buf = [0u16; 1024];
    unsafe {
        GetWindowTextW(hwnd as HWND, buf.as_mut_ptr(), buf.len() as i32);
    }
    from_wide(&buf).trim().to_string()
}
fn control_checked(hwnd: usize) -> bool {
    unsafe { SendMessageW(hwnd as HWND, BM_GETCHECK, 0, 0) == BST_CHECKED as isize }
}

unsafe extern "system" fn settings_wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            match w & 0xFFFF {
                ID_CANCEL => {
                    DestroyWindow(hwnd);
                }
                ID_BROWSE => {
                    if let Some(folder) = choose_folder(hwnd, "EDCBのフォルダ (EpgTimerSrv.exeのある場所) を選んでください") {
                        let ctl = state().lock().unwrap().as_ref().map(|st| st.ctl_edcb).unwrap_or(0);
                        if ctl != 0 {
                            SetWindowTextW(ctl as HWND, wide(&folder.display().to_string()).as_ptr());
                        }
                    }
                }
                ID_AUTODETECT => {
                    let (ctl_url, ctl_edcb, cur_url) = {
                        let guard = state().lock().unwrap();
                        match guard.as_ref() {
                            Some(st) => (st.ctl_url, st.ctl_edcb, control_text(st.ctl_url)),
                            None => (0, 0, String::new()),
                        }
                    };
                    let mut found: Vec<String> = Vec::new();
                    let folders = detect::detect_edcb_folders();
                    if let Some(first) = folders.first() {
                        if ctl_edcb != 0 {
                            SetWindowTextW(ctl_edcb as HWND, wide(&first.display().to_string()).as_ptr());
                        }
                        found.push(format!("EDCBフォルダ: {}", first.display()));
                        if folders.len() > 1 {
                            found.push(format!("(他に候補{}件あり。違う場合は参照で選んでください)", folders.len() - 1));
                        }
                    } else {
                        found.push("EDCBフォルダ: 見つかりませんでした".to_string());
                    }
                    match detect::detect_mirakurun_url(&cur_url) {
                        Some(url) => {
                            if ctl_url != 0 {
                                SetWindowTextW(ctl_url as HWND, wide(&url).as_ptr());
                            }
                            found.push(format!("Mirakurun URL: {}", url));
                        }
                        None => found.push("Mirakurun URL: 見つかりませんでした (手入力してください)".to_string()),
                    }
                    MessageBoxW(hwnd, wide(&found.join("\n")).as_ptr(), wide("自動検出").as_ptr(), MB_OK | MB_ICONINFORMATION);
                }
                ID_SAVE => {
                    let (mut cfg, config_path, startup_on) = {
                        let guard = state().lock().unwrap();
                        let Some(st) = guard.as_ref() else { return 0 };
                        let mut cfg = st.cfg.clone();
                        cfg.mirakurun_url = control_text(st.ctl_url).trim_end_matches('/').to_string();
                        cfg.edcb_folder = control_text(st.ctl_edcb);
                        cfg.interval_hours = control_text(st.ctl_interval)
                            .parse::<f64>().unwrap_or(6.0).clamp(0.1, 168.0);
                        cfg.retry_minutes = control_text(st.ctl_retry)
                            .parse().unwrap_or(10).clamp(1, 1440);
                        cfg.fetch_on_start = control_checked(st.ctl_fetch_on_start);
                        (cfg, st.config_path.clone(), control_checked(st.ctl_startup))
                    };
                    if cfg.mirakurun_url.is_empty() {
                        cfg.mirakurun_url = "http://127.0.0.1:40772".to_string();
                    }
                    let mut errors: Vec<String> = Vec::new();
                    if let Err(e) = save_config(&config_path, &cfg) {
                        errors.push(e);
                    }
                    if startup_on != startup_registered() {
                        if let Err(e) = set_startup_registered(startup_on) {
                            errors.push(e);
                        } else {
                            log_line(if startup_on {
                                "スタートアップに登録しました"
                            } else {
                                "スタートアップ登録を削除しました"
                            });
                        }
                    }
                    if errors.is_empty() {
                        {
                            let mut guard = state().lock().unwrap();
                            if let Some(st) = guard.as_mut() {
                                st.cfg = cfg;
                                if !st.fetching {
                                    st.next_due = Instant::now()
                                        + Duration::from_secs_f64(st.cfg.interval_hours * 3600.0);
                                }
                            }
                        }
                        log_line("設定を保存しました");
                        DestroyWindow(hwnd);
                    } else {
                        MessageBoxW(hwnd, wide(&errors.join("\n")).as_ptr(), wide("保存エラー").as_ptr(), MB_OK | MB_ICONERROR);
                    }
                }
                _ => {}
            }
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            let mut guard = state().lock().unwrap();
            if let Some(st) = guard.as_mut() {
                st.settings_hwnd = 0;
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, w, l),
    }
}

// ---------- トレイメニュー ----------
fn show_menu(hwnd: HWND) {
    let (fetching, last_time, last_result) = {
        let guard = state().lock().unwrap();
        match guard.as_ref() {
            Some(st) => (st.fetching, st.last_time.clone(), st.last_result.clone()),
            None => (false, String::new(), String::new()),
        }
    };
    unsafe {
        let menu = CreatePopupMenu();
        let fetch_flags = if fetching { MF_STRING | MF_GRAYED } else { MF_STRING };
        AppendMenuW(menu, fetch_flags, ID_FETCH_NOW, wide(if fetching { "EPG取得中..." } else { "今すぐEPG取得" }).as_ptr());
        AppendMenuW(menu, MF_STRING, ID_SETTINGS, wide("設定...").as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        let last = if last_time.is_empty() {
            "最終取得: まだありません".to_string()
        } else {
            format!("最終取得: {}", last_time)
        };
        AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, wide(&last).as_ptr());
        if !last_result.is_empty() {
            let short: String = last_result.chars().take(60).collect();
            AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, wide(&format!("結果: {}", short)).as_ptr());
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        let startup_flags = MF_STRING | if startup_registered() { MF_CHECKED } else { 0 };
        AppendMenuW(menu, startup_flags, ID_STARTUP, wide("Windows起動時に自動開始").as_ptr());
        AppendMenuW(menu, MF_STRING, ID_OPEN_LOG, wide("ログを開く").as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, ID_EXIT, wide("終了").as_ptr());
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, std::ptr::null());
        PostMessageW(hwnd, 0x0000, 0, 0); // WM_NULL (メニューを確実に閉じる)
        DestroyMenu(menu);
    }
}

unsafe extern "system" fn main_wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let taskbar_created = state()
        .lock()
        .unwrap()
        .as_ref()
        .map(|st| st.taskbar_created_msg)
        .unwrap_or(0);
    if msg != 0 && msg == taskbar_created {
        // Explorer再起動でアイコンが消えたら付け直す
        let (icon_state, tip) = {
            let guard = state().lock().unwrap();
            match guard.as_ref() {
                Some(st) => (st.icon_state, current_tip(st)),
                None => (IconState::Idle, "mirakurun-epg-edcb".to_string()),
            }
        };
        tray_add(hwnd, icon_state, &tip);
        return 0;
    }
    match msg {
        WM_TRAYICON => {
            match l as u32 {
                WM_RBUTTONUP | WM_LBUTTONUP => show_menu(hwnd),
                WM_LBUTTONDBLCLK => open_settings(),
                _ => {}
            }
            0
        }
        WM_COMMAND => {
            match w & 0xFFFF {
                ID_FETCH_NOW => start_fetch(),
                ID_SETTINGS => open_settings(),
                ID_STARTUP => {
                    let on = !startup_registered();
                    match set_startup_registered(on) {
                        Ok(()) => {
                            log_line(if on {
                                "スタートアップに登録しました"
                            } else {
                                "スタートアップ登録を削除しました"
                            });
                            tray_balloon(
                                hwnd,
                                "mirakurun-epg-edcb",
                                if on {
                                    "Windows起動時に自動開始します"
                                } else {
                                    "Windows起動時の自動開始を解除しました"
                                },
                                false,
                            );
                        }
                        Err(e) => {
                            MessageBoxW(hwnd, wide(&e).as_ptr(), wide("スタートアップ設定").as_ptr(), MB_OK | MB_ICONERROR);
                        }
                    }
                }
                ID_OPEN_LOG => {
                    let log = exe_dir().join("mirakurun-epg-edcb.log");
                    if !log.exists() {
                        let _ = std::fs::write(&log, "");
                    }
                    ShellExecuteW(
                        hwnd,
                        wide("open").as_ptr(),
                        wide(&log.display().to_string()).as_ptr(),
                        std::ptr::null(),
                        std::ptr::null(),
                        SW_SHOW,
                    );
                }
                ID_EXIT => {
                    DestroyWindow(hwnd);
                }
                _ => {}
            }
            0
        }
        WM_TIMER => {
            let due = {
                let guard = state().lock().unwrap();
                match guard.as_ref() {
                    Some(st) => !st.fetching && Instant::now() >= st.next_due,
                    None => false,
                }
            };
            if due {
                start_fetch();
            }
            0
        }
        WM_DESTROY => {
            KillTimer(hwnd, TIMER_ID);
            tray_delete(hwnd);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, w, l),
    }
}

// ---------- 初回自動検出 ----------
/// 検出して設定を補う。手入力が必要なら true を返す (設定画面を開く)。
fn initial_detect(cfg: &mut Config, ini_existed: bool) -> bool {
    let mut need_settings = false;
    let edcb_ok = !cfg.edcb_folder.is_empty()
        && detect::valid_edcb_folder(std::path::Path::new(&cfg.edcb_folder));
    if !edcb_ok {
        let folders = detect::detect_edcb_folders();
        match folders.len() {
            1 => {
                cfg.edcb_folder = folders[0].display().to_string();
                log_line(&format!("自動検出: EDCBフォルダ {}", cfg.edcb_folder));
            }
            0 => {
                log_line("自動検出: EDCBフォルダが見つかりません。フォルダ選択で指定してください");
                match choose_folder(std::ptr::null_mut(), "EDCBのフォルダ (EpgTimerSrv.exeのある場所) を選んでください") {
                    Some(folder) => {
                        cfg.edcb_folder = folder.display().to_string();
                    }
                    None => need_settings = true,
                }
            }
            _ => {
                log_line(&format!(
                    "自動検出: EDCBフォルダ候補が{}件あります。フォルダ選択で指定してください",
                    folders.len()
                ));
                for f in &folders {
                    log_line(&format!("  候補: {}", f.display()));
                }
                match choose_folder(std::ptr::null_mut(), "EDCBのフォルダ候補が複数あります。正しいフォルダを選んでください") {
                    Some(folder) => {
                        cfg.edcb_folder = folder.display().to_string();
                    }
                    None => {
                        cfg.edcb_folder = folders[0].display().to_string();
                        need_settings = true;
                    }
                }
            }
        }
    }
    if !ini_existed || cfg.mirakurun_url.is_empty() {
        match detect::detect_mirakurun_url(&cfg.mirakurun_url) {
            Some(url) => {
                cfg.mirakurun_url = url;
                log_line(&format!("自動検出: Mirakurun URL {}", cfg.mirakurun_url));
            }
            None => {
                log_line("自動検出: Mirakurunが見つかりません。設定画面でURLを入力してください");
                need_settings = true;
            }
        }
    }
    need_settings
}

pub(crate) fn run_tray(args: Args) -> Result<(), String> {
    unsafe {
        // 常駐時はコンソール窓を出さない (CLI実行時はそのまま)
        FreeConsole();
        // 二重起動防止
        let mutex = CreateMutexW(
            std::ptr::null_mut(),
            0,
            wide("Local\\mirakurun-epg-edcb-tray").as_ptr(),
        );
        if !mutex.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            log_line("既に常駐しています (二重起動しません)");
            return Ok(());
        }
        // mutexハンドルはプロセス終了まで保持する (閉じない)
        let _ = mutex;

        set_log_path(Some(exe_dir().join("mirakurun-epg-edcb.log")));
        let config_path = args
            .config
            .clone()
            .unwrap_or_else(|| exe_dir().join("mirakurun-epg-edcb.ini"));
        let ini_existed = config_path.exists();
        let mut cfg = load_config(&config_path)?;
        let need_settings = initial_detect(&mut cfg, ini_existed);
        // 検出結果と既定値 (間隔等) をiniへ保存して次回から自動
        if let Err(e) = save_config(&config_path, &cfg) {
            log_line(&format!("警告: 設定を保存できません: {}", e));
        }
        log_line(&format!(
            "常駐開始: Mirakurun={} EDCB={} 間隔={}時間 起動時取得={}",
            cfg.mirakurun_url,
            cfg.edcb_folder,
            cfg.interval_hours,
            if cfg.fetch_on_start { "する" } else { "しない" }
        ));

        let class = wide("MirakurunEpgTray");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(main_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: GetModuleHandleW(std::ptr::null()),
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            0, class.as_ptr(), wide("mirakurun-epg-edcb").as_ptr(),
            WS_OVERLAPPED, 0, 0, 0, 0,
            std::ptr::null_mut(), std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()), std::ptr::null_mut(),
        );
        if hwnd.is_null() {
            return Err("ウィンドウを作成できません".into());
        }
        ShowWindow(hwnd, SW_HIDE);
        let next_due = if cfg.fetch_on_start {
            Instant::now() + Duration::from_secs(3)
        } else {
            Instant::now() + Duration::from_secs_f64(cfg.interval_hours * 3600.0)
        };
        {
            let mut guard = state().lock().unwrap();
            *guard = Some(State {
                hwnd: hwnd as usize,
                settings_hwnd: 0,
                config_path,
                cfg,
                fetching: false,
                last_time: String::new(),
                last_result: String::new(),
                next_due,
                first_success_notified: false,
                icon_state: IconState::Idle,
                taskbar_created_msg: RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
                ctl_url: 0,
                ctl_edcb: 0,
                ctl_interval: 0,
                ctl_retry: 0,
                ctl_fetch_on_start: 0,
                ctl_startup: 0,
            });
        }
        tray_add(hwnd, IconState::Idle, "mirakurun-epg-edcb: 待機中");
        SetTimer(hwnd, TIMER_ID, 20_000, None);
        if need_settings {
            open_settings();
        }
        let mut msg: MSG = std::mem::zeroed();
        loop {
            let r = GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0);
            if r <= 0 {
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        Ok(())
    }
}
