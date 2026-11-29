# Notes for coding agents

## Test runs make no sound

Every klang window, simulator or emulator you start yourself to test
something starts muted. Music must never come out of the speakers of the
machine you work on. The player then works as usual, only at volume 0.

- Desktop: `KLANG_MUTED=1 cargo run`, or `open -n /Applications/klang.app --args --muted`
- iOS Simulator: launch with the argument `--muted`
  (agent-device: `open cloud.laudinger.klang --relaunch --launch-args --muted`)
- Anything else: the environment variable `KLANG_MUTED=1`, or the argument `--muted`

Never press play on the user's own running app. Never cast to a speaker
(Echo, Fire TV) from a test either: those are real rooms. If something you
started still plays, stop it at once (kill the process you started).

`src/preview_tests.rs` renders screenshots without any audio output; prefer it
for layout checks.
