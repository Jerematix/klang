//! Playback in a dedicated thread: rodio's sink is not Send, so the audio
//! stream lives here and the UI only sends it bytes.

use std::io::Cursor;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

pub enum Command {
    Play(Vec<u8>),
    Toggle,
    /// Jump to this many seconds into the track.
    Seek(u64),
    /// Loudness from 0 (silent) to 1 (as recorded).
    Volume(f32),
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
                    Command::Play(bytes) => {
                        sink.stop();
                        sink = rodio::Sink::connect_new(stream.mixer());
                        sink.set_volume(volume);
                        match rodio::Decoder::new(Cursor::new(bytes)) {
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

    pub fn play(&self, bytes: Vec<u8>) {
        let _ = self.tx.send(Command::Play(bytes));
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
