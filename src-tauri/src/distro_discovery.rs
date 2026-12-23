use serde::Serialize;
use std::{collections::HashSet, io, path::PathBuf, time::Duration};
use tokio::{process::Command, time::timeout};

pub const WSL: &str = r"C:\Windows\System32\wsl.exe";

#[derive(Debug, Clone, Serialize)]
pub struct DistroInfo {
    guid: String,
    pub name: String,
    version: u32,
    default_uid: u32,
    is_default: bool,
    is_system_distro: bool,
    running: bool,
}

#[cfg(windows)]
fn installed() -> io::Result<Vec<DistroInfo>> {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    let key = match RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Lxss")
    {
        Ok(key) => key,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let default: String = key.get_value("DefaultDistribution").unwrap_or_default();
    let mut distros = Vec::new();
    for guid in key.enum_keys() {
        let guid = guid?;
        let Ok(item) = key.open_subkey(&guid) else {
            continue;
        };
        if item.get_value::<u32, _>("State").ok() != Some(1) {
            continue;
        }
        let Ok(name) = item.get_value::<String, _>("DistributionName") else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        distros.push(DistroInfo {
            is_default: guid.eq_ignore_ascii_case(&default),
            guid,
            name,
            version: item.get_value("Version").unwrap_or(1),
            default_uid: item.get_value("DefaultUid").unwrap_or(0),
            is_system_distro: false,
            running: false,
        });
    }
    Ok(distros)
}

#[cfg(not(windows))]
fn installed() -> io::Result<Vec<DistroInfo>> {
    Ok(Vec::new())
}

pub fn system_root() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

pub fn hidden_wsl() -> Command {
    let mut command = Command::new(WSL);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    command.current_dir(system_root()).kill_on_drop(true);
    command
}

fn running_names(bytes: &[u8]) -> io::Result<HashSet<String>> {
    let odd = bytes.iter().take(80).skip(1).step_by(2);
    let wide = bytes.starts_with(&[0xff, 0xfe])
        || odd.clone().filter(|&&b| b == 0).count() * 3 > odd.count()
        || bytes.ends_with(b"\n\0");
    let text = if wide {
        if !bytes.len().is_multiple_of(2) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "WSL 输出不完整"));
        }
        let units: Vec<_> = bytes
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect();
        String::from_utf16(&units).map_err(io::Error::other)?
    } else {
        std::str::from_utf8(bytes)
            .map_err(io::Error::other)?
            .to_owned()
    };
    Ok(text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect())
}

async fn running() -> io::Result<Vec<u8>> {
    let output = timeout(
        Duration::from_secs(5),
        hidden_wsl()
            .args(["--list", "--running", "--quiet"])
            .env("WSLENV", "WSL_UTF8")
            .env("WSL_UTF8", "1")
            .output(),
    )
    .await??;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "查询 WSL 状态失败 ({})",
            output.status
        )));
    }
    Ok(output.stdout)
}

async fn merge(
    mut distros: Vec<DistroInfo>,
    query: impl AsyncFnOnce() -> io::Result<Vec<u8>>,
) -> io::Result<Vec<DistroInfo>> {
    if distros.is_empty() {
        return Ok(distros);
    }
    let names = running_names(&query().await?)?;
    for d in &mut distros {
        d.running = names.contains(&d.name);
        d.is_system_distro = matches!(
            d.name.to_ascii_lowercase().as_str(),
            "docker-desktop" | "docker-desktop-data"
        );
    }
    Ok(distros)
}

pub async fn list() -> io::Result<Vec<DistroInfo>> {
    merge(installed()?, running).await
}

