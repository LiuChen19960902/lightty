use crate::GuestPosixPath;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct SshTarget(String);

impl TryFrom<String> for SshTarget {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let s = value.trim();
        if s.len() > 128
            || s.matches('@').count() > 1
            || s.split('@')
                .any(|part| part.is_empty() || part.starts_with('-'))
            || !s
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._@-".contains(&b))
        {
            return Err("Enter a valid SSH alias or user@host (up to 128 ASCII characters)");
        }
        Ok(Self(s.to_owned()))
    }
}

impl SshTarget {
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn target(&self, distro: &str) -> String {
        format!("ssh://{distro}/{}", self.0)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SshHostInfo {
    pub alias: SshTarget,
    pub user: Option<String>,
    pub port: Option<u16>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteTransport {
    Mosh,
    Ssh,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct TmuxSession(String);

impl TryFrom<String> for TmuxSession {
    type Error = &'static str;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        if !(1..=64).contains(&s.len())
            || !s
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        {
            return Err("tmux session name must be 1-64 ASCII letters, digits, hyphens, or underscores");
        }
        Ok(Self(s))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PtyRemote {
    pub host: SshTarget,
    pub transport: RemoteTransport,
    pub tmux_session: Option<TmuxSession>,
}

pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

impl PtyRemote {
    pub fn command(&self, cwd: Option<&GuestPosixPath>) -> (&'static str, Vec<String>) {
        let mut script = match cwd {
            Some(dir) => format!(
                "cd {} 2>/dev/null || cd \"$HOME\" || exit 1\n",
                shell_quote(dir.as_str())
            ),
            None => "cd \"$HOME\" || exit 1\n".to_owned(),
        };
        if let Some(session) = &self.tmux_session {
            script.push_str(&format!(r#"if command -v tmux >/dev/null 2>&1; then exec tmux new-session -A -s '{}' -c "$PWD"; fi
"#,session.0));
        }
        script.push_str(r#"exec "${SHELL:-/bin/sh}" -l"#);
        let host = self.host.0.clone();
        match self.transport {
            // Mosh 1.4 inserts `--` on the server side; passing a second one is treated as an executable name.
            RemoteTransport::Mosh => (
                "mosh",
                vec!["--".into(), host, "sh".into(), "-c".into(), script],
            ),
            RemoteTransport::Ssh => (
                "ssh",
                vec![
                    "-t".into(),
                    "--".into(),
                    host,
                    format!("sh -c {}", shell_quote(&script)),
                ],
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_options_and_malformed_ssh_or_tmux_targets() {
        for s in [
            "",
            " -x",
            "-oProxyCommand=bad",
            "home:22",
            "@h",
            "u@",
            "u@-h",
            "u@a@b",
            "a/b",
            "a b",
            "a;id",
            "caf\u{00E9}",
            &"a".repeat(129),
        ] {
            assert!(SshTarget::try_from(s.to_string()).is_err(), "{s}");
        }
        for s in ["home", "u_0@test.domain-x", "127.0.0.1", &"x".repeat(128)] {
            assert_eq!(SshTarget::try_from(format!(" {s} ")).unwrap().as_str(), s);
        }
        for s in ["", "foo.bar", "a b", "a';id", &"x".repeat(65)] {
            assert!(TmuxSession::try_from(s.to_string()).is_err());
        }
    }

    #[test]
    fn remote_spawn_round_trip_and_legacy_local_spawn() {
        use crate::HelperRequest;
        let old = serde_json::json!({"op":"pty_spawn","cwd":null,"cols":80,"rows":24});
        assert!(matches!(
            serde_json::from_value::<HelperRequest>(old.clone()).unwrap(),
            HelperRequest::PtySpawn { remote: None, .. }
        ));
        for transport in ["mosh", "ssh"] {
            let mut input = old.clone();
            input["remote"] =
                serde_json::json!({"host":"home","transport":transport,"tmux_session":"home-2"});
            let req: HelperRequest = serde_json::from_value(input.clone()).unwrap();
            assert_eq!(serde_json::to_value(req).unwrap(), input);
            input["remote"]["host"] = "-oProxyCommand=bad".into();
            assert!(serde_json::from_value::<HelperRequest>(input).is_err());
        }
    }
}
