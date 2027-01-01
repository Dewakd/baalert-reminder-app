//! Lets the native pet accept images dragged from other apps. Screenshot
//! thumbnails and browsers usually offer a promised file, which is only written
//! once it is dropped; Finder offers file URLs.
use objc2::{
    msg_send,
    runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel},
    sel,
};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        OnceLock,
    },
};
use tauri::{AppHandle, Manager};

use super::toolbox::{hold_pet_drop, PetDrop, Toolbox};

const COPY: usize = 1; // NSDragOperationCopy
const IMAGE_TYPES: [&str; 2] = ["public.png", "public.tiff"];

static APP: OnceLock<AppHandle> = OnceLock::new();
static HOVERING: AtomicBool = AtomicBool::new(false);

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {
    static NSPasteboardURLReadingFileURLsOnlyKey: *mut AnyObject;
}

/// Whether an image that the pet will accept is being held over it.
pub fn hovering() -> bool {
    HOVERING.load(Ordering::Acquire)
}

unsafe fn accepted_types() -> *mut AnyObject {
    let receiver = AnyClass::get("NSFilePromiseReceiver").expect("AppKit file promises");
    let promised: *mut AnyObject = msg_send![receiver, readableDraggedTypes];
    let array = AnyClass::get("NSMutableArray").expect("Foundation arrays");
    let types: *mut AnyObject = msg_send![array, arrayWithArray: promised];
    for name in ["public.file-url"].iter().chain(&IMAGE_TYPES) {
        let _: () = msg_send![types, addObject: super::ns_string(name)];
    }
    types
}

/// Call on the main thread for every new pet view.
pub unsafe fn register(app: &AppHandle, view: usize) {
    let _ = APP.set(app.clone());
    HOVERING.store(false, Ordering::Release);
    let _: () = msg_send![view as *mut AnyObject, registerForDraggedTypes: accepted_types()];
}

extern "C" fn dragging_entered(_: &AnyObject, _: Sel, info: *mut AnyObject) -> usize {
    let enabled = APP
        .get()
        .is_some_and(|app| app.state::<Toolbox>().drop_on_pet());
    let accepted = enabled
        && unsafe {
            let pasteboard: *mut AnyObject = msg_send![info, draggingPasteboard];
            let found: *mut AnyObject =
                msg_send![pasteboard, availableTypeFromArray: accepted_types()];
            !found.is_null()
        };
    HOVERING.store(accepted, Ordering::Release);
    operation()
}

fn operation() -> usize {
    if hovering() {
        COPY
    } else {
        0
    }
}

extern "C" fn dragging_updated(_: &AnyObject, _: Sel, _: *mut AnyObject) -> usize {
    operation()
}

extern "C" fn drag_left(_: &AnyObject, _: Sel, _: *mut AnyObject) {
    HOVERING.store(false, Ordering::Release);
}

extern "C" fn prepare(_: &AnyObject, _: Sel, _: *mut AnyObject) -> Bool {
    Bool::new(hovering())
}

extern "C" fn perform(_: &AnyObject, _: Sel, info: *mut AnyObject) -> Bool {
    HOVERING.store(false, Ordering::Release);
    Bool::new(unsafe { receive(info) })
}

unsafe fn string(value: *mut AnyObject) -> Option<String> {
    if value.is_null() {
        return None;
    }
    let bytes: *const std::ffi::c_char = msg_send![value, UTF8String];
    (!bytes.is_null()).then(|| {
        std::ffi::CStr::from_ptr(bytes)
            .to_string_lossy()
            .into_owned()
    })
}

