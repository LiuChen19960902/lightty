//! flags 的低位表示 RPC 后附原始数据。首帧对应字段留空，后接同 ID 的
//! StreamChunk 和一个 StreamEnd。写入请求的 content 和读取响应的 content /
//! preview_content 为 UTF-8 字节，DirList 的 entries 为 JSON 数组。
//! 宿主用 write_request 连续发送一次请求（包括附件），不交织上传。
//! 接收端按 ID 收集响应附件，结束成功后调用 attach_response 还原完整响应。

use crate::{
    DEFAULT_EDITABLE_BYTES, HelperError, HelperRequest, HelperResponse, MAX_STAGED_IMAGE_BYTES,
    TextLoadOutcome,
};
use serde::{Serialize, de::DeserializeOwned};
use std::io::{self, ErrorKind, Read, Write};

pub const MAGIC: &[u8; 8] = b"WSLGW01\n";
pub const HEADER_LEN: usize = 12;
pub const MAX_PAYLOAD: usize = 256 * 1024;
pub const MAX_CHUNK: usize = 64 * 1024;
pub const PTY_WINDOW: u32 = 256 * 1024;
pub const FLAG_ATTACHMENT: u8 = 1;

fn invalid(message: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}

pub fn write_magic(mut writer: impl Write) -> io::Result<()> {
    writer.write_all(MAGIC)?;
    writer.flush()
}

