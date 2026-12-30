// タスクトレイ (通知領域) 常駐。外部クレートなしでWin32 APIを直接呼ぶ。
// 右クリックメニュー: 今すぐ取得 / 設定 / セットアップ / 最終取得・結果 /
// Windows起動時に自動開始 (チェック表示) / ログを開く / 終了。
// 初回 (SetupDone未設定) はセットアップウィザードを表示し、
// 自動検出 (EDCBフォルダ / BonDriver_Mirakurun設定 / LANスキャン) の
// 成否と出所を画面とログの両方に出す。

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
const WM_DETECT_DONE: u32 = WM_APP + 3;
const WM_TEST_DONE: u32 = WM_APP + 4;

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
const BS_GROUPBOX: u32 = 0x00000007;
const SS_LEFT: u32 = 0x00000000;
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
const MB_YESNO: u32 = 0x00000004;
const IDYES: i32 = 6;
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
const ID_SETUP: usize = 1006;
const ID_SAVE: usize = 2001;
const ID_CANCEL: usize = 2002;
const ID_BROWSE: usize = 2003;
const ID_AUTODETECT: usize = 2004;
const ID_TEST: usize = 2005;
const ID_OPEN_SETUP: usize = 2006;
const ID_WIZ_BACK: usize = 3001;
const ID_WIZ_NEXT: usize = 3002;
const ID_WIZ_CANCEL: usize = 3003;
const ID_WIZ_BROWSE: usize = 3004;
const ID_WIZ_TEST: usize = 3005;
const ID_WIZ_DETECT: usize = 3006;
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
    fn EnableWindow(hwnd: HWND, enable: i32) -> i32;
    fn GetSystemMetrics(index: i32) -> i32;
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
    fn CreateFontW(
        height: i32, width: i32, escapement: i32, orientation: i32, weight: i32,
        italic: u32, underline: u32, strikeout: u32, charset: u32,
        out_precision: u32, clip_precision: u32, quality: u32,
        pitch_and_family: u32, face: *const u16,
    ) -> *mut c_void;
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
    ctl_status: usize,
    ctl_test_btn: usize,
    ctl_detect_btn: usize,
    // セットアップウィザード
    wizard_hwnd: usize,
    wiz_page: u32,
    wiz_title: usize,
    wiz_desc: usize,
    wiz_edcb_label: usize,
    wiz_edcb: usize,
    wiz_browse: usize,
    wiz_url_label: usize,
    wiz_url: usize,
    wiz_test_btn: usize,
    wiz_detect_btn: usize,
    wiz_status: usize,
    wiz_interval_label: usize,
    wiz_interval: usize,
    wiz_retry_label: usize,
    wiz_retry: usize,
    wiz_fetch_chk: usize,
    wiz_startup_chk: usize,
    wiz_summary: usize,
    wiz_fetch_now_chk: usize,
    wiz_cancel: usize,
    wiz_back: usize,
    wiz_next: usize,
    // 自動検出 / 接続テスト (スレッド結果の受け渡し)
    detecting: bool,
    detect_target: Option<UiTarget>,
    detect_outcome: Option<DetectOutcome>,
    testing: bool,
    test_target: Option<UiTarget>,
    test_result: Option<String>,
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
            setup: false,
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

// ---------- 設定画面 / セットアップウィザード 共通 ----------
fn make_font(px: i32, bold: bool) -> *mut c_void {
    unsafe {
        CreateFontW(
            -px, 0, 0, 0,
            if bold { 700 } else { 400 },
            0, 0, 0, 1, // DEFAULT_CHARSET
            0, 0, 0, 0,
            wide("Yu Gothic UI").as_ptr(),
        )
    }
}

fn create_control(
    class: &str, text: &str, style: u32, x: i32, y: i32, w: i32, h: i32,
    parent: HWND, id: usize,
) -> HWND {
    create_control_font(class, text, style, x, y, w, h, parent, id, 15, false)
}

fn create_control_font(
    class: &str, text: &str, style: u32, x: i32, y: i32, w: i32, h: i32,
    parent: HWND, id: usize, px: i32, bold: bool,
) -> HWND {
    unsafe {
        let hwnd = CreateWindowExW(
            0, wide(class).as_ptr(), wide(text).as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            x, y, w, h, parent, id as HMENU,
            GetModuleHandleW(std::ptr::null()), std::ptr::null_mut(),
        );
        // フォントハンドルはプロセス寿命の間使うので意図的に保持する (数個のみ)
        SendMessageW(hwnd, WM_SETFONT, make_font(px, bold) as usize, 1);
        hwnd
    }
}

fn centered(w: i32, h: i32) -> (i32, i32) {
    unsafe {
        let sw = GetSystemMetrics(0); // SM_CXSCREEN
        let sh = GetSystemMetrics(1); // SM_CYSCREEN
        (((sw - w) / 2).max(0), ((sh - h) / 2).max(0))
    }
}