unsafe fn receive(info: *mut AnyObject) -> bool {
    let (Some(app), Some(receiver_class), Some(url_class)) = (
        APP.get(),
        AnyClass::get("NSFilePromiseReceiver"),
        AnyClass::get("NSURL"),
    ) else {
        return false;
    };
    let array = AnyClass::get("NSMutableArray").expect("Foundation arrays");
    let classes: *mut AnyObject = msg_send![array, array];
    let _: () =
        msg_send![classes, addObject: receiver_class as *const AnyClass as *const AnyObject];
    let _: () = msg_send![classes, addObject: url_class as *const AnyClass as *const AnyObject];
    let number = AnyClass::get("NSNumber").expect("Foundation numbers");
    let yes: *mut AnyObject = msg_send![number, numberWithBool: Bool::YES];
    let dictionary = AnyClass::get("NSDictionary").expect("Foundation dictionaries");
    let options: *mut AnyObject = msg_send![
        dictionary,
        dictionaryWithObject: yes,
        forKey: NSPasteboardURLReadingFileURLsOnlyKey
    ];
    let pasteboard: *mut AnyObject = msg_send![info, draggingPasteboard];
    let items: *mut AnyObject =
        msg_send![pasteboard, readObjectsForClasses: classes, options: options];
    let count: usize = if items.is_null() {
        0
    } else {
        msg_send![items, count]
    };

    let mut files = Vec::new();
    let mut promised = false;
    for index in 0..count {
        let item: *mut AnyObject = msg_send![items, objectAtIndex: index];
        let is_promise: Bool = msg_send![item, isKindOfClass: receiver_class];
        if is_promise.as_bool() {
            promised |= receive_promise(app, item);
        } else if let Some(path) = string(msg_send![item, path]) {
            files.push(PathBuf::from(path));
        }
    }
    if !files.is_empty() {
        hold(app, PetDrop::Files(files));
        return true;
    }
    if promised {
        return true;
    }
    // Some apps drag the pixels themselves, with no file behind them.
    for name in IMAGE_TYPES {
        let data: *mut AnyObject = msg_send![pasteboard, dataForType: super::ns_string(name)];
        if !data.is_null() {
            // A plain copy: bridged Swift data reports its length with another type.
            let class = AnyClass::get("NSMutableData").expect("Foundation data");
            let data: *mut AnyObject = msg_send![class, dataWithData: data];
            let length: usize = msg_send![data, length];
            let bytes: *const std::ffi::c_void = msg_send![data, bytes];
            if length > 0 && !bytes.is_null() {
                let bytes = std::slice::from_raw_parts(bytes.cast::<u8>(), length).to_vec();
                hold(app, PetDrop::Data(bytes));
                return true;
            }
        }
    }
    false
}

/// Decoding and saving must not stall the pet's animation on the main thread.
fn hold(app: &AppHandle, drop: PetDrop) {
    let app = app.clone();
    std::thread::spawn(move || hold_pet_drop(&app, drop));
}

/// Asks the source app to write its file to a private folder, then keeps a copy.
unsafe fn receive_promise(app: &AppHandle, receiver: *mut AnyObject) -> bool {
    static QUEUE: OnceLock<usize> = OnceLock::new();
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let queue = *QUEUE.get_or_init(|| {
        let class = AnyClass::get("NSOperationQueue").expect("Foundation queues");
        let queue: *mut AnyObject = msg_send![class, new];
        queue as usize
    }) as *mut AnyObject;
    let folder = std::env::temp_dir().join(format!(
        "baalert-drop-{}-{}-{}",
        std::process::id(),
        super::current_time_millis(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    if std::fs::create_dir(&folder).is_err() {
        return false;
    }
    let url_class = AnyClass::get("NSURL").expect("Foundation URLs");
    let destination: *mut AnyObject = msg_send![
        url_class,
        fileURLWithPath: super::ns_string(&folder.to_string_lossy()),
        isDirectory: Bool::YES
    ];
    let dictionary = AnyClass::get("NSDictionary").expect("Foundation dictionaries");
    let options: *mut AnyObject = msg_send![dictionary, dictionary];
    let app = app.clone();
    // Runs on the queue above, once per promised file.
    let reader = block2::RcBlock::new(move |url: *mut AnyObject, error: *mut AnyObject| {
        let path = if error.is_null() && !url.is_null() {
            string(msg_send![url, path]).map(PathBuf::from)
        } else {
            None
        };
        match path {
            Some(path) => {
                hold_pet_drop(&app, PetDrop::Files(vec![path.clone()]));
                let _ = std::fs::remove_file(path);
            }
            None => super::tools_window::report_drop_error(
                &app,
                "The other app could not hand over this image. Try dragging it again.".into(),
            ),
        }
        // Succeeds once the last promised file is gone.
        let _ = std::fs::remove_dir(&folder);
    });
    let _: () = msg_send![
        receiver,
        receivePromisedFilesAtDestination: destination,
        options: options,
        operationQueue: queue,
        reader: &*reader
    ];
    true
}

pub unsafe fn add_methods(class: &mut ClassBuilder) {
    class.add_method(
        sel!(draggingEntered:),
        dragging_entered as extern "C" fn(_, _, _) -> _,
    );
    class.add_method(
        sel!(draggingUpdated:),
        dragging_updated as extern "C" fn(_, _, _) -> _,
    );
    class.add_method(
        sel!(prepareForDragOperation:),
        prepare as extern "C" fn(_, _, _) -> _,
    );
    class.add_method(
        sel!(performDragOperation:),
        perform as extern "C" fn(_, _, _) -> _,
    );
    // NSImageView would otherwise swap the pet's picture for the dropped one.
    for selector in [
        sel!(draggingExited:),
        sel!(draggingEnded:),
        sel!(concludeDragOperation:),
    ] {
        class.add_method(selector, drag_left as extern "C" fn(_, _, _));
    }
}
