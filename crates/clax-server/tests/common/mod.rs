//! What the tests of sign-in through a connection share
//! (`tests/api_hosted_github.rs`, `tests/api_hosted_bluesky.rs`).

/// Where a sign-in's answer goes on to: the page that goes there itself, as
/// a same-origin navigation (`clax_server::connections::hop_page`), with the
/// path in its `data-next`, its script and its refresh alike.
///
/// # Panics
/// When `res` is not that page.
pub async fn hop_target(res: reqwest::Response) -> String {
    assert!(
        res.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/html")
    );
    assert_eq!(res.headers()["x-frame-options"], "DENY");
    assert_eq!(res.headers()["cache-control"], "no-store");
    let html = res.text().await.unwrap();
    let at = html.find("data-next=\"").expect("data-next") + "data-next=\"".len();
    let next = &html[at..at + html[at..].find('"').unwrap()];
    assert!(
        html.contains(&format!("content=\"0;url={next}\"")),
        "{html}"
    );
    let unescaped = next
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">");
    assert!(
        html.contains(&format!(
            "location.replace({})",
            serde_json::to_string(&unescaped)
                .unwrap()
                .replace('<', "\\u003c")
                .replace('>', "\\u003e")
                .replace('&', "\\u0026")
        )),
        "{html}"
    );
    unescaped
}
