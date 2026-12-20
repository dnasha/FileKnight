//! Notification-area (system tray) icon for the background guardian.
//!
//! Shows that Hydra is guarding even with the window closed. Double-click or
//! "Open FileKnight" opens the app; "Exit" stops the guardian (it stays
//! stopped until the user starts it again or signs in anew).

use fk_core::win::wide;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, OnceLock};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
const CMD_OPEN: usize = 1;
const CMD_EXIT: usize = 2;
const TIMER_TIP: usize = 1;

struct Ctx {
    stop: Arc<AtomicBool>,
    taskbar_created: u32,
}

static CTX: OnceLock<Ctx> = OnceLock::new();
static HWND_VAL: AtomicIsize = AtomicIsize::new(0);

/// Show the tray icon and pump messages until the guardian stops (it calls
/// [`close`]) or the user picks Exit. `stop` is the guardian's stop flag.
pub fn run(stop: Arc<AtomicBool>) {
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide("FileKnightTray");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);
        let taskbar_created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        let _ = CTX.set(Ctx { stop, taskbar_created });
        // A hidden top-level window (not message-only) so it receives the
        // TaskbarCreated broadcast when Explorer restarts.
        let hwnd = CreateWindowExW(0, class.as_ptr(), wide("FileKnight").as_ptr(), 0, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), hinst, std::ptr::null());
        if hwnd.is_null() {
            tracing::warn!("couldn't create the tray window");
            return;
        }
        HWND_VAL.store(hwnd as isize, Ordering::SeqCst);
        add_icon(hwnd);
        SetTimer(hwnd, TIMER_TIP, 30_000, None);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        HWND_VAL.store(0, Ordering::SeqCst);
    }
}

/// Remove the icon and end [`run`]; safe to call from any thread.
pub fn close() {
    let h = HWND_VAL.load(Ordering::SeqCst);
    if h != 0 {
        unsafe {
            PostMessageW(h as HWND, WM_CLOSE, 0, 0);
        }
    }
}

fn tip_text() -> String {
    let state = fk_hydra::state::State::load();
    let last = state.targets.values().filter_map(|t| t.last_backup).max();
    match last {
        Some(t) => format!("FileKnight: Hydra on watch\nLast backup {}", crate::theme::ago(t)),
        None => "FileKnight: Hydra on watch".into(),
    }
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid
}

fn set_tip(nid: &mut NOTIFYICONDATAW) {
    let tip = wide(&tip_text());
    let n = tip.len().min(nid.szTip.len() - 1);
    nid.szTip[..n].copy_from_slice(&tip[..n]);
    nid.szTip[n] = 0;
}

unsafe fn add_icon(hwnd: HWND) {
    unsafe {
        let mut nid = icon_data(hwnd);
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        nid.uCallbackMessage = WM_TRAY;
        let hinst = GetModuleHandleW(std::ptr::null());
        let size = GetSystemMetrics(SM_CXSMICON);
        // Resource 1 is the app icon embedded by build.rs.
        let mut icon = LoadImageW(hinst, 1 as _, IMAGE_ICON, size, size, LR_DEFAULTCOLOR);
        if icon.is_null() {
            icon = LoadIconW(std::ptr::null_mut(), IDI_APPLICATION);
        }
        nid.hIcon = icon as _;
        set_tip(&mut nid);
        let ok = Shell_NotifyIconW(NIM_ADD, &nid);
        tracing::info!("tray icon added: {}", ok != 0);
    }
}

fn open_app() {
    let Ok(exe) = std::env::current_exe() else { return };
    let dir = fk_core::paths::data_dir_override().map(|d| d.display().to_string());
    let mut args: Vec<&str> = Vec::new();
    if let Some(d) = &dir {
        args.extend(["--data-dir", d.as_str()]);
    }
    let _ = std::process::Command::new(exe).args(args).spawn();
}

unsafe fn show_menu(hwnd: HWND) {
    unsafe {
        let menu = CreatePopupMenu();
        AppendMenuW(menu, MF_STRING, CMD_OPEN, wide("Open FileKnight").as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, CMD_EXIT, wide("Exit (stop backing up)").as_ptr());
        SetMenuDefaultItem(menu, CMD_OPEN as u32, 0);
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd); // so the menu closes when clicking elsewhere
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, 0, hwnd, std::ptr::null());
        DestroyMenu(menu);
        match cmd as usize {
            CMD_OPEN => open_app(),
            CMD_EXIT => exit(hwnd),
            _ => {}
        }
    }
}

/// User chose Exit: stop the guardian and keep it stopped.
fn exit(hwnd: HWND) {
    tracing::info!("guardian stopped from the tray");
    fk_hydra::guardian::pause();
    if let Some(c) = CTX.get() {
        c.stop.store(true, Ordering::SeqCst);
    }
    unsafe {
        DestroyWindow(hwnd);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let ctx = CTX.get();
        match msg {
            WM_TRAY => {
                match lp as u32 {
                    WM_LBUTTONDBLCLK => open_app(),
                    WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                    _ => {}
                }
                0
            }
            WM_COMMAND if wp & 0xffff == CMD_EXIT => {
                exit(hwnd);
                0
            }
            WM_COMMAND if wp & 0xffff == CMD_OPEN => {
                open_app();
                0
            }
            WM_TIMER if wp == TIMER_TIP => {
                let mut nid = icon_data(hwnd);
                nid.uFlags = NIF_TIP | NIF_SHOWTIP;
                set_tip(&mut nid);
                Shell_NotifyIconW(NIM_MODIFY, &nid);
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                let nid = icon_data(hwnd);
                Shell_NotifyIconW(NIM_DELETE, &nid);
                PostQuitMessage(0);
                0
            }
            m if ctx.is_some_and(|c| c.taskbar_created != 0 && m == c.taskbar_created) => {
                add_icon(hwnd); // Explorer restarted
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
