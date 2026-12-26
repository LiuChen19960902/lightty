use crate::helper_client::HelperClient;
use futures_util::TryStreamExt;
use protocol::{DirEntryItem, EntryKind, GuestPosixPath, HelperRequest, HelperResponse};
use std::{
    io::{self, Write},
    path::PathBuf,
};
use tokio_util::sync::CancellationToken;

async fn stat(client: &HelperClient, path: &GuestPosixPath) -> io::Result<DirEntryItem> {
    match client
        .request(HelperRequest::StatPath { path: path.clone() })
        .await?
    {
        HelperResponse::Stat { entry: Some(entry) } => Ok(entry),
        HelperResponse::Stat { entry: None } => Err(io::ErrorKind::NotFound.into()),
        other => Err(io::Error::other(format!("{other:?}"))),
    }
}

async fn copy_file(
    client: &HelperClient,
    file: &DirEntryItem,
    root: &GuestPosixPath,
    out: &mut impl Write,
    on_bytes: &mut impl FnMut(u64),
) -> io::Result<()> {
    let relative = file
        .path
        .as_str()
        .strip_prefix(root.as_str())
        .and_then(|path| {
            if root.as_str() == "/" {
                Some(path)
            } else {
                path.strip_prefix('/')
            }
        })
        .ok_or(io::ErrorKind::InvalidInput)?;
    const RANGE: u64 = 4 * 1024 * 1024;
    let mut offset = 0;
    loop {
        // 限制一次在途的数据，给同一 SSH 通道的目录操作留出机会。
        let count = (file.size - offset).min(RANGE);
        let (reply, pending) = client
            .preview_range(root.clone(), relative.to_owned(), offset, Some(count))
            .await?;
        let HelperResponse::StreamOpened {
            size, total_size, ..
        } = reply
        else {
            return Err(io::Error::other(format!("{reply:?}")));
        };
        if size != count || total_size != Some(file.size) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Remote file size changed",
            ));
        }
        let stream = pending.stream(size);
        tokio::pin!(stream);
        let mut block = Vec::with_capacity(count as usize);
        while let Some(bytes) = stream.try_next().await? {
            block.extend_from_slice(&bytes);
            on_bytes(bytes.len() as u64);
        }
        out.write_all(&block)?;
        offset += size;
        if offset == file.size {
            // 多次打开同一文件时，避免拼接出两个版本的内容。
            if offset > RANGE {
                let after = stat(client, &file.path).await?;
                if after.kind != EntryKind::File
                    || after.mtime_ns != file.mtime_ns
                    || after.size != file.size
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Remote file changed during download",
                    ));
                }
            }
            return Ok(());
        }
    }
}

fn portable_name(name: &str) -> bool {
    // 在 Windows 上，反斜杠会变成路径分隔符，冒号也有特殊语义。
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !name.is_empty()
        && !name.ends_with(['.', ' '])
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name.chars().any(char::is_control)
        && !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        && !matches!(
            stem.as_bytes(),
            [b'C', b'O', b'M', b'0'..=b'9'] | [b'L', b'P', b'T', b'0'..=b'9']
        )
}

async fn collect(
    client: &HelperClient,
    folder: DirEntryItem,
    progress: &mut Progress,
) -> io::Result<Vec<DirEntryItem>> {
    if !portable_name(&folder.name) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, folder.name));
    }
    let mut entries = vec![folder];
    let mut index = 0;
    while index < entries.len() {
        let directory = &entries[index];
        index += 1;
        if directory.kind != EntryKind::Directory {
            continue;
        }
        let path = directory.path.clone();
        let reply = client
            .request(HelperRequest::ListDir {
                path: path.clone(),
                include_hidden: true,
            })
            .await?;
        let HelperResponse::DirList { entries: children } = reply else {
            return Err(io::Error::other(format!("{reply:?}")));
        };
        let mut names = std::collections::HashSet::new();
        for child in children {
            if !matches!(child.kind, EntryKind::File | EntryKind::Directory)
                || protocol::sensitive_path(child.path.as_ref())
            {
                progress.skipped += 1;
                continue;
            }
            if child.path.as_str() != format!("{}/{}", path.as_str(), child.name)
                || !portable_name(&child.name)
                || !names.insert(child.name.to_lowercase())
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Incompatible Windows path: {}", child.path.as_str()),
                ));
            }
            if child.kind == EntryKind::File {
                progress.total = progress
                    .total
                    .checked_add(child.size)
                    .ok_or(io::ErrorKind::InvalidData)?;
            }
            entries.push(child);
        }
    }
    Ok(entries)
}

