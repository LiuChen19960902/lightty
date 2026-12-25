use crate::pty::{LOCAL_BIN, search_path};
use protocol::{HelperResponse, SshHostInfo, SshTarget};
use rustix::fs::{Access, access};
use std::{collections::BTreeMap, env, fs, path::Path};

fn forge(name: &str) -> bool {
    matches!(
        name.trim_end_matches('.').to_ascii_lowercase().as_str(),
        "github.com" | "gitee.com" | "gitlab.com"
    )
}

#[derive(Default)]
struct Config {
    hosts: BTreeMap<String, SshHostInfo>,
    current: Vec<String>,
}

impl Config {
    fn include(&mut self, home: &Path, pattern: &str) {
        if pattern.contains("**") {
            return;
        }
        let pattern = if let Some(s) = pattern.strip_prefix("~/") {
            home.join(s)
        } else {
            home.join(".ssh").join(pattern)
        };
        let Some(pattern) = pattern.to_str() else {
            return;
        };
        let Ok(paths) = glob::glob(pattern) else {
            return;
        };
        for path in paths.flatten() {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            // Prevent broad Include globs from reading private keys, credentials, or SSH state files.
            let lower = name.to_ascii_lowercase();
            if lower.starts_with("id_")
                || lower.starts_with(".")
                || lower.contains("private")
                || lower.contains("token")
                || lower.contains("passwd")
                || lower == "shadow"
                || lower == "environment"
                || lower.contains("rsa")
                || lower.contains("ed25519")
                || lower.contains("key")
                || lower.contains("identity")
                || lower.contains("credential")
                || lower.contains("password")
                || lower.contains("secret")
                || lower.starts_with("known_hosts")
                || lower.ends_with(".pem")
                || lower.ends_with(".pub")
                || lower.ends_with(".p12")
                || lower.ends_with(".ppk")
            {
                continue;
            }
            let ssh = home.join(".ssh");
            let config_dir = path.parent().is_some_and(|dir| {
                (dir.starts_with(&ssh)
                    && dir != ssh
                    && !dir
                        .components()
                        .any(|p| p == std::path::Component::ParentDir))
                    || dir.ends_with("ssh_config.d")
            });
            let named_config = lower.starts_with("config")
                || lower.starts_with("ssh_config")
                || lower.starts_with("hosts")
                || lower.ends_with(".conf")
                || lower.ends_with(".config")
                || lower.ends_with(".cfg");
            if named_config
                || config_dir
                || (path.parent() == Some(&ssh) && !pattern.contains(['*', '?', '[']))
            {
                self.parse(home, &path, false);
            }
        }
    }

    fn parse(&mut self, home: &Path, path: &Path, includes: bool) {
        if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() <= 1024 * 1024) {
            return;
        }
        let Ok(text) = fs::read_to_string(path) else {
            return;
        };
        for line in text.lines().map(str::trim) {
            let Some((key, rest)) = line.split_once(|c: char| c == '=' || c.is_whitespace()) else {
                continue;
            };
            let value = rest.trim_start().trim_start_matches('=').trim_start();
            let key = key.to_ascii_lowercase();
            if !matches!(
                key.as_str(),
                "host" | "user" | "port" | "hostname" | "match" | "include"
            ) {
                continue;
            }
            let Some(values) = shlex::split(value) else {
                continue;
            };
            match key.as_str() {
                "host" => {
                    self.current.clear();
                    for name in values {
                        let Ok(alias) = SshTarget::try_from(name) else {
                            continue;
                        };
                        let key = alias.as_str().to_ascii_lowercase();
                        if forge(&key) || key.starts_with("git@") {
                            continue;
                        }
                        self.hosts.entry(key.clone()).or_insert(SshHostInfo {
                            alias,
                            user: None,
                            port: None,
                        });
                        self.current.push(key);
                    }
                }
                "match" => self.current.clear(),
                "include" if includes => {
                    for pattern in values {
                        self.include(home, &pattern)
                    }
                }
                "user" | "port" | "hostname" => {
                    let Some(value) = values.first() else {
                        continue;
                    };
                    for key_name in &self.current {
                        if (key == "user" && value.eq_ignore_ascii_case("git"))
                            || (key == "hostname" && forge(value))
                        {
                            self.hosts.remove(key_name);
                        } else if let Some(host) = self.hosts.get_mut(key_name) {
                            if key == "user" && host.user.is_none() {
                                host.user = Some(value.clone())
                            }
                            if key == "port" && host.port.is_none() {
                                host.port = value.parse().ok().filter(|p| *p > 0)
                            }
                        }
                    }
                }
                _ => (),
            }
        }
    }
}

pub fn discover() -> HelperResponse {
    let home = env::home_dir().unwrap_or_else(|| "/".into());
    let mut config = Config::default();
    config.parse(&home, &home.join(".ssh/config"), true);
    let mosh_available = search_path(Path::new(LOCAL_BIN), &home).is_ok_and(|path| {
        env::split_paths(&path)
            .map(|dir| dir.join("mosh"))
            .any(|p| p.is_file() && access(&p, Access::EXEC_OK).is_ok())
    });
    HelperResponse::SshHosts {
        hosts: config.hosts.into_values().collect(),
        mosh_available,
    }
}
