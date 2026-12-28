//! Web pages in tabs. Each is a browser view of its own, laid over the window where the UI says.
//!
//! They are made with `wry` directly rather than as Tauri webviews, so that no page can reach this
//! app's commands, and share a browser profile that is separate from the UI's.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use tauri::{
    ipc::{Channel, InvokeResponseBody},
    AppHandle, Manager, Url, WebviewWindow,
};
use tokio::sync::oneshot;
use wry::{
    dpi::{LogicalPosition, LogicalSize},
    NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder,
};
use zeroize::Zeroizing;

use crate::{
    model::{CredentialMode, Node},
    session::{Link, SessionEvent, SessionIo},
    web_proxy::{self, Lease},
};

/// Where cookies and other data of web pages are kept.
pub struct Profile(pub PathBuf);

/// Pages can ask for new tabs by themselves, so not many at once.
const BETWEEN_TABS: Duration = Duration::from_millis(300);

/// Tells the UI that a page got the keyboard, which it can't see for itself.
const REPORT_FOCUS: &str = r#"for (const type of ["focus", "pointerdown"]) addEventListener(type, () => window.ipc?.postMessage("focus"), true);"#;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum WebEvent {
    Loading,
    Loaded {
        url: String,
    },
    Focus,
    /// The page wants to open another one.
    Open {
        url: String,
    },
}

/// In the UI's own pixels, from the corner of its window.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Place {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    visible: bool,
}

impl Place {
    fn bounds(&self) -> Rect {
        Rect {
            position: LogicalPosition::new(self.x, self.y).into(),
            size: LogicalSize::new(self.width.max(1.0), self.height.max(1.0)).into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Back,
    Forward,
    Reload,
    Focus,
    To(String),
}

#[derive(Debug, Clone, Serialize)]
pub struct Opened {
    url: String,
    /// There is a saved sign-in to fill in.
    fills: bool,
}

type Events = Arc<Mutex<Channel<WebEvent>>>;

struct Page {
    view: WebView,
    /// Has to live as long as the view.
    _context: WebContext,
    /// The jump host it goes through.
    _lease: Option<Lease>,
    window: RefCell<String>,
    events: Events,
    fills: bool,
}

thread_local! {
    /// By session id. Views belong to the main thread. Never borrowed while calling into one,
    /// since that can run other work of the main thread.
    static PAGES: RefCell<HashMap<String, Rc<Page>>> = RefCell::default();
}

fn page(id: &str) -> Option<Rc<Page>> {
    PAGES.with_borrow(|pages| pages.get(id).cloned())
}

async fn on_main<T: Send + 'static>(
    app: &AppHandle,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = oneshot::channel();
    app.run_on_main_thread(move || {
        let _ = tx.send(work());
    })
    .map_err(|e| e.to_string())?;
    rx.await.map_err(|_| "The window closed.".into())
}

/// Understands an address without `https://` too.
pub fn address(text: &str) -> Result<Url, String> {
    let text = text.trim();
    let full = if text.contains("://") {
        text.to_owned()
    } else {
        format!("https://{text}")
    };
    Url::parse(&full)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
        .ok_or_else(|| format!("\"{text}\" isn't the address of a web page."))
}

/// Whether a saved sign-in for one address may be filled in at another. Servers often send
/// visitors on to their encrypted address.
fn may_fill(saved: &Url, current: &Url) -> bool {
    saved.origin() == current.origin()
        || saved.scheme() == "http" && current.scheme() == "https" && saved.host() == current.host()
}

fn build(
    window: &WebviewWindow,
    profile: PathBuf,
    lease: Option<Lease>,
    url: &Url,
    place: Place,
    fills: bool,
    channel: Channel<WebEvent>,
) -> Result<Page, String> {
    let events: Events = Arc::new(Mutex::new(channel));
    let sender = || {
        let events = events.clone();
        move |event| {
            let _ = events.lock().unwrap().send(event);
        }
    };
    let (navigates, loads, focuses, opens) = (sender(), sender(), sender(), sender());
    let last = Cell::new(None::<Instant>);
    let mut context = WebContext::new(Some(profile));
    let builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(url.as_str())
        .with_bounds(place.bounds())
        .with_visible(place.visible)
        .with_focused(false)
        .with_hotkeys_zoom(true)
        .with_initialization_script(REPORT_FOCUS)
        .with_ipc_handler(move |request| {
            if request.body() == "focus" {
                focuses(WebEvent::Focus);
            }
        })
        .with_navigation_handler(move |url| {
            let scheme = url.split(':').next().unwrap_or_default();
            let allowed = matches!(scheme, "http" | "https" | "about" | "blob" | "data");
            if allowed {
                navigates(WebEvent::Loading);
            }
            allowed
        })
        .with_on_page_load_handler(move |event, url| {
            if let PageLoadEvent::Finished = event {
                loads(WebEvent::Loaded { url });
            }
        })
        .with_new_window_req_handler(move |url, _| {
            let soon = last.get().is_some_and(|at| at.elapsed() < BETWEEN_TABS);
            if !soon && url.contains("://") && address(&url).is_ok() {
                last.set(Some(Instant::now()));
                opens(WebEvent::Open { url });
            }
            NewWindowResponse::Deny
        });
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        // The usual arguments would turn off SmartScreen as well.
        let mut arguments = String::from("--disable-features=msWebOOUI,msPdfOOUI");
        if let Some(lease) = &lease {
            // Browsers go around proxies to reach `localhost`, which here is the jump host. The
            // last one is about video calls, which would go around them too.
            arguments += &format!(
                " --proxy-server=socks5://127.0.0.1:{} --proxy-bypass-list=<-loopback> --force-webrtc-ip-handling-policy=disable_non_proxied_udp",
                lease.port()
            );
        }
        builder.with_additional_browser_args(arguments)
    };
    #[cfg(not(windows))]
    let builder = match &lease {
        Some(lease) => builder.with_proxy_config(wry::ProxyConfig::Socks5(wry::ProxyEndpoint {
            host: "127.0.0.1".into(),
            port: lease.port().to_string(),
        })),
        None => builder,
    };
    let view = builder
        .build_as_child(window)
        .map_err(|e| format!("The page couldn't be shown: {e}"))?;
    Ok(Page {
        view,
        _context: context,
        _lease: lease,
        window: RefCell::new(window.label().into()),
        events,
        fills,
    })
}

