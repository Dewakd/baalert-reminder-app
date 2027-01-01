use serde::{Deserialize, Serialize};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

#[cfg(target_os = "macos")]
mod native_panel {
    use tauri::Manager;

    tauri_nspanel::tauri_panel! {
        BaalertToolsPanel {
            config: {
                can_become_key_window: true,
                can_become_main_window: false,
                is_floating_panel: true,
                hides_on_deactivate: false
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Anchor {
    x: f64,
    y: f64,
    size: f64,
    work_x: f64,
    work_y: f64,
    work_width: f64,
    work_height: f64,
}

#[derive(Default)]
pub struct ToolsWindow {
    anchor: Mutex<Option<Anchor>>,
    placement: Mutex<Placement>,
    shown: AtomicBool,
    drop_error: Mutex<Option<String>>,
    pub capturing: AtomicBool,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Context {
    dark_mode: bool,
    platform: &'static str,
    anchor: Placement,
    /// Why an image dropped on the pet was not saved, until the panel closes.
    drop_error: Option<String>,
}

#[derive(Clone, PartialEq, Serialize)]
struct Placement {
    side: &'static str,
    y: f64,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            side: "left",
            y: 350.0,
        }
    }
}

fn place_connector(app: &AppHandle, left: bool, y: f64) {
    let next = Placement {
        side: if left { "left" } else { "right" },
        y,
    };
    let state = app.state::<ToolsWindow>();
    if let Ok(mut current) = state.placement.lock() {
        if *current != next {
            *current = next.clone();
            if let Some(window) = app.get_webview_window("pet-tools") {
                let _ = window.emit("toolbox-anchor", next);
            }
        }
    };
}

pub fn create(app: &AppHandle) -> Result<(), String> {
    app.manage(ToolsWindow::default());
    WebviewWindowBuilder::new(
        app,
        "pet-tools",
        WebviewUrl::App("index.html?mode=tools".into()),
    )
    .background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled)
    .title("Baalert tools")
    .decorations(false)
    .transparent(true)
    .always_on_top(true)
    .visible_on_all_workspaces(true)
    .skip_taskbar(true)
    .resizable(false)
    .focused(false)
    .accept_first_mouse(true)
    // Let WebKit/WebView2 deliver real File objects and browser image drops to
    // React. Tauri's path-only handler consumes promised/browser images as []
    // and prevents the DOM drop handler from receiving them.
    .disable_drag_drop_handler()
    .visible(false)
    .shadow(false)
    .inner_size(372.0, 440.0)
    .build()
    .map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    unsafe {
        use objc2::{
            msg_send,
            runtime::{AnyObject, Bool},
        };
        use tauri_nspanel::{objc2_app_kit::NSWindowStyleMask, WebviewWindowExt};
        let window = app
            .get_webview_window("pet-tools")
            .ok_or("Tools window missing")?;
        // A normal NSWindow cannot accompany the pet into another app's fullscreen
        // Space. A nonactivating NSPanel also avoids switching Spaces on click.
        let panel = window
            .to_panel::<native_panel::BaalertToolsPanel>()
            .map_err(|e| e.to_string())?;
        panel.set_style_mask(NSWindowStyleMask::NonactivatingPanel);
        panel.set_floating_panel(true);
        panel.set_hides_on_deactivate(false);
        panel.set_works_when_modal(true);
        let native = window.ns_window().map_err(|e| e.to_string())? as *mut AnyObject;
        // AppKit only tells the window server about NonactivatingPanel when a panel
        // is created with it. This one is converted from a window, so without this
        // any click in it, even Close, activates Baalert and raises the dashboard.
        let prevents_activation = objc2::sel!(_setPreventsActivation:);
        let supported: Bool = msg_send![native, respondsToSelector: prevents_activation];
        if supported.as_bool() {
            let _: () = msg_send![native, _setPreventsActivation: Bool::YES];
        }
        let _: () = msg_send![native, setLevel: super::macos_overlay_window_level() + 1];
        let _: () = msg_send![native, setCanHide: false];
        let behavior: u64 = 1 | 16 | 64 | 256 | (1 << 18);
        let _: () = msg_send![native, setCollectionBehavior: behavior];
    }
    Ok(())
}

#[tauri::command]
pub fn get_toolbox_context(app: AppHandle) -> Result<Context, String> {
    let settings = app.state::<super::PetSettingsRepository>();
    let dark_mode = settings
        .settings
        .lock()
        .map_err(|e| e.to_string())?
        .dark_mode;
    Ok(Context {
        dark_mode,
        platform: std::env::consts::OS,
        anchor: app
            .state::<ToolsWindow>()
            .placement
            .lock()
            .map_err(|e| e.to_string())?
            .clone(),
        drop_error: app
            .state::<ToolsWindow>()
            .drop_error
            .lock()
            .map_err(|e| e.to_string())?
            .clone(),
    })
}

pub fn report_drop_error(app: &AppHandle, message: String) {
    if let Ok(mut error) = app.state::<ToolsWindow>().drop_error.lock() {
        *error = Some(message);
    }
    let runner = app.clone();
    let _ = app.run_on_main_thread(move || {
        let _ = open(&runner);
    });
}

pub fn report_drop_saved(app: &AppHandle) {
    clear_drop_error(app);
    let _ = app.emit_to("pet-tools", "toolbox-drop-saved", ());
}

fn clear_drop_error(app: &AppHandle) {
    if let Ok(mut error) = app.state::<ToolsWindow>().drop_error.lock() {
        *error = None;
    }
}

pub fn hide(app: &AppHandle) {
    clear_drop_error(app);
    #[cfg(target_os = "macos")]
    {
        use tauri_nspanel::ManagerExt;
        if let Ok(panel) = app.get_webview_panel("pet-tools") {
            let _ = app.run_on_main_thread(move || panel.hide());
        }
    }
    #[cfg(not(target_os = "macos"))]
    if let Some(window) = app.get_webview_window("pet-tools") {
        let _ = window.hide();
    }
}

pub fn close(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    {
        use tauri_nspanel::ManagerExt;
        if let Ok(panel) = app.get_webview_panel("pet-tools") {
            // Restore Tauri's window class and delegate before its normal close path.
            if let Some(window) = panel.to_window() {
                let _ = window.close();
            }
            return;
        }
    }
    if let Some(window) = app.get_webview_window("pet-tools") {
        let _ = window.close();
    }
}

fn show(app: &AppHandle) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use tauri_nspanel::ManagerExt;
        let panel = app
            .get_webview_panel("pet-tools")
            .map_err(|_| "Tools panel is unavailable".to_string())?;
        app.run_on_main_thread(move || panel.show_and_make_key())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let window = app
            .get_webview_window("pet-tools")
            .ok_or("Tools window is unavailable")?;
        window.show().map_err(|e| e.to_string())?;
        window.set_focus().map_err(|e| e.to_string())
    }
}

