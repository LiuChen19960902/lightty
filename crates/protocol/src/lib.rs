//! 握手双方先写入并刷新 `WSLGW01\n`，再验证对方魔数。按 req_id 分发帧，事件使用 0。
//!
//! `OpenPreviewStream` 打开失败只返回一个 `RpcResponse(Error)`。成功先返回
//! `RpcResponse(StreamOpened { size, mime_hint })`，再发零个或多个原始 `StreamChunk`，
//! 最后发且只发一个 `StreamEnd`。结束帧为空表示成功，否则是 `HelperError` JSON。
//! 同一流内有序，不同请求和事件可交织。预览的所有帧 flags 均为 0。
//!
//! 纳秒时间戳在 JSON 中写作十进制字符串，读入也接受整数，避免 JS 丢失精度。
//! 普通 RPC 使用单帧 JSON。大文本和大目录使用 `FLAG_ATTACHMENT`，详情见 [frame]。
//!
//! 终端先返回 PtySpawned，再双向传递 PtyData，最后推送 PtyExited。
//! PtyData / PtyWindow 使用独立的非零 pty_id，可与在途 RPC 编号相同。
//! 初始下行窗口为 PTY_WINDOW 字节，宿主按已消费字节数用 PtyWindow 归还额度。
pub mod frame;
mod remote;
pub mod types;

pub use frame::*;
pub use remote::*;
pub use types::*;
