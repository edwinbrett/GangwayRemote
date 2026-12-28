//! Extra windows for detached tabs, and passing tabs between windows.

use std::{collections::HashMap, path::PathBuf, sync::Mutex};

use serde::Deserialize;
use serde_json::Value;
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, State, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

use crate::{
    displays::{around, displays, Display},
    session::Sessions,
    web,
};

pub const MAIN: &str = "main";
/// What the names of windows in full screen start with, on one display or on all.
const FULL: &str = "sessions-full-";
const OVER_ALL: &str = "sessions-full-all-";

pub fn is_over_all(label: &str) -> bool {
    label.starts_with(OVER_ALL)
}

/// Where a new window goes.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Place {
    Anywhere,
    /// Under the pointer, as if the tab was being held.
    Cursor,
    /// Over the display that the tab is on.
    Full,
    /// Over all displays.
    All,
}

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

/// The display that most of a window is on.
fn display_of(window: &WebviewWindow, displays: &[Display]) -> Option<Display> {
    let (at, size) = (window.outer_position().ok()?, window.outer_size().ok()?);
    let shared = |from: i32, length: u32, other: i32, other_length: u32| {
        let end = (from + length as i32).min(other + other_length as i32);
        i64::from((end - from.max(other)).max(0))
    };
    displays.iter().copied().max_by_key(|d| {
        shared(at.x, size.width, d.x, d.width) * shared(at.y, size.height, d.y, d.height)
    })
}

/// A window without a frame that covers one display, or all of them.
fn open_full(app: &AppHandle, label: &str, from: &WebviewWindow, all: bool) -> tauri::Result<()> {
    let displays = displays(app.clone());
    let area = if all {
        around(&displays)
    } else {
        display_of(from, &displays).map(|d| (d.x, d.y, d.width, d.height))
    };
    let (x, y, width, height) = area.ok_or(tauri::Error::WindowNotFound)?;
    let builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()));
    let window = with_profile(app, builder)
        .title("Gangway Remote")
        .decorations(false)
        .shadow(false)
        .resizable(false)
        .visible(false)
        .build()?;
    let place = || {
        window.set_position(PhysicalPosition::new(x, y))?;
        window.set_size(PhysicalSize::new(width, height))
    };
    place()?;
    use_sharp_icons(&window);
    window.show()?;
    // Again, because arriving on a display with other scaling changes a window's size.
    place()?;
    window.set_focus()
}

fn open_window(app: &AppHandle, label: &str, at_cursor: bool) -> tauri::Result<()> {
    let builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()));
    let window = with_profile(app, builder)
        .title("Gangway Remote")
        .inner_size(1000.0, 700.0)
        .min_inner_size(480.0, 320.0)
        .visible(false)
        .build()?;
    if at_cursor {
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
    place: Place,
) -> Result<(), String> {
    // The window it came from may be gone by the time it leaves full screen.
    let to = to.map(|label| match app.get_webview_window(&label) {
        Some(_) => label,
        None => MAIN.into(),
    });
    let label = match &to {
        Some(label) => label.clone(),
        None => {
            let kind = match place {
                Place::Anywhere | Place::Cursor => "sessions-",
                Place::Full => FULL,
                Place::All => OVER_ALL,
            };
            format!("{kind}{}", uuid::Uuid::new_v4())
        }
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
        None => match match place {
            Place::Full | Place::All => open_full(&app, &label, &window, place == Place::All),
            _ => open_window(&app, &label, place == Place::Cursor),
        }
        .map_err(|e| e.to_string())
        {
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
            // One in full screen is only what happens to be behind.
            let usable = label != window.label()
                && !label.starts_with(FULL)
                && !other.is_minimized().unwrap_or(false);
            (inside && usable).then_some(label)
        })
}

#[tauri::command]
pub fn other_windows(app: AppHandle) -> usize {
    app.webview_windows().len() - 1
}
