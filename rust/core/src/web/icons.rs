//! The icons a site declares. Mirrors `packages/adapters/src/web/favicon.ts`.

use url::Url;

use super::html::{Element, Html};
use crate::js::{is_space, trim};
use crate::sites::registered_site;

/// The origin whose icon is asked for, if it is that of a site on its scheme's own port. Only the
/// registered name counts, so that whatever a link puts before it never leaves this server.
pub fn origin(given: &str) -> Option<String> {
    let url = Url::parse(given).ok()?;
    let is_web = matches!(url.scheme(), "http" | "https");
    let is_bare = url.as_str() == format!("{}/", url.origin().ascii_serialization());
    if !is_web || url.port().is_some() || !is_bare {
        return None;
    }
    Some(format!("{}://{}", url.scheme(), registered_site(&url)?))
}

fn on_the_web(url: Url) -> Option<Url> {
    Some(url).filter(|url| matches!(url.scheme(), "http" | "https"))
}

/// What relative links start from: the first `<base href>`, as in a browser, or the page itself.
fn base(html: &Html, page: &Url) -> Url {
    let mut bases = html.elements().filter(|element| element.is("base"));
    let declared = bases.find_map(|base| base.attribute("href"));
    let declared = declared.and_then(|href| page.join(trim(href)).ok());
    declared
        .and_then(on_the_web)
        .unwrap_or_else(|| page.clone())
}

/// Whether a link is to an icon a phone puts on its home screen, if it is to an icon at all.
fn is_for_phones(link: &Element) -> Option<bool> {
    let kinds = link.attribute("rel").unwrap_or_default().to_lowercase();
    let is = |kind: &str| kinds.split(is_space).any(|own| own == kind);
    let phones = || is("apple-touch-icon") || is("apple-touch-icon-precomposed");
    if is("icon") {
        return Some(false);
    }
    phones().then_some(true)
}

/// The addresses of a page's icons in the order they are declared, those for phones last. Drawings
/// are left out.
pub fn declared(html: &str, page: &Url) -> Vec<String> {
    let html = Html::read(html);
    let base = base(&html, page);
    let (mut icons, mut for_phones) = (Vec::new(), Vec::new());
    for link in html.elements().filter(|element| element.is("link")) {
        let href = trim(link.attribute("href").unwrap_or_default());
        let kind = link.attribute("type").unwrap_or_default().to_lowercase();
        let Some(phones) = is_for_phones(link).filter(|_| !href.is_empty()) else {
            continue;
        };
        let url = base.join(href).ok().and_then(on_the_web);
        let url = url.filter(|url| !url.path().to_lowercase().ends_with(".svg"));
        if let Some(url) = url
            && !kind.contains("svg")
        {
            let list = if phones { &mut for_phones } else { &mut icons };
            list.push(String::from(url));
        }
    }
    let mut all = Vec::with_capacity(icons.len() + for_phones.len());
    for url in icons.into_iter().chain(for_phones) {
        if !all.contains(&url) {
            all.push(url);
        }
    }
    all
}
