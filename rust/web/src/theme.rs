//! Serves `RAKAZO_THEME`'s stylesheet and font files. Mirrors `apps/web/server/instance-theme.ts`.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use http::header::{CACHE_CONTROL, CONTENT_TYPE};
use http::{HeaderValue, Response};
use regex::Regex;
use serde_json::{Map, Value};

use rakazo_core::body::{Body, full};
use rakazo_core::logging::Logger;

pub const CSS_PATH: &str = "/instance-theme.css";
pub const FONT_PATH: &str = "/instance-theme/font/";
/// The generated palette, which names every token a theme may set.
const TOKENS_CSS: &str = include_str!("../../../packages/ui-tokens/src/tokens.css");

struct Patterns {
    color: Regex,
    /// Font stacks only: names, quotes, commas and spaces. No url(), braces or semicolons.
    font_stack: Regex,
    family: Regex,
    weight: Regex,
    length: Regex,
}

impl Patterns {
    fn new() -> Result<Self, regex::Error> {
        Ok(Self {
            color: Regex::new(
                r"^#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$",
            )?,
            font_stack: Regex::new(r#"^[0-9A-Za-z_\s"',-]+$"#)?,
            family: Regex::new(r"^[0-9A-Za-z_ -]+$")?,
            weight: Regex::new(r"^[0-9]{3}(?: [0-9]{3})?$")?,
            length: Regex::new(r"^[0-9]+(?:\.[0-9]+)?(?:px|rem)$")?,
        })
    }
}

#[derive(Debug)]
struct Font {
    family: String,
    file: PathBuf,
    extension: String,
    weight: Option<String>,
}

fn font_type(extension: &str) -> Option<(&'static str, &'static str)> {
    match extension {
        "woff2" => Some(("woff2", "font/woff2")),
        "woff" => Some(("woff", "font/woff")),
        "ttf" => Some(("truetype", "font/ttf")),
        "otf" => Some(("opentype", "font/otf")),
        _ => None,
    }
}

#[derive(Debug)]
struct Theme {
    css: String,
    fonts: Vec<Font>,
}

fn css_variable(token: &str) -> String {
    token.chars().fold(String::from("--"), |mut name, letter| {
        if letter.is_ascii_uppercase() {
            name.push('-');
        }
        name.push(letter.to_ascii_lowercase());
        name
    })
}

fn is_token(name: &str) -> bool {
    let variable = css_variable(name);
    // The palette also lists the corner size, which a theme sets through `radius`.
    name.bytes().all(|byte| byte.is_ascii_alphanumeric())
        && name != "radius"
        && TOKENS_CSS.lines().any(|line| {
            line.trim_start()
                .split_once(':')
                .is_some_and(|(declared, _)| declared == variable)
        })
}

fn palette(value: Option<&Value>, name: &str, patterns: &Patterns) -> Result<Vec<String>, String> {
    let entries: Vec<(String, &Value)> = match value {
        None => return Ok(Vec::new()),
        Some(Value::Object(entries)) => entries
            .iter()
            .map(|(key, color)| (key.clone(), color))
            .collect(),
        Some(Value::Array(entries)) => entries
            .iter()
            .enumerate()
            .map(|(index, color)| (index.to_string(), color))
            .collect(),
        Some(_) => return Err(format!("{name} must be an object")),
    };
    entries
        .into_iter()
        .map(|(key, color)| {
            if !is_token(&key) {
                return Err(format!("{name}.{key} is not a token"));
            }
            color
                .as_str()
                .filter(|color| patterns.color.is_match(color))
                .map(|color| format!("  {}: {color};", css_variable(&key)))
                .ok_or_else(|| format!("{name}.{key} must be a hex color"))
        })
        .collect()
}

fn matching(
    value: Option<&Value>,
    pattern: &Regex,
    problem: impl Fn() -> String,
) -> Result<Option<String>, String> {
    match value {
        None => Ok(None),
        Some(Value::String(text)) if pattern.is_match(text) => Ok(Some(text.clone())),
        Some(_) => Err(problem()),
    }
}

/// Removes `.` and `..` without touching the disk; `..` at the root stays at the root.
pub fn normalize(path: &Path) -> PathBuf {
    let mut normal = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => drop(normal.pop()),
            Component::CurDir => {}
            kept => normal.push(kept),
        }
    }
    normal
}

/// `file` against `dir`, which is absolute and normal, when it names something below `dir`.
pub fn resolve_inside(dir: &Path, file: &str) -> Option<PathBuf> {
    let resolved = normalize(&dir.join(file));
    (resolved != dir && resolved.starts_with(dir)).then_some(resolved)
}

