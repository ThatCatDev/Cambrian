//! Addresses: what origin one belongs to, where a link leads, and where an
//! app may send a request.
//!
//! These are the rules that keep one origin's apps from another's, so
//! there is one copy of them: the browser asks here before it makes a
//! request for an app, and so does a web page that runs one.

use http::Uri;

/// The origin of a URL: its scheme, host and port, written as the start of a
/// URL (`https://example.org`, `http://localhost:8000`). Apps from one origin
/// share a process and a store; apps from different origins share nothing.
/// A URL that cannot be read as one is an origin of its own.
pub fn origin(url: &str) -> String {
    url.parse()
        .ok()
        .and_then(|uri| origin_of(&uri))
        .unwrap_or_else(|| url.to_owned())
}

fn origin_of(uri: &Uri) -> Option<String> {
    let scheme = uri.scheme_str()?.to_ascii_lowercase();
    let host = uri.host()?.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    };
    Some(match uri.port_u16() {
        Some(port) if Some(port) != default_port => format!("{scheme}://{host}:{port}"),
        _ => format!("{scheme}://{host}"),
    })
}

/// Where a link written in the app or document at `base` leads, if it is
/// somewhere a tab may be taken: an `http` or `https` URL, given whole or
/// relative to `base`. Everything else (`javascript:`, `file:`, `data:`, a
/// bare fragment, anything with spaces or control characters) leads nowhere.
pub fn resolve_link(base: &str, link: &str) -> Option<String> {
    let link = link.trim();
    let unusable =
        |character: char| character.is_control() || character.is_whitespace() || character == '\\';
    if link.is_empty() || link.len() > 8192 || link.contains(unusable) {
        return None;
    }
    let lower = link.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return link.parse::<Uri>().ok()?.host().map(|_| link.to_owned());
    }
    // Any other scheme: a colon before the first `/`, `?` or `#`.
    let first_part = link.split(['/', '?', '#']).next().unwrap_or("");
    if first_part.contains(':') || link.starts_with('#') {
        return None;
    }
    let base_uri: Uri = base.parse().ok()?;
    let scheme = base_uri.scheme_str()?.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    if let Some(rest) = link.strip_prefix("//") {
        return resolve_link(base, &format!("{scheme}://{rest}"));
    }
    let authority = format!("{scheme}://{}", base_uri.authority()?);
    let base_path = base_uri.path();
    if link.starts_with('?') {
        return Some(format!("{authority}{base_path}{link}"));
    }
    // Split the link's path from its query and fragment, which pass through.
    let path_end = link.find(['?', '#']).unwrap_or(link.len());
    let (path, rest) = link.split_at(path_end);
    let directory = match path.starts_with('/') {
        true => "",
        // The base's path up to its last `/`.
        false => base_path
            .rsplit_once('/')
            .map_or("", |(directory, _)| directory),
    };
    let mut segments: Vec<&str> = Vec::new();
    for segment in directory.split('/').chain(path.split('/')) {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            segment => segments.push(segment),
        }
    }
    let trailing = if path.ends_with('/') || path.ends_with("/.") || path.ends_with("..") {
        "/"
    } else {
        ""
    };
    let joined = segments.join("/");
    let separator = if joined.is_empty() { "" } else { "/" };
    let trailing = if joined.is_empty() { "/" } else { trailing };
    Some(format!("{authority}{separator}{joined}{trailing}{rest}"))
}

