use protocol::{GitChangeItem, GitDiffOutcome, GitStatusOutcome, GuestPosixPath, HelperError};
use std::{
    io,
    path::{Component, Path},
    process::{Command, Stdio},
};

const MAX_STATUS_ENTRIES: usize = 1000;
const MAX_DIFF_BYTES: usize = 512 * 1024;

fn git(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null());
    cmd
}

fn clean_rel_path(rel_path: &str) -> Result<&str, HelperError> {
    if rel_path.is_empty() || rel_path.contains('\0') {
        return Err(HelperError::Io {
            message: "invalid repository relative path".into(),
        });
    }
    let path = Path::new(rel_path);
    if path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
    {
        return Err(HelperError::Io {
            message: "relative path must stay within repository root".into(),
        });
    }
    Ok(rel_path)
}

fn parse_branch(header: &str) -> Option<String> {
    let body = header.strip_prefix("## ")?.trim();
    if let Some(rest) = body.strip_prefix("No commits yet on ") {
        return Some(rest.trim().to_owned());
    }
    if let Some(rest) = body.strip_prefix("Initial commit on ") {
        return Some(rest.trim().to_owned());
    }
    if body.starts_with("HEAD (") {
        return Some("HEAD (detached)".to_owned());
    }
    let name = body.split("...").next().unwrap_or(body).trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_owned())
    }
}

fn join_repo_path(repo_root: &str, rel_path: &str) -> Option<GuestPosixPath> {
    let full = if repo_root == "/" {
        format!("/{rel_path}")
    } else {
        format!("{}/{rel_path}", repo_root.trim_end_matches('/'))
    };
    GuestPosixPath::try_from(full).ok()
}

pub fn status(path: &GuestPosixPath) -> Result<GitStatusOutcome, HelperError> {
    let dir = Path::new(path.as_str());
    let top = match git(dir)
        .args(["rev-parse", "--show-toplevel"])
        .output()
    {
        Ok(out) if out.status.success() => out,
        Ok(_) => {
            return Ok(GitStatusOutcome {
                is_repo: false,
                repo_root: None,
                branch: None,
                entries: vec![],
                truncated: false,
            });
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(GitStatusOutcome {
                is_repo: false,
                repo_root: None,
                branch: None,
                entries: vec![],
                truncated: false,
            });
        }
        Err(e) => {
            return Err(HelperError::Io {
                message: format!("failed to run git: {e}"),
            });
        }
    };

    let root_str = String::from_utf8_lossy(&top.stdout).trim().to_owned();
    let repo_root = GuestPosixPath::try_from(root_str.clone()).map_err(|msg| HelperError::Io {
        message: msg.into(),
    })?;

    let out = git(Path::new(&root_str))
        .args(["status", "--porcelain=v1", "-z", "-unormal", "--branch"])
        .output()
        .map_err(|e| HelperError::Io {
            message: format!("failed to read git status: {e}"),
        })?;
    if !out.status.success() {
        return Err(HelperError::Io {
            message: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        });
    }

    let mut tokens = out.stdout.split(|&b| b == 0).peekable();
    let mut branch = None;
    let mut entries = Vec::new();
    let mut truncated = false;

    while let Some(raw) = tokens.next() {
        if raw.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(raw);
        if text.starts_with("## ") {
            branch = parse_branch(&text);
            continue;
        }
        if raw.len() < 4 || raw[2] != b' ' {
            continue;
        }
        let x = raw[0] as char;
        let y = raw[1] as char;
        let rel_path = String::from_utf8_lossy(&raw[3..]).into_owned();
        // In -z mode, rename/copy entries are immediately followed by the original path token.
        let old_rel_path = if matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C') {
            tokens
                .next()
                .filter(|b| !b.is_empty())
                .map(|b| String::from_utf8_lossy(b).into_owned())
        } else {
            None
        };
        if entries.len() >= MAX_STATUS_ENTRIES {
            truncated = true;
            continue;
        }
        let Some(full_path) = join_repo_path(&root_str, &rel_path) else {
            continue;
        };
        entries.push(GitChangeItem {
            path: full_path,
            rel_path,
            index_status: x.to_string(),
            worktree_status: y.to_string(),
            old_rel_path,
        });
    }

    Ok(GitStatusOutcome {
        is_repo: true,
        repo_root: Some(repo_root),
        branch,
        entries,
        truncated,
    })
}

