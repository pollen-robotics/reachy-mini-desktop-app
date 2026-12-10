//! Checks the `http:default` allow-list in `capabilities/default.json` with the
//! same URLPattern parsing that tauri-plugin-http 2.x applies (see its
//! `scope.rs`), so a scope entry that silently never matches is caught here.

use urlpattern::{UrlPattern, UrlPatternInit, UrlPatternMatchInput};

fn parse_like_plugin(s: &str) -> UrlPattern {
    let mut init = UrlPatternInit::parse_constructor_string::<regex::Regex>(s, None)
        .unwrap_or_else(|e| panic!("`{s}` is not a valid URL pattern: {e:?}"));
    if init.search.as_ref().map(|p| p.is_empty()).unwrap_or(true) {
        init.search.replace("*".to_string());
    }
    if init.hash.as_ref().map(|p| p.is_empty()).unwrap_or(true) {
        init.hash.replace("*".to_string());
    }
    if init
        .pathname
        .as_ref()
        .map(|p| p.is_empty() || p == "/")
        .unwrap_or(true)
    {
        init.pathname.replace("*".to_string());
    }
    UrlPattern::parse(init, Default::default()).expect("pattern should compile")
}

fn http_scope() -> Vec<(String, UrlPattern)> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/capabilities/default.json");
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).expect("read default.json"))
            .expect("parse default.json");
    let http = json["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["identifier"] == "http:default")
        .expect("http:default permission");
    http["allow"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            let s = e["url"].as_str().unwrap().to_string();
            let p = parse_like_plugin(&s);
            (s, p)
        })
        .collect()
}

fn allowed(url: &str) -> bool {
    let u = url::Url::parse(url).unwrap();
    http_scope()
        .iter()
        .any(|(_, p)| p.test(UrlPatternMatchInput::Url(u.clone())).unwrap())
}

#[test]
fn scope_allows_cgnat_robot() {
    for url in [
        "http://100.100.10.20:8000/api/daemon/status",
        "http://100.100.10.20:8000/api/daemon/stop?goto_sleep=false",
        "http://100.64.0.1:8000/api/daemon/status",
        "http://100.127.255.255:8000/api/daemon/status",
    ] {
        assert!(allowed(url), "{url} should be in the HTTP scope");
    }
}

#[test]
fn scope_rejects_public_neighbours_of_cgnat() {
    for url in [
        "http://100.63.255.255:8000/api/daemon/status",
        "http://100.128.0.1:8000/api/daemon/status",
        "http://100.9.1.1:8000/api/daemon/status",
        "http://8.8.8.8:8000/api/daemon/status",
    ] {
        assert!(!allowed(url), "{url} must stay out of the HTTP scope");
    }
}

#[test]
fn scope_keeps_hostname_entries() {
    assert!(allowed("http://reachy-mini.local:8000/api/daemon/status"));
    assert!(allowed("http://localhost:8000/api/daemon/status"));
}