/// For questions and messages about a page that is opening or being filled in.
fn session_io(app: &AppHandle, id: &str, events: Channel<SessionEvent>) -> SessionIo {
    let nothing: Channel<InvokeResponseBody> = Channel::new(|_| Ok(()));
    let link = Arc::new(Mutex::new(Link::new((events, nothing))));
    SessionIo::new(id.into(), app.clone(), link)
}

/// Async because creating a view from a synchronous command deadlocks on Windows.
#[tauri::command]
#[allow(clippy::too_many_arguments)] // Each one is a named argument in the UI's call.
pub async fn web_open(
    app: AppHandle,
    window: WebviewWindow,
    session_id: String,
    node_id: String,
    quick: Option<Node>,
    mut place: Place,
    events: Channel<WebEvent>,
    session: Channel<SessionEvent>,
) -> Result<Opened, String> {
    let (node, credential, jumps) = crate::find_node(&app, &node_id, quick)?;
    let url = address(&node.host)?;
    let fills = matches!(
        credential.mode,
        CredentialMode::OnePassword | CredentialMode::Bitwarden
    );
    let opened = Opened {
        url: url.to_string(),
        fills,
    };
    let mut profile = app.state::<Profile>().0.clone();
    let lease = if jumps.is_empty() {
        None
    } else if cfg!(target_os = "macos") {
        // The browser there would ignore it, and go around the jump host.
        return Err("Web pages can't go through a jump host on macOS yet.".into());
    } else {
        let host = url.host_str().unwrap_or_default();
        let host = host.trim_matches(['[', ']']);
        let port = url.port_or_known_default().unwrap_or(443);
        let io = session_io(&app, &session_id, session);
        let lease = web_proxy::enter(jumps, host, port, io).await?;
        profile.set_file_name(format!("web-{}", lease.name()));
        // The tab may have moved or closed since. The UI shows the page when it knows of it.
        place.visible = false;
        Some(lease)
    };
    on_main(&app, move || {
        let page = build(&window, profile, lease, &url, place, fills, events)?;
        PAGES.with_borrow_mut(|pages| pages.insert(session_id, Rc::new(page)));
        Ok(opened)
    })
    .await?
}

