//! Playback in a dedicated thread: rodio's sink is not Send, so the audio
//! stream lives here and the UI only sends it bytes.

use std::io::Cursor;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

pub enum Command {
    Play(Vec<u8>),
    Toggle,
    Stop,
}

#[derive(Clone, Copy, Default)]
pub struct PlayerState {
    pub active: bool,
    pub paused: bool,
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

            for command in rx {
                match command {
                    Command::Play(bytes) => {
                        sink.stop();
                        sink = rodio::Sink::connect_new(stream.mixer());
                        match rodio::Decoder::new(Cursor::new(bytes)) {
                            Ok(decoder) => {
                                sink.append(decoder);
                                sink.play();
                                let mut state = shared.lock().unwrap();
                                state.active = true;
                                state.paused = false;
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
                    Command::Stop => {
                        sink.stop();
                        let mut state = shared.lock().unwrap();
                        state.active = false;
                        state.paused = false;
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

    pub fn stop(&self) {
        let _ = self.tx.send(Command::Stop);
    }

    pub fn state(&self) -> PlayerState {
        *self.state.lock().unwrap()
    }
}