/// Font files resolve against the theme file's folder, so a theme and its fonts mount together.
fn font_files(value: Option<&Value>, dir: &Path, patterns: &Patterns) -> Result<Vec<Font>, String> {
    let entries = match value {
        None => return Ok(Vec::new()),
        Some(Value::Array(entries)) => entries,
        Some(_) => return Err("fonts.files must be a list".into()),
    };
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let at = format!("fonts.files[{index}]");
            let family = matching(entry.get("family"), &patterns.family, || {
                format!("{at}.family must be a font name")
            })?
            .ok_or_else(|| format!("{at}.family must be a font name"))?;
            let wrong_file = || format!("{at}.file must be a .woff2, .woff, .ttf or .otf file");
            let file = entry
                .get("file")
                .and_then(Value::as_str)
                .ok_or_else(wrong_file)?;
            let extension = Path::new(file)
                .extension()
                .map(|extension| extension.to_string_lossy().to_lowercase())
                .filter(|extension| font_type(extension).is_some())
                .ok_or_else(wrong_file)?;
            let weight = matching(entry.get("weight"), &patterns.weight, || {
                format!("{at}.weight must look like \"400\" or \"100 900\"")
            })?;
            let file = resolve_inside(dir, file)
                .ok_or_else(|| format!("{at}.file must be inside the theme's folder"))?;
            Ok(Font {
                family,
                file,
                extension,
                weight,
            })
        })
        .collect()
}

fn block(selector: &str, lines: &[String]) -> Option<String> {
    (!lines.is_empty()).then(|| format!("{selector} {{\n{}\n}}", lines.join("\n")))
}

fn parse(source: &str, dir: &Path) -> Result<Theme, String> {
    let patterns = Patterns::new().map_err(|error| error.to_string())?;
    let raw: Value = serde_json::from_str(source).map_err(|error| error.to_string())?;
    let empty = Map::new();
    let fields = match &raw {
        Value::Object(fields) => fields,
        Value::Array(entries) if entries.is_empty() => &empty,
        _ => return Err("theme must be an object".into()),
    };
    if let Some(unknown) = fields
        .keys()
        .find(|key| !matches!(key.as_str(), "dark" | "light" | "fonts" | "radius"))
    {
        return Err(format!("{unknown} is not a theme field"));
    }
    let radius = matching(fields.get("radius"), &patterns.length, || {
        "radius must look like \"12px\" or \"0.5rem\"".into()
    })?;
    let dark = palette(fields.get("dark"), "dark", &patterns)?;
    let light = palette(fields.get("light"), "light", &patterns)?;
    let font = |name: &str| fields.get("fonts").and_then(|fonts| fonts.get(name));
    let stack = |name: &str| {
        matching(font(name), &patterns.font_stack, || {
            format!("fonts.{name} must be a font-family list")
        })
    };
    let root: Vec<String> = [
        ("--font-sans", stack("sans")?),
        ("--font-mono", stack("mono")?),
        ("--radius", radius),
    ]
    .into_iter()
    .filter_map(|(name, value)| value.map(|value| format!("  {name}: {value};")))
    .collect();
    let fonts = font_files(font("files"), dir, &patterns)?;
    let mut blocks: Vec<String> = Vec::new();
    for (index, font) in fonts.iter().enumerate() {
        let format = font_type(&font.extension).map_or("", |(format, _)| format);
        let mut lines = vec![
            format!("  font-family: \"{}\";", font.family),
            format!(
                "  src: url(\"{FONT_PATH}{index}.{}\") format(\"{format}\");",
                font.extension
            ),
        ];
        lines.extend(
            font.weight
                .iter()
                .map(|weight| format!("  font-weight: {weight};")),
        );
        lines.push("  font-display: swap;".into());
        blocks.extend(block("@font-face", &lines));
    }
    // `html[...]` outranks the token blocks' `:root, [data-theme]`.
    blocks.extend(block("html:root", &root));
    blocks.extend(block("html[data-theme=\"dark\"]", &dark));
    blocks.extend(block("html[data-theme=\"light\"]", &light));
    Ok(Theme {
        css: blocks.join("\n\n"),
        fonts,
    })
}

/// Size and change time: unlike the modified time, a copy cannot set the change time back.
type Stamp = (u64, i64, i64);

fn stamp(stats: &fs::Metadata) -> Stamp {
    use std::os::unix::fs::MetadataExt;
    (stats.len(), stats.ctime(), stats.ctime_nsec())
}

pub struct ThemeFiles {
    file: PathBuf,
    log: Logger,
    parsed: Mutex<Option<(Stamp, Arc<Theme>)>>,
}

impl ThemeFiles {
    pub fn new(file: PathBuf, log: Logger) -> Self {
        Self {
            file,
            log,
            parsed: Mutex::new(None),
        }
    }

    fn dir(&self) -> Result<PathBuf, String> {
        let file = std::path::absolute(&self.file).map_err(|error| error.to_string())?;
        normalize(&file)
            .parent()
            .map(Path::to_owned)
            .ok_or_else(|| "the theme has no folder".into())
    }

    /// The file is read again only when it changed, so a self-hoster sees edits on reload.
    fn load(&self) -> Result<Arc<Theme>, String> {
        let stamp = stamp(&fs::metadata(&self.file).map_err(|error| error.to_string())?);
        let mut parsed = self.parsed.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((known, theme)) = parsed.as_ref()
            && *known == stamp
        {
            return Ok(theme.clone());
        }
        let source = fs::read_to_string(&self.file).map_err(|error| error.to_string())?;
        let theme = Arc::new(parse(&source, &self.dir()?)?);
        *parsed = Some((stamp, theme.clone()));
        Ok(theme)
    }

