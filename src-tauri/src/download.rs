use crate::helper_client::HelperClient;
use futures_util::TryStreamExt;
use protocol::{DirEntryItem, EntryKind, GuestPosixPath, HelperRequest, HelperResponse};
use std::{
    io::{self, Write},
    path::Path,
};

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
    let mut offset = 0;
    loop {
        // 限制一次在途的数据，给同一 SSH 通道的目录操作留出机会。
        let count = (file.size - offset).min(4 * 1024 * 1024);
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
        }
        out.write_all(&block)?;
        offset += size;
        if offset == file.size {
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

async fn collect(client: &HelperClient, folder: DirEntryItem) -> io::Result<Vec<DirEntryItem>> {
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
            entries.push(child);
        }
    }
    Ok(entries)
}

pub async fn save(
    client: &HelperClient,
    source: &GuestPosixPath,
    destination: &Path,
) -> io::Result<()> {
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
    let mut tmp =
        tempfile::NamedTempFile::new_in(destination.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let parent = crate::external_launch::parent(source.as_str());
    match entry.kind {
        EntryKind::File => {
            let root = GuestPosixPath::try_from(parent).map_err(io::Error::other)?;
            copy_file(client, &entry, &root, &mut tmp).await?;
        }
        EntryKind::Directory => {
            let entries = collect(client, entry).await?;
            let mut zip = zip::ZipWriter::new(&mut tmp);
            for item in entries {
                let name = item.path.as_str()[parent.len()..].trim_start_matches('/');
                let options = zip::write::SimpleFileOptions::default();
                if item.kind == EntryKind::Directory {
                    zip.add_directory(name, options)?;
                } else {
                    zip.start_file(name, options.large_file(item.size >= 4_000_000_000))?;
                    copy_file(client, &item, source, &mut zip).await?;
                }
            }
            zip.finish()?;
        }
        _ => return Err(io::ErrorKind::Unsupported.into()),
    }
    tmp.persist(destination)?;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::helper_client::tests::{guest, mock_ssh};
    use std::fs;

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
        save(&client, &guest(&file), &local).await?;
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
        let error = save(&client, &guest(&file), &saved).await.unwrap_err();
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
        save(&client, &guest(&folder), &zip).await?;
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
        let err = save(&client, &guest(&folder), &zip).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(!zip.exists());
        client.shutdown().await
    }
}
