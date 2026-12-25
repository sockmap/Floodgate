include!(concat!(env!("OUT_DIR"), "/assets.rs"));

pub struct Asset {
    pub content_type: &'static str,
    pub bytes: &'static [u8],
    pub immutable: bool,
}

pub fn find(path: &str) -> Option<Asset> {
    let wanted = if path == "/" { "/index.html" } else { path };
    FILES
        .iter()
        .find(|(name, _)| *name == wanted)
        .map(|(name, bytes)| Asset {
            content_type: content_type(name),
            bytes,
            immutable: name.starts_with("/assets/"),
        })
}

fn content_type(name: &str) -> &'static str {
    match name.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        _ => "application/octet-stream",
    }
}