    fn warn(&self, reason: String) {
        self.log
            .warn("web.instance_theme_ignored", &[("reason", reason.into())]);
    }

    fn css(&self) -> String {
        match self.load() {
            Ok(theme) => theme.css.clone(),
            Err(reason) => {
                self.warn(reason);
                String::new()
            }
        }
    }

    /// Only indexes into the theme's own list are served, never a path from the URL.
    fn font(&self, index: usize) -> Result<Option<(Vec<u8>, &'static str)>, String> {
        let theme = self.load()?;
        let Some(font) = theme.fonts.get(index) else {
            return Ok(None);
        };
        let text = |error: std::io::Error| error.to_string();
        // A symlink in the theme folder must not reach outside it either.
        let dir = fs::canonicalize(self.dir()?).map_err(text)?;
        let real = fs::canonicalize(&font.file).map_err(text)?;
        if !real.starts_with(&dir) || real == dir {
            return Err(format!(
                "{} is outside the theme's folder",
                font.file.display()
            ));
        }
        let mime = font_type(&font.extension).map_or("", |(_, mime)| mime);
        Ok(Some((fs::read(real).map_err(text)?, mime)))
    }

    /// The theme's answer to a path, or none when the path is not the theme's.
    pub async fn respond(self: &Arc<Self>, pathname: &str) -> Option<Response<Body>> {
        let theme = self.clone();
        let (body, mime): (Vec<u8>, _) = if pathname == CSS_PATH {
            let css = tokio::task::spawn_blocking(move || theme.css())
                .await
                .ok()?;
            (css.into_bytes(), "text/css; charset=utf-8")
        } else {
            let index = leading_index(pathname.strip_prefix(FONT_PATH)?)?;
            match tokio::task::spawn_blocking(move || theme.font(index))
                .await
                .ok()?
            {
                Ok(font) => font?,
                Err(reason) => {
                    self.warn(reason);
                    return None;
                }
            }
        };
        let mut response = Response::new(full(body));
        let headers = response.headers_mut();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(mime));
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        Some(response)
    }
}

/// The number a font's URL starts with; the rest is its extension.
fn leading_index(name: &str) -> Option<usize> {
    let digits = name
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(name.len());
    name.get(..digits)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_a_theme_and_refuses_anything_that_could_inject_css() {
        let theme = parse(
            r##"{"dark":{"mutedForeground":"#AbC"},"radius":"0.5rem",
                "fonts":{"sans":"\"Inter\", sans-serif","files":[{"family":"Inter","file":"f/Inter.WOFF2","weight":"100 900"}]}}"##,
            Path::new("/theme"),
        )
        .unwrap();
        assert_eq!(
            theme.css,
            "@font-face {\n  font-family: \"Inter\";\n  src: url(\"/instance-theme/font/0.woff2\") format(\"woff2\");\n  font-weight: 100 900;\n  font-display: swap;\n}\n\nhtml:root {\n  --font-sans: \"Inter\", sans-serif;\n  --radius: 0.5rem;\n}\n\nhtml[data-theme=\"dark\"] {\n  --muted-foreground: #AbC;\n}"
        );
        for bad in [
            r##"{"dark":{"muted-foreground":"#abc"}}"##,
            r##"{"dark":{"radius":"#abc"}}"##,
            r##"{"dark":{"background":"red;}"}}"##,
            r##"{"dark":{"background":"#abc\n"}}"##,
            r##"{"fonts":{"sans":"x; } body {"}}"##,
            r##"{"fonts":{"files":[{"family":"A","file":"../x.woff2"}]}}"##,
            r##"{"fonts":{"files":[{"family":"A","file":"a/../../x.woff2"}]}}"##,
            r##"{"fonts":{"files":[{"family":"A","file":"/etc/x.woff2"}]}}"##,
            r##"{"fonts":{"files":[{"family":"A","file":"x.js"}]}}"##,
            r##"{"extra":1}"##,
            "[1]",
            "null",
        ] {
            assert!(parse(bad, Path::new("/theme")).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn does_not_serve_a_font_linked_from_outside_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("theme");
        fs::create_dir(&folder).unwrap();
        fs::write(dir.path().join("secret"), "secret").unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret"), folder.join("a.woff2")).unwrap();
        fs::write(folder.join("b.woff2"), "font").unwrap();
        fs::write(
            folder.join("theme.json"),
            r#"{"fonts":{"files":[{"family":"A","file":"a.woff2"},{"family":"B","file":"b.woff2"}]}}"#,
        )
        .unwrap();
        let theme = Arc::new(ThemeFiles::new(
            folder.join("theme.json"),
            Logger::to_sink("rakazo-web", |_| {}),
        ));
        assert!(
            theme
                .respond("/instance-theme/font/0.woff2")
                .await
                .is_none()
        );
        assert!(
            theme
                .respond("/instance-theme/font/1.woff2")
                .await
                .is_some()
        );
        assert!(
            theme
                .respond("/instance-theme/font/2.woff2")
                .await
                .is_none()
        );
    }
}