pub fn toggle(app: &AppHandle) -> Result<(), String> {
    let window = app
        .get_webview_window("pet-tools")
        .ok_or("Tools window is unavailable")?;
    if window.is_visible().unwrap_or(false) {
        hide(app);
    } else {
        open(app)?;
    }
    Ok(())
}

fn open(app: &AppHandle) -> Result<(), String> {
    let window = app
        .get_webview_window("pet-tools")
        .ok_or("Tools window is unavailable")?;
    position(app)?;
    window
        .emit("toolbox-open", get_toolbox_context(app.clone())?)
        .map_err(|e| e.to_string())?;
    show(app)?;
    // Give a previously hidden WebKit view a fresh first paint on its first reveal.
    if !app
        .state::<ToolsWindow>()
        .shown
        .swap(true, Ordering::AcqRel)
    {
        window.reload().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn open_toolbox(app: AppHandle) -> Result<(), String> {
    open(&app)
}

#[tauri::command]
pub fn toolbox_ready(app: AppHandle) -> Result<Context, String> {
    get_toolbox_context(app)
}

#[tauri::command]
pub fn toggle_toolbox(app: AppHandle) -> Result<(), String> {
    toggle(&app)
}

#[tauri::command]
pub fn close_toolbox(app: AppHandle) {
    hide(&app);
}

#[tauri::command]
pub fn update_toolbox_anchor(
    app: AppHandle,
    state: State<'_, ToolsWindow>,
    anchor: Anchor,
) -> Result<(), String> {
    if ![
        anchor.x,
        anchor.y,
        anchor.size,
        anchor.work_x,
        anchor.work_y,
        anchor.work_width,
        anchor.work_height,
    ]
    .iter()
    .all(|value| value.is_finite())
    {
        return Err("Invalid pet position".into());
    }
    *state.anchor.lock().map_err(|e| e.to_string())? = Some(anchor);
    position(&app)
}

#[cfg(not(target_os = "macos"))]
pub fn position(app: &AppHandle) -> Result<(), String> {
    let Some(window) = app.get_webview_window("pet-tools") else {
        return Ok(());
    };
    let Some(anchor) = *app
        .state::<ToolsWindow>()
        .anchor
        .lock()
        .map_err(|e| e.to_string())?
    else {
        return Ok(());
    };
    let width = 372.0;
    let height = 440.0;
    let left = anchor.x - width + 8.0 >= anchor.work_x;
    let x = if left {
        anchor.x - width + 8.0
    } else {
        anchor.x + anchor.size - 8.0
    };
    let y = anchor.y + anchor.size - height + 16.0;
    let x = x.clamp(
        anchor.work_x,
        (anchor.work_x + anchor.work_width - width).max(anchor.work_x),
    );
    let y = y.clamp(
        anchor.work_y,
        (anchor.work_y + anchor.work_height - height).max(anchor.work_y),
    );
    window
        .set_position(tauri::LogicalPosition::new(x, y))
        .map_err(|e| e.to_string())?;
    place_connector(
        app,
        left,
        (anchor.y + anchor.size / 2.0 - y).clamp(28.0, 412.0),
    );
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn position(app: &AppHandle) -> Result<(), String> {
    // Called by the native pet's main-thread animation callback, keeping AppKit's
    // point coordinates intact across displays with different scaling factors.
    unsafe {
        use objc2::{
            msg_send,
            runtime::{AnyClass, AnyObject},
        };
        let Some(window) = app.get_webview_window("pet-tools") else {
            return Ok(());
        };
        let Some((pet_x, pet_y)) = *super::LAST_PET_POSITION.lock().map_err(|e| e.to_string())?
        else {
            return Ok(());
        };
        let settings = app.state::<super::PetSettingsRepository>();
        let size = settings
            .settings
            .lock()
            .map_err(|e| e.to_string())?
            .pet_size as f64;
        let native = window.ns_window().map_err(|e| e.to_string())? as *mut AnyObject;
        let current: super::CGRect = msg_send![native, frame];
        let screen_class = AnyClass::get("NSScreen").ok_or("NSScreen unavailable")?;
        let screens: *mut AnyObject = msg_send![screen_class, screens];
        let enumerator: *mut AnyObject = msg_send![screens, objectEnumerator];
        let mut selected: *mut AnyObject = msg_send![screen_class, mainScreen];
        loop {
            let screen: *mut AnyObject = msg_send![enumerator, nextObject];
            if screen.is_null() {
                break;
            }
            let frame: super::CGRect = msg_send![screen, frame];
            if pet_x + size / 2.0 >= frame.origin.x
                && pet_x + size / 2.0 < frame.origin.x + frame.size.width
                && pet_y + size / 2.0 >= frame.origin.y
                && pet_y + size / 2.0 < frame.origin.y + frame.size.height
            {
                selected = screen;
                break;
            }
        }
        if selected.is_null() {
            return Ok(());
        }
        let work: super::CGRect = msg_send![selected, visibleFrame];
        let left = pet_x - current.size.width + 8.0 >= work.origin.x;
        let x = if left {
            pet_x - current.size.width + 8.0
        } else {
            pet_x + size - 8.0
        };
        let x = x.clamp(
            work.origin.x,
            (work.origin.x + work.size.width - current.size.width).max(work.origin.x),
        );
        let y = (pet_y - 16.0).clamp(
            work.origin.y,
            (work.origin.y + work.size.height - current.size.height).max(work.origin.y),
        );
        if (x - current.origin.x).abs() > 0.5 || (y - current.origin.y).abs() > 0.5 {
            let _: () = msg_send![native, setFrameOrigin: super::CGPoint { x, y }];
        }
        place_connector(
            app,
            left,
            (current.size.height - (pet_y + size / 2.0 - y)).clamp(28.0, 412.0),
        );
    }
    Ok(())
}

#[tauri::command]
pub async fn choose_held_images(app: AppHandle) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let (tx, rx) = std::sync::mpsc::channel();
        let runner = app.clone();
        app.run_on_main_thread(move || unsafe {
            use objc2::{
                msg_send,
                runtime::{AnyClass, AnyObject, Bool},
            };
            let Some(window) = runner.get_webview_window("pet-tools") else {
                let _ = tx.send(Err("Tools window is unavailable".to_string()));
                return;
            };
            let native = match window.ns_window() {
                Ok(value) => value as *mut AnyObject,
                Err(error) => {
                    let _ = tx.send(Err(error.to_string()));
                    return;
                }
            };
            let class = AnyClass::get("NSOpenPanel").unwrap();
            let picker: *mut AnyObject = msg_send![class, openPanel];
            let _: () = msg_send![picker, setCanChooseFiles: Bool::YES];
            let _: () = msg_send![picker, setCanChooseDirectories: Bool::NO];
            let _: () = msg_send![picker, setAllowsMultipleSelection: Bool::YES];
            let _: () = msg_send![picker, setLevel: super::macos_overlay_window_level() + 2];
            let address = picker as usize;
            let handler = block2::RcBlock::new(move |response: isize| {
                let mut paths = Vec::new();
                if response == 1 {
                    let picker = address as *mut AnyObject;
                    let urls: *mut AnyObject = msg_send![picker, URLs];
                    let enumerator: *mut AnyObject = msg_send![urls, objectEnumerator];
                    loop {
                        let url: *mut AnyObject = msg_send![enumerator, nextObject];
                        if url.is_null() {
                            break;
                        }
                        let path: *mut AnyObject = msg_send![url, path];
                        let bytes: *const std::ffi::c_char = msg_send![path, UTF8String];
                        if !bytes.is_null() {
                            paths.push(
                                std::ffi::CStr::from_ptr(bytes)
                                    .to_string_lossy()
                                    .into_owned(),
                            );
                        }
                    }
                }
                let _ = tx.send(Ok(paths));
            });
            // An asynchronous sheet remains above its floating parent and does
            // not block Tauri's event loop as WebKit's default runModal dialog does.
            let _: () =
                msg_send![picker, beginSheetModalForWindow: native, completionHandler: &*handler];
        })
        .map_err(|e| e.to_string())?;
        let paths =
            tauri::async_runtime::spawn_blocking(move || rx.recv().map_err(|e| e.to_string())?)
                .await
                .map_err(|e| e.to_string())??;
        super::toolbox::hold_image_files(
            app.clone(),
            app.state::<super::toolbox::Toolbox>(),
            paths,
        )
        .await?;
        let _ = show(&app);
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        Err("Use the image chooser in this window.".into())
    }
}

#[tauri::command]
pub async fn pick_screen_color(app: AppHandle) -> Result<Option<String>, String> {
    #[cfg(target_os = "macos")]
    {
        if app
            .state::<ToolsWindow>()
            .capturing
            .swap(true, Ordering::SeqCst)
        {
            return Err("A capture is already in progress".into());
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let runner = app.clone();
        let dispatch = app.run_on_main_thread(move || unsafe {
            use objc2::{
                msg_send,
                runtime::{AnyClass, AnyObject},
            };
            let Some(class) = AnyClass::get("NSColorSampler") else {
                let _ = tx.send(Err(
                    "Screen color picking requires macOS 10.15 or newer".into()
                ));
                return;
            };
            hide(&runner);
            let sampler: *mut AnyObject = msg_send![class, new];
            let sampler_address = sampler as usize;
            let handler = block2::RcBlock::new(move |color: *mut AnyObject| {
                let value = if color.is_null() {
                    Ok(None)
                } else {
                    let spaces = AnyClass::get("NSColorSpace").unwrap();
                    let space: *mut AnyObject = msg_send![spaces, sRGBColorSpace];
                    let rgb: *mut AnyObject = msg_send![color, colorUsingColorSpace: space];
                    if rgb.is_null() {
                        Err("Could not convert the selected color to sRGB".into())
                    } else {
                        let r: f64 = msg_send![rgb, redComponent];
                        let g: f64 = msg_send![rgb, greenComponent];
                        let b: f64 = msg_send![rgb, blueComponent];
                        Ok(Some(format!(
                            "#{:02x}{:02x}{:02x}",
                            (r.clamp(0.0, 1.0) * 255.0).round() as u8,
                            (g.clamp(0.0, 1.0) * 255.0).round() as u8,
                            (b.clamp(0.0, 1.0) * 255.0).round() as u8
                        )))
                    }
                };
                let _ = tx.send(value);
                let sampler = sampler_address as *mut AnyObject;
                let _: *mut AnyObject = msg_send![sampler, autorelease];
            });
            let _: () = msg_send![sampler, showSamplerWithSelectionHandler: &*handler];
        });
        let result = match dispatch {
            Ok(()) => tauri::async_runtime::spawn_blocking(move || {
                rx.recv().map_err(|e| e.to_string())?
            })
            .await
            .map_err(|e| e.to_string())?,
            Err(error) => Err(error.to_string()),
        };
        app.state::<ToolsWindow>()
            .capturing
            .store(false, Ordering::SeqCst);
        let _ = show(&app);
        result
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        Err("Use the screen eyedropper in this window.".into())
    }
}

#[tauri::command]
pub async fn take_toolbox_screenshot(app: AppHandle) -> Result<bool, String> {
    if app
        .state::<ToolsWindow>()
        .capturing
        .swap(true, Ordering::SeqCst)
    {
        return Err("A capture is already in progress".into());
    }
    hide(&app);
    let runner = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || -> Result<bool, String> {
        #[cfg(target_os = "macos")]
        {
            let path = std::env::temp_dir().join(format!("baalert-capture-{}.png", super::current_time_millis()));
            let capture = std::process::Command::new("/usr/sbin/screencapture")
                .args(["-i", "-s", "-x", "-t", "png"]).arg(&path).output();
            let result = match capture {
                Ok(_) if path.is_file() => (|| {
                    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
                    runner.state::<super::toolbox::Toolbox>().add_image(&runner, bytes,
                        "Screenshot.png".into(), "recent", "screenshot")?;
                    Ok(true)
                })(),
                Ok(output) if output.status.success() || output.stderr.is_empty() => Ok(false),
                Ok(_) => Err("Could not take a screenshot. Allow Baalert in System Settings → Privacy & Security → Screen Recording, then try again.".into()),
                Err(error) => Err(format!("Could not start screen capture: {error}")),
            };
            let _ = std::fs::remove_file(path);
            result
        }
        #[cfg(target_os = "windows")]
        {
            let _ = runner;
            // Windows sends the selected region to the clipboard. The clipboard
            // worker imports it using the same image-only routing as any copy.
            std::process::Command::new("explorer.exe").arg("ms-screenclip:")
                .spawn().map_err(|e| format!("Could not open Windows Snipping Tool: {e}"))?;
            Ok(false)
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            let _ = runner;
            Err("Use your system screenshot tool and copy the capture to the clipboard.".into())
        }
    }).await.map_err(|e| e.to_string()).and_then(|result| result);
    app.state::<ToolsWindow>()
        .capturing
        .store(false, Ordering::SeqCst);
    // On Windows the system snipping UI is still open; do not cover the capture.
    if !cfg!(target_os = "windows") || result.is_err() {
        let _ = show(&app);
    }
    result
}
