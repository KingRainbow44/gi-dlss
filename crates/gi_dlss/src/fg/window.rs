use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

pub fn is_main_game_window(window: HWND) -> bool {
    let mut name = [0u16; 64];
    let length = unsafe { GetClassNameW(window, &mut name) } as usize;
    let top_level = unsafe { GetAncestor(window, GA_ROOT) } == window;
    top_level && String::from_utf16_lossy(&name[..length]) == "UnityWndClass"
}

pub fn client_size(window: HWND) -> (u32, u32) {
    let mut rect = RECT::default();
    let _ = unsafe { GetClientRect(window, &mut rect) };
    ((rect.right - rect.left).max(0) as u32, (rect.bottom - rect.top).max(0) as u32)
}

/// Hidden child of `parent`, owned by a thread that pumps its messages so cross-thread sends never stall.
pub fn create_hidden_child(parent: HWND, width: u32, height: u32) -> Option<HWND> {
    let (sender, receiver) = mpsc::channel();
    let abandoned = Arc::new(Mutex::new(false));
    let thread_abandoned = abandoned.clone();
    let parent_value = parent.0 as usize;
    let spawned = std::thread::Builder::new().name("gi-dlss fg window".into()).spawn(move || unsafe {
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(child_window_procedure),
            lpszClassName: w!("GiDlssFgTarget"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        let created = CreateWindowExW(
            WS_EX_NOPARENTNOTIFY,
            w!("GiDlssFgTarget"),
            w!(""),
            WS_CHILD | WS_DISABLED,
            0,
            0,
            width.max(1) as i32,
            height.max(1) as i32,
            Some(HWND(parent_value as *mut _)),
            None,
            None,
            None,
        );
        let window = match created {
            Ok(window) => window,
            Err(error) => {
                crate::error!("fg: hidden window: {error}");
                let _ = sender.send(0usize);
                return;
            }
        };
        {
            let abandoned = thread_abandoned.lock().unwrap_or_else(|e| e.into_inner());
            if *abandoned {
                let _ = DestroyWindow(window);
                return;
            }
            let _ = sender.send(window.0 as usize);
        }
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    });
    if let Err(error) = spawned {
        crate::error!("fg: window thread: {error}");
        return None;
    }
    let value = match receiver.recv_timeout(Duration::from_secs(2)) {
        Ok(value) => value,
        Err(_) => {
            *abandoned.lock().unwrap_or_else(|e| e.into_inner()) = true;
            receiver.try_recv().unwrap_or(0)
        }
    };
    (value != 0).then(|| HWND(value as *mut _))
}

unsafe extern "system" fn child_window_procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if message == WM_DESTROY {
        super::shut_down_for_destroyed_window(window);
    }
    if message == WM_NCDESTROY {
        unsafe { PostQuitMessage(0) };
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

pub fn resize_hidden_child(window: HWND, width: u32, height: u32) {
    let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
    let _ = unsafe { SetWindowPos(window, None, 0, 0, width as i32, height as i32, flags) };
}

/// Shows the hidden child over the parent's client area; disabled, so input still hits the parent.
pub fn show_hidden_child(window: HWND, parent: HWND) {
    let (width, height) = client_size(parent);
    let flags = SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
    let _ = unsafe { SetWindowPos(window, Some(HWND_TOP), 0, 0, width as i32, height as i32, flags) };
}

enum Placement {
    Borderless(usize),
    Restore(usize),
}

static PLACEMENT_QUEUE: Mutex<Option<mpsc::Sender<Placement>>> = Mutex::new(None);

/// Turns the game window into a borderless popup over its monitor.
pub fn enter_borderless(window: HWND) {
    queue_placement(Placement::Borderless(window.0 as usize));
}

/// Restores the style and rect the window had before `enter_borderless`.
pub fn leave_borderless(window: HWND) {
    queue_placement(Placement::Restore(window.0 as usize));
}

fn queue_placement(request: Placement) {
    let mut queue = PLACEMENT_QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if queue.is_none() {
        let (sender, receiver) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("gi-dlss fg placement".into()).spawn(move || apply_placements(receiver));
        if let Err(error) = spawned {
            crate::error!("fg: placement thread: {error}");
            return;
        }
        *queue = Some(sender);
    }
    if let Some(sender) = queue.as_ref() {
        let _ = sender.send(request);
    }
}

/// Style changes send messages to the window's thread, which may be waiting on the render thread.
fn apply_placements(receiver: mpsc::Receiver<Placement>) {
    let mut saved: Option<(usize, isize, RECT)> = None;
    for request in receiver {
        match request {
            Placement::Borderless(value) if saved.is_none() => unsafe {
                let window = HWND(value as *mut _);
                let style = GetWindowLongPtrW(window, GWL_STYLE);
                let mut rect = RECT::default();
                let _ = GetWindowRect(window, &mut rect);
                let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
                let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(monitor, &mut info);
                let borderless = (style & !(WS_OVERLAPPEDWINDOW.0 as isize)) | WS_POPUP.0 as isize;
                apply_placement(window, borderless, info.rcMonitor);
                saved = Some((value, style, rect));
            },
            Placement::Restore(value) => {
                if let Some((_, style, rect)) = saved.take_if(|(window, _, _)| *window == value) {
                    apply_placement(HWND(value as *mut _), style, rect);
                }
            }
            Placement::Borderless(_) => {}
        }
    }
}

fn apply_placement(window: HWND, style: isize, rect: RECT) {
    unsafe {
        SetWindowLongPtrW(window, GWL_STYLE, style);
        let flags = SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW;
        let _ = SetWindowPos(window, Some(HWND_TOP), rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, flags);
    }
}