fn set_text(ctl: usize, text: &str) {
    if ctl != 0 {
        unsafe { SetWindowTextW(ctl as HWND, wide(text).as_ptr()) };
    }
}
fn show_ctl(ctl: usize, show: bool) {
    if ctl != 0 {
        unsafe { ShowWindow(ctl as HWND, if show { SW_SHOW } else { SW_HIDE }) };
    }
}
fn enable_ctl(ctl: usize, on: bool) {
    if ctl != 0 {
        unsafe { EnableWindow(ctl as HWND, if on { 1 } else { 0 }) };
    }
}
fn control_text(hwnd: usize) -> String {
    let mut buf = [0u16; 1024];
    if hwnd != 0 {
        unsafe { GetWindowTextW(hwnd as HWND, buf.as_mut_ptr(), buf.len() as i32) };
    }
    from_wide(&buf).trim().to_string()
}
fn control_checked(hwnd: usize) -> bool {
    hwnd != 0 && unsafe { SendMessageW(hwnd as HWND, BM_GETCHECK, 0, 0) } == BST_CHECKED as isize
}
fn set_checked(ctl: usize, on: bool) {
    if ctl != 0 {
        unsafe { SendMessageW(ctl as HWND, BM_SETCHECK, if on { BST_CHECKED } else { 0 }, 0) };
    }
}

#[derive(Clone, Copy, PartialEq)]
enum UiTarget {
    Settings,
    Wizard,
}

struct DetectOutcome {
    edcb: Option<PathBuf>,
    edcb_source: String,
    mira: detect::MirakurunDetect,
}

/// 自動検出をスレッドで実行し、結果を画面とログの両方に出す。
fn start_detect(target: UiTarget) {
    let (main_hwnd, existing_url, edcb_hint) = {
        let mut guard = state().lock().unwrap();
        let Some(st) = guard.as_mut() else { return };
        if st.detecting {
            return;
        }
        st.detecting = true;
        st.detect_target = Some(target);
        let (url_ctl, edcb_ctl) = match target {
            UiTarget::Settings => (st.ctl_url, st.ctl_edcb),
            UiTarget::Wizard => (st.wiz_url, st.wiz_edcb),
        };
        (
            st.hwnd,
            detect::normalize_url(&control_text(url_ctl)),
            control_text(edcb_ctl),
        )
    };
    set_detect_status(target, "自動検出中... EDCBフォルダとMirakurunを探しています");
    set_detect_busy_ui(target, true);
    log_line("自動検出を開始しました");
    std::thread::spawn(move || {
        // EDCB: 現在の入力が正しければそれを尊重、無ければ候補の先頭
        let hint = PathBuf::from(&edcb_hint);
        let (edcb, edcb_source) = if !edcb_hint.is_empty() && detect::valid_edcb_folder(&hint) {
            log_line(&format!("自動検出: EDCBフォルダ {} (現在の設定)", edcb_hint));
            (Some(hint), "現在の設定".to_string())
        } else {
            let folders = detect::detect_edcb_folders();
            match folders.len() {
                0 => {
                    log_line("自動検出: EDCBフォルダが見つかりませんでした");
                    (None, "見つかりませんでした。「参照...」で選んでください".to_string())
                }
                1 => {
                    log_line(&format!("自動検出: EDCBフォルダ {} が見つかりました", folders[0].display()));
                    (Some(folders[0].clone()), "自動検出".to_string())
                }
                n => {
                    log_line(&format!("自動検出: EDCBフォルダ候補が{}件あります。先頭を提示します", n));
                    for f in &folders {
                        log_line(&format!("  候補: {}", f.display()));
                    }
                    (
                        Some(folders[0].clone()),
                        format!("自動検出 (候補{}件の先頭。違う場合は「参照...」で変更)", n),
                    )
                }
            }
        };
        let mira = detect::detect_mirakurun(&existing_url, edcb.as_deref());
        {
            let mut guard = state().lock().unwrap();
            if let Some(st) = guard.as_mut() {
                st.detect_outcome = Some(DetectOutcome { edcb, edcb_source, mira });
            }
        }
        unsafe { PostMessageW(main_hwnd as HWND, WM_DETECT_DONE, 0, 0) };
    });
}

fn set_detect_status(target: UiTarget, text: &str) {
    let ctl = {
        let guard = state().lock().unwrap();
        match guard.as_ref() {
            Some(st) => match target {
                UiTarget::Settings => st.ctl_status,
                UiTarget::Wizard => st.wiz_status,
            },
            None => 0,
        }
    };
    set_text(ctl, text);
}

fn set_detect_busy_ui(target: UiTarget, busy: bool) {
    let (detect_btn, test_btn, next_btn) = {
        let guard = state().lock().unwrap();
        match guard.as_ref() {
            Some(st) => match target {
                UiTarget::Settings => (st.ctl_detect_btn, st.ctl_test_btn, 0),
                UiTarget::Wizard => (st.wiz_detect_btn, st.wiz_test_btn, st.wiz_next),
            },
            None => (0, 0, 0),
        }
    };
    enable_ctl(detect_btn, !busy);
    enable_ctl(test_btn, !busy);
    if next_btn != 0 {
        enable_ctl(next_btn, !busy);
    }
}

