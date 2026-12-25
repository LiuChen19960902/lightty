/// Embedded static frontend assets for the usage and audit dashboard (compiled into lightty.exe with no external file dependencies).
pub fn get(rel_path: &str) -> Option<(&'static [u8], &'static str)> {
    match rel_path {
        "" | "index.html" | "inspector.html" => Some((
            include_bytes!("../usage-web/inspector.html"),
            "text/html; charset=utf-8",
        )),
        "inspector.css" => Some((
            include_bytes!("../usage-web/inspector.css"),
            "text/css; charset=utf-8",
        )),
        "inspector.js" => Some((
            include_bytes!("../usage-web/inspector.js"),
            "text/javascript; charset=utf-8",
        )),
        "root-tokens.css" => Some((
            include_bytes!("../usage-web/root-tokens.css"),
            "text/css; charset=utf-8",
        )),
        "root-tokens.js" => Some((
            include_bytes!("../usage-web/root-tokens.js"),
            "text/javascript; charset=utf-8",
        )),
        "shared/tokens.css" => Some((
            include_bytes!("../usage-web/shared/tokens.css"),
            "text/css; charset=utf-8",
        )),
        "shared/tz.js" => Some((
            include_bytes!("../usage-web/shared/tz.js"),
            "text/javascript; charset=utf-8",
        )),
        "shared/i18n.js" => Some((
            include_bytes!("../usage-web/shared/i18n.js"),
            "text/javascript; charset=utf-8",
        )),
        "shared/motion.js" => Some((
            include_bytes!("../usage-web/shared/motion.js"),
            "text/javascript; charset=utf-8",
        )),
        "shared/agent-icons.js" => Some((
            include_bytes!("../usage-web/shared/agent-icons.js"),
            "text/javascript; charset=utf-8",
        )),
        _ => None,
    }
}