/// Turns the URL an app asked for into one the browser will request, or says
/// why not. `origin` is where the app was loaded from.
pub fn resolve(origin: &str, requested: &str) -> Result<Uri, String> {
    if !(origin.starts_with("http://") || origin.starts_with("https://")) {
        return Err("apps loaded from here cannot make requests".into());
    }
    // Characters that parsers disagree about have no place in a request.
    if requested
        .chars()
        .any(|c| c == '\\' || c.is_whitespace() || c.is_control())
    {
        return Err(format!("`{}` is not a URL", requested.escape_default()));
    }
    let absolute = if requested.starts_with('/') && !requested.starts_with("//") {
        format!("{origin}{requested}")
    } else {
        requested.to_owned()
    };
    let uri: Uri = absolute
        .parse()
        .map_err(|_| format!("`{requested}` is not a URL"))?;
    // Checked on the parsed URL that is then requested, whichever way it was
    // written, so the check and the request cannot disagree.
    if origin_of(&uri).as_deref() != Some(origin) {
        return Err(format!(
            "apps can only make requests to where they were loaded from ({origin})"
        ));
    }
    Ok(uri)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_resolve_against_the_page_and_only_to_the_web() {
        let base = "http://example.org:8000/docs/guide/intro.json?x=1#top";
        let to = |link| resolve_link(base, link);
        let at = |url: &str| Some(url.to_owned());

        assert_eq!(
            to("https://other.example/a?b#c"),
            at("https://other.example/a?b#c")
        );
        assert_eq!(to("HTTP://other.example"), at("HTTP://other.example"));
        assert_eq!(to("//other.example/a"), at("http://other.example/a"));
        assert_eq!(to("/top.json"), at("http://example.org:8000/top.json"));
        assert_eq!(
            to("next.json"),
            at("http://example.org:8000/docs/guide/next.json")
        );
        assert_eq!(
            to("./next.json#part"),
            at("http://example.org:8000/docs/guide/next.json#part")
        );
        assert_eq!(to("../other/"), at("http://example.org:8000/docs/other/"));
        assert_eq!(to("../../../../up"), at("http://example.org:8000/up"));
        assert_eq!(to(".."), at("http://example.org:8000/docs/"));
        assert_eq!(to("/"), at("http://example.org:8000/"));
        assert_eq!(
            to("?page=2"),
            at("http://example.org:8000/docs/guide/intro.json?page=2")
        );
        assert_eq!(
            to("a/b?c=d/e:f"),
            at("http://example.org:8000/docs/guide/a/b?c=d/e:f")
        );
        assert_eq!(
            resolve_link("https://example.org", "about.json"),
            at("https://example.org/about.json")
        );

        for nowhere in [
            "",
            "  ",
            "#top",
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,x",
            "about:blank",
            "mailto:someone@example.org",
            "http://",
            "/a b",
            "/a\\b",
            "/a\nb",
            "java\tscript:alert(1)",
        ] {
            assert_eq!(to(nowhere), None, "{nowhere:?}");
        }
        // A page that is not on the web has nothing to be relative to.
        assert_eq!(resolve_link("about:blank", "/x"), None);
        assert_eq!(resolve_link("file:///home/page", "x"), None);
    }

    #[test]
    fn origin_is_scheme_host_and_port() {
        assert_eq!(origin("https://Example.org/a/b?c"), "https://example.org");
        assert_eq!(origin("https://example.org:443/x"), "https://example.org");
        assert_eq!(origin("http://example.org:80/"), "http://example.org");
        assert_eq!(
            origin("http://localhost:8000/app.wasm"),
            "http://localhost:8000"
        );
        assert_ne!(
            origin("http://example.org/"),
            origin("https://example.org/")
        );
        assert_ne!(
            origin("https://a.example.org/"),
            origin("https://example.org/")
        );
        assert_ne!(
            origin("https://example.org:8443/"),
            origin("https://example.org/")
        );
        // A user name does not make a different origin, nor hide the real host.
        assert_eq!(
            origin("https://example.org@evil.example/"),
            "https://evil.example"
        );
        assert_eq!(origin("not a url"), "not a url");
    }

    #[test]
    fn requests_resolve_only_within_the_origin() {
        let origin = "https://example.org";
        let allowed = |url: &str| resolve(origin, url).map(|uri| uri.to_string());
        assert_eq!(
            allowed("/api/items?page=2").unwrap(),
            "https://example.org/api/items?page=2"
        );
        assert_eq!(
            allowed("https://example.org/x").unwrap(),
            "https://example.org/x"
        );
        assert_eq!(
            allowed("https://EXAMPLE.org:443/x").unwrap(),
            "https://EXAMPLE.org:443/x"
        );

        for foreign in [
            "https://other.example/x",
            "http://example.org/x",
            "https://example.org:8443/x",
            "https://sub.example.org/x",
            "https://example.org.evil.example/x",
            "https://example.org@evil.example/x",
            "//evil.example/x",
            "/\\evil.example/x",
            "file:///etc/passwd",
            "/a b",
            "/a\nHost: evil.example",
            "relative/path",
            "",
        ] {
            assert!(allowed(foreign).is_err(), "{foreign} should be refused");
        }
        // An app that did not come from the web has nowhere to ask.
        assert!(resolve("file:///tmp/app.wasm", "/x").is_err());
    }
}
