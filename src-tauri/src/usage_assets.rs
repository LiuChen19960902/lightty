/// 内嵌的用量与审计看板前端静态资源（编译期打包进 lightty.exe，无外部文件依赖）。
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