/// 解析命令行参数中的 `--smoke-test`（支持 `--smoke-test=<发行版名>` 与 `--smoke-test <发行版名>`）。
/// 返回 `None` 表示非冒烟模式；`Some(Ok(None))` 表示自动选择；`Some(Ok(Some(name)))` 表示显式指定。
#[cfg(any(windows, test))]
pub fn smoke_test_request<I, S>(args: I) -> Option<io::Result<Option<String>>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let mut iter = args.into_iter().peekable();
    let mut found: Option<Option<String>> = None;
    while let Some(arg) = iter.next() {
        let raw = arg.as_ref();
        let Some(text) = raw.to_str() else {
            if raw.to_string_lossy().starts_with("--smoke-test=") {
                return Some(Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "--smoke-test 参数包含无效 UTF-8 字符",
                )));
            }
            continue;
        };
        let requested = if let Some(name) = text.strip_prefix("--smoke-test=") {
            let name = name.trim();
            if name.is_empty() {
                return Some(Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "--smoke-test= 后需提供发行版名",
                )));
            }
            Some(name.to_owned())
        } else if text == "--smoke-test" {
            match iter.peek() {
                Some(next) => match next.as_ref().to_str() {
                    Some(next_text) if next_text.starts_with('-') => None,
                    Some(next_text) => {
                        let name = next_text.trim().to_owned();
                        iter.next();
                        if name.is_empty() {
                            return Some(Err(io::Error::new(
                                io::ErrorKind::InvalidInput,
                                "--smoke-test 后需提供非空发行版名",
                            )));
                        }
                        Some(name)
                    }
                    None => {
                        return Some(Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "--smoke-test 后的发行版名包含无效 UTF-8 字符",
                        )));
                    }
                },
                None => None,
            }
        } else {
            continue;
        };
        if found.is_some() {
            return Some(Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "请勿重复指定 --smoke-test 参数",
            )));
        }
        found = Some(requested);
    }
    found.map(Ok)
}

/// 选择冒烟测试目标发行版：优先使用显式指定项，否则在运行中的非系统发行版里选默认项或唯一实例。
/// 始终沿用 `allow_boot = false`，绝不自动唤醒已停止的发行版。
#[cfg(any(windows, test))]
pub fn select_smoke_distro<'a>(
    distros: &'a [DistroInfo],
    requested: Option<&str>,
) -> io::Result<&'a str> {
    if let Some(name) = requested {
        let name = name.trim();
        if name.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "发行版名不能为空",
            ));
        }
        authorize(distros, name, false).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("发行版 {name} 不可用于冒烟测试：{e}（需已安装且正在运行）"),
            )
        })?;
        return Ok(distros
            .iter()
            .find(|d| d.name == name)
            .map(|d| d.name.as_str())
            .expect("authorize 已确认发行版存在"));
    }
    let running: Vec<&DistroInfo> = distros
        .iter()
        .filter(|d| d.running && !d.is_system_distro)
        .collect();
    if let Some(default) = running.iter().find(|d| d.is_default) {
        return Ok(default.name.as_str());
    }
    if running.len() == 1 {
        return Ok(running[0].name.as_str());
    }
    let names: Vec<&str> = running.iter().map(|d| d.name.as_str()).collect();
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            "无法自动确定冒烟测试发行版（正在运行的非系统发行版：{}），请用 --smoke-test=<发行版名> 指定",
            if names.is_empty() {
                "无".into()
            } else {
                names.join(", ")
            }
        ),
    ))
}

