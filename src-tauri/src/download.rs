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
    out: &mut impl Write,
) -> io::Result<()> {
    let parent = crate::external_launch::parent(file.path.as_str());
    let root = GuestPosixPath::try_from(parent).map_err(io::Error::other)?;
    let mut offset = 0;
    loop {
        // 限制一次在途的数据，给同一 SSH 通道的目录操作留出机会。
        let count = (file.size - offset).min(4 * 1024 * 1024);
        let (reply, pending) = client
            .preview_range(root.clone(), file.name.clone(), offset, Some(count))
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

pub async fn save(
    client: &HelperClient,
    source: &GuestPosixPath,
    destination: &Path,
) -> io::Result<()> {
    if protocol::sensitive_path(source.as_ref()) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let entry = stat(client, source).await?;
    if entry.kind != EntryKind::File {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let mut tmp =
        tempfile::NamedTempFile::new_in(destination.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    copy_file(client, &entry, &mut tmp).await?;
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
}