pub fn read_magic(mut reader: impl Read) -> io::Result<()> {
    let mut magic = [0; 8];
    reader.read_exact(&mut magic)?;
    if &magic != MAGIC {
        return Err(invalid("WSL 助手握手魔数不匹配"));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameKind {
    RpcRequest = 1,
    RpcResponse = 2,
    StreamChunk = 3,
    StreamEnd = 4,
    PushEvent = 5,
    PtyData = 6,
    PtyWindow = 7,
}

impl TryFrom<u8> for FrameKind {
    type Error = io::Error;

    fn try_from(value: u8) -> io::Result<Self> {
        match value {
            1 => Ok(Self::RpcRequest),
            2 => Ok(Self::RpcResponse),
            3 => Ok(Self::StreamChunk),
            4 => Ok(Self::StreamEnd),
            5 => Ok(Self::PushEvent),
            6 => Ok(Self::PtyData),
            7 => Ok(Self::PtyWindow),
            _ => Err(invalid("未知帧类型")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: FrameKind,
    pub flags: u8,
    pub req_id: u32,
    pub payload: Vec<u8>,
}

fn validate(kind: FrameKind, flags: u8, req_id: u32, len: usize) -> io::Result<()> {
    if matches!(kind, FrameKind::PtyData | FrameKind::PtyWindow) && (req_id == 0 || flags != 0) {
        return Err(invalid("终端帧需要非零 ID 和空标志"));
    }
    if (kind == FrameKind::PtyData && !(1..=MAX_CHUNK).contains(&len))
        || (kind == FrameKind::PtyWindow && len != 4)
    {
        return Err(invalid("终端帧长度无效"));
    }
    if len > MAX_PAYLOAD || (kind == FrameKind::StreamChunk && len > MAX_CHUNK) {
        return Err(invalid("负载超过帧大小限制"));
    }
    if kind == FrameKind::PushEvent && req_id != 0 {
        return Err(invalid("推送事件的请求 ID 必须为 0"));
    }
    Ok(())
}

impl Frame {
    pub fn new(kind: FrameKind, req_id: u32, payload: Vec<u8>) -> Self {
        Self {
            kind,
            flags: 0,
            req_id,
            payload,
        }
    }

    pub fn json(kind: FrameKind, req_id: u32, value: &impl Serialize) -> io::Result<Self> {
        let payload = serde_json::to_vec(value)?;
        validate(kind, 0, req_id, payload.len())?;
        Ok(Self::new(kind, req_id, payload))
    }

    pub fn decode<T: DeserializeOwned>(&self) -> io::Result<T> {
        Ok(serde_json::from_slice(&self.payload)?)
    }

    pub fn pty_window(pty_id: u32, bytes: u32) -> Self {
        Self::new(FrameKind::PtyWindow, pty_id, bytes.to_le_bytes().into())
    }

    pub fn end(req_id: u32, error: Option<HelperError>) -> io::Result<Self> {
        match error {
            Some(e) => Self::json(FrameKind::StreamEnd, req_id, &e),
            None => Ok(Self::new(FrameKind::StreamEnd, req_id, Vec::new())),
        }
    }

    /// 仅在两个完整帧之间遇到 EOF 时返回 None。残缺帧返回 UnexpectedEof。
    pub fn read(mut reader: impl Read) -> io::Result<Option<Self>> {
        let mut header = [0; HEADER_LEN];
        if reader.read(&mut header[..1])? == 0 {
            return Ok(None);
        }
        reader.read_exact(&mut header[1..])?;
        let kind = FrameKind::try_from(header[0])?;
        let req_id = u32::from_le_bytes(header[4..8].try_into().unwrap());
        let len = u32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
        validate(kind, header[1], req_id, len)?;
        let mut payload = vec![0; len];
        reader.read_exact(&mut payload)?;
        Ok(Some(Self {
            kind,
            flags: header[1],
            req_id,
            payload,
        }))
    }

    pub fn write(&self, mut writer: impl Write) -> io::Result<()> {
        validate(self.kind, self.flags, self.req_id, self.payload.len())?;
        let mut header = [0; HEADER_LEN];
        header[0] = self.kind as u8;
        header[1] = self.flags;
        header[4..8].copy_from_slice(&self.req_id.to_le_bytes());
        header[8..].copy_from_slice(&(self.payload.len() as u32).to_le_bytes());
        writer.write_all(&header)?;
        writer.write_all(&self.payload)
    }
}

pub fn write_request(
    mut writer: impl Write,
    id: u32,
    mut request: HelperRequest,
) -> io::Result<()> {
    let attachment = match &mut request {
        HelperRequest::StageTempFile { data, .. } if !data.is_empty() => {
            if data.len() > MAX_STAGED_IMAGE_BYTES {
                return Err(invalid("暂存文件超过大小上限"));
            }
            Some(std::mem::take(data))
        }
        HelperRequest::WriteTextFile { content, .. } if content.len() > MAX_PAYLOAD => {
            if content.len() as u64 > DEFAULT_EDITABLE_BYTES {
                return Err(invalid("写入文本超过编辑上限"));
            }
            Some(std::mem::take(content).into_bytes())
        }
        _ => None,
    };
    if let Some(bytes) = attachment {
        let mut head = Frame::json(FrameKind::RpcRequest, id, &request)?;
        head.flags = FLAG_ATTACHMENT;
        head.write(&mut writer)?;
        for chunk in bytes.chunks(MAX_CHUNK) {
            Frame::new(FrameKind::StreamChunk, id, chunk.to_vec()).write(&mut writer)?;
        }
        Frame::end(id, None)?.write(&mut writer)?;
        return writer.flush();
    }
    let payload = serde_json::to_vec(&request)?;
    if payload.len() <= MAX_PAYLOAD {
        Frame::new(FrameKind::RpcRequest, id, payload).write(&mut writer)?;
        return writer.flush();
    }
    let HelperRequest::WriteTextFile { content, .. } = &mut request else {
        return Err(invalid("请求超过帧大小限制"));
    };
    if content.len() as u64 > DEFAULT_EDITABLE_BYTES {
        return Err(invalid("写入文本超过编辑上限"));
    }
    let bytes = std::mem::take(content).into_bytes();
    let mut head = Frame::json(FrameKind::RpcRequest, id, &request)?;
    head.flags = FLAG_ATTACHMENT;
    head.write(&mut writer)?;
    for chunk in bytes.chunks(MAX_CHUNK) {
        Frame::new(FrameKind::StreamChunk, id, chunk.to_vec()).write(&mut writer)?;
    }
    Frame::end(id, None)?.write(&mut writer)?;
    writer.flush()
}

pub fn read_request(mut reader: impl Read) -> io::Result<Option<(u32, HelperRequest)>> {
    Frame::read(&mut reader)?
        .map(|head| read_rpc(head, reader))
        .transpose()
}

pub fn read_rpc(head: Frame, mut reader: impl Read) -> io::Result<(u32, HelperRequest)> {
    if head.kind != FrameKind::RpcRequest || head.flags & !FLAG_ATTACHMENT != 0 {
        return Err(invalid("需要 RPC 请求帧"));
    }
    let mut request = head.decode()?;
    if head.flags == FLAG_ATTACHMENT {
        let limit = match &request {
            HelperRequest::WriteTextFile { content, .. } => {
                if !content.is_empty() {
                    return Err(invalid("附件与内联文本冲突"));
                }
                DEFAULT_EDITABLE_BYTES as usize
            }
            HelperRequest::StageTempFile { data, .. } => {
                if !data.is_empty() {
                    return Err(invalid("附件与内联数据冲突"));
                }
                MAX_STAGED_IMAGE_BYTES
            }
            _ => return Err(invalid("当前请求不支持附件")),
        };
        let mut bytes = Vec::new();
        loop {
            let part = Frame::read(&mut reader)?.ok_or_else(|| invalid("请求附件不完整"))?;
            if part.req_id != head.req_id || part.flags != 0 {
                return Err(invalid("附件帧与请求不匹配"));
            }
            match part.kind {
                FrameKind::StreamEnd if part.payload.is_empty() => break,
                FrameKind::StreamChunk if bytes.len() + part.payload.len() <= limit => {
                    bytes.extend(part.payload)
                }
                _ => return Err(invalid("请求附件无效或超出大小上限")),
            }
        }
        match &mut request {
            HelperRequest::WriteTextFile { content, .. } => {
                *content = String::from_utf8(bytes).map_err(|_| invalid("写入文本必须为 UTF-8"))?;
            }
            HelperRequest::StageTempFile { data, .. } => {
                *data = bytes;
            }
            _ => unreachable!(),
        }
    }
    Ok((head.req_id, request))
}

pub fn response_parts(
    id: u32,
    mut response: HelperResponse,
) -> io::Result<(Frame, Option<Vec<u8>>)> {
    let definitely_large = matches!(
        &response,
        HelperResponse::TextLoaded(TextLoadOutcome::Utf8 { content, .. }) if content.len() > MAX_PAYLOAD
    ) || matches!(
        &response,
        HelperResponse::JsonPayload { json } if json.len() > MAX_PAYLOAD
    );
    if !definitely_large {
        let payload = serde_json::to_vec(&response)?;
        if payload.len() <= MAX_PAYLOAD {
            return Ok((Frame::new(FrameKind::RpcResponse, id, payload), None));
        }
    }
    let body = match &mut response {
        HelperResponse::TextLoaded(
            TextLoadOutcome::Utf8 { content, .. }
            | TextLoadOutcome::LossyNonUtf8 {
                preview_content: content,
                ..
            },
        ) => std::mem::take(content).into_bytes(),
        HelperResponse::DirList { entries } => serde_json::to_vec(&std::mem::take(entries))?,
        HelperResponse::JsonPayload { json } => std::mem::take(json).into_bytes(),
        _ => return Err(invalid("响应超过帧大小限制")),
    };
    let mut head = Frame::json(FrameKind::RpcResponse, id, &response)?;
    head.flags = FLAG_ATTACHMENT;
    Ok((head, Some(body)))
}

pub fn attach_response(response: &mut HelperResponse, body: Vec<u8>) -> io::Result<()> {
    match response {
        HelperResponse::TextLoaded(
            TextLoadOutcome::Utf8 { content, .. }
            | TextLoadOutcome::LossyNonUtf8 {
                preview_content: content,
                ..
            },
        ) => {
            *content = String::from_utf8(body).map_err(|_| invalid("文本附件不是 UTF-8"))?;
        }
        HelperResponse::DirList { entries } => *entries = serde_json::from_slice(&body)?,
        HelperResponse::JsonPayload { json } => {
            *json = String::from_utf8(body).map_err(|_| invalid("JSON 附件不是 UTF-8"))?;
        }
        _ => return Err(invalid("当前响应不接受附件")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DirEntryItem, EntryKind, HelperEvent, LineEnding};
    use std::io::BufWriter;

    #[test]
    fn handshake_flushes_and_rejects_pollution_before_framing() {
        let mut output = BufWriter::new(Vec::new());
        write_magic(&mut output).unwrap();
        assert_eq!(output.get_ref(), b"WSLGW01\n");
        read_magic(&output.get_ref()[..]).unwrap();
        let mut bad = &b"welcome\npayload"[..];
        assert_eq!(
            read_magic(&mut bad).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(bad, b"payload");
        assert_eq!(
            read_magic(&MAGIC[..7]).unwrap_err().kind(),
            ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn header_is_little_endian_and_no_extra_bytes_are_consumed() {
        let mut frame = Frame::new(FrameKind::RpcRequest, 0x12345678, b"{}".to_vec());
        frame.flags = 1;
        let mut wire = vec![];
        frame.write(&mut wire).unwrap();
        assert_eq!(
            wire,
            [1, 1, 0, 0, 0x78, 0x56, 0x34, 0x12, 2, 0, 0, 0, b'{', b'}']
        );
        let mut input = wire.as_slice();
        assert_eq!(Frame::read(&mut input).unwrap(), Some(frame));
        assert!(Frame::read(input).unwrap().is_none());
        for n in 1..wire.len() {
            assert_eq!(
                Frame::read(&wire[..n]).unwrap_err().kind(),
                ErrorKind::UnexpectedEof
            );
        }
    }

    #[test]
    fn invalid_headers_fail_without_reading_the_body() {
        for (kind, len, id) in [
            (0, 0u32, 0),
            (8, 1, 1),
            (6, 0, 1),
            (6, 1, 0),
            (6, 65537, 1),
            (7, 4, 0),
            (7, 3, 1),
            (7, 5, 1),
            (255, 0, 0),
            (1, 262145, 1),
            (2, u32::MAX, 2),
            (3, 65537, 1),
            (4, 262145, 4),
            (5, 1, 1),
        ] {
            let mut bytes = [0; 15];
            bytes[0] = kind;
            bytes[4] = id;
            bytes[8..12].copy_from_slice(&len.to_le_bytes());
            let mut input = &bytes[..];
            assert_eq!(
                Frame::read(&mut input).unwrap_err().kind(),
                ErrorKind::InvalidData
            );
            assert_eq!(input.len(), 3);
        }
    }

    #[test]
    fn encoder_checks_limits_before_writing_header() {
        for (kind, limit) in [
            (FrameKind::RpcResponse, 262144),
            (FrameKind::StreamChunk, 65536),
            (FrameKind::PtyData, 65536),
            (FrameKind::PtyWindow, 4),
        ] {
            let mut frame = Frame::new(kind, 9, vec![0; limit]);
            let mut wire = vec![];
            frame.write(&mut wire).unwrap();
            assert_eq!(Frame::read(&wire[..]).unwrap(), Some(frame.clone()));
            frame.payload.push(0);
            wire.clear();
            assert!(frame.write(&mut wire).is_err());
            assert!(wire.is_empty());
        }
    }

    #[test]
    fn terminal_frames_are_raw_and_credit_is_little_endian() {
        let mut wire = vec![];
        let window = Frame::pty_window(3, 0x12345678);
        window.write(&mut wire).unwrap();
        assert_eq!(
            wire,
            [7, 0, 0, 0, 3, 0, 0, 0, 4, 0, 0, 0, 0x78, 0x56, 0x34, 0x12]
        );
        assert_eq!(Frame::read(&wire[..]).unwrap(), Some(window));
        let data = Frame::new(FrameKind::PtyData, 3, vec![0, 0xff, 0x03]);
        wire.clear();
        data.write(&mut wire).unwrap();
        assert_eq!(wire[0], 6);
        assert_eq!(&wire[HEADER_LEN..], [0, 0xff, 0x03]);
        assert_eq!(Frame::read(&wire[..]).unwrap(), Some(data));
        for bad in [
            Frame::pty_window(0, 1),
            Frame::new(FrameKind::PtyData, 0, vec![1]),
            Frame::new(FrameKind::PtyData, 1, vec![]),
        ] {
            assert!(bad.write(Vec::new()).is_err());
        }
    }

    #[test]
    fn mixed_frames_roundtrip() {
        let event = HelperEvent::FsChanged {
            dirs: vec!["/x".try_into().unwrap()],
            paths: vec![],
        };
        let error = HelperError::Io {
            message: "中断".into(),
        };
        let frames = [
            Frame::json(FrameKind::RpcRequest, 1, &HelperRequest::GetEnvInfo).unwrap(),
            Frame::new(
                FrameKind::StreamChunk,
                2,
                (0..=255).cycle().take(65536).collect(),
            ),
            Frame::json(FrameKind::RpcResponse, 1, &HelperResponse::Ack).unwrap(),
            Frame::json(FrameKind::PushEvent, 0, &event).unwrap(),
            Frame::end(2, None).unwrap(),
            Frame::end(3, Some(error.clone())).unwrap(),
        ];
        let mut wire = vec![];
        for frame in &frames {
            frame.write(&mut wire).unwrap();
        }
        let mut reader = io::BufReader::with_capacity(3, wire.as_slice());
        for frame in frames {
            assert_eq!(Frame::read(&mut reader).unwrap(), Some(frame));
        }
        assert!(Frame::read(reader).unwrap().is_none());
    }

    fn write_text(content: String) -> HelperRequest {
        HelperRequest::WriteTextFile {
            path: "/a".try_into().unwrap(),
            content,
            line_ending: LineEnding::Lf,
            has_bom: false,
            expected_mtime_ns: Some(i128::MAX),
            expected_size: None,
            force_overwrite: false,
        }
    }

    #[test]
    fn write_requests_accept_integer_and_decimal_timestamps() {
        let mut json = serde_json::to_value(write_text("abc".into())).unwrap();
        assert_eq!(json["expected_mtime_ns"], i128::MAX.to_string());
        json["expected_mtime_ns"] = serde_json::json!(1_800_000_000_000_000_001u64);
        let request: HelperRequest = serde_json::from_value(json).unwrap();
        assert!(matches!(
            request,
            HelperRequest::WriteTextFile {
                expected_mtime_ns: Some(1_800_000_000_000_000_001),
                ..
            }
        ));
    }

    #[test]
    fn large_writes_split_and_rejoin_even_across_utf8_boundaries() {
        for content in [
            "text".to_owned(),
            "好".repeat(100_000),
            "\u{1}".repeat(60_000),
        ] {
            let request = write_text(content);
            let mut wire = vec![];
            write_request(&mut wire, 7, request.clone()).unwrap();
            let mut input = wire.as_slice();
            assert_eq!(read_request(&mut input).unwrap(), Some((7, request)));
            assert!(input.is_empty());
        }
        assert!(write_request(Vec::new(), 8, write_text("x".repeat(5_242_881))).is_err());
        let img = HelperRequest::StageTempFile {
            ext: "png".into(),
            data: (0..=255u8).cycle().take(150_000).collect(),
        };
        let mut wire = vec![];
        write_request(&mut wire, 9, img.clone()).unwrap();
        let mut input = wire.as_slice();
        assert_eq!(read_request(&mut input).unwrap(), Some((9, img)));
        assert!(input.is_empty());
        assert!(
            write_request(
                Vec::new(),
                10,
                HelperRequest::StageTempFile {
                    ext: "png".into(),
                    data: vec![0; MAX_STAGED_IMAGE_BYTES + 1],
                },
            )
            .is_err()
        );
    }

    #[test]
    fn invalid_attachments_never_become_writes() {
        for part in [
            Frame::new(FrameKind::StreamChunk, 2, vec![1]),
            Frame::new(FrameKind::StreamChunk, 1, vec![255]),
            Frame::new(FrameKind::StreamEnd, 1, vec![1]),
            Frame::new(FrameKind::RpcRequest, 1, vec![]),
        ] {
            let mut head =
                Frame::json(FrameKind::RpcRequest, 1, &write_text(String::new())).unwrap();
            head.flags = FLAG_ATTACHMENT;
            let mut wire = Vec::new();
            head.write(&mut wire).unwrap();
            assert!(read_request(wire.as_slice()).is_err());
            part.write(&mut wire).unwrap();
            Frame::end(1, None).unwrap().write(&mut wire).unwrap();
            assert!(read_request(wire.as_slice()).is_err());
        }
    }

    #[test]
    fn large_responses_keep_metadata_in_the_first_frame() {
        let entry = DirEntryItem {
            name: "a".into(),
            path: "/a".try_into().unwrap(),
            kind: EntryKind::File,
            size: 0,
            mtime_ns: 0,
            readonly: false,
            is_hidden: false,
            symlink_target: None,
        };
        for response in [
            HelperResponse::DirList {
                entries: vec![entry; 3000],
            },
            HelperResponse::TextLoaded(TextLoadOutcome::Utf8 {
                content: "文".repeat(100_000),
                line_ending: LineEnding::Mixed,
                has_bom: true,
                size: 300003,
                mtime_ns: i128::MIN,
                mode: 0o755,
                readonly: false,
            }),
            HelperResponse::JsonPayload {
                json: format!("{{\"blob\":\"{}\"}}", "x".repeat(300_000)),
            },
        ] {
            let (head, body) = response_parts(44, response.clone()).unwrap();
            assert_eq!(head.flags, FLAG_ATTACHMENT);
            assert!(head.payload.len() < 1024);
            let mut result = head.decode().unwrap();
            attach_response(&mut result, body.unwrap()).unwrap();
            assert_eq!(response, result);
        }
    }
}
