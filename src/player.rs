//! Playback in a dedicated thread: rodio's sink is not Send, so the audio
//! stream lives here and the UI only sends it a reader.
//!
//! Songs play from a `Download` that fills while they play: the decoder reads
//! what has arrived and waits at the edge for the rest.

use std::io::{Read, Seek, SeekFrom};
use std::sync::Condvar;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[allow(dead_code)] // Next, Previous, SetPaused come from the iPhone's lock screen.
pub enum Command {
    /// Play this song now (its download may still be filling).
    Play(Track, Item),
    /// Silence now: a new song was picked and is still loading.
    Stop,
    Toggle,
    /// Paused (true) or playing (false), from the lock screen's own buttons.
    SetPaused(bool),
    /// Jump to this many seconds into the track.
    Seek(u64),
    /// Loudness from 0 (silent) to 1 (as recorded).
    Volume(f32),
    /// The songs after the current one, in order: the player moves on by
    /// itself, also while the app sleeps in the background.
    Upcoming(Vec<Item>),
    Next,
    Previous,
    /// The audio output went away (a call, Siri, iOS resetting its media
    /// services): open a new one and go on where the song was.
    Reopen,
    /// Where songs come from and who hears about changes (set after login).
    Setup(Source, Notify),
}

/// A song as the player knows it: enough to show it on the lock screen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: u64,
    /// The cover's id on the server, and where it is (or will be) kept on disk.
    pub cover_id: String,
    pub cover: std::path::PathBuf,
}

/// Starts fetching a song by id and hands back its download.
pub type Source = Arc<dyn Fn(&str) -> Arc<Download> + Send + Sync>;
/// Told what plays (or nothing), how far in, and whether it is playing.
pub type Notify = Arc<dyn Fn(Option<&Item>, u64, bool) + Send + Sync>;

/// Seconds of a song that have to be in before it starts.
const HEAD_START: u64 = 8;

/// Whether enough of `download` arrived to start a song of `duration` seconds.
pub fn ready(download: &Download, duration: u64) -> bool {
    let (have, total, done, _) = download.progress();
    let enough = match total {
        Some(total) if duration > 0 => total * HEAD_START.min(duration) / duration,
        _ => 512 * 1024,
    };
    done || have >= enough
}

/// A song's file as it arrives: bytes so far, the full length once known.
#[derive(Default)]
pub struct Download {
    state: Mutex<Arrived>,
    more: Condvar,
    /// How far the decoder has read: the player pauses before it would have
    /// to wait for the network (on the system's audio thread, which must not).
    reading: std::sync::atomic::AtomicU64,
}

#[derive(Default)]
struct Arrived {
    bytes: Vec<u8>,
    total: Option<u64>,
    done: bool,
    error: Option<String>,
}

impl Download {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn set_total(&self, total: u64) {
        let mut state = self.state.lock().unwrap();
        state.total = Some(total);
        state.bytes.reserve(total as usize);
    }

    pub fn push(&self, chunk: &[u8]) {
        self.state.lock().unwrap().bytes.extend_from_slice(chunk);
        self.more.notify_all();
    }

    /// The download ended; `error` if it broke off.
    pub fn finish(&self, error: Option<String>) {
        let mut state = self.state.lock().unwrap();
        state.done = true;
        state.error = error;
        self.more.notify_all();
    }

    /// Bytes arrived beyond what the decoder has read, and whether all are in.
    fn buffered(&self) -> (u64, bool) {
        let state = self.state.lock().unwrap();
        let reading = self.reading.load(std::sync::atomic::Ordering::Relaxed);
        ((state.bytes.len() as u64).saturating_sub(reading), state.done)
    }

    /// (bytes so far, full length if known, finished, error).
    pub fn progress(&self) -> (u64, Option<u64>, bool, Option<String>) {
        let state = self.state.lock().unwrap();
        (state.bytes.len() as u64, state.total, state.done, state.error.clone())
    }
}