fn apply_detect_done() {
    let (target, outcome) = {
        let mut guard = state().lock().unwrap();
        let Some(st) = guard.as_mut() else { return };
        st.detecting = false;
        (st.detect_target.take(), st.detect_outcome.take())
    };
    let (Some(target), Some(outcome)) = (target, outcome) else { return };
    let (edcb_ctl, url_ctl) = {
        let guard = state().lock().unwrap();
        match guard.as_ref() {
            Some(st) => match target {
                UiTarget::Settings => (st.ctl_edcb, st.ctl_url),
                UiTarget::Wizard => (st.wiz_edcb, st.wiz_url),
            },
            None => (0, 0),
        }
    };
    let mut lines: Vec<String> = Vec::new();
    match &outcome.edcb {
        Some(p) => {
            set_text(edcb_ctl, &p.display().to_string());
            lines.push(format!("EDCBフォルダ: {} ({})", p.display(), outcome.edcb_source));
        }
        None => lines.push(format!("EDCBフォルダ: {}", outcome.edcb_source)),
    }
    match &outcome.mira.url {
        Some(url) => {
            set_text(url_ctl, url);
            if outcome.mira.responded {
                lines.push(format!(
                    "Mirakurun: {} ({}) 接続OK{}",
                    url,
                    outcome.mira.source,
                    outcome
                        .mira
                        .version
                        .as_ref()
                        .map(|v| format!(" / バージョン {}", v))
                        .unwrap_or_default()
                ));
            } else {
                lines.push(format!(
                    "Mirakurun: {} ({}) ただし応答しません。起動しているか確認してください",
                    url, outcome.mira.source
                ));
            }
        }
        None => lines.push("Mirakurun: 見つかりませんでした。URLを入力して「接続テスト」してください".to_string()),
    }
    let summary = lines.join("\r\n");
    log_line(&format!("自動検出結果: {}", lines.join(" / ")));
    set_detect_status(target, &summary);
    set_detect_busy_ui(target, false);
    if target == UiTarget::Wizard {
        refresh_wizard_page_status();
    }
}

/// 接続テストをスレッドで実行し、結果を画面とログに出す。
fn start_test(target: UiTarget) {
    let (main_hwnd, url) = {
        let mut guard = state().lock().unwrap();
        let Some(st) = guard.as_mut() else { return };
        if st.testing || st.detecting {
            return;
        }
        let url_ctl = match target {
            UiTarget::Settings => st.ctl_url,
            UiTarget::Wizard => st.wiz_url,
        };
        let url = detect::normalize_url(&control_text(url_ctl));
        if url.is_empty() {
            drop(guard);
            set_detect_status(target, "Mirakurun URLが空です。入力してください");
            return;
        }
        set_text(url_ctl, &url);
        st.testing = true;
        st.test_target = Some(target);
        (st.hwnd, url)
    };
    set_detect_status(target, &format!("接続テスト中... {}", url));
    set_detect_busy_ui(target, true);
    std::thread::spawn(move || {
        let version = detect::probe_mirakurun_version(&url, Duration::from_secs(3));
        let text = match &version {
            Some(v) => format!("接続OK: {} (Mirakurun {})", url, v),
            None => format!(
                "接続失敗: {} が応答しません。Mirakurunの起動・URL・ポートを確認してください",
                url
            ),
        };
        log_line(&format!("接続テスト: {}", text));
        {
            let mut guard = state().lock().unwrap();
            if let Some(st) = guard.as_mut() {
                st.test_result = Some(text);
            }
        }
        unsafe { PostMessageW(main_hwnd as HWND, WM_TEST_DONE, 0, 0) };
    });
}

fn apply_test_done() {
    let (target, text) = {
        let mut guard = state().lock().unwrap();
        let Some(st) = guard.as_mut() else { return };
        st.testing = false;
        (st.test_target.take(), st.test_result.take())
    };
    if let (Some(target), Some(text)) = (target, text) {
        set_detect_status(target, &text);
        set_detect_busy_ui(target, false);
    }
}

