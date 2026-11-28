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

pub enum Command {
    Play(Track),
    /// Silence now: a new song was picked and is still loading.
    Stop,
    Toggle,
    /// Jump to this many seconds into the track.
    Seek(u64),
    /// Loudness from 0 (silent) to 1 (as recorded).
    Volume(f32),
}

/// A song's file as it arrives: bytes so far, the full length once known.
#[derive(Default)]
pub struct Download {
    state: Mutex<Arrived>,
    more: Condvar,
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
        Ok(self.position)
    }
}

#[derive(Clone, Copy, Default)]
pub struct PlayerState {
    pub active: bool,
    pub paused: bool,
    /// Seconds into the current track.
    pub elapsed: u64,
}

pub struct Player {
    tx: Sender<Command>,
    state: Arc<Mutex<PlayerState>>,
}

impl Player {
    pub fn spawn() -> Self {
        let (tx, rx): (Sender<Command>, Receiver<Command>) = channel();
        let state = Arc::new(Mutex::new(PlayerState::default()));
        let shared = state.clone();

        thread::spawn(move || {
            let stream = rodio::OutputStreamBuilder::open_default_stream();
            let Ok(stream) = stream else {
                eprintln!("audio output unavailable");
                return;
            };
            let mut sink = rodio::Sink::connect_new(stream.mixer());
            let mut volume = 1.0;

            loop {
                // Wake up a few times a second so the elapsed time stays current.
                let command = match rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(command) => command,
                    Err(RecvTimeoutError::Timeout) => {
                        let mut state = shared.lock().unwrap();
                        if state.active {
                            state.elapsed = sink.get_pos().as_secs();
                            if sink.empty() {
                                state.active = false;
                                state.paused = false;
                            }
                        }
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                match command {
                    Command::Play(track) => {
                        sink.stop();
                        sink = rodio::Sink::connect_new(stream.mixer());
                        sink.set_volume(volume);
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
                                state.elapsed = 0;
                            }
                            Err(error) => eprintln!("decode failed: {error}"),
                        }
                    }
                    Command::Stop => {
                        sink.stop();
                        let mut state = shared.lock().unwrap();
                        state.active = false;
                        state.paused = false;
                        state.elapsed = 0;
                    }
                    Command::Toggle => {
                        let mut state = shared.lock().unwrap();
                        if sink.is_paused() {
                            sink.play();
                            state.paused = false;
                        } else {
                            sink.pause();
                            state.paused = true;
                        }
                    }
                    Command::Volume(level) => {
                        volume = level;
                        sink.set_volume(level);
                    }
                    Command::Seek(seconds) => {
                        if sink.try_seek(Duration::from_secs(seconds)).is_ok() {
                            shared.lock().unwrap().elapsed = seconds;
                        }
                    }
                }
            }
        });

        Self { tx, state }
    }

    pub fn play(&self, download: Arc<Download>) {
        let _ = self.tx.send(Command::Play(Track::new(download)));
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

    pub fn state(&self) -> PlayerState {
        *self.state.lock().unwrap()
    }
}
