//! The built app's files: hashed assets, static files, and the page every other path gets.

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use futures_util::TryStreamExt;
use http::header::{
    ACCEPT, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, ETAG, IF_NONE_MATCH, LAST_MODIFIED,
};
use http::{HeaderMap, HeaderValue, Method, Response, StatusCode};
use http_body::Frame;
use http_body_util::{BodyExt, StreamBody};
use percent_encoding::percent_decode_str;
use tokio::fs::File;
use tokio::io::AsyncReadExt;
use tokio_util::io::ReaderStream;

use crate::config::Settings;
use crate::theme::{CSS_PATH, normalize, resolve_inside};
use rakazo_core::body::{Body, empty, full};
use rakazo_core::headers::joined;

const ASSETS_URL: &str = "/assets/";
const READ_CHUNK: usize = 64 * 1024;

fn content_type(file: &Path) -> HeaderValue {
    HeaderValue::from_static(
        match file.extension().and_then(|extension| extension.to_str()) {
            Some("html") => "text/html; charset=utf-8",
            Some("js" | "mjs") => "text/javascript",
            Some("css") => "text/css",
            Some("map" | "json") => "application/json",
            Some("wasm") => "application/wasm",
            Some("woff2") => "font/woff2",
            Some("woff") => "font/woff",
            Some("svg") => "image/svg+xml",
            Some("png") => "image/png",
            Some("jpg") => "image/jpeg",
            Some("webp") => "image/webp",
            Some("ico") => "image/x-icon",
            Some("webmanifest") => "application/manifest+json",
            _ => "application/octet-stream",
        },
    )
}

/// Streams a file in fixed-size pieces, so its size never decides how much memory a request uses.
fn stream(file: File, length: u64) -> Body {
    let pieces = ReaderStream::with_capacity(file.take(length), READ_CHUNK);
    StreamBody::new(pieces.map_ok(Frame::data).map_err(Into::into)).boxed_unsync()
}

/// `decodeURI`: escapes of characters that structure a URL stay escaped.
fn decode_uri(path: &str) -> Option<String> {
    let mut protected = String::with_capacity(path.len());
    let mut rest = path;
    while let Some(at) = rest.find('%') {
        let (before, escape) = rest.split_at(at);
        protected.push_str(before);
        let code = u8::from_str_radix(escape.get(1..3).filter(|hex| is_hex(hex))?, 16).ok()?;
        if b";/?:@&=+$,#".contains(&code) {
            protected.push_str("%25");
            protected.push_str(escape.get(1..3)?);
        } else {
            protected.push_str(escape.get(..3)?);
        }
        rest = escape.get(3..)?;
    }
    protected.push_str(rest);
    percent_decode_str(&protected)
        .decode_utf8()
        .ok()
        .map(std::borrow::Cow::into_owned)
}

fn is_hex(text: &str) -> bool {
    text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// `decodeURIComponent`: a malformed escape is an error rather than itself.
fn decode_component(text: &str) -> Option<String> {
    let mut rest = text;
    while let Some(at) = rest.find('%') {
        rest = rest.get(at + 1..)?;
        if !rest.get(..2).is_some_and(is_hex) {
            return None;
        }
    }
    percent_decode_str(text)
        .decode_utf8()
        .ok()
        .map(std::borrow::Cow::into_owned)
}

struct Found {
    path: PathBuf,
    file: File,
    length: u64,
    modified: SystemTime,
}

async fn open_file(path: PathBuf) -> io::Result<Option<Found>> {
    let missing = |error: io::Error| match error.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory => Ok(None),
        _ => Err(error),
    };
    // Looked at before it is opened: opening something other than a file could wait forever.
    match tokio::fs::metadata(&path).await {
        Ok(stats) if stats.is_file() => {}
        Ok(_) => return Ok(None),
        Err(error) => return missing(error),
    }
    let file = match File::open(&path).await {
        Ok(file) => file,
        Err(error) => return missing(error),
    };
    let stats = file.metadata().await?;
    Ok(Some(Found {
        path,
        file,
        length: stats.len(),
        modified: stats.modified()?,
    }))
}

