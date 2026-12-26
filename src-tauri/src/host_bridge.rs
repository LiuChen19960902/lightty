use protocol::MAX_STAGED_IMAGE_BYTES;
use std::{
    io,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

pub const MAX_CLIPBOARD_TEXT_BYTES: usize = 2 * 1024 * 1024;
const ATTENTION_COOLDOWN_MS: u64 = 1500;

#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum ClipboardContent {
    Text(String),
    Image { ext: &'static str, bytes: Vec<u8> },
    Empty,
}

/// Prepend a 14-byte BITMAPFILEHEADER to a Windows CF_DIB block to form a standard BMP file.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn dib_to_bmp(dib: &[u8]) -> io::Result<Vec<u8>> {
    if dib.len() < 40 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Incomplete clipboard bitmap header",
        ));
    }
    let header_size = u32::from_le_bytes(dib[0..4].try_into().unwrap()) as usize;
    if header_size < 40 || header_size > dib.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid clipboard bitmap header length",
        ));
    }
    let bit_count = u16::from_le_bytes(dib[14..16].try_into().unwrap());
    let compression = u32::from_le_bytes(dib[16..20].try_into().unwrap());
    let clr_used = u32::from_le_bytes(dib[32..36].try_into().unwrap()) as usize;
    let extra = if header_size == 40 && (compression == 3 || compression == 6) {
        (if compression == 6 { 4 } else { 3 }) * 4
    } else if clr_used > 0 {
        clr_used.saturating_mul(4)
    } else if bit_count <= 8 {
        (1usize << bit_count).saturating_mul(4)
    } else {
        0
    };
    let pixel_offset = 14usize
        .checked_add(header_size)
        .and_then(|v| v.checked_add(extra))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Bitmap offset overflow"))?;
    let total_size = 14usize
        .checked_add(dib.len())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Bitmap size overflow"))?;
    if pixel_offset > total_size || total_size > MAX_STAGED_IMAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid bitmap offset or size exceeds limit",
        ));
    }
    let mut out = Vec::with_capacity(total_size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(total_size as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(pixel_offset as u32).to_le_bytes());
    out.extend_from_slice(dib);
    Ok(out)
}

/// Map a Windows path (drive letter or `\\wsl.localhost\<distro>\...`) to a WSL POSIX path.
pub fn windows_path_to_wsl(raw: &str, distro: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }
    let stripped = if let Some(rest) = trimmed.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = trimmed.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        trimmed.to_owned()
    };

    for prefix in [r"\\wsl.localhost\", r"\\wsl$\"] {
        if stripped.len() > prefix.len()
            && stripped[..prefix.len()].eq_ignore_ascii_case(prefix)
        {
            let rest = &stripped[prefix.len()..];
            let (name, tail) = rest.split_once(['\\', '/']).unwrap_or((rest, ""));
            if name.eq_ignore_ascii_case(distro) {
                let posix = format!("/{}", tail.replace('\\', "/").trim_start_matches('/'));
                return Some(posix);
            }
            return None;
        }
    }

    let bytes = stripped.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let rest = stripped[2..].replace('\\', "/");
        let tail = rest.trim_start_matches('/');
        return Some(if tail.is_empty() {
            format!("/mnt/{drive}")
        } else {
            format!("/mnt/{drive}/{tail}")
        });
    }
    None
}

/// Format a list of paths for pasting dropped files or images into terminals and herdr.
pub fn format_terminal_paths(paths: &[String]) -> String {
    paths
        .iter()
        .map(|p| {
            let safe = !p.is_empty()
                && p.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b':' | b'+' | b'@')
                });
            if safe {
                p.clone()
            } else {
                format!("'{}'", p.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn image_extension(path: &str) -> Option<&'static str> {
    let ext = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("png"),
        "jpg" => Some("jpg"),
        "jpeg" => Some("jpeg"),
        "gif" => Some("gif"),
        "webp" => Some("webp"),
        "bmp" => Some("bmp"),
        _ => None,
    }
}

pub fn read_local_image_file(win_path: &str) -> io::Result<Option<(&'static str, Vec<u8>)>> {
    let Some(ext) = image_extension(win_path) else {
        return Ok(None);
    };
    let meta = std::fs::metadata(win_path)?;
    if !meta.is_file() || meta.len() == 0 || meta.len() as usize > MAX_STAGED_IMAGE_BYTES {
        return Ok(None);
    }
    Ok(Some((ext, std::fs::read(win_path)?)))
}

