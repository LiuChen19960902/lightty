use crate::distro_discovery::{WSL, system_root};
use protocol::{GuestPosixPath, PtyRemote};
use serde::Deserialize;
use std::{io, path::PathBuf, process::Command};
use url::Url;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[derive(Deserialize)]
pub struct Selection {
    path: GuestPosixPath,
    is_dir: bool,
}

pub fn parent(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit_once('/')
        .map(|(p, _)| p)
        .filter(|s| !s.is_empty())
        .unwrap_or("/")
}

fn target_dir<'a>(workspace: &'a GuestPosixPath, selection: Option<&'a Selection>) -> &'a str {
    match selection {
        Some(Selection { path, is_dir: true }) => path.as_str(),
        Some(Selection {
            path,
            is_dir: false,
        }) => parent(path.as_str()),
        None => workspace.as_str(),
    }
}

fn terminal(distro: &str, dir: &str, wt: Option<PathBuf>, remote: Option<&PtyRemote>) -> Command {
    let use_wt = wt.is_some();
    let local = if remote.is_some() { "~" } else { dir };
    let mut command = if let Some(exe) = wt {
        let base = dir
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("/");
        let escape = |s: &str| s.replace(';', r"\;");
        let mut cmd = Command::new(exe);
        cmd.args([
            "-w",
            "0",
            "new-tab",
            "--title",
            &escape(&format!("{distro} - {base}")),
            WSL,
            "-d",
            &escape(distro),
            "--cd",
            &escape(local),
        ]);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        cmd
    } else {
        let mut cmd = Command::new(WSL);
        cmd.args(["-d", distro, "--cd", local]);
        #[cfg(windows)]
        cmd.creation_flags(0x00000010); // CREATE_NEW_CONSOLE: GUI host has no console to inherit.
        cmd
    };
    if let Some(remote) = remote {
        let cwd: GuestPosixPath = dir.try_into().expect("directory comes from a validated absolute path");
        let (program, args) = remote.command(Some(&cwd));
        command.args([
            "--exec",
            "/bin/sh",
            "-c",
            r#"export PATH="/usr/local/bin:$HOME/.local/bin:$PATH"
exec "$@""#,
            "lightty",
            program,
        ]);
        for arg in args {
            command.arg(if use_wt { arg.replace(';', r"\;") } else { arg });
        }
    }
    command.current_dir(system_root());
    command
}

pub fn open_terminal(
    distro: &str,
    workspace: &GuestPosixPath,
    selection: Option<&Selection>,
    remote: Option<&PtyRemote>,
) -> io::Result<()> {
    let dir = target_dir(workspace, selection);
    let alias = std::env::var_os("LOCALAPPDATA")
        .map(|p| PathBuf::from(p).join(r"Microsoft\WindowsApps\wt.exe"));
    for exe in alias.into_iter().chain([PathBuf::from("wt.exe")]) {
        match terminal(distro, dir, Some(exe), remote).spawn() {
            Ok(_) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        }
    }
    terminal(distro, dir, None, remote).spawn().map(|_| ())
}