/// Shows a page's events in the window that took over its tab. `None` if it is gone.
#[tauri::command]
pub async fn web_attach(
    app: AppHandle,
    id: String,
    events: Channel<WebEvent>,
) -> Result<Option<Opened>, String> {
    on_main(&app, move || {
        let page = page(&id)?;
        *page.events.lock().unwrap() = events;
        Some(Opened {
            url: page.view.url().unwrap_or_default(),
            fills: page.fills,
        })
    })
    .await
}

#[tauri::command]
pub fn web_place(app: AppHandle, id: String, place: Place) {
    let _ = app.run_on_main_thread(move || {
        let Some(page) = page(&id) else { return };
        // Moved first when it appears, and last when it goes.
        if place.visible {
            let _ = page.view.set_bounds(place.bounds());
        }
        let _ = page.view.set_visible(place.visible);
    });
}

#[tauri::command]
pub fn web_go(app: AppHandle, id: String, action: Action) -> Result<(), String> {
    let to = match &action {
        Action::To(text) => Some(address(text)?),
        _ => None,
    };
    app.run_on_main_thread(move || {
        let Some(page) = page(&id) else { return };
        let _ = match action {
            Action::Back => page.view.go_back(),
            Action::Forward => page.view.go_forward(),
            Action::Reload => page.view.reload(),
            Action::Focus => page.view.focus(),
            Action::To(_) => to.map_or(Ok(()), |url| page.view.load_url(url.as_str())),
        };
    })
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn web_close(app: AppHandle, id: String) {
    let _ = app.run_on_main_thread(move || {
        let page = PAGES.with_borrow_mut(|pages| pages.remove(&id));
        drop(page);
    });
}

/// Puts the saved sign-in into the page's form, without sending it. Returns what it did.
#[tauri::command]
pub async fn web_fill(
    app: AppHandle,
    id: String,
    node_id: String,
    quick: Option<Node>,
    events: Channel<SessionEvent>,
) -> Result<&'static str, String> {
    let (node, credential, _) = crate::find_node(&app, &node_id, quick)?;
    let saved = address(&node.host)?;
    // Before asking for any secret.
    let check = move |url: String| -> Result<Url, String> {
        let current = Url::parse(&url).map_err(|_| "The page isn't ready yet.")?;
        if may_fill(&saved, &current) {
            return Ok(current);
        }
        Err(format!(
            "Not filled in: this page is from {}, and the sign-in is saved for {}.",
            current.origin().ascii_serialization(),
            saved.origin().ascii_serialization(),
        ))
    };
    let at = {
        let id = id.clone();
        move || page(&id).and_then(|p| p.view.url().ok())
    };
    let gone = "The page is closed.";
    check(on_main(&app, at).await?.ok_or(gone)?)?;

    let io = session_io(&app, &id, events);
    let credentials = crate::resolve_credentials(credential, node.name, false, &io).await?;

    let (tx, rx) = oneshot::channel();
    on_main(&app, move || {
        let page = page(&id).ok_or(gone)?;
        // It may have gone elsewhere while the password manager was asking.
        let current = check(page.view.url().unwrap_or_default())?;
        let password = credentials.password.as_ref().map_or("", |p| p.as_str());
        let script = fill_script(&credentials.username, password, &current)?;
        let tx = Mutex::new(Some(tx));
        page.view
            .evaluate_script_with_callback(&script, move |result| {
                if let Some(tx) = tx.lock().unwrap().take() {
                    let _ = tx.send(result);
                }
            })
            .map_err(|e| e.to_string())
    })
    .await??;
    let result = tokio::time::timeout(Duration::from_secs(5), rx).await;
    match result.ok().and_then(Result::ok).as_deref() {
        Some("\"filled\"") => Ok("Filled in. Check it, then sign in."),
        Some("\"name\"") => Ok("User name filled in. Go on, then fill in again for the password."),
        Some("\"none\"") => Err("There is no sign-in form on this page.".into()),
        _ => Err("The page didn't take it. Try again once it has loaded.".into()),
    }
}

