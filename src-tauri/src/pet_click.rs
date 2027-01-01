//! AppKit delivers click events independently of the animation timer. Keeping
//! clicks here avoids losing a quick press/release between two animation frames.
use objc2::{
    msg_send,
    runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel},
    sel,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex, OnceLock,
};

static CLICKED: AtomicBool = AtomicBool::new(false);
static PRESS: Mutex<Option<(super::CGPoint, bool)>> = Mutex::new(None);

pub fn take_click() -> bool {
    CLICKED.swap(false, Ordering::AcqRel)
}

unsafe fn cursor() -> Option<super::CGPoint> {
    let events = AnyClass::get("NSEvent")?;
    Some(msg_send![events, mouseLocation])
}

extern "C" fn mouse_down(_: &AnyObject, _: Sel, _: *mut AnyObject) {
    if let (Ok(mut press), Some(point)) = (PRESS.lock(), unsafe { cursor() }) {
        *press = Some((point, false));
    }
}

extern "C" fn mouse_dragged(_: &AnyObject, _: Sel, _: *mut AnyObject) {
    if let (Ok(mut press), Some(point)) = (PRESS.lock(), unsafe { cursor() }) {
        if let Some((origin, moved)) = press.as_mut() {
            *moved |= (point.x - origin.x).abs() >= 5.0 || (point.y - origin.y).abs() >= 5.0;
        }
    }
}

extern "C" fn mouse_up(_: &AnyObject, _: Sel, _: *mut AnyObject) {
    if let (Ok(mut press), Some(point)) = (PRESS.lock(), unsafe { cursor() }) {
        if let Some((origin, moved)) = press.take() {
            if !moved && (point.x - origin.x).abs() < 5.0 && (point.y - origin.y).abs() < 5.0 {
                CLICKED.store(true, Ordering::Release);
            }
        }
    }
}

extern "C" fn accepts_first_mouse(_: &AnyObject, _: Sel, _: *mut AnyObject) -> Bool {
    Bool::YES
}
extern "C" fn accessibility_press(_: &AnyObject, _: Sel) -> Bool {
    CLICKED.store(true, Ordering::Release);
    Bool::YES
}

pub fn image_view_class() -> &'static AnyClass {
    static CLASS: OnceLock<&'static AnyClass> = OnceLock::new();
    CLASS.get_or_init(|| {
        let mut class = ClassBuilder::new(
            "BaalertPetImageView",
            AnyClass::get("NSImageView").expect("AppKit image view"),
        )
        .expect("Unique pet image view class");
        unsafe {
            class.add_method(sel!(mouseDown:), mouse_down as extern "C" fn(_, _, _));
            class.add_method(sel!(mouseDragged:), mouse_dragged as extern "C" fn(_, _, _));
            class.add_method(sel!(mouseUp:), mouse_up as extern "C" fn(_, _, _));
            class.add_method(
                sel!(acceptsFirstMouse:),
                accepts_first_mouse as extern "C" fn(_, _, _) -> _,
            );
            class.add_method(
                sel!(accessibilityPerformPress),
                accessibility_press as extern "C" fn(_, _) -> _,
            );
            super::pet_drop::add_methods(&mut class);
        }
        class.register()
    })
}
