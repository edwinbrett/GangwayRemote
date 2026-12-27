//! Extra windows for detached tabs, and passing tabs between windows.

use std::{collections::HashMap, path::PathBuf, sync::Mutex};

use serde_json::Value;
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, State, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

use crate::{session::Sessions, web};

pub const MAIN: &str = "main";

/// Tabs on their way to a window, by its label. Only the UI looks inside them.
#[derive(Default)]
pub struct Handoffs(Mutex<HashMap<String, Vec<Value>>>);

/// Where the UI's own browser data goes, if not in the usual place.
pub struct UiProfile(pub Option<PathBuf>);

type Builder<'a> = WebviewWindowBuilder<'a, tauri::Wry, AppHandle>;

fn with_profile<'a>(app: &AppHandle, builder: Builder<'a>) -> Builder<'a> {
    match &app.state::<UiProfile>().0 {
        Some(dir) => builder.data_directory(dir.clone()),
        None => builder,
    }
}

pub fn open_main(app: &AppHandle) -> tauri::Result<()> {
    let config = &app.config().app.windows[0];
    let window = with_profile(app, WebviewWindowBuilder::from_config(app, config)?).build()?;
    use_sharp_icons(&window);
    Ok(())
}

/// Tauri gives windows the largest icon, which Windows then shrinks. The .ico has simpler drawings
/// for small sizes, so take the ones that fit the title bar and taskbar.
#[cfg(windows)]
pub fn use_sharp_icons(window: &WebviewWindow) {
    use windows_sys::Win32::{
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
            WindowsAndMessaging::{
                LoadImageW, SendMessageW, ICON_BIG, ICON_SMALL, IMAGE_ICON, SM_CXICON, SM_CXSMICON,
                WM_SETICON,
            },
        },
    };
    // Where tauri-build puts the app's icon.
    const RESOURCE: *const u16 = 32512 as *const u16;
    let Ok(window) = window.hwnd() else { return };
    let window = window.0;
    for (kind, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
        // SAFETY: the window is alive, and the icon is kept for as long as the app runs.
        unsafe {
            let size = GetSystemMetricsForDpi(metric, GetDpiForWindow(window));
            let module = GetModuleHandleW(std::ptr::null());
            let icon = LoadImageW(module, RESOURCE, IMAGE_ICON, size, size, 0);
            if !icon.is_null() {
                SendMessageW(window, WM_SETICON, kind as usize, icon as isize);
            }
        }
    }
}

#[cfg(not(windows))]
pub fn use_sharp_icons(_: &WebviewWindow) {}

fn open_window(app: &AppHandle, label: &str, at_cursor: bool) -> tauri::Result<()> {
    let builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()));
    let window = with_profile(app, builder)
        .title("Gangway Remote")
        .inner_size(1000.0, 700.0)
        .min_inner_size(480.0, 320.0)
        .visible(false)
        .build()?;
    if at_cursor {
        // Under the pointer, as if the tab was being held.
        if let Ok(cursor) = app.cursor_position() {
            let position = PhysicalPosition::new(cursor.x as i32 - 60, cursor.y as i32 - 40);
            let _ = window.set_position(position);
        }
    }
    use_sharp_icons(&window);
    window.show()?;
    window.set_focus()
}

/// Passes a tab to a window, or to a new one. Async because creating a window from a
/// synchronous command deadlocks on Windows.
#[tauri::command]
pub async fn hand_off(
    app: AppHandle,
    window: WebviewWindow,
    tab: Value,
    session_id: String,
    to: Option<String>,
    at_cursor: bool,
) -> Result<(), String> {
    let label = match &to {
        Some(label) => label.clone(),
        None => format!("sessions-{}", uuid::Uuid::new_v4()),
    };
    let sessions = app.state::<Sessions>();
    let handoffs = app.state::<Handoffs>();
    sessions.give(&session_id, &label);
    handoffs
        .0
        .lock()
        .unwrap()
        .entry(label.clone())
        .or_default()
        .push(tab);
    let find = || {
        app.get_webview_window(&label)
            .ok_or_else(|| "That window is closed.".to_string())
    };
    let result = match to {
        None => match open_window(&app, &label, at_cursor).map_err(|e| e.to_string()) {
            Ok(()) => match find() {
                Ok(target) => {
                    let given = web::give(&app, &session_id, &target).await;
                    if given.is_err() {
                        let _ = target.destroy();
                    }
                    given
                }
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        },
        Some(_) => match find() {
            Ok(target) => {
                let _ = target.unminimize();
                let _ = target.set_focus();
                // Before the old window hears that it may close, which would close the page too.
                match web::give(&app, &session_id, &target).await {
                    Ok(()) => target
                        .emit_to(&label, "handoff", ())
                        .map_err(|e| e.to_string()),
                    Err(e) => Err(e),
                }
            }
            Err(e) => Err(e),
        },
    };
    if result.is_err() {
        handoffs.0.lock().unwrap().remove(&label);
        sessions.give(&session_id, window.label());
        let _ = web::give(&app, &session_id, &window).await;
    }
    result
}

#[tauri::command]
pub fn take_handoffs(window: WebviewWindow, handoffs: State<Handoffs>) -> Vec<Value> {
    let mut waiting = handoffs.0.lock().unwrap();
    waiting.remove(window.label()).unwrap_or_default()
}

/// The app's other window that a tab was dropped on.
#[tauri::command]
pub fn window_under_cursor(app: AppHandle, window: WebviewWindow) -> Option<String> {
    let cursor = app.cursor_position().ok()?;
    app.webview_windows()
        .into_iter()
        .find_map(|(label, other)| {
            let position = other.outer_position().ok()?;
            let size = other.outer_size().ok()?;
            let (x, y) = (
                cursor.x - f64::from(position.x),
                cursor.y - f64::from(position.y),
            );
            let inside = (0.0..f64::from(size.width)).contains(&x)
                && (0.0..f64::from(size.height)).contains(&y);
            let usable = label != window.label() && !other.is_minimized().unwrap_or(false);
            (inside && usable).then_some(label)
        })
}

#[tauri::command]
pub fn other_windows(app: AppHandle) -> usize {
    app.webview_windows().len() - 1
}