pub fn diff(
    repo_root: &GuestPosixPath,
    rel_path: &str,
    staged: bool,
    untracked: bool,
) -> Result<GitDiffOutcome, HelperError> {
    let rel = clean_rel_path(rel_path)?;
    let root = Path::new(repo_root.as_str());
    let mut cmd = git(root);
    if untracked {
        cmd.args([
            "diff",
            "--no-index",
            "--no-color",
            "--unified=3",
            "--",
            "/dev/null",
            rel,
        ]);
    } else if staged {
        cmd.args([
            "diff",
            "--cached",
            "--no-color",
            "--unified=3",
            "--",
            rel,
        ]);
    } else {
        cmd.args(["diff", "--no-color", "--unified=3", "--", rel]);
    }

    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| HelperError::Io {
            message: format!("failed to start git diff: {e}"),
        })?;
    let mut stdout = child.stdout.take().unwrap();
    let mut buf = Vec::new();
    let mut truncated = false;
    let mut chunk = [0u8; 16384];
    loop {
        use std::io::Read;
        let n = stdout.read(&mut chunk).map_err(|e| HelperError::Io {
            message: format!("failed to read git diff: {e}"),
        })?;
        if n == 0 {
            break;
        }
        let room = (MAX_DIFF_BYTES + 1).saturating_sub(buf.len());
        buf.extend_from_slice(&chunk[..n.min(room)]);
        if buf.len() > MAX_DIFF_BYTES {
            truncated = true;
            buf.truncate(MAX_DIFF_BYTES);
            let _ = child.kill();
            break;
        }
    }
    let status = child.wait().map_err(|e| HelperError::Io {
        message: format!("failed waiting for git diff: {e}"),
    })?;
    // `git diff --no-index` exits with code 1 when differences exist; deliberate truncation kill is also normal.
    let ok = truncated || status.success() || (untracked && status.code() == Some(1));
    if !ok {
        let mut err = String::new();
        if let Some(mut stderr) = child.stderr.take() {
            use std::io::Read;
            let _ = stderr.read_to_string(&mut err);
        }
        let stderr = err.trim().to_owned();
        return Err(HelperError::Io {
            message: if stderr.is_empty() {
                format!("git diff failed ({status})")
            } else {
                stderr
            },
        });
    }

    let text = String::from_utf8_lossy(&buf).into_owned();
    let is_binary = text.lines().any(|line| {
        (line.starts_with("Binary files ") && line.ends_with(" differ")) || line == "GIT binary patch"
    });
    Ok(GitDiffOutcome {
        diff: text,
        is_binary,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn run_git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .status()
            .unwrap();
        assert!(status.success(), "git {:?} failed", args);
    }

    #[test]
    fn non_repo_returns_is_repo_false() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let path = GuestPosixPath::try_from(dir.path().to_str().unwrap()).unwrap();
        let res = status(&path).unwrap();
        assert!(!res.is_repo);
        assert!(res.entries.is_empty());
    }

    #[test]
    fn status_and_diff_handle_modified_staged_untracked_and_utf8_names() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let p = dir.path();
        run_git(p, &["init", "-b", "main"]);
        fs::write(p.join("alpha.txt"), "line1\nline2\n").unwrap();
        fs::write(p.join("caf\u{00E9} file.txt"), "old\n").unwrap();
        run_git(p, &["add", "."]);
        run_git(p, &["commit", "-m", "init"]);

        // 1. Modify tracked file in worktree
        fs::write(p.join("alpha.txt"), "line1\nline2-changed\nline3\n").unwrap();
        // 2. Modify and stage non-ASCII filename with space
        fs::write(p.join("caf\u{00E9} file.txt"), "old\nnew-staged\n").unwrap();
        run_git(p, &["add", "caf\u{00E9} file.txt"]);
        // 3. Create untracked file
        fs::write(p.join("fresh.rs"), "fn main() {}\n").unwrap();

        let root = GuestPosixPath::try_from(p.to_str().unwrap()).unwrap();
        let st = status(&root).unwrap();
        assert!(st.is_repo);
        assert_eq!(st.branch.as_deref(), Some("main"));
        assert_eq!(st.repo_root.as_ref(), Some(&root));
        assert_eq!(st.entries.len(), 3);

        let d_work = diff(&root, "alpha.txt", false, false).unwrap();
        assert!(d_work.diff.contains("-line2") && d_work.diff.contains("+line2-changed"));
        assert!(!d_work.is_binary && !d_work.truncated);

        let d_staged = diff(&root, "caf\u{00E9} file.txt", true, false).unwrap();
        assert!(d_staged.diff.contains("+new-staged"));

        let d_untracked = diff(&root, "fresh.rs", false, true).unwrap();
        assert!(d_untracked.diff.contains("+fn main() {}"));

        // Out-of-bounds relative path must be rejected
        assert!(diff(&root, "../etc/passwd", false, false).is_err());
    }
}