/// Reads a `Download` from the start, waiting where it has not arrived yet.
pub struct Track {
    download: Arc<Download>,
    position: u64,
}

impl Track {
    pub fn new(download: Arc<Download>) -> Self {
        Self { download, position: 0 }
    }
}

impl Read for Track {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let mut state = self.download.state.lock().unwrap();
        while (state.bytes.len() as u64) <= self.position && !state.done {
            state = self.download.more.wait(state).unwrap();
        }
        let start = self.position as usize;
        if start >= state.bytes.len() {
            return Ok(0);
        }
        let count = buffer.len().min(state.bytes.len() - start);
        buffer[..count].copy_from_slice(&state.bytes[start..start + count]);
        self.position += count as u64;
        self.download.reading.store(self.position, std::sync::atomic::Ordering::Relaxed);
        Ok(count)
    }
}

impl Seek for Track {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let target = match to {
            SeekFrom::Start(offset) => offset as i64,
            SeekFrom::Current(offset) => self.position as i64 + offset,
            SeekFrom::End(offset) => {
                // Without a Content-Length the end is known only once it arrived.
                let mut state = self.download.state.lock().unwrap();
                while state.total.is_none() && !state.done {
                    state = self.download.more.wait(state).unwrap();
                }
                state.total.unwrap_or(state.bytes.len() as u64) as i64 + offset
            }
        };
        if target < 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "seek before start"));
        }
        self.position = target as u64;
        self.download.reading.store(self.position, std::sync::atomic::Ordering::Relaxed);
        Ok(self.position)
    }
}

#[derive(Clone, Copy, Default)]
pub struct PlayerState {
    pub active: bool,
    pub paused: bool,
    /// The next song is on its way (the player moved on by itself).
    pub loading: bool,
    /// Seconds into the current track.
    pub elapsed: u64,
    /// The same in milliseconds, for timed lyrics.
    pub position_ms: u64,
}

pub struct Player {
    tx: Sender<Command>,
    state: Arc<Mutex<PlayerState>>,
    current: Arc<Mutex<Option<String>>>,
}

/// A second way to steer the player, e.g. from the lock screen.
#[allow(dead_code)]
#[derive(Clone)]
pub struct Handle(Sender<Command>);

impl Handle {
    #[allow(dead_code)]
    pub fn send(&self, command: Command) {
        let _ = self.0.send(command);
    }
}

impl Player {
    pub fn spawn() -> Self {
        let (tx, rx): (Sender<Command>, Receiver<Command>) = channel();
        let state = Arc::new(Mutex::new(PlayerState::default()));
        let current = Arc::new(Mutex::new(None));
        let (shared, shared_current) = (state.clone(), current.clone());
        thread::spawn(move || run(rx, shared, shared_current));
        Self { tx, state, current }
    }

    pub fn play(&self, download: Arc<Download>, item: Item) {
        let _ = self.tx.send(Command::Play(Track::new(download), item));
    }

    pub fn stop(&self) {
        let _ = self.tx.send(Command::Stop);
    }

    pub fn toggle(&self) {
        let _ = self.tx.send(Command::Toggle);
    }

    pub fn set_volume(&self, level: f32) {
        let _ = self.tx.send(Command::Volume(level.clamp(0.0, 1.0)));
    }

    pub fn seek(&self, seconds: u64) {
        let _ = self.tx.send(Command::Seek(seconds));
    }

    pub fn upcoming(&self, items: Vec<Item>) {
        let _ = self.tx.send(Command::Upcoming(items));
    }

    pub fn setup(&self, source: Source, notify: Notify) {
        let _ = self.tx.send(Command::Setup(source, notify));
    }

    #[allow(dead_code)]
    pub fn handle(&self) -> Handle {
        Handle(self.tx.clone())
    }

    pub fn state(&self) -> PlayerState {
        *self.state.lock().unwrap()
    }