#[derive(Default, Clone, Copy, Debug, serde::Serialize)]
pub struct Progress {
    pub written: u64,
    pub total: u64,
    pub skipped: usize,
}

pub async fn save(
    client: &HelperClient,
    source: &GuestPosixPath,
    choose: impl FnOnce(&str) -> io::Result<PathBuf>,
    cancel: &CancellationToken,
    mut on_progress: impl FnMut(Progress),
) -> io::Result<(PathBuf, Progress)> {
    let transfer = async {
        if source.as_str()[1..]
            .split('/')
            .any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if protocol::sensitive_path(source.as_ref()) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let entry = stat(client, source).await?;
        if !matches!(entry.kind, EntryKind::File | EntryKind::Directory) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let name = if portable_name(&entry.name) {
            entry.name.as_str()
        } else {
            "download"
        };
        let suggested = if entry.kind == EntryKind::Directory {
            format!("{name}.zip")
        } else {
            name.to_owned()
        };
        let destination = choose(&suggested)?;
        let replace = destination.try_exists()?;
        let mut progress = Progress::default();
        let entries = match entry.kind {
            EntryKind::File => {
                progress.total = entry.size;
                None
            }
            EntryKind::Directory => Some(collect(client, entry.clone(), &mut progress).await?),
            _ => return Err(io::ErrorKind::Unsupported.into()),
        };
        on_progress(progress);
        let mut advance = |bytes| {
            progress.written += bytes;
            on_progress(progress);
        };
        let mut tmp = tempfile::NamedTempFile::new_in(
            destination.parent().ok_or(io::ErrorKind::InvalidInput)?,
        )?;
        let parent = crate::external_launch::parent(source.as_str());
        match entries {
            None => {
                let root = GuestPosixPath::try_from(parent).map_err(io::Error::other)?;
                copy_file(client, &entry, &root, &mut tmp, &mut advance).await?;
            }
            Some(entries) => {
                let mut zip = zip::ZipWriter::new(&mut tmp);
                for item in entries {
                    let name = item.path.as_str()[parent.len()..].trim_start_matches('/');
                    let options = zip::write::SimpleFileOptions::default();
                    if item.kind == EntryKind::Directory {
                        zip.add_directory(name, options)?;
                    } else {
                        zip.start_file(name, options.large_file(item.size >= 4_000_000_000))?;
                        copy_file(client, &item, source, &mut zip, &mut advance).await?;
                    }
                }
                zip.finish()?;
            }
        }
        tmp.as_file().sync_all()?;
        Ok::<_, io::Error>((tmp, destination, replace, progress))
    };
    let (tmp, destination, replace, progress) = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(io::ErrorKind::Interrupted.into()),
        result = transfer => result?,
    };
    if cancel.is_cancelled() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    // 保存窗口只对当时已经存在的文件确认了覆盖。
    if replace {
        tmp.persist(&destination)?;
    } else {
        tmp.persist_noclobber(&destination)?;
    }
    Ok((destination, progress))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::helper_client::tests::{guest, mock_ssh};
    use std::{fs, path::Path};

    async fn remote(home: &Path) -> HelperClient {
        let host = "home".to_owned().try_into().unwrap();
        mock_ssh(home, &host, "ok", |_| {}).await.unwrap()
    }

    #[tokio::test]
    async fn downloads_binary_from_remote_without_text_conversion() -> io::Result<()> {
        let dir = tempfile::tempdir_in("/tmp")?;
        let client = remote(dir.path()).await;
        let file = dir.path().join("晨光 01.bin");
        let local = dir.path().join("另存为.bin");
        let bytes = [0xff, 0, 13, 10, 0x80].repeat(1_800_000);
        fs::write(&file, &bytes)?;
        save(
            &client,
            &guest(&file),
            |_| Ok(local.clone()),
            &CancellationToken::new(),
            |_| {},
        )
        .await?;
        assert_eq!(fs::read(&local)?, bytes);
        client.shutdown().await
    }

    #[tokio::test]
    async fn protected_file_does_not_replace_existing_destination() -> io::Result<()> {
        let dir = tempfile::tempdir_in("/tmp")?;
        let client = remote(dir.path()).await;
        let file = dir.path().join(".env");
        let out = dir.path().join("out");
        fs::create_dir(&out)?;
        let saved = out.join("existing");
        fs::write(&file, b"fixture")?;
        fs::write(&saved, b"original")?;
        let error = save(
            &client,
            &guest(&file),
            |_| Ok(saved.clone()),
            &CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(fs::read(&saved)?, b"original");
        assert_eq!(fs::read_dir(&out)?.count(), 1);
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        client.shutdown().await
    }

    #[tokio::test]
    async fn directory_download_is_an_extractable_zip_with_only_portable_files() -> io::Result<()> {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir_in("/tmp")?;
        let client = remote(dir.path()).await;
        let folder = dir.path().join("项目 A");
        fs::create_dir_all(folder.join("images/empty"))?;
        fs::write(folder.join("images/示例.dat"), [255, 0, 1])?;
        fs::write(folder.join(".keep"), [])?;
        fs::write(folder.join(".env.local"), "excluded")?;
        symlink(&folder, folder.join("loop"))?;
        symlink("/nonexistent/outside", folder.join("broken"))?;
        let zip = dir.path().join("result.zip");
        save(
            &client,
            &guest(&folder),
            |_| Ok(zip.clone()),
            &CancellationToken::new(),
            |_| {},
        )
        .await?;
        let mut archive = zip::ZipArchive::new(fs::File::open(zip)?)?;
        let out = dir.path().join("extracted");
        archive.extract(&out)?;
        assert_eq!(fs::read(out.join("项目 A/images/示例.dat"))?, [255, 0, 1]);
        assert!(out.join("项目 A/images/empty").is_dir());
        assert!(out.join("项目 A/.keep").is_file());
        assert_eq!(archive.len(), 5);
        client.shutdown().await
    }

    #[tokio::test]
    async fn archive_rejects_a_linux_name_that_escapes_on_windows() -> io::Result<()> {
        let dir = tempfile::tempdir_in("/tmp")?;
        let client = remote(dir.path()).await;
        let folder = dir.path().join("work");
        fs::create_dir(&folder)?;
        fs::write(folder.join(r"..\escape.txt"), "fixture")?;
        let zip = dir.path().join("out.zip");
        let err = save(
            &client,
            &guest(&folder),
            |_| Ok(zip.clone()),
            &CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(!zip.exists());
        client.shutdown().await
    }

    #[tokio::test]
    async fn download_reports_uncompressed_bytes_and_skipped_entries() -> io::Result<()> {
        let dir = tempfile::tempdir_in("/tmp")?;
        let client = remote(dir.path()).await;
        let folder = dir.path().join("album");
        fs::create_dir(&folder)?;
        fs::write(folder.join("a"), b"aa")?;
        fs::write(folder.join("b"), b"bbb")?;
        fs::write(folder.join(".env"), b"excluded")?;
        let mut updates = vec![];
        let (_, result) = save(
            &client,
            &guest(&folder),
            |_| Ok(dir.path().join("out.zip")),
            &CancellationToken::new(),
            |p| {
                updates.push((p.written, p.total));
            },
        )
        .await?;
        assert_eq!((result.written, result.total, result.skipped), (5, 5, 1));
        assert_eq!(updates.first(), Some(&(0, 5)));
        assert!(
            updates
                .iter()
                .any(|(n, total)| *n > 0 && *n < 5 && *total == 5)
        );
        assert_eq!(updates.last(), Some(&(5, 5)));
        client.shutdown().await
    }

    #[tokio::test]
    async fn cancelling_mid_transfer_removes_partial_and_keeps_prior_file() -> io::Result<()> {
        let dir = tempfile::tempdir_in("/tmp")?;
        let client = remote(dir.path()).await;
        let source = dir.path().join("video.mp4");
        fs::File::create(&source)?.set_len(9_000_000)?;
        let out = dir.path().join("out");
        fs::create_dir(&out)?;
        let saved = out.join("existing");
        fs::write(&saved, "keep")?;
        let cancel = CancellationToken::new();
        let err = save(
            &client,
            &guest(&source),
            |_| Ok(saved.clone()),
            &cancel,
            |p| {
                if p.written > 4_200_000 {
                    cancel.cancel();
                }
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
        assert_eq!(fs::read(&saved)?, b"keep");
        assert_eq!(fs::read_dir(out)?.count(), 1);
        client.shutdown().await
    }

    #[tokio::test]
    async fn lost_remote_never_leaves_a_truncated_download() -> io::Result<()> {
        let dir = tempfile::tempdir_in("/tmp")?;
        let client = remote(dir.path()).await;
        let file = dir.path().join("movie");
        fs::File::create(&file)?.set_len(32_000_000)?;
        let out = dir.path().join("out");
        fs::create_dir(&out)?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let mut started = Some(tx);
        let input = guest(&file);
        let dest = out.join("copy");
        let token = CancellationToken::new();
        let download = save(
            &client,
            &input,
            |_| Ok(dest.clone()),
            &token,
            |p| {
                if p.written > 0
                    && let Some(tx) = started.take()
                {
                    let _ = tx.send(());
                }
            },
        );
        let (result, _) = tokio::join!(download, async {
            rx.await.unwrap();
            client.shutdown().await
        });
        assert!(result.is_err());
        assert_eq!(fs::read_dir(out)?.count(), 0);
        Ok(())
    }

    #[tokio::test]
    async fn changing_a_large_file_between_ranges_cannot_publish_a_mixed_result() -> io::Result<()>
    {
        let dir = tempfile::tempdir_in("/tmp")?;
        let client = remote(dir.path()).await;
        let file = dir.path().join("movie");
        let dest = dir.path().join("download");
        fs::File::create(&file)?.set_len(6_000_000)?;
        let replacement = dir.path().join("replacement");
        fs::write(&replacement, vec![42; 6_000_000])?;
        fs::File::options()
            .write(true)
            .open(&replacement)?
            .set_modified(std::time::UNIX_EPOCH)?;
        let mut changed = false;
        let result = save(
            &client,
            &guest(&file),
            |_| Ok(dest.clone()),
            &CancellationToken::new(),
            |p| {
                if p.written > 0 && !changed {
                    changed = true;
                    fs::rename(&replacement, &file).unwrap();
                }
            },
        )
        .await;
        assert!(changed);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(!dest.exists());
        client.shutdown().await
    }

    #[tokio::test]
    async fn save_dialog_suggests_zip_and_cancel_stops_before_transfer() -> io::Result<()> {
        let dir = tempfile::tempdir_in("/tmp")?;
        let client = remote(dir.path()).await;
        let folder = dir.path().join("照片 2026");
        fs::create_dir(&folder)?;
        let result = save(
            &client,
            &guest(&folder),
            |name| {
                assert_eq!(name, "照片 2026.zip");
                Err(io::ErrorKind::Interrupted.into())
            },
            &CancellationToken::new(),
            |_| panic!("保存窗口取消后不应开始传输"),
        )
        .await;
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        client.shutdown().await
    }
}
