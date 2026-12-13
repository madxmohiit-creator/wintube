use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    ShowWindow,
    TogglePlayPause,
    NextTrack,
    PrevTrack,
    StopPlayback,
    QuitApp,
}

#[cfg(target_os = "windows")]
mod win_impl {
    use std::mem;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::{Arc, OnceLock};
    use std::time::Duration;

    use tokio::sync::mpsc;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK,
        VK_MEDIA_STOP,
    };
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
        DispatchMessageW, GetCursorPos, GetMessageW, LoadIconW, PostMessageW, PostQuitMessage,
        RegisterClassW, SetForegroundWindow, TrackPopupMenu, TranslateMessage, IDI_APPLICATION,
        MF_SEPARATOR, MF_STRING, MSG, TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_CLOSE, WM_COMMAND,
        WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WM_USER, WNDCLASSW,
        WS_OVERLAPPED,
    };

    use super::TrayEvent;

    const WM_TRAYICON: u32 = WM_USER + 42;
    const IDM_SHOW: usize = 2001;
    const IDM_PLAY_PAUSE: usize = 2002;
    const IDM_NEXT: usize = 2003;
    const IDM_QUIT: usize = 2004;

    static EVENT_TX: OnceLock<mpsc::UnboundedSender<TrayEvent>> = OnceLock::new();

    pub struct TrayGuard {
        hwnd_raw: Arc<AtomicIsize>,
        stop_keys: Arc<AtomicBool>,
    }

    impl TrayGuard {
        pub fn shutdown(&self) {
            self.stop_keys.store(true, Ordering::Relaxed);
            let raw = self.hwnd_raw.swap(0, Ordering::AcqRel);
            if raw != 0 {
                unsafe {
                    let _ = PostMessageW(HWND(raw as *mut std::ffi::c_void), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
    }

    impl Drop for TrayGuard {
        fn drop(&mut self) {
            self.shutdown();
        }
    }

    pub fn spawn(tx: mpsc::UnboundedSender<TrayEvent>) -> TrayGuard {
        let _ = EVENT_TX.set(tx.clone());
        let hwnd_raw = Arc::new(AtomicIsize::new(0));
        let stop_keys = Arc::new(AtomicBool::new(false));

        // 1. Hardware media keys global listener (pure Win32 GetAsyncKeyState rising-edge detector)
        let stop_keys_bg = stop_keys.clone();
        std::thread::spawn(move || {
            let mut prev_play = false;
            let mut prev_next = false;
            let mut prev_prev = false;
            let mut prev_stop = false;

            while !stop_keys_bg.load(Ordering::Relaxed) {
                unsafe {
                    let play_down = (GetAsyncKeyState(VK_MEDIA_PLAY_PAUSE.0 as i32) as u16 & 0x8000) != 0;
                    let next_down = (GetAsyncKeyState(VK_MEDIA_NEXT_TRACK.0 as i32) as u16 & 0x8000) != 0;
                    let prev_down = (GetAsyncKeyState(VK_MEDIA_PREV_TRACK.0 as i32) as u16 & 0x8000) != 0;
                    let stop_down = (GetAsyncKeyState(VK_MEDIA_STOP.0 as i32) as u16 & 0x8000) != 0;

                    if play_down && !prev_play {
                        let _ = tx.send(TrayEvent::TogglePlayPause);
                    }
                    if next_down && !prev_next {
                        let _ = tx.send(TrayEvent::NextTrack);
                    }
                    if prev_down && !prev_prev {
                        let _ = tx.send(TrayEvent::PrevTrack);
                    }
                    if stop_down && !prev_stop {
                        let _ = tx.send(TrayEvent::StopPlayback);
                    }

                    prev_play = play_down;
                    prev_next = next_down;
                    prev_prev = prev_down;
                    prev_stop = stop_down;
                }
                std::thread::sleep(Duration::from_millis(45));
            }
        });

        // 2. Native Windows System Tray icon & context menu message loop
        let hwnd_store = hwnd_raw.clone();
        std::thread::spawn(move || {
            unsafe {
                let Ok(hmodule) = GetModuleHandleW(None) else {
                    return;
                };
                let hinst: windows::Win32::Foundation::HINSTANCE = hmodule.into();
                let class_name = w!("WinTubeSystemTrayClass");
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(tray_wnd_proc),
                    hInstance: hinst,
                    lpszClassName: class_name,
                    ..Default::default()
                };
                RegisterClassW(&wc);

                let Ok(hwnd) = CreateWindowExW(
                    Default::default(),
                    class_name,
                    w!("WinTube Tray"),
                    WS_OVERLAPPED,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    hinst,
                    None,
                ) else {
                    return;
                };

                hwnd_store.store(hwnd.0 as isize, Ordering::Release);

                let mut nid: NOTIFYICONDATAW = mem::zeroed();
                nid.cbSize = mem::size_of::<NOTIFYICONDATAW>() as u32;
                nid.hWnd = hwnd;
                nid.uID = 1;
                nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
                nid.uCallbackMessage = WM_TRAYICON;
                if let Ok(icon) = LoadIconW(None, IDI_APPLICATION) {
                    nid.hIcon = icon;
                }
                let tip: Vec<u16> = "WinTube\0".encode_utf16().collect();
                let copy_len = nid.szTip.len().min(tip.len());
                nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);

                let _ = Shell_NotifyIconW(NIM_ADD, &nid);

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                hwnd_store.store(0, Ordering::Release);
            }
        });

        TrayGuard {
            hwnd_raw,
            stop_keys,
        }
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_TRAYICON => {
                let event = (lparam.0 & 0xFFFF) as u32;
                match event {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                        if let Some(tx) = EVENT_TX.get() {
                            let _ = tx.send(TrayEvent::ShowWindow);
                        }
                    }
                    WM_RBUTTONUP => {
                        let _ = SetForegroundWindow(hwnd);
                        if let Ok(hmenu) = CreatePopupMenu() {
                            let _ = AppendMenuW(hmenu, MF_STRING, IDM_SHOW, w!("Show WinTube"));
                            let _ = AppendMenuW(hmenu, MF_STRING, IDM_PLAY_PAUSE, w!("Play / Pause"));
                            let _ = AppendMenuW(hmenu, MF_STRING, IDM_NEXT, w!("Next Video"));
                            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
                            let _ = AppendMenuW(hmenu, MF_STRING, IDM_QUIT, w!("Quit WinTube"));

                            let mut pt = POINT::default();
                            let _ = GetCursorPos(&mut pt);
                            let _ = TrackPopupMenu(
                                hmenu,
                                TPM_LEFTALIGN | TPM_BOTTOMALIGN,
                                pt.x,
                                pt.y,
                                0,
                                hwnd,
                                None,
                            );
                            let _ = DestroyMenu(hmenu);
                        }
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                let id = wparam.0 & 0xFFFF;
                if let Some(tx) = EVENT_TX.get() {
                    match id {
                        IDM_SHOW => {
                            let _ = tx.send(TrayEvent::ShowWindow);
                        }
                        IDM_PLAY_PAUSE => {
                            let _ = tx.send(TrayEvent::TogglePlayPause);
                        }
                        IDM_NEXT => {
                            let _ = tx.send(TrayEvent::NextTrack);
                        }
                        IDM_QUIT => {
                            let _ = tx.send(TrayEvent::QuitApp);
                        }
                        _ => {}
                    }
                }
                LRESULT(0)
            }
            WM_CLOSE | WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod win_impl {
    use tokio::sync::mpsc;
    use super::TrayEvent;

    pub struct TrayGuard;

    impl TrayGuard {
        pub fn shutdown(&self) {}
    }

    pub fn spawn(_tx: mpsc::UnboundedSender<TrayEvent>) -> TrayGuard {
        TrayGuard
    }
}

pub use win_impl::{spawn, TrayGuard};