pub fn authorize(distros: &[DistroInfo], name: &str, allow_boot: bool) -> io::Result<()> {
    let distro = distros
        .iter()
        .find(|d| d.name == name)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "发行版未安装"))?;
    if !allow_boot && !distro.running {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "发行版已停止，需要手动启动",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn distro(name: &str) -> DistroInfo {
        DistroInfo {
            name: name.into(),
            guid: "{test}".into(),
            version: 2,
            default_uid: 1000,
            is_default: false,
            is_system_distro: false,
            running: false,
        }
    }

    #[test]
    fn dual_encoding_preserves_spaces() {
        let list = "  Ubuntu  2 \r\n开发 环境\r\n\n";
        for bom in ["", "\u{feff}"] {
            let text = format!("{bom}{list}");
            let wide: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
            for bytes in [text.as_bytes(), wide.as_slice()] {
                assert_eq!(
                    running_names(bytes).unwrap(),
                    HashSet::from(["Ubuntu  2".into(), "开发 环境".into()])
                );
            }
        }
        assert!(running_names(&[255, 254, 0]).is_err());
        let name = "开发环境".repeat(12);
        let wide: Vec<_> = format!("{name}\r\n")
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert!(running_names(&wide).unwrap().contains(&name));
    }

    #[tokio::test]
    async fn no_installation_skips_wsl_and_stopped_requires_consent() {
        assert!(
            merge(vec![], async || panic!("未安装时不得执行 wsl.exe"))
                .await
                .unwrap()
                .is_empty()
        );
        let entries = ["Ubuntu  2", "docker-desktop", "docker-desktop-data"].map(distro);
        let list = merge(entries.into(), async || Ok(b"Ubuntu  2\r\n".to_vec()))
            .await
            .unwrap();
        assert!(!list[0].is_system_distro);
        assert!(authorize(&list, "Ubuntu  2", false).is_ok());
        assert!(authorize(&list, "unknown", true).is_err());
        for d in &list[1..] {
            assert!(d.is_system_distro);
            assert!(authorize(&list, &d.name, false).is_err());
            assert!(authorize(&list, &d.name, true).is_ok());
        }
    }

    #[test]
    fn smoke_distro_selection_never_boots_and_handles_custom_names() {
        let mut default_ubuntu = distro("Ubuntu-22.04");
        default_ubuntu.is_default = true;
        default_ubuntu.running = true;
        let mut other = distro("Debian");
        other.running = true;
        let stopped = distro("Ubuntu-Stopped");
        let mut docker = distro("docker-desktop");
        docker.running = true;
        docker.is_system_distro = true;
        docker.is_default = true;

        // 默认自动选中正在运行的默认发行版。
        assert_eq!(
            select_smoke_distro(&[default_ubuntu.clone(), stopped.clone()], None).unwrap(),
            "Ubuntu-22.04"
        );
        // 显式指定优先于默认发行版；未安装或已停止时明确报错而不唤醒。
        assert_eq!(
            select_smoke_distro(&[default_ubuntu.clone(), other.clone()], Some(" Debian "))
                .unwrap(),
            "Debian"
        );
        let err = select_smoke_distro(
            &[default_ubuntu.clone(), stopped.clone()],
            Some("Ubuntu-Stopped"),
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert!(err.to_string().contains("Ubuntu-Stopped"));
        assert_eq!(
            select_smoke_distro(&[default_ubuntu.clone()], Some("Missing"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(
            select_smoke_distro(&[default_ubuntu], Some(" "))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );

        // 运行中的系统发行版即使被设为默认，也会在自动选择时被忽略；仅在唯一普通运行实例时自动选择。
        other.is_default = false;
        let mut non_default_a = distro("Ubuntu-22.04");
        non_default_a.running = true;
        let mut non_default_b = distro("Debian");
        non_default_b.running = true;
        assert_eq!(
            select_smoke_distro(&[docker.clone(), non_default_a.clone()], None).unwrap(),
            "Ubuntu-22.04"
        );
        assert_eq!(
            select_smoke_distro(&[non_default_a, non_default_b], None)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(
            select_smoke_distro(&[stopped, docker], None)
                .unwrap_err()
                .to_string()
                .contains("无")
        );
    }

    #[test]
    fn smoke_test_cli_arg_parsing() {
        assert!(smoke_test_request(["--other"]).is_none());
        assert_eq!(
            smoke_test_request(["--smoke-test"]).unwrap().unwrap(),
            None
        );
        assert_eq!(
            smoke_test_request(["--smoke-test", "--other"])
                .unwrap()
                .unwrap(),
            None
        );
        assert_eq!(
            smoke_test_request(["--smoke-test=Ubuntu-22.04"])
                .unwrap()
                .unwrap()
                .as_deref(),
            Some("Ubuntu-22.04")
        );
        assert_eq!(
            smoke_test_request(["--smoke-test", "  Ubuntu  2 "])
                .unwrap()
                .unwrap()
                .as_deref(),
            Some("Ubuntu  2")
        );
        for invalid in [
            vec!["--smoke-test="],
            vec!["--smoke-test=   "],
            vec!["--smoke-test", "   "],
            vec!["--smoke-test", "--smoke-test=Debian"],
            vec!["--smoke-test=Ubuntu-22.04", "--smoke-test=Debian"],
        ] {
            assert_eq!(
                smoke_test_request(invalid).unwrap().unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }
}
