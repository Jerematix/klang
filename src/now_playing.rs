//! iPhone: what plays, on the lock screen, in Control Center and the Dynamic
//! Island (MPNowPlayingInfoCenter), and their buttons (MPRemoteCommandCenter)
//! back into klang.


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

#[link(name = "AVFAudio", kind = "framework")]
unsafe extern "C" {
    static AVAudioSessionInterruptionNotification: &'static AnyObject;
    static AVAudioSessionMediaServicesWereResetNotification: &'static AnyObject;
    static AVAudioSessionInterruptionTypeKey: &'static AnyObject;
    static AVAudioSessionInterruptionOptionKey: &'static AnyObject;
}

/// What happened to the audio session.
pub enum Session {
    /// A call, Siri, an alarm took the audio: the output stopped.
    Began,
    /// It is back; `resume` when iOS says playing on is expected.
    Ended { resume: bool },
    /// iOS restarted its media services: every output is gone.
    Reset,
}

/// Hear about interruptions of the audio session, on whatever thread iOS
/// posts them, also in the background. Once.
pub fn observe_session(on: impl Fn(Session) + Send + Sync + 'static) {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if DONE.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let on = std::sync::Arc::new(on);
    unsafe {
        let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
        if center.is_null() {
            return;
        }
        let none: *mut AnyObject = std::ptr::null_mut();
        let interrupted = {
            let on = on.clone();
            RcBlock::new(move |note: *mut AnyObject| {
                if note.is_null() {
                    return;
                }
                let info: *mut AnyObject = msg_send![note, userInfo];
                if info.is_null() {
                    return;
                }
                let value = |key: &AnyObject| -> usize {
                    let number: *mut AnyObject = msg_send![info, objectForKey: key];
                    if number.is_null() { 0 } else { msg_send![number, unsignedIntegerValue] }
                };
                // AVAudioSessionInterruptionTypeBegan = 1, Ended = 0;
                // AVAudioSessionInterruptionOptionShouldResume = 1.
                match value(AVAudioSessionInterruptionTypeKey) {
                    1 => on(Session::Began),
                    _ => on(Session::Ended { resume: value(AVAudioSessionInterruptionOptionKey) & 1 == 1 }),
                }
            })
        };
        let reset = RcBlock::new(move |_note: *mut AnyObject| on(Session::Reset));
        let _: *mut AnyObject = msg_send![center, addObserverForName: AVAudioSessionInterruptionNotification, object: none, queue: none, usingBlock: &*interrupted];
        let _: *mut AnyObject = msg_send![center, addObserverForName: AVAudioSessionMediaServicesWereResetNotification, object: none, queue: none, usingBlock: &*reset];
    }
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

/// Hook up the lock screen buttons to `on`, which runs on whatever thread
/// MediaPlayer calls from, also while the app is in the background. Once.
pub fn install(on: impl Fn(Remote) + Send + Sync + 'static) {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if DONE.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let on = std::sync::Arc::new(on);
    unsafe {
        let center: *mut AnyObject = msg_send![class!(MPRemoteCommandCenter), sharedCommandCenter];
        if center.is_null() {
            return;
        }
        let add = |command: *mut AnyObject, make: fn(*mut AnyObject) -> Option<Remote>| {
            let on = on.clone();
            let handler = RcBlock::new(move |event: *mut AnyObject| -> isize {
                if let Some(remote) = make(event) {
                    on(remote);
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
