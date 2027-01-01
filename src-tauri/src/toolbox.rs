use arboard::Clipboard;
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{DynamicImage, ImageFormat, ImageReader};
use serde::{Deserialize, Serialize};
use std::{
    collections::hash_map::DefaultHasher,
    fs,
    hash::{Hash, Hasher},
    io::Cursor,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};

const HISTORY_LIMIT: usize = 100;
/// Keep in step with HELD_LIMIT in src/PetTools.tsx.
const HELD_LIMIT: usize = 15;
const RECENT_LIMIT: usize = 5;
const MAX_IMAGE_BYTES: u64 = 40 * 1024 * 1024;
const MAX_TEXT_BYTES: usize = 1024 * 1024;
const TOTAL_TEXT_BYTES: usize = 8 * 1024 * 1024;
static NEXT_ID: AtomicU64 = AtomicU64::new(0);

fn new_id() -> String {
    format!(
        "{}-{}",
        super::current_time_millis(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    )
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextEntry {
    id: String,
    text: String,
    created_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColorEntry {
    id: String,
    text: String,
    hex: String,
    ink: String,
    created_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageEntry {
    id: String,
    name: String,
    file_name: String,
    thumbnail: String,
    fingerprint: u64,
    width: u32,
    height: u32,
    source: String,
    created_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct History {
    revision: u64,
    texts: Vec<TextEntry>,
    colors: Vec<ColorEntry>,
    held_images: Vec<ImageEntry>,
    recent_images: Vec<ImageEntry>,
    monitoring: bool,
    drop_on_pet: bool,
    #[serde(default, skip_deserializing)]
    capture_error: Option<String>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            revision: 0,
            texts: vec![],
            colors: vec![],
            held_images: vec![],
            recent_images: vec![],
            monitoring: true,
            drop_on_pet: false,
            capture_error: None,
        }
    }
}

pub fn parse_color(text: &str) -> Option<(String, String)> {
    let text = text.trim();
    if text.len() > 256 || text.is_empty() {
        return None;
    }
    // A bare hexadecimal word such as "bad" or "face" is ordinary text.
    // Explicit # codes, named colors, and complete color functions are accepted.
    if !text.starts_with('#')
        && !text.contains('(')
        && text.chars().all(|c| c.is_ascii_hexdigit())
        && !text.eq_ignore_ascii_case("transparent")
    {
        return None;
    }
    let color = csscolorparser::parse(text).ok()?;
    let [r, g, b, a] = color.to_rgba8();
    let alpha = a as f64 / 255.0;
    let lightness =
        (0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64) * alpha + 255.0 * (1.0 - alpha);
    Some((
        color.to_css_hex(),
        if lightness > 148.0 {
            "#17151c"
        } else {
            "#ffffff"
        }
        .into(),
    ))
}

impl History {
    fn add_color(&mut self, text: &str) -> bool {
        let Some((hex, ink)) = parse_color(text) else {
            return false;
        };
        self.colors.retain(|entry| entry.hex != hex);
        self.colors.insert(
            0,
            ColorEntry {
                id: new_id(),
                text: text.trim().into(),
                hex,
                ink,
                created_at: super::current_time_millis(),
            },
        );
        self.colors.truncate(HISTORY_LIMIT);
        true
    }

    fn add_text(&mut self, text: String) -> bool {
        if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES {
            return false;
        }
        self.add_color(&text);
        self.texts.retain(|entry| entry.text != text);
        self.texts.insert(
            0,
            TextEntry {
                id: new_id(),
                text,
                created_at: super::current_time_millis(),
            },
        );
        self.texts.truncate(HISTORY_LIMIT);
        let mut bytes = 0;
        self.texts.retain(|entry| {
            bytes += entry.text.len();
            bytes <= TOTAL_TEXT_BYTES
        });
        true
    }

    fn images(&self, collection: &str) -> Result<&Vec<ImageEntry>, String> {
        match collection {
            "held" => Ok(&self.held_images),
            "recent" => Ok(&self.recent_images),
            _ => Err("Unknown image collection".into()),
        }
    }

    fn images_mut(&mut self, collection: &str) -> Result<&mut Vec<ImageEntry>, String> {
        match collection {
            "held" => Ok(&mut self.held_images),
            "recent" => Ok(&mut self.recent_images),
            _ => Err("Unknown image collection".into()),
        }
    }
}

enum ClipboardRequest {
    Text(String, mpsc::Sender<Result<(), String>>),
    Image(PathBuf, mpsc::Sender<Result<(), String>>),
}

#[derive(Clone)]
pub struct Toolbox {
    history: Arc<Mutex<History>>,
    directory: Arc<PathBuf>,
    clipboard: mpsc::Sender<ClipboardRequest>,
}

impl Toolbox {
    fn snapshot(&self) -> Result<History, String> {
        self.history
            .lock()
            .map(|h| h.clone())
            .map_err(|e| e.to_string())
    }

    fn change(
        &self,
        app: &AppHandle,
        edit: impl FnOnce(&mut History) -> Result<(), String>,
    ) -> Result<History, String> {
        let next = self.persist_change(edit)?;
        let _ = app.emit("toolbox-changed", next.revision);
        Ok(next)
    }

    fn persist_change(
        &self,
        edit: impl FnOnce(&mut History) -> Result<(), String>,
    ) -> Result<History, String> {
        let mut current = self.history.lock().map_err(|e| e.to_string())?;
        let mut next = current.clone();
        edit(&mut next)?;
        next.revision += 1;
        let path = self.directory.join("history.json");
        let temporary = self.directory.join("history.json.tmp");
        fs::write(
            &temporary,
            serde_json::to_vec(&next).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        fs::rename(&temporary, &path).map_err(|e| e.to_string())?;
        // Only app-owned copies can be removed, and only after the manifest is saved.
        for old in current.held_images.iter().chain(&current.recent_images) {
            if !next
                .held_images
                .iter()
                .chain(&next.recent_images)
                .any(|e| e.file_name == old.file_name)
            {
                if safe_file_name(&old.file_name) {
                    let _ = fs::remove_file(self.directory.join(&old.file_name));
                }
            }
        }
        *current = next.clone();
        Ok(next)
    }

    fn error(&self, app: &AppHandle, message: Option<String>) {
        if let Ok(mut state) = self.history.lock() {
            if state.capture_error != message {
                state.capture_error = message;
                state.revision += 1;
                let _ = app.emit("toolbox-changed", state.revision);
            }
        }
    }

    pub fn drop_on_pet(&self) -> bool {
        self.history.lock().is_ok_and(|h| h.drop_on_pet)
    }

    fn hold_files(&self, app: &AppHandle, paths: Vec<PathBuf>) -> Result<History, String> {
        // Preflight a whole drop so a full holder does not silently discard files.
        if paths.is_empty() {
            return self.snapshot();
        }
        if paths.len() + self.snapshot()?.held_images.len() > HELD_LIMIT {
            return Err(format!("Your image holder has room for {HELD_LIMIT} images. Drop fewer files or remove an image first."));
        }
        let files: Result<Vec<_>, String> = paths
            .iter()
            .map(|path| {
                let metadata = fs::metadata(path).map_err(|e| e.to_string())?;
                if !metadata.is_file() || metadata.len() > MAX_IMAGE_BYTES {
                    return Err("Choose image files smaller than 40 MB each.".into());
                }
                let bytes = fs::read(path).map_err(|e| e.to_string())?;
                decode_image(&bytes)?;
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                Ok((bytes, name.into_owned()))
            })
            .collect();
        for (bytes, name) in files? {
            self.add_image(app, bytes, name, "held", "drop")?;
        }
        self.snapshot()
    }

    pub fn add_image(
        &self,
        app: &AppHandle,
        bytes: Vec<u8>,
        name: String,
        collection: &str,
        source: &str,
    ) -> Result<History, String> {
        let next = self.store_image(bytes, name, collection, source)?;
        let _ = app.emit("toolbox-changed", next.revision);
        Ok(next)
    }

    fn store_image(
        &self,
        bytes: Vec<u8>,
        name: String,
        collection: &str,
        source: &str,
    ) -> Result<History, String> {
        if bytes.len() as u64 > MAX_IMAGE_BYTES {
            return Err("Images must be smaller than 40 MB.".into());
        }
        let image = decode_image(&bytes)?;
        let mut hasher = DefaultHasher::new();
        bytes.hash(&mut hasher);
        let fingerprint = hasher.finish();
        let id = new_id();
        let format = image::guess_format(&bytes).map_err(|e| e.to_string())?;
        let extension = format
            .extensions_str()
            .first()
            .ok_or("Unsupported image format")?;
        let file_name = format!("{id}.{extension}");
        let mut preview = Cursor::new(Vec::new());
        image
            .thumbnail(240, 160)
            .write_to(&mut preview, ImageFormat::Png)
            .map_err(|e| e.to_string())?;
        let entry = ImageEntry {
            id,
            name: name.chars().take(180).collect(),
            file_name: file_name.clone(),
            thumbnail: format!(
                "data:image/png;base64,{}",
                STANDARD.encode(preview.into_inner())
            ),
            fingerprint,
            width: image.width(),
            height: image.height(),
            source: source.into(),
            created_at: super::current_time_millis(),
        };
        let result = self.persist_change(|history| {
            let entries = history.images_mut(collection)?;
            let duplicate = entries.iter().position(|e| e.fingerprint == fingerprint);
            if collection == "held" && duplicate.is_some() {
                return Ok(());
            }
            if collection == "held" && entries.len() >= HELD_LIMIT {
                return Err(holder_full());
            }
            fs::write(self.directory.join(&file_name), &bytes).map_err(|e| e.to_string())?;
            if let Some(index) = duplicate {
                entries.remove(index);
            }
            entries.insert(0, entry);
            entries.truncate(if collection == "held" {
                HELD_LIMIT
            } else {
                RECENT_LIMIT
            });
            Ok(())
        });
        if result.is_err() {
            let _ = fs::remove_file(self.directory.join(file_name));
        }
        result
    }

    fn image_path(&self, collection: &str, id: &str) -> Result<PathBuf, String> {
        let history = self.snapshot()?;
        let entry = history
            .images(collection)?
            .iter()
            .find(|e| e.id == id)
            .ok_or("This image has been removed.")?;
        if !safe_file_name(&entry.file_name) {
            return Err("Invalid stored image path".into());
        }
        Ok(self.directory.join(&entry.file_name))
    }
}

fn holder_full() -> String {
    format!("Your image holder is full. Remove an image to make room ({HELD_LIMIT} maximum).")
}

fn safe_file_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\']) && name != "." && name != ".."
}

fn decode_image(bytes: &[u8]) -> Result<DynamicImage, String> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(160 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().map_err(|_| {
        "Could not open this image. Use PNG, JPEG, GIF, WebP, BMP, or TIFF (up to 40 MB).".into()
    })
}

pub fn create(app: &AppHandle) -> Result<Toolbox, String> {
    let directory = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("toolbox");
    fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let path = directory.join("history.json");
    let mut history: History = if path.exists() {
        serde_json::from_slice(&fs::read(&path).map_err(|e| e.to_string())?)
            .map_err(|e| format!("Could not read saved tool history: {e}"))?
    } else {
        History::default()
    };
    history.texts.truncate(HISTORY_LIMIT);
    history.colors.truncate(HISTORY_LIMIT);
    for (entries, limit) in [
        (&mut history.held_images, HELD_LIMIT),
        (&mut history.recent_images, RECENT_LIMIT),
    ] {
        entries.retain(|e| safe_file_name(&e.file_name) && directory.join(&e.file_name).is_file());
        entries.truncate(limit);
    }
    // Remove orphaned managed images left behind by an interrupted write.
    for entry in fs::read_dir(&directory)
        .map_err(|e| e.to_string())?
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name != "history.json"
            && name != "history.json.tmp"
            && entry.path().is_file()
            && !history
                .held_images
                .iter()
                .chain(&history.recent_images)
                .any(|e| e.file_name == name)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
    let (tx, rx) = mpsc::channel();
    let toolbox = Toolbox {
        history: Arc::new(Mutex::new(history)),
        directory: Arc::new(directory),
        clipboard: tx,
    };
    spawn_clipboard(app.clone(), toolbox.clone(), rx);
    Ok(toolbox)
}

#[cfg(target_os = "macos")]
fn clipboard_revision() -> Option<u64> {
    objc2::rc::autoreleasepool(|_| unsafe {
        use objc2::{
            msg_send,
            runtime::{AnyClass, AnyObject},
        };
        let class = AnyClass::get("NSPasteboard")?;
        let board: *mut AnyObject = msg_send![class, generalPasteboard];
        let count: isize = msg_send![board, changeCount];
        Some(count as u64)
    })
}

#[cfg(target_os = "windows")]
fn clipboard_revision() -> Option<u64> {
    #[link(name = "User32")]
    extern "system" {
        fn GetClipboardSequenceNumber() -> u32;
    }
    Some(unsafe { GetClipboardSequenceNumber() as u64 })
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn clipboard_revision() -> Option<u64> {
    None
}

fn spawn_clipboard(app: AppHandle, toolbox: Toolbox, rx: mpsc::Receiver<ClipboardRequest>) {
    std::thread::spawn(move || {
        let mut clipboard: Option<Clipboard> = None;
        let mut revision = None;
        let mut fingerprint = None;
        loop {
            if clipboard.is_none() {
                match Clipboard::new() {
                    Ok(value) => clipboard = Some(value),
                    Err(_) => toolbox.error(
                        &app,
                        Some(
                            "Clipboard capture is unavailable. Baalert will retry automatically."
                                .into(),
                        ),
                    ),
                }
            }
            match rx.recv_timeout(Duration::from_millis(600)) {
                Ok(request) => {
                    let (result, reply) = match request {
                        ClipboardRequest::Text(text, reply) => (
                            clipboard
                                .as_mut()
                                .ok_or_else(|| "Clipboard is unavailable".to_string())
                                .and_then(|c| c.set_text(text).map_err(|e| e.to_string())),
                            reply,
                        ),
                        ClipboardRequest::Image(path, reply) => {
                            let result = (|| {
                                let bytes = fs::read(path).map_err(|e| e.to_string())?;
                                let image = decode_image(&bytes)?.to_rgba8();
                                clipboard
                                    .as_mut()
                                    .ok_or("Clipboard is unavailable")?
                                    .set_image(arboard::ImageData {
                                        width: image.width() as usize,
                                        height: image.height() as usize,
                                        bytes: std::borrow::Cow::Owned(image.into_raw()),
                                    })
                                    .map_err(|e| e.to_string())
                            })();
                            (result, reply)
                        }
                    };
                    let _ = reply.send(result);
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
            let Some(clipboard) = clipboard.as_mut() else {
                continue;
            };
            let next_revision = clipboard_revision();
            let monitoring = toolbox
                .history
                .lock()
                .map(|h| h.monitoring)
                .unwrap_or(false);
            if !monitoring {
                revision = next_revision;
                continue;
            }
            if next_revision.is_some() && revision == next_revision {
                continue;
            }
            // Images take precedence over their text/HTML fallback representation.
            let image_files: Vec<PathBuf> = clipboard
                .get()
                .file_list()
                .unwrap_or_default()
                .into_iter()
                .filter(|path| {
                    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                        ["png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff"]
                            .contains(&e.to_ascii_lowercase().as_str())
                    })
                })
                .take(RECENT_LIMIT)
                .collect();
            let result = if !image_files.is_empty() {
                let mut hash = DefaultHasher::new();
                image_files.hash(&mut hash);
                let current = (true, hash.finish());
                if next_revision.is_none() && fingerprint == Some(current) {
                    continue;
                }
                fingerprint = Some(current);
                image_files.into_iter().try_for_each(|path| {
                    if fs::metadata(&path).map_err(|e| e.to_string())?.len() > MAX_IMAGE_BYTES {
                        return Err("A copied image was too large (40 MB maximum).".into());
                    }
                    let name = path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    toolbox
                        .add_image(
                            &app,
                            fs::read(path).map_err(|e| e.to_string())?,
                            name,
                            "recent",
                            "clipboard",
                        )
                        .map(|_| ())
                })
            } else if let Ok(image) = clipboard.get_image() {
                if image.bytes.len() > 160 * 1024 * 1024 {
                    Err("The copied image is too large to keep (160 MB of pixels maximum).".into())
                } else {
                    let mut hash = DefaultHasher::new();
                    image.width.hash(&mut hash);
                    image.height.hash(&mut hash);
                    image.bytes.hash(&mut hash);
                    let current = (true, hash.finish());
                    if next_revision.is_none() && fingerprint == Some(current) {
                        continue;
                    }
                    fingerprint = Some(current);
                    let result = (|| {
                        let rgba = image::RgbaImage::from_raw(
                            image.width as u32,
                            image.height as u32,
                            image.bytes.into_owned(),
                        )
                        .ok_or("Invalid clipboard image")?;
                        let mut png = Cursor::new(Vec::new());
                        DynamicImage::ImageRgba8(rgba)
                            .write_to(&mut png, ImageFormat::Png)
                            .map_err(|e| e.to_string())?;
                        toolbox.add_image(
                            &app,
                            png.into_inner(),
                            "Copied image.png".into(),
                            "recent",
                            "clipboard",
                        )?;
                        Ok(())
                    })();
                    result
                }
            } else if let Ok(text) = clipboard.get_text() {
                let mut hash = DefaultHasher::new();
                text.hash(&mut hash);
                let current = (false, hash.finish());
                if next_revision.is_none() && fingerprint == Some(current) {
                    continue;
                }
                fingerprint = Some(current);
                if text.len() > MAX_TEXT_BYTES {
                    Err("Text larger than 1 MB was skipped.".into())
                } else {
                    toolbox
                        .change(&app, |h| {
                            h.add_text(text);
                            Ok(())
                        })
                        .map(|_| ())
                }
            } else {
                // Clipboard owners can be temporarily busy. Retry without consuming the change.
                fingerprint = None;
                continue;
            };
            revision = next_revision;
            toolbox.error(&app, result.err());
        }
    });
}

#[tauri::command]
pub fn get_toolbox(toolbox: State<'_, Toolbox>) -> Result<History, String> {
    toolbox.snapshot()
}

#[tauri::command]
pub fn set_clipboard_monitoring(
    app: AppHandle,
    toolbox: State<'_, Toolbox>,
    enabled: bool,
) -> Result<History, String> {
    toolbox.change(&app, |h| {
        h.monitoring = enabled;
        Ok(())
    })
}

#[tauri::command]
pub fn set_drop_on_pet(
    app: AppHandle,
    toolbox: State<'_, Toolbox>,
    enabled: bool,
) -> Result<History, String> {
    toolbox.change(&app, |h| {
        h.drop_on_pet = enabled;
        Ok(())
    })
}

#[tauri::command]
pub fn clear_toolbox_collection(
    app: AppHandle,
    toolbox: State<'_, Toolbox>,
    collection: String,
) -> Result<History, String> {
    toolbox.change(&app, |h| {
        match collection.as_str() {
            "texts" => h.texts.clear(),
            "colors" => h.colors.clear(),
            "held" | "recent" => h.images_mut(&collection)?.clear(),
            _ => return Err("Unknown collection".into()),
        }
        Ok(())
    })
}

#[tauri::command]
pub fn remove_toolbox_item(
    app: AppHandle,
    toolbox: State<'_, Toolbox>,
    collection: String,
    id: String,
) -> Result<History, String> {
    toolbox.change(&app, |h| {
        match collection.as_str() {
            "texts" => h.texts.retain(|e| e.id != id),
            "colors" => h.colors.retain(|e| e.id != id),
            "held" | "recent" => h.images_mut(&collection)?.retain(|e| e.id != id),
            _ => return Err("Unknown collection".into()),
        }
        Ok(())
    })
}

#[tauri::command]
pub fn save_picked_color(
    app: AppHandle,
    toolbox: State<'_, Toolbox>,
    color: String,
) -> Result<History, String> {
    toolbox.change(&app, |h| {
        if h.add_color(&color) {
            Ok(())
        } else {
            Err("Invalid color".into())
        }
    })
}

#[tauri::command]
pub async fn copy_toolbox_text(toolbox: State<'_, Toolbox>, text: String) -> Result<(), String> {
    if text.len() > MAX_TEXT_BYTES {
        return Err("Text is too large to copy".into());
    }
    let (tx, rx) = mpsc::channel();
    toolbox
        .clipboard
        .send(ClipboardRequest::Text(text, tx))
        .map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        rx.recv_timeout(Duration::from_secs(8))
            .map_err(|e| e.to_string())?
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn copy_toolbox_image(
    toolbox: State<'_, Toolbox>,
    collection: String,
    id: String,
) -> Result<(), String> {
    let path = toolbox.image_path(&collection, &id)?;
    let (tx, rx) = mpsc::channel();
    toolbox
        .clipboard
        .send(ClipboardRequest::Image(path, tx))
        .map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        rx.recv_timeout(Duration::from_secs(8))
            .map_err(|e| e.to_string())?
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn hold_image_files(
    app: AppHandle,
    toolbox: State<'_, Toolbox>,
    paths: Vec<String>,
) -> Result<History, String> {
    let toolbox = toolbox.inner().clone();
    let paths = paths.into_iter().map(PathBuf::from).collect();
    tauri::async_runtime::spawn_blocking(move || toolbox.hold_files(&app, paths))
        .await
        .map_err(|e| e.to_string())?
}

pub enum PetDrop {
    Files(Vec<PathBuf>),
    #[cfg(target_os = "macos")]
    Data(Vec<u8>),
}

/// Saves something dropped on the pet. The pet has no room for messages, so a
/// failure opens the tools panel to explain itself.
pub fn hold_pet_drop(app: &AppHandle, drop: PetDrop) {
    let toolbox = app.state::<Toolbox>().inner().clone();
    let result = match drop {
        PetDrop::Files(paths) => toolbox.hold_files(app, paths),
        #[cfg(target_os = "macos")]
        PetDrop::Data(bytes) => {
            toolbox.add_image(app, bytes, "Dropped image".into(), "held", "drop")
        }
    };
    match result {
        Ok(_) => super::tools_window::report_drop_saved(app),
        Err(message) => super::tools_window::report_drop_error(app, message),
    }
}

#[tauri::command]
pub async fn hold_image_data(
    app: AppHandle,
    toolbox: State<'_, Toolbox>,
    name: String,
    data: String,
) -> Result<History, String> {
    if data.len() > MAX_IMAGE_BYTES as usize * 4 / 3 + 4 {
        return Err("Image is too large (40 MB maximum).".into());
    }
    let toolbox = toolbox.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        toolbox.add_image(
            &app,
            STANDARD.decode(data).map_err(|e| e.to_string())?,
            name,
            "held",
            "drop",
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn hold_image_url(
    app: AppHandle,
    toolbox: State<'_, Toolbox>,
    url: String,
) -> Result<History, String> {
    if toolbox.snapshot()?.held_images.len() >= HELD_LIMIT {
        return Err(holder_full());
    }
    let (bytes, name) = if url.starts_with("data:image/") {
        let (header, data) = url.split_once(',').ok_or("Invalid image data")?;
        if !header.ends_with(";base64") || data.len() > MAX_IMAGE_BYTES as usize * 4 / 3 + 4 {
            return Err("Drop an image file smaller than 40 MB.".into());
        }
        (
            STANDARD.decode(data).map_err(|e| e.to_string())?,
            "Dropped image.png".into(),
        )
    } else {
        let url = reqwest::Url::parse(&url).map_err(|_| "Drop an image file or image URL.")?;
        if !matches!(url.scheme(), "https" | "http") {
            return Err("This app cannot share that image directly. Copy the image, then find it in Recent screenshots.".into());
        }
        let name = url
            .path_segments()
            .and_then(|mut s| s.next_back())
            .filter(|s| !s.is_empty())
            .unwrap_or("Dropped image")
            .to_string();
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| e.to_string())?;
        let mut response = client.get(url).send().await
            .and_then(|r| r.error_for_status())
            .map_err(|_| "Could not download this image. Copy the image instead, then find it in Recent screenshots.")?;
        if response
            .content_length()
            .is_some_and(|size| size > MAX_IMAGE_BYTES)
        {
            return Err("Images must be smaller than 40 MB.".into());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
            if bytes.len() + chunk.len() > MAX_IMAGE_BYTES as usize {
                return Err("Images must be smaller than 40 MB.".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        (bytes, name)
    };
    let toolbox = toolbox.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        toolbox.add_image(&app, bytes, name, "held", "drop")
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn drag_toolbox_image(
    app: AppHandle,
    window: WebviewWindow,
    toolbox: State<'_, Toolbox>,
    collection: String,
    id: String,
) -> Result<(), String> {
    let path = toolbox.image_path(&collection, &id)?;
    let snapshot = toolbox.snapshot()?;
    let entry = snapshot
        .images(&collection)?
        .iter()
        .find(|entry| entry.id == id)
        .ok_or("This image has been removed.")?;
    let preview = STANDARD
        .decode(
            entry
                .thumbnail
                .split_once(',')
                .ok_or("Invalid image preview")?
                .1,
        )
        .map_err(|e| e.to_string())?;
    if !path.is_file() {
        return Err("The stored image file is missing.".into());
    }
    let (tx, rx) = mpsc::channel();
    app.run_on_main_thread(move || {
        let finished = tx.clone();
        let on_drop = move |_, _| {
            let _ = finished.send(Ok(()));
        };
        #[cfg(target_os = "linux")]
        let result = window
            .gtk_window()
            .map_err(|e| e.to_string())
            .and_then(|native| {
                drag::start_drag(
                    &native,
                    drag::DragItem::Files(vec![path]),
                    drag::Image::Raw(preview),
                    on_drop,
                    drag::Options::default(),
                )
                .map_err(|e| e.to_string())
            });
        #[cfg(not(target_os = "linux"))]
        let result = drag::start_drag(
            &window,
            drag::DragItem::Files(vec![path]),
            drag::Image::Raw(preview),
            on_drop,
            drag::Options::default(),
        )
        .map_err(|e| e.to_string());
        if let Err(error) = result {
            let _ = tx.send(Err(error));
        }
    })
    .map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || rx.recv().map_err(|e| e.to_string())?)
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_toolbox() -> Toolbox {
        let directory = std::env::temp_dir().join(format!("baalert-toolbox-test-{}", new_id()));
        fs::create_dir_all(&directory).unwrap();
        Toolbox {
            history: Arc::new(Mutex::new(History::default())),
            directory: Arc::new(directory),
            clipboard: mpsc::channel().0,
        }
    }

    fn test_png(value: u8) -> Vec<u8> {
        let rgba = image::RgbaImage::from_pixel(3, 2, image::Rgba([value, 40, 90, 255]));
        let mut png = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(rgba)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        png.into_inner()
    }

    #[test]
    fn held_images_never_evict_and_recent_images_roll_over_independently() {
        let toolbox = test_toolbox();
        for n in 0..HELD_LIMIT as u8 {
            toolbox
                .store_image(test_png(n), format!("held {n}.png"), "held", "drop")
                .unwrap();
        }
        // Reusing the same file is harmless, even when all slots are occupied.
        toolbox
            .store_image(test_png(0), "duplicate.png".into(), "held", "drop")
            .unwrap();
        assert!(toolbox
            .store_image(test_png(99), "one too many.png".into(), "held", "drop")
            .is_err());
        for n in 0..7 {
            toolbox
                .store_image(
                    test_png(n),
                    format!("recent {n}.png"),
                    "recent",
                    "clipboard",
                )
                .unwrap();
        }
        let state = toolbox.snapshot().unwrap();
        assert_eq!(state.held_images.len(), 15);
        assert_eq!(state.held_images[0].name, "held 14.png");
        assert_eq!(state.recent_images.len(), 5);
        assert_eq!(state.recent_images[0].name, "recent 6.png");
        assert_eq!(state.recent_images[4].name, "recent 2.png");
        assert!(
            state.texts.is_empty(),
            "Images must never create clipboard text entries"
        );
        assert!(state.colors.is_empty());
        assert_eq!(
            fs::read_dir(toolbox.directory.as_ref()).unwrap().count(),
            21 // 15 held + 5 recent + history.json
        );
        let saved: History =
            serde_json::from_slice(&fs::read(toolbox.directory.join("history.json")).unwrap())
                .unwrap();
        assert_eq!(saved.held_images.len(), 15);
        assert_eq!(saved.recent_images[0].id, state.recent_images[0].id);
        fs::remove_dir_all(toolbox.directory.as_ref()).unwrap();
    }

    #[test]
    fn clear_and_remove_delete_only_the_selected_managed_copies() {
        let toolbox = test_toolbox();
        toolbox
            .store_image(test_png(1), "one.png".into(), "held", "drop")
            .unwrap();
        toolbox
            .store_image(test_png(2), "two.png".into(), "recent", "clipboard")
            .unwrap();
        let before = toolbox.snapshot().unwrap();
        let held = toolbox
            .image_path("held", &before.held_images[0].id)
            .unwrap();
        let recent = toolbox
            .image_path("recent", &before.recent_images[0].id)
            .unwrap();
        toolbox
            .persist_change(|h| {
                h.recent_images.clear();
                Ok(())
            })
            .unwrap();
        assert!(held.exists());
        assert!(!recent.exists());
        assert_eq!(toolbox.snapshot().unwrap().held_images.len(), 1);
        assert!(toolbox.image_path("held", "../history.json").is_err());
        toolbox
            .persist_change(|h| {
                h.held_images.retain(|e| e.id != before.held_images[0].id);
                Ok(())
            })
            .unwrap();
        assert!(!held.exists());
        fs::remove_dir_all(toolbox.directory.as_ref()).unwrap();
    }

    #[test]
    fn dropping_on_the_pet_is_opt_in_and_remembered() {
        // Histories saved before the setting existed must still load, switched off.
        let old: History = serde_json::from_str(r#"{"revision":3,"monitoring":false}"#).unwrap();
        assert!(!old.drop_on_pet && !old.monitoring);
        let toolbox = test_toolbox();
        assert!(!toolbox.drop_on_pet());
        toolbox
            .persist_change(|h| {
                h.drop_on_pet = true;
                Ok(())
            })
            .unwrap();
        assert!(toolbox.drop_on_pet());
        let saved: History =
            serde_json::from_slice(&fs::read(toolbox.directory.join("history.json")).unwrap())
                .unwrap();
        assert!(saved.drop_on_pet);
        fs::remove_dir_all(toolbox.directory.as_ref()).unwrap();
    }

    #[test]
    fn a_failed_save_leaves_history_intact() {
        let toolbox = test_toolbox();
        toolbox
            .persist_change(|h| {
                h.add_text("keep me".into());
                Ok(())
            })
            .unwrap();
        // A directory at the temporary filename forces a write failure.
        fs::create_dir(toolbox.directory.join("history.json.tmp")).unwrap();
        assert!(toolbox
            .persist_change(|h| {
                h.texts.clear();
                Ok(())
            })
            .is_err());
        assert_eq!(toolbox.snapshot().unwrap().texts[0].text, "keep me");
        let saved: History =
            serde_json::from_slice(&fs::read(toolbox.directory.join("history.json")).unwrap())
                .unwrap();
        assert_eq!(saved.texts[0].text, "keep me");
        fs::remove_dir_all(toolbox.directory.as_ref()).unwrap();
    }

    #[test]
    fn recognizes_complete_color_formats_without_matching_prose() {
        for color in [
            "#abc",
            "#abcd",
            "#00ff0080",
            "rgb(12, 34, 56)",
            "rgba(12, 34, 56, .5)",
            "rgb(100% 0% 0% / 50%)",
            "hsl(120 100% 50%)",
            "hsla(120, 100%, 50%, .5)",
            "hwb(90 10% 10%)",
            "oklch(60% .15 50)",
            "lab(50% 20 30)",
            "rebeccapurple",
            "transparent",
        ] {
            assert!(parse_color(color).is_some(), "{color}");
        }
        for text in [
            "face",
            "bad",
            "hello #abc",
            "rgb(no)",
            "#12345",
            "remember to buy red paint",
        ] {
            assert!(parse_color(text).is_none(), "{text}");
        }
    }

    #[test]
    fn routes_color_text_to_both_histories_and_preserves_original_copy() {
        let mut history = History::default();
        history.add_text("  rgba(255, 0, 0, 0.5)  ".into());
        history.add_text("plain text\nwith lines".into());
        assert_eq!(history.texts.len(), 2);
        assert_eq!(history.texts[1].text, "  rgba(255, 0, 0, 0.5)  ");
        assert_eq!(history.colors.len(), 1);
        assert_eq!(history.colors[0].hex, "#ff000080");
        assert!(history.recent_images.is_empty());
        assert!(history.held_images.is_empty());
    }

    #[test]
    fn picked_colors_do_not_change_text_history_and_duplicates_move_to_front() {
        let mut h = History::default();
        h.add_color("#abc");
        h.add_color("#000");
        h.add_color("#aabbcc");
        assert_eq!(h.colors.len(), 2);
        assert_eq!(h.colors[0].hex, "#aabbcc");
        assert!(h.texts.is_empty());
        h.add_text("first".into());
        h.add_text("second".into());
        h.add_text("first".into());
        assert_eq!(h.texts.len(), 2);
        assert_eq!(h.texts[0].text, "first");
    }

    #[test]
    fn history_is_bounded_and_rejects_invalid_images_and_paths() {
        let mut h = History::default();
        for n in 0..120 {
            h.add_text(format!("item {n}"));
        }
        assert_eq!(h.texts.len(), HISTORY_LIMIT);
        assert_eq!(h.texts[0].text, "item 119");
        assert!(!h.add_text("x".repeat(MAX_TEXT_BYTES + 1)));
        assert!(decode_image(b"not an image").is_err());
        assert!(!safe_file_name("../settings.json"));
        assert!(!safe_file_name("..\\settings.json"));
    }
}
