//! Node's `path.posix` functions, which look at the text of a path only.

fn segments(path: &str, absolute: bool) -> String {
    let mut kept: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." if kept.last().is_some_and(|last| *last != "..") => {
                kept.pop();
            }
            ".." if absolute => {}
            _ => kept.push(segment),
        }
    }
    kept.join("/")
}

/// `path.normalize`: keeps a trailing slash.
pub fn normalize(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut kept = segments(path, absolute);
    if kept.is_empty() && !absolute {
        kept.push('.');
    }
    if path.ends_with('/') && !kept.is_empty() {
        kept.push('/');
    }
    if absolute { format!("/{kept}") } else { kept }
}

/// `path.join`.
pub fn join(parts: &[&str]) -> String {
    let filled: Vec<&str> = parts
        .iter()
        .copied()
        .filter(|part| !part.is_empty())
        .collect();
    normalize(&filled.join("/"))
}

/// `path.resolve(base, path)` for an absolute base: no trailing slash.
pub fn resolve(base: &str, path: &str) -> String {
    let whole = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("{base}/{path}")
    };
    format!("/{}", segments(&whole, true))
}

/// The part of `path` below `root`, both as `resolve` gives them.
pub fn below<'p>(root: &str, path: &'p str) -> Option<&'p str> {
    let rest = path.strip_prefix(root.trim_end_matches('/'))?;
    rest.strip_prefix('/').filter(|rest| !rest.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_node() {
        assert_eq!(normalize("/a//b/./c/../d/"), "/a/b/d/");
        assert_eq!(normalize("../a/../../b"), "../../b");
        assert_eq!(normalize("/../.."), "/");
        assert_eq!(normalize(""), ".");
        assert_eq!(join(&["/data", "homes", "a/../b"]), "/data/homes/b");
        assert_eq!(resolve("/srv/app", "./data/"), "/srv/app/data");
        assert_eq!(resolve("/srv/app", "/x/../y"), "/y");
        assert_eq!(below("/data", "/data/homes/b"), Some("homes/b"));
        assert_eq!(below("/data", "/database"), None);
        assert_eq!(below("/data", "/data"), None);
    }
}
