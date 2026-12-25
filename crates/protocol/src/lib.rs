//! Both peers write and flush `WSLGW01\n` during the handshake, then verify the peer's magic.
//! Frames are dispatched by `req_id`; push events use `0`.
//!
//! If `OpenPreviewStream` fails to open, it returns only `RpcResponse(Error)`. On success, it
//! first returns `RpcResponse(StreamOpened { size, mime_hint })`, followed by zero or more raw
//! `StreamChunk` frames, and finally exactly one `StreamEnd` frame. An empty `StreamEnd` signals
//! success; otherwise its payload is `HelperError` JSON. Ordering is preserved within a stream,
//! while distinct requests and events may interleave. All preview frames set `flags = 0`.
//!
//! Nanosecond timestamps are serialized as decimal strings in JSON (and integers are accepted on
//! input) to avoid precision loss in JavaScript. Regular RPCs use single-frame JSON; large texts
//! and directories use `FLAG_ATTACHMENT` (see [frame]).
//!
//! Terminals first return `PtySpawned`, then exchange `PtyData` bidirectionally, and finally push
//! `PtyExited`. `PtyData` / `PtyWindow` use an independent non-zero `pty_id` that may collide with
//! in-flight RPC IDs. The initial downstream credit window is `PTY_WINDOW` bytes; the host returns
//! consumed credit via `PtyWindow`.
pub mod frame;
mod remote;
pub mod types;

pub use frame::*;
pub use remote::*;
pub use types::*;
