//! iPhone: a real UITextField over egui's text fields while one is edited, so
//! typing gets everything iOS offers: the edit menu (Einsetzen, Auswählen),
//! the magnifier, password AutoFill, dictation and autocorrect. egui draws the
//! field's frame underneath and keeps the text while nobody is typing.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::OnceLock;

use objc2::encode::{Encode, Encoding};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject};
use objc2::{class, define_class, msg_send, sel, ClassType};

/// What kind of text a field takes: decides keyboard, AutoFill and autocorrect.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Url,
    Username,
    Password,
    /// Header names and values, tokens: typed exactly, no corrections.
    Plain,
    Search,
}

/// What happened in a field this frame.
#[derive(Default)]
pub struct Outcome {
    pub changed: bool,
    /// Return was tapped: the keyboard is gone and the form may go.
    pub submitted: bool,
}

/// The app's UIView (winit's), which the text field goes into.
static VIEW: AtomicPtr<AnyObject> = AtomicPtr::new(std::ptr::null_mut());
/// To draw again when UIKit changes the text: egui hears nothing of it.
static CONTEXT: OnceLock<egui::Context> = OnceLock::new();
static RETURNED: AtomicBool = AtomicBool::new(false);

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct CGSize {
    width: f64,
    height: f64,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}
unsafe impl Encode for CGPoint {
    const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
}
unsafe impl Encode for CGSize {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
}
unsafe impl Encode for CGRect {
    const ENCODING: Encoding = Encoding::Struct("CGRect", &[CGPoint::ENCODING, CGSize::ENCODING]);
}

define_class!(
    /// Receives the text field's events.
    #[unsafe(super(NSObject))]
    #[name = "KlangTextTarget"]
    struct Target;

    impl Target {
        #[unsafe(method(changed:))]
        fn changed(&self, _sender: *mut AnyObject) {
            repaint();
        }

        #[unsafe(method(returned:))]
        fn returned(&self, _sender: *mut AnyObject) {
            RETURNED.store(true, Ordering::Relaxed);
            repaint();
        }
    }
);

fn repaint() {
    if let Some(ctx) = CONTEXT.get() {
        ctx.request_repaint();
    }
}

struct Field {
    view: Retained<AnyObject>,
    _target: Retained<AnyObject>,
    /// The egui field being edited, if one is.
    active: Option<egui::Id>,
    /// Whether the active field was drawn this frame: when not, it is gone.
    seen: bool,
    /// The text last read from UIKit, to tell a change.
    text: String,
}

thread_local! {
    static FIELD: RefCell<Option<Field>> = const { RefCell::new(None) };
}

/// Remembers winit's view; called every frame before anything is drawn. A
/// touch egui sees (anywhere outside the native field, which takes its own
/// touches: a scroll, a button, another field) ends the editing.
pub fn begin_frame(ctx: &egui::Context, view: *mut AnyObject) {
    let _ = CONTEXT.set(ctx.clone());
    VIEW.store(view, Ordering::Relaxed);
    let touched = ctx.input(|i| i.pointer.any_pressed());
    FIELD.with_borrow_mut(|field| {
        if let Some(field) = field {
            if field.active.is_some() && touched {
                stop(field);
            }
            field.seen = false;
        }
    });
}

/// Called after everything is drawn: a field that was not on screen this
/// frame (the login is done, another page) puts the keyboard away right now.
pub fn end_frame() {
    FIELD.with_borrow_mut(|field| {
        if let Some(field) = field {
            if field.active.is_some() && !field.seen {
                stop(field);
            }
        }
    });
}

/// Whether `id` is being typed in natively: egui then draws it empty.
pub fn editing(id: egui::Id) -> bool {
    FIELD.with_borrow(|field| field.as_ref().is_some_and(|f| f.active == Some(id)))
}

/// One egui text field. `tapped` starts editing it; `rect` is where its text
/// goes, in egui points. Copies what is typed into `value`.
pub fn edit(
    ctx: &egui::Context,
    id: egui::Id,
    rect: egui::Rect,
    value: &mut String,
    kind: Kind,
    tapped: bool,
) -> Outcome {
    let mut outcome = Outcome::default();
    FIELD.with_borrow_mut(|slot| {
        if tapped && slot.as_ref().is_none_or(|f| f.active != Some(id)) {
            if slot.is_none() {
                *slot = create();
            }
            if let Some(field) = slot.as_mut() {
                start(field, id, value, kind, scale(ctx) * crate::TEXT_BODY as f64);
            }
        }
        let Some(field) = slot.as_mut() else {
            return;
        };
        if field.active != Some(id) {
            return;
        }
        field.seen = true;
        unsafe {
            let _: () = msg_send![&*field.view, setFrame: to_uikit(ctx, rect)];
        }
        let text = read_text(&field.view);
        if text != field.text {
            *value = text.clone();
            field.text = text;
            outcome.changed = true;
        }
        if RETURNED.swap(false, Ordering::Relaxed) {
            outcome.submitted = true;
            stop(field);
            return;
        }
        // UIKit let go of it (the keyboard's own dismiss key, say).
        let responding: Bool = unsafe { msg_send![&*field.view, isFirstResponder] };
        if !responding.as_bool() && !tapped {
            stop(field);
        }
    });
    outcome
}