fn fill_script(username: &str, password: &str, at: &Url) -> Result<Zeroizing<String>, String> {
    let text = |value: &str| {
        serde_json::to_string(value)
            .map(Zeroizing::new)
            .map_err(|e| e.to_string())
    };
    Ok(Zeroizing::new(format!(
        "({})({}, {}, {})",
        include_str!("fill.js").trim().trim_end_matches(';'),
        *text(username)?,
        *text(password)?,
        *text(&at.origin().ascii_serialization())?,
    )))
}

#[cfg(windows)]
fn reparent(page: &Page, window: &WebviewWindow) -> Result<(), String> {
    use wry::WebViewExtWindows;
    let parent = window.hwnd().map_err(|e| e.to_string())?;
    page.view
        .reparent(parent.0 as isize)
        .map_err(|e| e.to_string())
}

#[cfg(target_os = "macos")]
fn reparent(page: &Page, window: &WebviewWindow) -> Result<(), String> {
    use wry::WebViewExtMacOS;
    let parent = window.ns_window().map_err(|e| e.to_string())?;
    page.view.reparent(parent.cast()).map_err(|e| e.to_string())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn reparent(_: &Page, _: &WebviewWindow) -> Result<(), String> {
    Err("web pages can't move between windows on this system".into())
}

/// Moves a page to another window, still open. Fine for sessions that aren't pages.
pub async fn give(app: &AppHandle, id: &str, window: &WebviewWindow) -> Result<(), String> {
    let (id, window) = (id.to_owned(), window.clone());
    on_main(app, move || {
        let Some(page) = page(&id) else { return Ok(()) };
        reparent(&page, &window)?;
        page.window.replace(window.label().into());
        Ok(())
    })
    .await?
}

fn pages_in(window: &str) -> Vec<(String, Rc<Page>)> {
    PAGES.with_borrow(|pages| {
        pages
            .iter()
            .filter(|(_, page)| *page.window.borrow() == window)
            .map(|(id, page)| (id.clone(), page.clone()))
            .collect()
    })
}

/// On the main thread, as window events are.
pub fn window_gone(window: &str) {
    for (id, page) in pages_in(window) {
        PAGES.with_borrow_mut(|pages| pages.remove(&id));
        drop(page);
    }
}

/// Lists that pages drop down are windows of their own, and have to know where the page is.
pub fn window_moved(window: &str) {
    #[cfg(windows)]
    for (_, page) in pages_in(window) {
        use wry::WebViewExtWindows;
        // SAFETY: the controller belongs to this thread, and the page keeps it alive.
        let _ = unsafe { page.view.controller().NotifyParentWindowPositionChanged() };
    }
    #[cfg(not(windows))]
    let _ = window;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_addresses() {
        let read = |text: &str| address(text).map(|url| url.to_string());
        assert_eq!(read(" router.test ").unwrap(), "https://router.test/");
        assert_eq!(
            read("10.0.0.1:8443/ui").unwrap(),
            "https://10.0.0.1:8443/ui"
        );
        assert_eq!(read("HTTP://nas:5000").unwrap(), "http://nas:5000/");
        for text in [
            "",
            "two words",
            "file:///c:/secret",
            "javascript:alert(1)",
            "ftp://x",
        ] {
            assert!(read(text).is_err(), "{text}");
        }
    }

    #[test]
    fn fills_only_where_the_sign_in_is_for() {
        let may = |saved: &str, current: &str| {
            may_fill(&Url::parse(saved).unwrap(), &Url::parse(current).unwrap())
        };
        assert!(may("https://a.test/", "https://a.test/login?x=1"));
        assert!(may("http://a.test", "https://a.test:8443/"));
        for current in [
            "http://a.test/",
            "https://a.test:8443/",
            "https://a.test.evil.test/",
            "https://evil.test/a.test",
            "about:blank",
        ] {
            assert!(!may("https://a.test/", current), "{current}");
        }
    }

    #[test]
    fn secrets_cannot_break_out_of_the_script() {
        let at = Url::parse("https://a.test/login").unwrap();
        let script = fill_script("me", "\"); alert(1); (\"\u{2028}", &at).unwrap();
        assert!(script.contains(r#"("me", "\"); alert(1); (\""#));
        assert!(script.ends_with("\"https://a.test\")"));
    }
}