fn should_trigger_attention() -> bool {
    static LAST_MS: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let prev = LAST_MS.load(Ordering::Relaxed);
    if now.saturating_sub(prev) < ATTENTION_COOLDOWN_MS {
        return false;
    }
    LAST_MS
        .compare_exchange(prev, now, Ordering::Relaxed, Ordering::Relaxed)
        .is_ok()
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::{ptr, thread, time::Duration};
    use windows_sys::Win32::{
        Foundation::{GlobalFree, HGLOBAL},
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
                OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
            },
            Diagnostics::Debug::MessageBeep,
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
            Ole::{CF_DIB, CF_UNICODETEXT},
        },
        UI::WindowsAndMessaging::{
            FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx, GetForegroundWindow, MB_OK,
        },
    };

    struct ClipboardGuard;

    impl ClipboardGuard {
        fn open() -> io::Result<Self> {
            for attempt in 0..6 {
                if unsafe { OpenClipboard(ptr::null_mut()) } != 0 {
                    return Ok(Self);
                }
                if attempt < 5 {
                    thread::sleep(Duration::from_millis(10));
                }
            }
            Err(io::Error::last_os_error())
        }
    }

    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            unsafe {
                CloseClipboard();
            }
        }
    }

    unsafe fn read_global_bytes(handle: HGLOBAL, max_bytes: usize) -> Option<Vec<u8>> {
        if handle.is_null() {
            return None;
        }
        let size = unsafe { GlobalSize(handle) };
        if size == 0 || size > max_bytes {
            return None;
        }
        let ptr = unsafe { GlobalLock(handle) };
        if ptr.is_null() {
            return None;
        }
        let slice = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), size) };
        let out = slice.to_vec();
        unsafe {
            GlobalUnlock(handle);
        }
        Some(out)
    }

    pub fn write_clipboard_text(text: &str) -> io::Result<()> {
        if text.len() > MAX_CLIPBOARD_TEXT_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Clipboard text exceeds 2 MiB limit",
            ));
        }
        let _guard = ClipboardGuard::open()?;
        if unsafe { EmptyClipboard() } == 0 {
            return Err(io::Error::last_os_error());
        }
        let utf16: Vec<u16> = text.encode_utf16().chain([0]).collect();
        let bytes = utf16.len() * size_of::<u16>();
        let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let locked = unsafe { GlobalLock(handle) };
        if locked.is_null() {
            let err = io::Error::last_os_error();
            unsafe {
                GlobalFree(handle);
            }
            return Err(err);
        }
        unsafe {
            ptr::copy_nonoverlapping(utf16.as_ptr().cast::<u8>(), locked.cast::<u8>(), bytes);
            GlobalUnlock(handle);
        }
        if unsafe { SetClipboardData(u32::from(CF_UNICODETEXT), handle) }.is_null() {
            let err = io::Error::last_os_error();
            unsafe {
                GlobalFree(handle);
            }
            return Err(err);
        }
        Ok(())
    }

    pub fn read_clipboard() -> io::Result<ClipboardContent> {
        let _guard = ClipboardGuard::open()?;
        if unsafe { IsClipboardFormatAvailable(u32::from(CF_UNICODETEXT)) } != 0 {
            let handle = unsafe { GetClipboardData(u32::from(CF_UNICODETEXT)) };
            if let Some(raw) =
                unsafe { read_global_bytes(handle, (MAX_CLIPBOARD_TEXT_BYTES + 2) * 2) }
            {
                let units: Vec<u16> = raw
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .take_while(|&u| u != 0)
                    .collect();
                let text = String::from_utf16_lossy(&units);
                if !text.is_empty() {
                    return Ok(ClipboardContent::Text(text));
                }
            }
        }
        let png_name: [u16; 4] = [b'P' as u16, b'N' as u16, b'G' as u16, 0];
        let png_fmt = unsafe { RegisterClipboardFormatW(png_name.as_ptr()) };
        if png_fmt != 0 && unsafe { IsClipboardFormatAvailable(png_fmt) } != 0 {
            let handle = unsafe { GetClipboardData(png_fmt) };
            if let Some(bytes) = unsafe { read_global_bytes(handle, MAX_STAGED_IMAGE_BYTES) }
                && bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            {
                return Ok(ClipboardContent::Image { ext: "png", bytes });
            }
        }
        if unsafe { IsClipboardFormatAvailable(u32::from(CF_DIB)) } != 0 {
            let handle = unsafe { GetClipboardData(u32::from(CF_DIB)) };
            if let Some(dib) = unsafe { read_global_bytes(handle, MAX_STAGED_IMAGE_BYTES - 14) }
                && let Ok(bytes) = dib_to_bmp(&dib)
            {
                return Ok(ClipboardContent::Image { ext: "bmp", bytes });
            }
        }
        Ok(ClipboardContent::Empty)
    }

    pub fn notify_attention(window: &tauri::WebviewWindow, play_sound: bool) {
        if !should_trigger_attention() {
            return;
        }
        let Ok(hwnd) = window.hwnd() else {
            return;
        };
        let hwnd = hwnd.0;
        if unsafe { GetForegroundWindow() } == hwnd {
            return;
        }
        let info = FLASHWINFO {
            cbSize: size_of::<FLASHWINFO>() as u32,
            hwnd,
            dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
            uCount: 3,
            dwTimeout: 0,
        };
        unsafe {
            FlashWindowEx(&info);
            if play_sound {
                MessageBeep(MB_OK);
            }
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;

    pub fn write_clipboard_text(text: &str) -> io::Result<()> {
        if text.len() > MAX_CLIPBOARD_TEXT_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Clipboard text exceeds 2 MiB limit",
            ));
        }
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn read_clipboard() -> io::Result<ClipboardContent> {
        Ok(ClipboardContent::Empty)
    }

    pub fn notify_attention(_window: &tauri::WebviewWindow, _play_sound: bool) {
        let _ = should_trigger_attention();
    }
}

