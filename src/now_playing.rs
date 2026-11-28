//! iPhone: what plays, on the lock screen, in Control Center and the Dynamic
//! Island (MPNowPlayingInfoCenter), and their buttons (MPRemoteCommandCenter)
//! back into klang.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{class, msg_send};

#[link(name = "MediaPlayer", kind = "framework")]
unsafe extern "C" {
    static MPMediaItemPropertyTitle: &'static AnyObject;
    static MPMediaItemPropertyArtist: &'static AnyObject;
    static MPMediaItemPropertyAlbumTitle: &'static AnyObject;
    static MPMediaItemPropertyPlaybackDuration: &'static AnyObject;
    static MPMediaItemPropertyArtwork: &'static AnyObject;
    static MPNowPlayingInfoPropertyElapsedPlaybackTime: &'static AnyObject;
    static MPNowPlayingInfoPropertyPlaybackRate: &'static AnyObject;
}

/// A button pressed outside the app.
pub enum Remote {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Seek(f64),
}

static EVENTS: OnceLock<Mutex<Receiver<Remote>>> = OnceLock::new();

/// What was shown last, to only tell iOS about changes.
#[derive(Clone, PartialEq, Default)]
pub struct Shown {
    pub id: String,
    pub playing: bool,
    pub elapsed: u64,
}

/// Hook up the lock screen buttons; `wake` asks klang to draw (and so read them).
pub fn install(wake: impl Fn() + Send + Sync + 'static) {
    let (tx, rx) = channel();
    if EVENTS.set(Mutex::new(rx)).is_err() {
        return;
    }
    let wake = std::sync::Arc::new(wake);
    unsafe {
        let center: *mut AnyObject = msg_send![class!(MPRemoteCommandCenter), sharedCommandCenter];
        if center.is_null() {
            return;
        }
        let add = |command: *mut AnyObject, make: fn(*mut AnyObject) -> Option<Remote>| {
            let tx: Sender<Remote> = tx.clone();
            let wake = wake.clone();
            let handler = RcBlock::new(move |event: *mut AnyObject| -> isize {
                if let Some(remote) = make(event) {
                    let _ = tx.send(remote);
                    wake();
                }
                0 // MPRemoteCommandHandlerStatusSuccess
            });
            let _: () = msg_send![command, setEnabled: Bool::YES];
            let _: *mut AnyObject = msg_send![command, addTargetWithHandler: &*handler];
        };
        add(msg_send![center, playCommand], |_| Some(Remote::Play));
        add(msg_send![center, pauseCommand], |_| Some(Remote::Pause));
        add(msg_send![center, togglePlayPauseCommand], |_| Some(Remote::Toggle));
        add(msg_send![center, nextTrackCommand], |_| Some(Remote::Next));
        add(msg_send![center, previousTrackCommand], |_| Some(Remote::Previous));
        add(msg_send![center, changePlaybackPositionCommand], |event| {
            let seconds: f64 = msg_send![event, positionTime];
            Some(Remote::Seek(seconds))
        });
    }
}

/// Buttons pressed since the last call.
pub fn pending() -> Vec<Remote> {
    EVENTS.get().map(|rx| rx.lock().unwrap().try_iter().collect()).unwrap_or_default()
}

fn ns_string(text: &str) -> Retained<AnyObject> {
    let c = std::ffi::CString::new(text.replace('\0', "")).unwrap_or_default();
    unsafe { msg_send![class!(NSString), stringWithUTF8String: c.as_ptr()] }
}

fn number(value: f64) -> Retained<AnyObject> {
    unsafe { msg_send![class!(NSNumber), numberWithDouble: value] }
}

/// Show a song (or nothing, with `None`). `cover` is the picture's file bytes.
pub fn show(song: Option<(&str, &str, &str, u64)>, elapsed: u64, playing: bool, cover: Option<&[u8]>) {
    unsafe {
        let center: *mut AnyObject = msg_send![class!(MPNowPlayingInfoCenter), defaultCenter];
        if center.is_null() {
            return;
        }
        let Some((title, artist, album, duration)) = song else {
            let none: *mut AnyObject = std::ptr::null_mut();
            let _: () = msg_send![center, setNowPlayingInfo: none];
            return;
        };
        let info: Retained<AnyObject> = msg_send![class!(NSMutableDictionary), dictionary];
        let set = |key: &AnyObject, value: &AnyObject| {
            let _: () = msg_send![&*info, setObject: value, forKey: key];
        };
        set(MPMediaItemPropertyTitle, &ns_string(title));
        set(MPMediaItemPropertyArtist, &ns_string(artist));
        set(MPMediaItemPropertyAlbumTitle, &ns_string(album));
        set(MPMediaItemPropertyPlaybackDuration, &number(duration as f64));
        set(MPNowPlayingInfoPropertyElapsedPlaybackTime, &number(elapsed as f64));
        set(MPNowPlayingInfoPropertyPlaybackRate, &number(if playing { 1.0 } else { 0.0 }));
        if let Some(bytes) = cover {
            let data: Retained<AnyObject> = msg_send![class!(NSData), dataWithBytes: bytes.as_ptr() as *const std::ffi::c_void, length: bytes.len()];
            let image: Option<Retained<AnyObject>> = msg_send![class!(UIImage), imageWithData: &*data];
            if let Some(image) = image {
                let size: CGSize = msg_send![&*image, size];
                let keep = image.clone();
                let handler = RcBlock::new(move |_size: CGSize| -> *mut AnyObject { Retained::as_ptr(&keep) as *mut AnyObject });
                let allocated: objc2::rc::Allocated<AnyObject> = msg_send![class!(MPMediaItemArtwork), alloc];
                let artwork: Option<Retained<AnyObject>> = msg_send![allocated, initWithBoundsSize: size, requestHandler: &*handler];
                if let Some(artwork) = artwork {
                    set(MPMediaItemPropertyArtwork, &artwork);
                }
            }
        }
        let _: () = msg_send![center, setNowPlayingInfo: &*info];
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGSize {
    width: f64,
    height: f64,
}
unsafe impl objc2::encode::Encode for CGSize {
    const ENCODING: objc2::encode::Encoding =
        objc2::encode::Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
}
unsafe impl objc2::encode::RefEncode for CGSize {
    const ENCODING_REF: objc2::encode::Encoding = objc2::encode::Encoding::Pointer(&<Self as objc2::encode::Encode>::ENCODING);
}