fn windows_path(distro: &str, path: &str) -> io::Result<String> {
    if distro.contains(['"', '\\', '/'])
        || path.contains(['"', '\\'])
        || path.split('/').any(|s| matches!(s, "." | ".."))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Path cannot be mapped to Windows Explorer",
        ));
    }
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    // /mnt/<single-letter-drive>(/...) is a WSL drvfs mount; looping back via \\wsl.localhost\...\mnt\<drive> is denied by Windows, so restore the native drive path.
    if let Some((&"mnt", rest)) = segments.split_first()
        && let Some((&drive, tail)) = rest.split_first()
        && drive.len() == 1
        && drive.as_bytes()[0].is_ascii_alphabetic()
    {
        let letter = drive.as_bytes()[0].to_ascii_uppercase() as char;
        return Ok(if tail.is_empty() {
            format!(r"{letter}:\")
        } else {
            format!(r"{letter}:\{}", tail.join(r"\"))
        });
    }
    Ok(if segments.is_empty() {
        format!(r"\\wsl.localhost\{distro}")
    } else {
        format!(r"\\wsl.localhost\{distro}\{}", segments.join(r"\"))
    })
}

fn explorer_arg(distro: &str, path: &str, is_dir: bool) -> io::Result<String> {
    let win_path = windows_path(distro, path)?;
    Ok(if is_dir {
        // Drive roots like E:\ end with a backslash; omit quotes so Windows command-line parsing does not treat \" as an escaped quote.
        if win_path.ends_with('\\') {
            win_path
        } else {
            format!(r#""{win_path}""#)
        }
    } else {
        format!(r#"/select,"{win_path}""#)
    })
}

pub fn show_in_explorer(distro: &str, path: &GuestPosixPath, is_dir: bool) -> io::Result<()> {
    launch_explorer(explorer_arg(distro, path.as_str(), is_dir)?)
}

pub fn show_download(path: &std::path::Path) -> io::Result<()> {
    launch_explorer(format!(r#"/select,"{}""#, path.display()))
}

fn launch_explorer(arg: String) -> io::Result<()> {
    #[cfg(windows)]
    {
        let mut cmd = Command::new(system_root().join("explorer.exe"));
        cmd.raw_arg(arg);
        cmd.creation_flags(0x08000000);
        cmd.current_dir(system_root()).spawn().map(|_| ())
    }
    #[cfg(not(windows))]
    {
        let _ = arg;
        Err(io::ErrorKind::Unsupported.into())
    }
}

fn web_url(input: &str) -> io::Result<Url> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "Only HTTP or HTTPS URLs are allowed");
    let url = Url::parse(input).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !input
            .get(url.scheme().len()..)
            .is_some_and(|s| s.starts_with("://"))
        || input.contains(['\\', '"'])
        || input.chars().any(char::is_control)
    {
        return Err(invalid());
    }
    Ok(url)
}

pub fn open_external_url(input: &str) -> io::Result<()> {
    let url = web_url(input)?;
    #[cfg(windows)]
    {
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        let address: Vec<_> = url.as_str().encode_utf16().chain([0]).collect();
        // Pointer stays valid for the duration of the call; the sole argument is a validated, normalized URL.
        let code = unsafe {
            ShellExecuteW(
                null_mut(),
                null(),
                address.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            )
        } as isize;
        if code <= 32 {
            return Err(io::Error::other(format!("Failed to launch browser ({code})")));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = url;
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_and_terminal_arguments() {
        let root = GuestPosixPath::try_from("/workspace").unwrap();
        let mut selection = Selection {
            path: "/a b/c;d/e".try_into().unwrap(),
            is_dir: true,
        };
        assert_eq!(target_dir(&root, None), "/workspace");
        assert_eq!(target_dir(&root, Some(&selection)), "/a b/c;d/e");
        selection.is_dir = false;
        let dir = target_dir(&root, Some(&selection));
        assert_eq!(dir, "/a b/c;d");
        assert_eq!(parent("/file"), "/");
        let cmd = terminal("U; 2", dir, Some("wt.exe".into()), None);
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [
                "-w",
                "0",
                "new-tab",
                "--title",
                r"U\; 2 - c\;d",
                WSL,
                "-d",
                r"U\; 2",
                "--cd",
                r"/a b/c\;d"
            ]
        );
        let fallback = terminal("U; 2", dir, None, None);
        assert_eq!(fallback.get_program(), WSL);
        assert_eq!(
            fallback.get_args().collect::<Vec<_>>(),
            ["-d", "U; 2", "--cd", "/a b/c;d"]
        );
    }

    #[test]
    fn remote_uses_local_home_and_separate_host_argument() {
        let mut remote = PtyRemote {
            host: "user@home".to_string().try_into().unwrap(),
            transport: protocol::RemoteTransport::Mosh,
            tmux_session: None,
        };
        for program in ["mosh", "ssh"] {
            let cmd = terminal("U", "/remote/a';b", Some("wt.exe".into()), Some(&remote));
            let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
            assert!(args.windows(3).any(|w| w == ["--cd", "~", "--exec"]));
            assert!(args.contains(&program));
            assert!(args.windows(2).any(|w| w == ["--", "user@home"]));
            assert!(args.last().unwrap().contains(r"\;b"));
            remote.transport = protocol::RemoteTransport::Ssh;
        }
    }

    #[test]
    fn explorer_preserves_spaces_maps_mnt_drives_and_rejects_embedded_quotes() {
        assert_eq!(
            explorer_arg("My WSL", "/", true).unwrap(),
            r#""\\wsl.localhost\My WSL""#
        );
        assert_eq!(
            explorer_arg("My WSL", "/a b,c/", true).unwrap(),
            r#""\\wsl.localhost\My WSL\a b,c""#
        );
        assert_eq!(
            explorer_arg("My WSL", "/a b/c.txt", false).unwrap(),
            r#"/select,"\\wsl.localhost\My WSL\a b\c.txt""#
        );
        assert_eq!(explorer_arg("My WSL", "/mnt/e", true).unwrap(), r"E:\");
        assert_eq!(
            explorer_arg("My WSL", "/mnt/e/workspace/lightty", true).unwrap(),
            r#""E:\workspace\lightty""#
        );
        assert_eq!(
            explorer_arg("My WSL", "/mnt/d/Desktop/a b.txt", false).unwrap(),
            r#"/select,"D:\Desktop\a b.txt""#
        );
        // Multi-character directories like /mnt/wsl are not Windows drive letters and should remain UNC paths.
        assert_eq!(
            explorer_arg("My WSL", "/mnt/wsl/docker", true).unwrap(),
            r#""\\wsl.localhost\My WSL\mnt\wsl\docker""#
        );
        assert!(explorer_arg("U", "/a\"b", false).is_err());
    }

    #[test]
    fn only_http_and_https_open_in_browser() {
        for good in ["http://localhost:1234", "https://example.com/a?x=1&y=2"] {
            assert!(web_url(good).is_ok());
        }
        for bad in [
            "javascript:alert(1)",
            "file:///c:/",
            "http:some.host",
            "http:some.host/path://foo",
            "https://x\n",
            "ms-settings://",
            "//host",
        ] {
            assert!(web_url(bad).is_err());
        }
    }
}