pub use platform::{notify_attention, read_clipboard, write_clipboard_text};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_windows_and_wsl_unc_paths_to_posix() {
        assert_eq!(
            windows_path_to_wsl(r"C:\Users\demo\pic.png", "Ubuntu").as_deref(),
            Some("/mnt/c/Users/demo/pic.png")
        );
        assert_eq!(
            windows_path_to_wsl(r"\\?\E:\workspace\my img.png", "Ubuntu").as_deref(),
            Some("/mnt/e/workspace/my img.png")
        );
        assert_eq!(
            windows_path_to_wsl(r"\\wsl.localhost\Ubuntu\workspace\a.txt", "Ubuntu").as_deref(),
            Some("/workspace/a.txt")
        );
        assert_eq!(
            windows_path_to_wsl(r"\\wsl$\ubuntu\home\u\b.png", "Ubuntu").as_deref(),
            Some("/home/u/b.png")
        );
        assert_eq!(
            windows_path_to_wsl(r"\\wsl.localhost\Debian\tmp\a", "Ubuntu"),
            None
        );
        assert_eq!(
            windows_path_to_wsl(r"\\?\UNC\wsl.localhost\Ubuntu\tmp\x", "Ubuntu").as_deref(),
            Some("/tmp/x")
        );
        assert_eq!(
            windows_path_to_wsl(r"D:\", "Ubuntu").as_deref(),
            Some("/mnt/d")
        );
    }

    #[test]
    fn quotes_only_paths_with_spaces_or_shell_metacharacters() {
        assert_eq!(
            format_terminal_paths(&["/mnt/c/Users/a/shot.png".into()]),
            "/mnt/c/Users/a/shot.png"
        );
        assert_eq!(
            format_terminal_paths(&[
                "/mnt/e/a b/c'd.png".into(),
                "/tmp/plain.txt".into(),
            ]),
            "'/mnt/e/a b/c'\\''d.png' /tmp/plain.txt"
        );
    }

    #[test]
    fn converts_dib_to_valid_bmp_header() {
        let mut dib = vec![0u8; 40 + 16];
        dib[0..4].copy_from_slice(&40u32.to_le_bytes()); // biSize
        dib[14..16].copy_from_slice(&32u16.to_le_bytes()); // 32bpp
        dib[16..20].copy_from_slice(&3u32.to_le_bytes()); // BI_BITFIELDS (3 masks = 12B)
        dib[40..56].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 255, 0, 0, 255]);
        let bmp = dib_to_bmp(&dib).unwrap();
        assert_eq!(&bmp[0..2], b"BM");
        assert_eq!(u32::from_le_bytes(bmp[2..6].try_into().unwrap()) as usize, 14 + dib.len());
        assert_eq!(u32::from_le_bytes(bmp[10..14].try_into().unwrap()), 14 + 40 + 12);
        assert_eq!(&bmp[14..], &dib);
        assert!(dib_to_bmp(&[0u8; 10]).is_err());
    }
}

#[cfg(windows)]
pub fn choose_download(
    window: &tauri::WebviewWindow,
    suggested: &str,
) -> io::Result<std::path::PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::{
        System::Ole::{OleInitialize, OleUninitialize},
        UI::Controls::Dialogs::*,
    };
    let mut buffer = vec![0u16; 32768];
    for (dst, ch) in buffer.iter_mut().zip(suggested.encode_utf16()) {
        *dst = ch;
    }
    let extension = suggested.rsplit_once('.').map_or("", |(_, ext)| ext);
    let extension: Vec<u16> = extension.encode_utf16().chain([0]).collect();
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: window.hwnd().map_err(io::Error::other)?.0,
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        lpstrDefExt: extension.as_ptr(),
        Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT
            | OFN_HIDEREADONLY | OFN_NOREADONLYRETURN,
        ..Default::default()
    };
    // 在同一阻塞线程初始化和释放 OLE，窗口句柄及 UTF-16 缓冲区在整个调用期间有效。
    let error = unsafe {
        let initialized = OleInitialize(std::ptr::null()) >= 0;
        let failed = GetSaveFileNameW(&mut dialog) == 0;
        let error = failed.then(|| CommDlgExtendedError());
        if initialized {
            OleUninitialize();
        }
        error
    };
    match error {
        Some(0) => Err(io::ErrorKind::Interrupted.into()),
        Some(code) => Err(io::Error::other(format!("GetSaveFileNameW: {code:#x}"))),
        None => {
            let len = buffer.iter().position(|c| *c == 0).ok_or(io::ErrorKind::InvalidData)?;
            Ok(OsString::from_wide(&buffer[..len]).into())
        }
    }
}

#[cfg(not(windows))]
pub fn choose_download(
    _window: &tauri::WebviewWindow,
    _suggested: &str,
) -> io::Result<std::path::PathBuf> {
    Err(io::ErrorKind::Unsupported.into())
}