pub struct Site {
    dist: PathBuf,
    archive: Option<PathBuf>,
    /// The rewritten page, when settings change what the build wrote.
    index: Option<bytes::Bytes>,
}

impl Site {
    pub fn new(dist: PathBuf, archive: Option<PathBuf>, settings: &Settings) -> io::Result<Self> {
        let themed = settings.theme_file.is_some();
        let index = if themed || settings.public_origin.is_some() {
            let mut html = std::fs::read_to_string(dist.join("index.html"))?;
            if themed {
                html = html.replacen(
                    "</head>",
                    &format!("  <link rel=\"stylesheet\" href=\"{CSS_PATH}\" />\n  </head>"),
                    1,
                );
            }
            if let Some(origin) = &settings.public_origin {
                // Link previews ignore a relative image, so the page names it in full.
                html = html.replace(
                    "content=\"/og-image.png\"",
                    &format!("content=\"{origin}/og-image.png\""),
                );
            }
            Some(html.into())
        } else {
            None
        };
        Ok(Self {
            dist,
            archive,
            index,
        })
    }

    async fn dist_file(&self, pathname: &str) -> io::Result<Option<Found>> {
        let Some(decoded) = decode_uri(pathname) else {
            return Ok(None);
        };
        // A trailing slash names a directory, never the file before it.
        if decoded.ends_with('/') {
            return Ok(None);
        }
        // A path that climbs past the root stays at the root, as it does in a browser.
        let clamped = normalize(Path::new(&format!("/{decoded}")));
        match clamped.strip_prefix("/") {
            Ok(relative) => open_file(self.dist.join(relative)).await,
            Err(_) => Ok(None),
        }
    }

    /// A tab from an older deploy asks for hashed chunks this build no longer has. They come from
    /// the archive when it holds them; otherwise 404 instead of the app's page, which the browser
    /// would try to run as a script.
    pub async fn missing_asset(
        &self,
        method: &Method,
        pathname: &str,
    ) -> io::Result<Option<Response<Body>>> {
        let Some(relative) = pathname.strip_prefix(ASSETS_URL) else {
            return Ok(None);
        };
        let relative = decode_component(relative);
        let below = |root: &Path| {
            relative
                .as_deref()
                .and_then(|name| resolve_inside(root, name))
        };
        if let Some(file) = below(&self.dist.join("assets"))
            && tokio::fs::try_exists(&file).await.unwrap_or(false)
        {
            return Ok(None);
        }
        let reads = matches!(*method, Method::GET | Method::HEAD);
        if let Some(archived) = self.archive.as_deref().filter(|_| reads).and_then(below)
            && let Ok(Some(found)) = open_file(archived).await
        {
            let mut response = Response::new(empty());
            let headers = response.headers_mut();
            headers.insert(CONTENT_TYPE, content_type(&found.path));
            headers.insert(CONTENT_LENGTH, found.length.into());
            // The name carries the content hash, so it never changes.
            headers.insert(
                CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            );
            if *method == Method::GET {
                *response.body_mut() = stream(found.file, found.length);
            }
            return Ok(Some(response));
        }
        let mut response = Response::new(full("Not found"));
        *response.status_mut() = StatusCode::NOT_FOUND;
        response
            .headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        Ok(Some(response))
    }