    /// The id of the song the player is on (it may have moved on by itself).
    pub fn current(&self) -> Option<String> {
        self.current.lock().unwrap().clone()
    }
}

fn run(rx: Receiver<Command>, shared: Arc<Mutex<PlayerState>>, shared_current: Arc<Mutex<Option<String>>>) {
    let stream = rodio::OutputStreamBuilder::open_default_stream();
    let Ok(mut stream) = stream else {
        eprintln!("audio output unavailable");
        return;
    };
    // The download of the song in the sink: to reopen the output at the same
    // place, and to pause before the decoder would wait for the network.
    let mut playing: Option<Arc<Download>> = None;
    // Paused by us because too little had arrived (not by the listener).
    let mut starved = false;
    let mut sink = rodio::Sink::connect_new(stream.mixer());
    let mut volume = 1.0;
    let mut source: Option<Source> = None;
    let mut notify: Option<Notify> = None;
    let mut current: Option<Item> = None;
    let mut upcoming: std::collections::VecDeque<Item> = Default::default();
    let mut history: Vec<Item> = Vec::new();
    // The song the player moved on to, while it loads.
    let mut pending: Option<(Item, Arc<Download>)> = None;
    // The next song, fetched ahead half a minute before the end.
    let mut ahead: Option<(String, Arc<Download>)> = None;
    // The lock screen hears where we are every few seconds, so it never drifts.
    let mut told = std::time::Instant::now();

    loop {
        // Ten times a second, so timed lyrics move with the music.
        let wait = 100;
        let command = match rx.recv_timeout(Duration::from_millis(wait)) {
            Ok(command) => Some(command),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        match command {
            None => {}
            Some(Command::Play(track, item)) => {
                pending = None;
                // What played before is where "previous" on the lock screen goes.
                if let Some(old) = current.take().filter(|old| old.id != item.id) {
                    history.push(old);
                    if history.len() > 200 {
                        history.remove(0);
                    }
                }
                playing = Some(track.download.clone());
                starved = false;
                start(&mut sink, &stream, volume, track, &shared);
                *shared_current.lock().unwrap() = Some(item.id.clone());
                tell(&notify, Some(&item), 0, true);
                current = Some(item);
            }
            Some(Command::Stop) => {
                sink.stop();
                pending = None;
                // The app picked another song and starts it itself.
                *shared_current.lock().unwrap() = None;
                let mut state = shared.lock().unwrap();
                state.active = false;
                state.paused = false;
                state.loading = false;
                state.elapsed = 0;
            }
            Some(Command::Toggle) => {
                // Waiting for data counts as playing: a tap then pauses.
                let paused = !(sink.is_paused() && !starved);
                starved = false;
                set_paused(&sink, paused, &shared);
                tell(&notify, current.as_ref(), sink.get_pos().as_secs(), !paused);
            }
            Some(Command::SetPaused(paused)) => {
                starved = false;
                set_paused(&sink, paused, &shared);
                tell(&notify, current.as_ref(), sink.get_pos().as_secs(), !paused);
            }
            Some(Command::Volume(level)) => {
                volume = level;
                sink.set_volume(audible(level));
            }
            Some(Command::Seek(seconds)) => {
                if sink.try_seek(Duration::from_secs(seconds)).is_ok() {
                    shared.lock().unwrap().elapsed = seconds;
                    tell(&notify, current.as_ref(), seconds, !sink.is_paused());
                }
            }
            Some(Command::Upcoming(items)) => upcoming = items.into(),
            Some(Command::Reopen) => {
                if let Ok(fresh) = rodio::OutputStreamBuilder::open_default_stream() {
                    let (position, paused) = (sink.get_pos(), sink.is_paused() && !starved);
                    stream = fresh;
                    match playing.clone() {
                        Some(download) if shared.lock().unwrap().active => {
                            if start(&mut sink, &stream, volume, Track::new(download), &shared) {
                                let _ = sink.try_seek(position);
                                shared.lock().unwrap().elapsed = position.as_secs();
                                set_paused(&sink, paused, &shared);
                            }
                        }
                        _ => {
                            sink.stop();
                            sink = rodio::Sink::connect_new(stream.mixer());
                            sink.set_volume(audible(volume));
                        }
                    }
                    starved = false;
                    tell(&notify, current.as_ref(), position.as_secs(), !paused);
                } else {
                    eprintln!("audio output still unavailable");
                }
            }
            Some(Command::Setup(new_source, new_notify)) => {
                source = Some(new_source);
                notify = Some(new_notify);
            }
            Some(Command::Next) => {
                if !upcoming.is_empty() {
                    if let Some(item) = current.take() {
                        history.push(item);
                    }
                    advance(&mut sink, &mut current, &mut pending, &mut ahead, &mut upcoming, None, &source, &notify, &shared, &shared_current);
                }
            }
            Some(Command::Previous) => {
                if sink.get_pos().as_secs() > 3 || history.is_empty() {
                    let _ = sink.try_seek(Duration::ZERO);
                    shared.lock().unwrap().elapsed = 0;
                    tell(&notify, current.as_ref(), 0, !sink.is_paused());
                } else if let Some(previous) = history.pop() {
                    if let Some(item) = current.take() {
                        upcoming.push_front(item);
                    }
                    advance(&mut sink, &mut current, &mut pending, &mut ahead, &mut upcoming, Some(previous), &source, &notify, &shared, &shared_current);
                }
            }
        }
        // The song that is loading starts once enough is in.
        if let Some((item, download)) = &pending {
            if download.progress().3.is_some() {
                // It broke off: on to the one after.
                pending = None;
                advance(&mut sink, &mut current, &mut pending, &mut ahead, &mut upcoming, None, &source, &notify, &shared, &shared_current);
            } else if ready(download, item.duration) {
                let (item, download) = pending.take().unwrap();
                playing = Some(download.clone());
                starved = false;
                if !start(&mut sink, &stream, volume, Track::new(download), &shared) {
                    // Not playable: on to the next instead of silence.
                    advance(&mut sink, &mut current, &mut pending, &mut ahead, &mut upcoming, None, &source, &notify, &shared, &shared_current);
                    continue;
                }
                shared.lock().unwrap().loading = false;
                tell(&notify, Some(&item), 0, true);
            }
            continue;
        }
        // Pause before the decoder runs dry, resume once a few seconds are in.
        if let Some(download) = &playing {
            let (ahead_bytes, done) = download.buffered();
            let active = shared.lock().unwrap().active;
            if active && !done && !starved && !sink.is_paused() && ahead_bytes < LOW_WATER {
                sink.pause();
                starved = true;
                shared.lock().unwrap().loading = true;
            } else if starved && (done || ahead_bytes >= HIGH_WATER) {
                sink.play();
                starved = false;
                shared.lock().unwrap().loading = false;
            }
        }
        let mut state = shared.lock().unwrap();
        if state.active {
            let position = sink.get_pos();
            state.elapsed = position.as_secs();
            state.position_ms = position.as_millis() as u64;
            if told.elapsed() >= Duration::from_secs(5) {
                told = std::time::Instant::now();
                let (elapsed, playing) = (state.elapsed, !state.paused);
                drop(state);
                tell(&notify, current.as_ref(), elapsed, playing);
                state = shared.lock().unwrap();
            }
            if sink.empty() {
                // It ran out: the next one, without waiting for the app.
                state.active = false;
                state.paused = false;
                drop(state);
                if let Some(item) = current.take() {
                    history.push(item);
                }
                advance(&mut sink, &mut current, &mut pending, &mut ahead, &mut upcoming, None, &source, &notify, &shared, &shared_current);
                continue;
            }
            // Half a minute before the end, fetch the next one.
            let left = current.as_ref().map(|item| item.duration.saturating_sub(state.elapsed)).unwrap_or(u64::MAX);
            drop(state);
            if left <= 30 {
                if let (Some(next), Some(source)) = (upcoming.front(), &source) {
                    if ahead.as_ref().map(|(id, _)| id) != Some(&next.id) {
                        ahead = Some((next.id.clone(), source(&next.id)));
                    }
                }
            }
        }
    }
}

/// Silent test runs: `--muted` on the command line (also as an iOS launch
/// argument) or `KLANG_MUTED=1` play everything at volume 0.
pub fn muted() -> bool {
    static MUTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *MUTED.get_or_init(|| {
        std::env::args().any(|arg| arg == "--muted")
            || std::env::var("KLANG_MUTED").is_ok_and(|value| !value.is_empty() && value != "0")
    })
}

fn audible(volume: f32) -> f32 {
    if muted() { 0.0 } else { volume }
}

fn tell(notify: &Option<Notify>, item: Option<&Item>, elapsed: u64, playing: bool) {
    if let Some(notify) = notify {
        notify(item, elapsed, playing);
    }
}

/// Move on to the next song (`next`, else the first upcoming): by itself at
/// the end of one, or asked to. It loads; the main loop starts it.
#[allow(clippy::too_many_arguments)]
fn advance(
    sink: &mut rodio::Sink,
    current: &mut Option<Item>,
    pending: &mut Option<(Item, Arc<Download>)>,
    ahead: &mut Option<(String, Arc<Download>)>,
    upcoming: &mut std::collections::VecDeque<Item>,
    next: Option<Item>,
    source: &Option<Source>,
    notify: &Option<Notify>,
    shared: &Arc<Mutex<PlayerState>>,
    shared_current: &Arc<Mutex<Option<String>>>,
) {
    sink.stop();
    let Some(next) = next.or_else(|| upcoming.pop_front()) else {
        *current = None;
        *shared_current.lock().unwrap() = None;
        let mut state = shared.lock().unwrap();
        state.active = false;
        state.loading = false;
        drop(state);
        tell(notify, None, 0, false);
        return;
    };
    let download = match ahead.take() {
        Some((id, download)) if id == next.id => download,
        _ => match source {
            Some(source) => source(&next.id),
            None => return,
        },
    };
    *shared_current.lock().unwrap() = Some(next.id.clone());
    {
        let mut state = shared.lock().unwrap();
        state.active = false;
        state.loading = true;
        state.elapsed = 0;
    }
    tell(notify, Some(&next), 0, false);
    *current = Some(next.clone());
    *pending = Some((next, download));
}

/// Below this many bytes ahead of the decoder the song pauses to wait
/// (about 2 s at 320 kbit/s); it goes on once HIGH_WATER are in.
const LOW_WATER: u64 = 80 * 1024;
const HIGH_WATER: u64 = 320 * 1024;

/// Whether the song could be decoded and plays now.
fn start(sink: &mut rodio::Sink, stream: &rodio::OutputStream, volume: f32, track: Track, shared: &Arc<Mutex<PlayerState>>) -> bool {
    sink.stop();
    *sink = rodio::Sink::connect_new(stream.mixer());
    sink.set_volume(audible(volume));
    // The length lets the decoder seek without reading to the end.
    let total = track.download.progress().1;
    let mut decoder = rodio::Decoder::builder().with_data(track).with_seekable(true);
    if let Some(total) = total {
        decoder = decoder.with_byte_len(total);
    }
    match decoder.build() {
        Ok(decoder) => {
            sink.append(decoder);
            sink.play();
            let mut state = shared.lock().unwrap();
            state.active = true;
            state.paused = false;
            state.loading = false;
            state.elapsed = 0;
            true
        }
        Err(error) => {
            eprintln!("decode failed: {error}");
            false
        }
    }
}

fn set_paused(sink: &rodio::Sink, paused: bool, shared: &Arc<Mutex<PlayerState>>) {
    if paused {
        sink.pause();
    } else {
        sink.play();
    }
    shared.lock().unwrap().paused = paused;
}