fn create() -> Option<Field> {
    let parent = VIEW.load(Ordering::Relaxed);
    if parent.is_null() {
        return None;
    }
    unsafe {
        let zero = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 0.0, height: 0.0 } };
        let allocated: objc2::rc::Allocated<AnyObject> = msg_send![class!(UITextField), alloc];
        let view: Retained<AnyObject> = msg_send![allocated, initWithFrame: zero];
        let target: Retained<AnyObject> = msg_send![Target::class(), new];
        let clear: *mut AnyObject = msg_send![class!(UIColor), clearColor];
        let _: () = msg_send![&*view, setBackgroundColor: clear];
        let text = color(crate::TEXT);
        let _: () = msg_send![&*view, setTextColor: &*text];
        let accent = color(crate::ACCENT);
        let _: () = msg_send![&*view, setTintColor: &*accent];
        let _: () = msg_send![&*view, setHidden: Bool::YES];
        // UIControlEventEditingChanged, UIControlEventEditingDidEndOnExit.
        let _: () = msg_send![&*view, addTarget: &*target, action: sel!(changed:), forControlEvents: 1usize << 17];
        let _: () = msg_send![&*view, addTarget: &*target, action: sel!(returned:), forControlEvents: 1usize << 19];
        let _: () = msg_send![parent, addSubview: &*view];
        Some(Field { view, _target: target, active: None, seen: false, text: String::new() })
    }
}

fn start(field: &mut Field, id: egui::Id, value: &str, kind: Kind, font_size: f64) {
    RETURNED.store(false, Ordering::Relaxed);
    let view = &*field.view;
    // UIKeyboardType: URL 3, default 0, web search 10. UIReturnKey: go 1, search 6.
    let (keyboard, content, correct, returns) = match kind {
        Kind::Url => (3isize, Some("url"), false, 1isize),
        Kind::Username => (0, Some("username"), false, 1),
        Kind::Password => (0, Some("password"), false, 1),
        Kind::Plain => (0, None, false, 1),
        Kind::Search => (10, None, true, 6),
    };
    unsafe {
        let font: *mut AnyObject = msg_send![class!(UIFont), systemFontOfSize: font_size];
        let _: () = msg_send![view, setFont: font];
        let _: () = msg_send![view, setSecureTextEntry: Bool::new(kind == Kind::Password)];
        let _: () = msg_send![view, setKeyboardType: keyboard];
        let _: () = msg_send![view, setReturnKeyType: returns];
        // The ⓧ that empties the field, while typing (UITextFieldViewModeWhileEditing).
        let _: () = msg_send![view, setClearButtonMode: if kind == Kind::Search { 1isize } else { 0isize }];
        // Autocapitalization none; autocorrection and spell checking: 1 = off, 0 = default.
        let _: () = msg_send![view, setAutocapitalizationType: if kind == Kind::Search { 2isize } else { 0isize }];
        let _: () = msg_send![view, setAutocorrectionType: if correct { 0isize } else { 1isize }];
        let _: () = msg_send![view, setSpellCheckingType: if correct { 0isize } else { 1isize }];
        let content = content.map(ns_string);
        let content_ptr: *const AnyObject = content.as_deref().map_or(std::ptr::null(), |c| c as *const AnyObject);
        let _: () = msg_send![view, setTextContentType: content_ptr];
        let text = ns_string(value);
        let _: () = msg_send![view, setText: &*text];
        let _: () = msg_send![view, setHidden: Bool::NO];
        let _: Bool = msg_send![view, becomeFirstResponder];
    }
    field.text = value.to_owned();
    field.active = Some(id);
    field.seen = true;
}

fn stop(field: &mut Field) {
    field.active = None;
    unsafe {
        let _: Bool = msg_send![&*field.view, resignFirstResponder];
        let _: () = msg_send![&*field.view, setHidden: Bool::YES];
        // UIKit hands first responder to winit's view (a UIKeyInput) when the
        // field lets go, which keeps a keyboard up: end all editing there too.
        let parent = VIEW.load(Ordering::Relaxed);
        if !parent.is_null() {
            let _: Bool = msg_send![parent, endEditing: Bool::YES];
        }
    }
    repaint();
}

/// egui points to UIKit points: egui may zoom past the screen's own scale.
fn scale(ctx: &egui::Context) -> f64 {
    (ctx.pixels_per_point() / ctx.native_pixels_per_point().unwrap_or(ctx.pixels_per_point())) as f64
}

fn to_uikit(ctx: &egui::Context, rect: egui::Rect) -> CGRect {
    let scale = scale(ctx);
    CGRect {
        origin: CGPoint { x: rect.min.x as f64 * scale, y: rect.min.y as f64 * scale },
        size: CGSize { width: rect.width() as f64 * scale, height: rect.height() as f64 * scale },
    }
}

fn ns_string(text: &str) -> Retained<AnyObject> {
    let c = std::ffi::CString::new(text.replace('\0', "")).unwrap_or_default();
    unsafe { msg_send![class!(NSString), stringWithUTF8String: c.as_ptr()] }
}

fn read_text(view: &AnyObject) -> String {
    unsafe {
        let text: *mut AnyObject = msg_send![view, text];
        if text.is_null() {
            return String::new();
        }
        let utf8: *const std::ffi::c_char = msg_send![text, UTF8String];
        if utf8.is_null() {
            return String::new();
        }
        std::ffi::CStr::from_ptr(utf8).to_string_lossy().into_owned()
    }
}

fn color(c: egui::Color32) -> Retained<AnyObject> {
    let [r, g, b, a] = c.to_srgba_unmultiplied().map(|v| v as f64 / 255.0);
    unsafe { msg_send![class!(UIColor), colorWithRed: r, green: g, blue: b, alpha: a] }
}