// ---------- 設定画面 ----------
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
        let (x, y) = centered(660, 560);
        let hwnd = CreateWindowExW(
            0, class.as_ptr(), wide("mirakurun-epg-edcb 設定").as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
            x, y, 660, 560, parent, std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()), std::ptr::null_mut(),
        );
        if hwnd.is_null() {
            return;
        }
        create_control_font("STATIC", "設定", 0, 24, 16, 200, 30, hwnd, 0, 22, true);
        create_control("STATIC", "MirakurunのEPGをEDCB (EpgTimer) の番組表へ投入します", 0, 24, 48, 560, 22, hwnd, 0);

        // 接続先グループ
        create_control("BUTTON", "接続先", BS_GROUPBOX, 20, 82, 604, 196, hwnd, 0);
        create_control("STATIC", "EDCBフォルダ", 0, 40, 116, 130, 24, hwnd, 0);
        let ctl_edcb = create_control("EDIT", &cfg.edcb_folder, WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL, 176, 112, 340, 28, hwnd, 0);
        create_control("BUTTON", "参照...", BS_PUSHBUTTON | WS_TABSTOP, 524, 112, 84, 28, hwnd, ID_BROWSE);
        create_control("STATIC", "Mirakurun URL", 0, 40, 158, 130, 24, hwnd, 0);
        let ctl_url = create_control("EDIT", &cfg.mirakurun_url, WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL, 176, 154, 340, 28, hwnd, 0);
        let ctl_test_btn = create_control("BUTTON", "接続テスト", BS_PUSHBUTTON | WS_TABSTOP, 524, 154, 84, 28, hwnd, ID_TEST);
        let ctl_detect_btn = create_control("BUTTON", "自動検出", BS_PUSHBUTTON | WS_TABSTOP, 176, 196, 120, 30, hwnd, ID_AUTODETECT);
        create_control("STATIC", "BonDriver_Mirakurunの設定も探します", 0, 308, 200, 300, 24, hwnd, 0);
        let ctl_status = create_control(
            "STATIC",
            "「自動検出」で接続先を探し、「接続テスト」でMirakurunへの接続を確認できます",
            SS_LEFT, 40, 236, 568, 36, hwnd, 0,
        );

        // 自動取得グループ
        create_control("BUTTON", "自動取得", BS_GROUPBOX, 20, 292, 604, 150, hwnd, 0);
        create_control("STATIC", "取得間隔 (時間)", 0, 40, 326, 130, 24, hwnd, 0);
        let ctl_interval = create_control("EDIT", &format!("{}", cfg.interval_hours), WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL, 176, 322, 80, 28, hwnd, 0);
        create_control("STATIC", "失敗時リトライ (分)", 0, 292, 326, 150, 24, hwnd, 0);
        let ctl_retry = create_control("EDIT", &cfg.retry_minutes.to_string(), WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL, 448, 322, 80, 28, hwnd, 0);
        let ctl_fetch = create_control("BUTTON", "起動時にEPG取得する", BS_AUTOCHECKBOX | WS_TABSTOP, 40, 364, 260, 26, hwnd, 0);
        set_checked(ctl_fetch as usize, cfg.fetch_on_start);
        let ctl_startup = create_control("BUTTON", "Windows起動時に自動開始する (スタートアップ登録)", BS_AUTOCHECKBOX | WS_TABSTOP, 40, 398, 460, 26, hwnd, 0);
        set_checked(ctl_startup as usize, startup_registered());

        create_control("BUTTON", "セットアップ...", BS_PUSHBUTTON | WS_TABSTOP, 20, 466, 140, 34, hwnd, ID_OPEN_SETUP);
        create_control("BUTTON", "保存", BS_PUSHBUTTON | WS_TABSTOP, 424, 466, 96, 34, hwnd, ID_SAVE);
        create_control("BUTTON", "キャンセル", BS_PUSHBUTTON | WS_TABSTOP, 528, 466, 96, 34, hwnd, ID_CANCEL);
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
                st.ctl_status = ctl_status as usize;
                st.ctl_test_btn = ctl_test_btn as usize;
                st.ctl_detect_btn = ctl_detect_btn as usize;
            }
        }
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
        SetForegroundWindow(hwnd);
    }
}