    /// Revalidated on every load by a weak size-and-time tag.
    async fn static_file(
        &self,
        method: &Method,
        pathname: &str,
        headers: &HeaderMap,
    ) -> io::Result<Option<Response<Body>>> {
        if !matches!(*method, Method::GET | Method::HEAD) {
            return Ok(None);
        }
        let Some(found) = self.dist_file(pathname).await? else {
            return Ok(None);
        };
        let millis = found
            .modified
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .saturating_add(Duration::from_micros(500))
            .as_millis();
        let rounded = Duration::from_millis(u64::try_from(millis).unwrap_or_default());
        let tag = format!("W/\"{}-{millis}\"", found.length);
        let mut response = Response::new(empty());
        if joined(headers, IF_NONE_MATCH).as_deref() == Some(&tag) {
            *response.status_mut() = StatusCode::NOT_MODIFIED;
            return Ok(Some(response));
        }
        let headers = response.headers_mut();
        headers.insert(CONTENT_LENGTH, found.length.into());
        headers.insert(CONTENT_TYPE, content_type(&found.path));
        let modified = httpdate::fmt_http_date(SystemTime::UNIX_EPOCH + rounded);
        if let (Ok(modified), Ok(tag)) = (modified.parse(), tag.parse()) {
            headers.insert(LAST_MODIFIED, modified);
            headers.insert(ETAG, tag);
        }
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        if *method == Method::GET {
            *response.body_mut() = stream(found.file, found.length);
        }
        Ok(Some(response))
    }

    /// The path a page request with no file of its own is answered from.
    async fn page_path(
        &self,
        method: &Method,
        url: &str,
        headers: &HeaderMap,
    ) -> io::Result<Option<String>> {
        let accepts_page = joined(headers, ACCEPT).is_none_or(|accept| {
            accept.is_empty() || accept.contains("text/html") || accept.contains("*/*")
        });
        if !matches!(*method, Method::GET | Method::HEAD) || url == "/favicon.ico" || !accepts_page
        {
            return Ok(None);
        }
        let pathname = path_of(url);
        let candidate = if pathname.ends_with(".html") {
            pathname.to_owned()
        } else if pathname.ends_with('/') {
            format!("{pathname}index.html")
        } else {
            format!("{pathname}.html")
        };
        let own = self.dist_file(&candidate).await?.is_some();
        Ok(Some(if own { candidate } else { "/index.html".into() }))
    }

    /// Everything after the proxies: a file, else the app's page, else 404.
    pub async fn respond(
        &self,
        method: &Method,
        url: &str,
        headers: &HeaderMap,
    ) -> io::Result<Response<Body>> {
        if let Some(response) = self.static_file(method, path_of(url), headers).await? {
            return Ok(response);
        }
        let resolved = self.page_path(method, url, headers).await?;
        let pathname = resolved.as_deref().unwrap_or_else(|| path_of(url));
        if let Some(index) = &self.index
            && pathname == "/index.html"
            && joined(headers, "sec-fetch-dest").as_deref() != Some("script")
        {
            let head = *method == Method::HEAD;
            let mut response = Response::new(if head { empty() } else { full(index.clone()) });
            let headers = response.headers_mut();
            headers.insert(
                CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            );
            headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            return Ok(response);
        }
        if let Some(response) = self.static_file(method, pathname, headers).await? {
            return Ok(response);
        }
        let mut response = Response::new(empty());
        *response.status_mut() = StatusCode::NOT_FOUND;
        Ok(response)
    }
}

pub fn path_of(url: &str) -> &str {
    url.split('?').next().unwrap_or(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_paths_as_node_does() {
        assert_eq!(decode_uri("/a%20b%C3%A9").as_deref(), Some("/a bé"));
        assert_eq!(decode_uri("/a%2Fb%2f").as_deref(), Some("/a%2Fb%2f"));
        assert_eq!(decode_uri("/%252e").as_deref(), Some("/%2e"));
        for bad in ["/%", "/%2", "/%zz", "/%ff", "/%+1"] {
            assert_eq!(decode_uri(bad), None, "{bad}");
            assert_eq!(decode_component(bad), None, "{bad}");
        }
    }

    #[test]
    fn never_resolves_outside_the_folder() {
        let root = Path::new("/srv/dist");
        assert_eq!(resolve_inside(root, "a/../b.js"), Some(root.join("b.js")));
        for bad in [
            "../x",
            "../dist-other/x",
            "a/../../x",
            "/etc/passwd",
            "",
            ".",
            "a/..",
        ] {
            assert_eq!(resolve_inside(root, bad), None, "{bad}");
        }
    }
}
