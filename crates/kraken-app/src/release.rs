//! Public GitHub release announcements use a separate client so account
//! credentials and venue headers never enter a release request.

use chrono::Utc;
use kraken_release::{GitHubRelease, WhatsNew, installed_version};
use reqwest::{Client, Response, header};
use std::time::Duration;

const RELEASES_URL: &str = "https://api.github.com/repos/krakenfx/kraken-cli/releases";
// GitHub embeds installer asset metadata even when only release notes are used.
const MAX_LIST_BYTES: usize = 16 * 1024 * 1024;

pub(crate) async fn whats_new() -> WhatsNew {
    report_at(RELEASES_URL).await
}

async fn report_at(endpoint: &str) -> WhatsNew {
    let installed = installed_version();
    let releases = tokio::time::timeout(Duration::from_secs(8), fetch_releases(endpoint))
        .await
        .inspect_err(|_| tracing::debug!("GitHub release lookup timed out"));
    match releases {
        Ok(Some(releases)) => {
            WhatsNew::from_announcements(installed, Utc::now().date_naive(), releases)
        }
        _ => WhatsNew::offline(installed),
    }
}

fn github_client() -> Option<Client> {
    Client::builder()
        .user_agent("kraken-cli")
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(4))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .inspect_err(|error| tracing::debug!(%error, "could not build GitHub release client"))
        .ok()
}

pub(crate) async fn fetch_latest(endpoint: &str) -> Option<Vec<u8>> {
    const MAX_LATEST_BYTES: usize = 128 * 1024;
    let response = github_client()?
        .get(endpoint)
        .timeout(Duration::from_secs(2))
        .send()
        .await
        .ok()?;
    response_bytes(response, MAX_LATEST_BYTES).await
}

async fn fetch_releases(endpoint: &str) -> Option<Vec<GitHubRelease>> {
    let client = github_client()?;
    let mut releases = Vec::new();
    let mut remaining = MAX_LIST_BYTES;
    for page in 1u32.. {
        let response = client
            .get(endpoint)
            .header(header::ACCEPT, "application/vnd.github+json")
            .query(&[("per_page", 30), ("page", page)])
            .send()
            .await
            .inspect_err(|error| {
                tracing::debug!(
                    page,
                    %error,
                    timeout = error.is_timeout(),
                    connect = error.is_connect(),
                    "GitHub release request failed"
                );
            })
            .ok()?;
        let has_next = has_next_page(response.headers());
        let bytes = response_bytes(response, remaining).await?;
        remaining -= bytes.len();
        let batch: Vec<GitHubRelease> = serde_json::from_slice(&bytes)
            .inspect_err(|error| {
                tracing::debug!(
                    page,
                    category = ?error.classify(),
                    line = error.line(),
                    column = error.column(),
                    "invalid GitHub release JSON"
                );
            })
            .ok()?;
        if has_next && batch.is_empty() {
            tracing::debug!(page, "empty GitHub release page with a next link");
            return None;
        }
        releases.extend(batch);
        if !has_next {
            return Some(releases);
        }
    }
    None
}

// Only use the relation from GitHub's Link header. Page requests stay on our
// endpoint.
fn has_next_page(headers: &header::HeaderMap) -> bool {
    headers
        .get_all(header::LINK)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|links| links.split(','))
        .flat_map(|link| link.split(';').skip(1))
        .any(|param| param.trim() == r#"rel="next""#)
}

async fn response_bytes(mut response: Response, limit: usize) -> Option<Vec<u8>> {
    if !response.status().is_success() {
        tracing::debug!(status = %response.status(), "unsuccessful GitHub release response");
        return None;
    }
    if let Some(size) = response.content_length()
        && size > limit as u64
    {
        tracing::debug!(size, limit, "GitHub release response exceeds byte limit");
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .inspect_err(|error| tracing::debug!(%error, "could not read GitHub release response"))
        .ok()?
    {
        if chunk.len() > limit - bytes.len() {
            tracing::debug!(
                received = bytes.len(),
                chunk = chunk.len(),
                limit,
                "GitHub release stream exceeds byte limit"
            );
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{header, method, path, query_param},
    };

    fn announcement(tag: &str) -> serde_json::Value {
        json!({
            "tag_name": tag, "draft": false, "prerelease": false,
            "html_url": format!("https://github.com/krakenfx/kraken-cli/releases/tag/{tag}"),
            "published_at": "2026-01-01T01:02:03Z", "body": "Changes in this release."
        })
    }

    #[tokio::test]
    async fn later_pages_use_the_original_endpoint_and_need_no_credentials() {
        let server = MockServer::start().await;
        let endpoint = format!("{}/releases", server.uri());
        Mock::given(method("GET"))
            .and(path("/releases"))
            .and(query_param("page", "1"))
            .and(query_param("per_page", "30"))
            .and(header("user-agent", "kraken-cli"))
            .respond_with(ResponseTemplate::new(200)
                .set_body_json([announcement("v97.0.0")])
                .insert_header("Link", r#"<https://example.invalid/?page=2>; rel="next", <https://example.invalid/?page=2>; rel="last""#))
            .expect(1)
            .mount(&server).await;
        Mock::given(method("GET"))
            .and(path("/releases"))
            .and(query_param("page", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_json([announcement("v99.0.0")]))
            .expect(1)
            .mount(&server)
            .await;

        let report = report_at(&endpoint).await;
        assert_eq!(report.latest_version.unwrap().to_string(), "99.0.0");
        assert_eq!(report.releases.len(), 2);
        for request in server.received_requests().await.unwrap() {
            for name in request.headers.keys().map(header::HeaderName::as_str) {
                assert!(!matches!(
                    name,
                    "authorization" | "api-key" | "api-sign" | "cookie"
                ));
                assert!(!name.starts_with("x-kraken"));
            }
        }
    }

    #[tokio::test]
    async fn an_incomplete_release_list_does_not_report_a_partial_latest() {
        let server = MockServer::start().await;
        Mock::given(query_param("page", "1"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json([announcement("v99.0.0")])
                    .insert_header("Link", r#"</releases?page=2>; rel="next""#),
            )
            .mount(&server)
            .await;
        Mock::given(query_param("page", "2"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;
        assert!(report_at(&server.uri()).await.latest_version.is_none());
    }

    #[tokio::test]
    async fn the_byte_limit_covers_all_pages_of_valid_json() {
        let server = MockServer::start().await;
        let mut release = announcement("v99.0.0");
        release["assets"] = json!(["x".repeat(MAX_LIST_BYTES / 2)]);
        let page = ResponseTemplate::new(200).set_body_json([release]);
        Mock::given(query_param("page", "1"))
            .respond_with(
                page.clone()
                    .insert_header("Link", r#"</releases?page=2>; rel="next""#),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(query_param("page", "2"))
            .respond_with(page)
            .expect(1)
            .mount(&server)
            .await;

        assert!(report_at(&server.uri()).await.latest_version.is_none());
    }

    #[tokio::test]
    async fn redirect_and_invalid_announcements_leave_the_remote_version_unknown() {
        let server = MockServer::start().await;
        Mock::given(path("/redirect"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", format!("{}/other", server.uri())),
            )
            .mount(&server)
            .await;
        Mock::given(path("/malformed"))
            .respond_with(ResponseTemplate::new(200).set_body_string("{"))
            .mount(&server)
            .await;
        Mock::given(path("/other"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;
        for name in ["redirect", "malformed", "missing"] {
            let report = report_at(&format!("{}/{name}", server.uri())).await;
            assert!(report.latest_version.is_none());
            assert!(report.active_fee_promotions.is_none());
        }
    }
}
