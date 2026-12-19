Linux, macOS and Windows use a trusted FFmpeg executable on PATH with libx264 and AAC support. Supply an absolute path under the app storage directory. Only use trusted local media. Delete returned files after upload. Build the matching native/<platform> Cargo project and put the library into the project plugin cache.

Build with `cargo build --release --manifest-path native/windows/Cargo.toml`. Install the library in the SDK plugin cache for this target.