/// 設定画面/ウィザードの入力をConfigへ反映して保存する。エラー文字列を返す。
fn apply_and_save(cfg: Config, startup_on: bool) -> Result<(), String> {
    let config_path = {
        let guard = state().lock().unwrap();
        match guard.as_ref() {
            Some(st) => st.config_path.clone(),
            None => return Err("内部状態がありません".into()),
        }
    };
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
        let mut guard = state().lock().unwrap();
        if let Some(st) = guard.as_mut() {
            st.cfg = cfg;
            if !st.fetching {
                st.next_due = Instant::now()
                    + Duration::from_secs_f64(st.cfg.interval_hours * 3600.0);
            }
        }
        log_line("設定を保存しました");
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

unsafe extern "system" fn settings_wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            match w & 0xFFFF {
                ID_CANCEL => { DestroyWindow(hwnd); }
                ID_BROWSE => {
                    if let Some(folder) = choose_folder(hwnd, "EDCBのフォルダ (EpgTimerSrv.exeのある場所) を選んでください") {
                        let ctl = state().lock().unwrap().as_ref().map(|st| st.ctl_edcb).unwrap_or(0);
                        set_text(ctl, &folder.display().to_string());
                        set_detect_status(UiTarget::Settings, &format!("EDCBフォルダ: {} (手動選択)", folder.display()));
                        log_line(&format!("EDCBフォルダを手動選択: {}", folder.display()));
                    }
                }
                ID_AUTODETECT => start_detect(UiTarget::Settings),
                ID_TEST => start_test(UiTarget::Settings),
                ID_OPEN_SETUP => {
                    DestroyWindow(hwnd);
                    open_wizard();
                }
                ID_SAVE => {
                    let (mut cfg, startup_on) = {
                        let guard = state().lock().unwrap();
                        let Some(st) = guard.as_ref() else { return 0 };
                        let mut cfg = st.cfg.clone();
                        cfg.mirakurun_url = detect::normalize_url(&control_text(st.ctl_url));
                        cfg.edcb_folder = control_text(st.ctl_edcb);
                        cfg.interval_hours = control_text(st.ctl_interval)
                            .parse::<f64>().unwrap_or(6.0).clamp(0.1, 168.0);
                        cfg.retry_minutes = control_text(st.ctl_retry)
                            .parse().unwrap_or(10).clamp(1, 1440);
                        cfg.fetch_on_start = control_checked(st.ctl_fetch_on_start);
                        cfg.setup_done = true;
                        (cfg, control_checked(st.ctl_startup))
                    };
                    if cfg.mirakurun_url.is_empty() {
                        cfg.mirakurun_url = "http://127.0.0.1:40772".to_string();
                    }
                    match apply_and_save(cfg, startup_on) {
                        Ok(()) => { DestroyWindow(hwnd); }
                        Err(e) => {
                            MessageBoxW(hwnd, wide(&e).as_ptr(), wide("保存エラー").as_ptr(), MB_OK | MB_ICONERROR);
                        }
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

// ---------- セットアップウィザード ----------
fn open_wizard() {
    let (parent, cfg) = {
        let guard = state().lock().unwrap();
        let Some(st) = guard.as_ref() else { return };
        if st.wizard_hwnd != 0 {
            unsafe {
                ShowWindow(st.wizard_hwnd as HWND, SW_SHOW);
                SetForegroundWindow(st.wizard_hwnd as HWND);
            }
            return;
        }
        (st.hwnd as HWND, st.cfg.clone())
    };
    unsafe {
        let class = wide("MirakurunEpgWizard");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wizard_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: GetModuleHandleW(std::ptr::null()),
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: (5 + 1) as *mut c_void,
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        RegisterClassW(&wc);
        let (x, y) = centered(680, 560);
        let hwnd = CreateWindowExW(
            0, class.as_ptr(), wide("mirakurun-epg-edcb セットアップ").as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
            x, y, 680, 560, parent, std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()), std::ptr::null_mut(),
        );
        if hwnd.is_null() {
            return;
        }
        let wiz_title = create_control_font("STATIC", "", 0, 28, 20, 600, 34, hwnd, 0, 22, true);
        let wiz_desc = create_control("STATIC", "", SS_LEFT, 28, 62, 612, 66, hwnd, 0);

        // ページ1: EDCBフォルダ
        let wiz_edcb_label = create_control("STATIC", "EDCBフォルダ", 0, 28, 146, 140, 24, hwnd, 0);
        let wiz_edcb = create_control("EDIT", &cfg.edcb_folder, WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL, 28, 176, 470, 30, hwnd, 0);
        let wiz_browse = create_control("BUTTON", "参照...", BS_PUSHBUTTON | WS_TABSTOP, 508, 176, 96, 30, hwnd, ID_WIZ_BROWSE);

        // ページ2: Mirakurun URL
        let wiz_url_label = create_control("STATIC", "Mirakurun URL", 0, 28, 146, 160, 24, hwnd, 0);
        let wiz_url = create_control("EDIT", &cfg.mirakurun_url, WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL, 28, 176, 470, 30, hwnd, 0);
        let wiz_test_btn = create_control("BUTTON", "接続テスト", BS_PUSHBUTTON | WS_TABSTOP, 508, 176, 96, 30, hwnd, ID_WIZ_TEST);

        // 共通: 自動検出ボタンと状態表示
        let wiz_detect_btn = create_control("BUTTON", "自動検出", BS_PUSHBUTTON | WS_TABSTOP, 28, 222, 130, 32, hwnd, ID_WIZ_DETECT);
        let wiz_status = create_control("STATIC", "", SS_LEFT, 28, 268, 612, 92, hwnd, 0);

        // ページ3: 取得設定
        let wiz_interval_label = create_control("STATIC", "取得間隔 (時間)", 0, 28, 146, 150, 24, hwnd, 0);
        let wiz_interval = create_control("EDIT", &format!("{}", cfg.interval_hours), WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL, 188, 142, 90, 28, hwnd, 0);
        let wiz_retry_label = create_control("STATIC", "失敗時リトライ (分)", 0, 28, 190, 150, 24, hwnd, 0);
        let wiz_retry = create_control("EDIT", &cfg.retry_minutes.to_string(), WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL, 188, 186, 90, 28, hwnd, 0);
        let wiz_fetch_chk = create_control("BUTTON", "起動時にEPG取得する", BS_AUTOCHECKBOX | WS_TABSTOP, 28, 238, 300, 28, hwnd, 0);
        set_checked(wiz_fetch_chk as usize, cfg.fetch_on_start);
        let wiz_startup_chk = create_control("BUTTON", "Windows起動時に自動開始する (スタートアップ登録)", BS_AUTOCHECKBOX | WS_TABSTOP, 28, 278, 520, 28, hwnd, 0);
        set_checked(wiz_startup_chk as usize, startup_registered());

        // ページ4: 完了
        let wiz_summary = create_control("STATIC", "", SS_LEFT, 28, 146, 612, 170, hwnd, 0);
        let wiz_fetch_now_chk = create_control("BUTTON", "完了したら今すぐEPG取得する", BS_AUTOCHECKBOX | WS_TABSTOP, 28, 330, 340, 28, hwnd, 0);
        set_checked(wiz_fetch_now_chk as usize, true);

        // ナビゲーション
        let wiz_cancel = create_control("BUTTON", "キャンセル", BS_PUSHBUTTON | WS_TABSTOP, 28, 466, 110, 36, hwnd, ID_WIZ_CANCEL);
        let wiz_back = create_control("BUTTON", "戻る", BS_PUSHBUTTON | WS_TABSTOP, 404, 466, 100, 36, hwnd, ID_WIZ_BACK);
        let wiz_next = create_control("BUTTON", "次へ", BS_PUSHBUTTON | WS_TABSTOP, 516, 466, 110, 36, hwnd, ID_WIZ_NEXT);
        {
            let mut guard = state().lock().unwrap();
            if let Some(st) = guard.as_mut() {
                st.wizard_hwnd = hwnd as usize;
                st.wiz_page = 1;
                st.wiz_title = wiz_title as usize;
                st.wiz_desc = wiz_desc as usize;
                st.wiz_edcb_label = wiz_edcb_label as usize;
                st.wiz_edcb = wiz_edcb as usize;
                st.wiz_browse = wiz_browse as usize;
                st.wiz_url_label = wiz_url_label as usize;
                st.wiz_url = wiz_url as usize;
                st.wiz_test_btn = wiz_test_btn as usize;
                st.wiz_detect_btn = wiz_detect_btn as usize;
                st.wiz_status = wiz_status as usize;
                st.wiz_interval_label = wiz_interval_label as usize;
                st.wiz_interval = wiz_interval as usize;
                st.wiz_retry_label = wiz_retry_label as usize;
                st.wiz_retry = wiz_retry as usize;
                st.wiz_fetch_chk = wiz_fetch_chk as usize;
                st.wiz_startup_chk = wiz_startup_chk as usize;
                st.wiz_summary = wiz_summary as usize;
                st.wiz_fetch_now_chk = wiz_fetch_now_chk as usize;
                st.wiz_cancel = wiz_cancel as usize;
                st.wiz_back = wiz_back as usize;
                st.wiz_next = wiz_next as usize;
            }
        }
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
        SetForegroundWindow(hwnd);
    }
    show_wizard_page(1);
    log_line("セットアップウィザードを表示しました");
    // 開いた時点で自動検出を走らせ、成否を画面に出す
    start_detect(UiTarget::Wizard);
}

fn show_wizard_page(page: u32) {
    let st = {
        let mut guard = state().lock().unwrap();
        let Some(st) = guard.as_mut() else { return };
        st.wiz_page = page;
        // ハンドルをコピーしてロックを離す
        (
            st.wiz_title, st.wiz_desc, st.wiz_edcb_label, st.wiz_edcb, st.wiz_browse,
            st.wiz_url_label, st.wiz_url, st.wiz_test_btn, st.wiz_detect_btn, st.wiz_status,
            st.wiz_interval_label, st.wiz_interval, st.wiz_retry_label, st.wiz_retry,
            st.wiz_fetch_chk, st.wiz_startup_chk, st.wiz_summary, st.wiz_fetch_now_chk,
            st.wiz_back, st.wiz_next,
        )
    };
    let (title, desc, edcb_label, edcb, browse, url_label, url, test_btn, detect_btn, status,
        interval_label, interval, retry_label, retry, fetch_chk, startup_chk, summary,
        fetch_now_chk, back, next) = st;
    let p1 = page == 1;
    let p2 = page == 2;
    let p3 = page == 3;
    let p4 = page == 4;
    for (ctl, show) in [
        (edcb_label, p1), (edcb, p1), (browse, p1),
        (url_label, p2), (url, p2), (test_btn, p2),
        (detect_btn, p1 || p2), (status, p1 || p2),
        (interval_label, p3), (interval, p3), (retry_label, p3), (retry, p3),
        (fetch_chk, p3), (startup_chk, p3),
        (summary, p4), (fetch_now_chk, p4),
    ] {
        show_ctl(ctl, show);
    }
    enable_ctl(back, page > 1);
    match page {
        1 => {
            set_text(title, "セットアップ (1/4) EDCBフォルダ");
            set_text(desc, "MirakurunのEPGをEDCB (EpgTimer) の番組表へ投入します。\r\nまずEDCBのフォルダ (EpgTimerSrv.exeのある場所) を確認してください。自動検出の結果が入っています。");
            set_text(next, "次へ");
        }
        2 => {
            set_text(title, "セットアップ (2/4) Mirakurun");
            set_text(desc, "MirakurunのURLを確認してください。BonDriver_Mirakurunの設定ファイルがあれば、そこから自動で取得します。「接続テスト」で応答を確認できます。");
            set_text(next, "次へ");
        }
        3 => {
            set_text(title, "セットアップ (3/4) 自動取得");
            set_text(desc, "EPGを自動で取得する間隔と、Windows起動時の自動開始を選んでください。あとからトレイメニューの「設定」で変更できます。");
            set_text(next, "次へ");
        }
        _ => {
            set_text(title, "セットアップ (4/4) 完了");
            set_text(desc, "この内容で保存します。よければ「完了」を押してください。");
            set_text(next, "完了");
            refresh_wizard_summary();
        }
    }
}

/// 検出完了後、現在のページに応じた案内を状態欄へ足す。
fn refresh_wizard_page_status() {
    // 状態欄には検出結果が入っているので上書きしない。ページ表示だけ整える。
    let page = {
        let guard = state().lock().unwrap();
        guard.as_ref().map(|st| st.wiz_page).unwrap_or(1)
    };
    if page == 4 {
        refresh_wizard_summary();
    }
}

fn refresh_wizard_summary() {
    let (summary_ctl, edcb, url, interval, retry, fetch, startup) = {
        let guard = state().lock().unwrap();
        let Some(st) = guard.as_ref() else { return };
        (
            st.wiz_summary,
            control_text(st.wiz_edcb),
            detect::normalize_url(&control_text(st.wiz_url)),
            control_text(st.wiz_interval),
            control_text(st.wiz_retry),
            control_checked(st.wiz_fetch_chk),
            control_checked(st.wiz_startup_chk),
        )
    };
    set_text(
        summary_ctl,
        &format!(
            "EDCBフォルダ: {}\r\nMirakurun URL: {}\r\n取得間隔: {}時間 / 失敗時リトライ: {}分\r\n起動時にEPG取得: {}\r\nWindows起動時に自動開始: {}",
            if edcb.is_empty() { "(未指定)" } else { &edcb },
            if url.is_empty() { "(未指定)" } else { &url },
            interval,
            retry,
            if fetch { "する" } else { "しない" },
            if startup { "する" } else { "しない" },
        ),
    );
}

fn wizard_next(hwnd: HWND) {
    let page = {
        let guard = state().lock().unwrap();
        guard.as_ref().map(|st| st.wiz_page).unwrap_or(1)
    };
    match page {
        1 => {
            let edcb = {
                let guard = state().lock().unwrap();
                guard.as_ref().map(|st| control_text(st.wiz_edcb)).unwrap_or_default()
            };
            if edcb.is_empty() {
                unsafe {
                    MessageBoxW(hwnd, wide("EDCBフォルダを指定してください。「参照...」で選べます。").as_ptr(), wide("セットアップ").as_ptr(), MB_OK | MB_ICONINFORMATION);
                }
                return;
            }
            if !detect::valid_edcb_folder(std::path::Path::new(&edcb)) {
                let r = unsafe {
                    MessageBoxW(
                        hwnd,
                        wide("指定されたフォルダにEpgTimerSrv.exe / Common.ini / ChSet5.txt が見つかりません。\nこのまま続けますか?").as_ptr(),
                        wide("セットアップ").as_ptr(),
                        MB_YESNO | MB_ICONINFORMATION,
                    )
                };
                if r != IDYES {
                    return;
                }
                log_line(&format!("セットアップ: EDCBフォルダ {} は判定に合わないがユーザーが継続を選択", edcb));
            }
            show_wizard_page(2);
        }
        2 => {
            let url = {
                let guard = state().lock().unwrap();
                guard.as_ref().map(|st| detect::normalize_url(&control_text(st.wiz_url))).unwrap_or_default()
            };
            if url.is_empty() {
                unsafe {
                    MessageBoxW(hwnd, wide("Mirakurun URLを入力してください (例: http://192.168.1.10:40772)。").as_ptr(), wide("セットアップ").as_ptr(), MB_OK | MB_ICONINFORMATION);
                }
                return;
            }
            let url_ctl = state().lock().unwrap().as_ref().map(|st| st.wiz_url).unwrap_or(0);
            set_text(url_ctl, &url);
            show_wizard_page(3);
        }
        3 => show_wizard_page(4),
        _ => finish_wizard(hwnd),
    }
}

fn finish_wizard(hwnd: HWND) {
    let (mut cfg, startup_on, fetch_now) = {
        let guard = state().lock().unwrap();
        let Some(st) = guard.as_ref() else { return };
        let mut cfg = st.cfg.clone();
        cfg.edcb_folder = control_text(st.wiz_edcb);
        cfg.mirakurun_url = detect::normalize_url(&control_text(st.wiz_url));
        cfg.interval_hours = control_text(st.wiz_interval)
            .parse::<f64>().unwrap_or(6.0).clamp(0.1, 168.0);
        cfg.retry_minutes = control_text(st.wiz_retry)
            .parse().unwrap_or(10).clamp(1, 1440);
        cfg.fetch_on_start = control_checked(st.wiz_fetch_chk);
        cfg.setup_done = true;
        (
            cfg,
            control_checked(st.wiz_startup_chk),
            control_checked(st.wiz_fetch_now_chk),
        )
    };
    if cfg.mirakurun_url.is_empty() {
        cfg.mirakurun_url = "http://127.0.0.1:40772".to_string();
    }
    log_line(&format!(
        "セットアップ完了: EDCB={} Mirakurun={} 間隔={}時間 起動時取得={} スタートアップ={}",
        cfg.edcb_folder,
        cfg.mirakurun_url,
        cfg.interval_hours,
        if cfg.fetch_on_start { "する" } else { "しない" },
        if startup_on { "登録" } else { "なし" }
    ));
    match apply_and_save(cfg, startup_on) {
        Ok(()) => {
            unsafe { DestroyWindow(hwnd) };
            let main_hwnd = state().lock().unwrap().as_ref().map(|st| st.hwnd).unwrap_or(0);
            if main_hwnd != 0 {
                tray_balloon(
                    main_hwnd as HWND,
                    "mirakurun-epg-edcb",
                    if fetch_now {
                        "セットアップ完了。EPG取得を開始します"
                    } else {
                        "セットアップ完了。タスクトレイに常駐しています"
                    },
                    false,
                );
            }
            if fetch_now {
                start_fetch();
            }
        }
        Err(e) => {
            unsafe {
                MessageBoxW(hwnd, wide(&e).as_ptr(), wide("保存エラー").as_ptr(), MB_OK | MB_ICONERROR);
            }
        }
    }
}

unsafe extern "system" fn wizard_wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            match w & 0xFFFF {
                ID_WIZ_CANCEL => {
                    log_line("セットアップをキャンセルしました (トレイメニューの「セットアップ...」から再開できます)");
                    DestroyWindow(hwnd);
                }
                ID_WIZ_BACK => {
                    let page = state().lock().unwrap().as_ref().map(|st| st.wiz_page).unwrap_or(1);
                    if page > 1 {
                        show_wizard_page(page - 1);
                    }
                }
                ID_WIZ_NEXT => wizard_next(hwnd),
                ID_WIZ_BROWSE => {
                    if let Some(folder) = choose_folder(hwnd, "EDCBのフォルダ (EpgTimerSrv.exeのある場所) を選んでください") {
                        let ctl = state().lock().unwrap().as_ref().map(|st| st.wiz_edcb).unwrap_or(0);
                        set_text(ctl, &folder.display().to_string());
                        set_detect_status(UiTarget::Wizard, &format!("EDCBフォルダ: {} (手動選択)", folder.display()));
                        log_line(&format!("セットアップ: EDCBフォルダを手動選択 {}", folder.display()));
                    }
                }
                ID_WIZ_DETECT => start_detect(UiTarget::Wizard),
                ID_WIZ_TEST => start_test(UiTarget::Wizard),
                _ => {}
            }
            0
        }
        WM_CLOSE => {
            log_line("セットアップを閉じました (トレイメニューの「セットアップ...」から再開できます)");
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            let mut guard = state().lock().unwrap();
            if let Some(st) = guard.as_mut() {
                st.wizard_hwnd = 0;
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
        AppendMenuW(menu, MF_STRING, ID_SETUP, wide("セットアップ...").as_ptr());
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
        WM_DETECT_DONE => {
            apply_detect_done();
            0
        }
        WM_TEST_DONE => {
            apply_test_done();
            0
        }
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
                ID_SETUP => open_wizard(),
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
        let cfg = load_config(&config_path)?;
        // 初回 (SetupDone未設定) と --setup 指定時はウィザードを表示する。
        // 検出はウィザードを開いてから非同期に走らせ、成否を画面に出す。
        let need_wizard = args.setup || !cfg.setup_done;
        if need_wizard {
            log_line("初回セットアップが必要です。ウィザードを表示します");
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
        let next_due = if need_wizard {
            // セットアップ完了までは自動取得しない (完了時に選択できる)
            Instant::now() + Duration::from_secs_f64(cfg.interval_hours * 3600.0)
        } else if cfg.fetch_on_start {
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
                cfg: cfg.clone(),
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
                ctl_status: 0,
                ctl_test_btn: 0,
                ctl_detect_btn: 0,
                wizard_hwnd: 0,
                wiz_page: 1,
                wiz_title: 0,
                wiz_desc: 0,
                wiz_edcb_label: 0,
                wiz_edcb: 0,
                wiz_browse: 0,
                wiz_url_label: 0,
                wiz_url: 0,
                wiz_test_btn: 0,
                wiz_detect_btn: 0,
                wiz_status: 0,
                wiz_interval_label: 0,
                wiz_interval: 0,
                wiz_retry_label: 0,
                wiz_retry: 0,
                wiz_fetch_chk: 0,
                wiz_startup_chk: 0,
                wiz_summary: 0,
                wiz_fetch_now_chk: 0,
                wiz_cancel: 0,
                wiz_back: 0,
                wiz_next: 0,
                detecting: false,
                detect_target: None,
                detect_outcome: None,
                testing: false,
                test_target: None,
                test_result: None,
            });
        }
        tray_add(hwnd, IconState::Idle, "mirakurun-epg-edcb: 待機中");
        SetTimer(hwnd, TIMER_ID, 20_000, None);
        if need_wizard {
            open_wizard();
        } else if cfg.edcb_folder.is_empty()
            || !detect::valid_edcb_folder(std::path::Path::new(&cfg.edcb_folder))
        {
            log_line(&format!(
                "警告: EDCBフォルダ {} が見つかりません。トレイメニューの「セットアップ...」で確認してください",
                cfg.edcb_folder
            ));
            tray_balloon(
                hwnd,
                "mirakurun-epg-edcb",
                "EDCBフォルダが見つかりません。トレイメニューの「セットアップ...」で確認してください",
                true,
            );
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
