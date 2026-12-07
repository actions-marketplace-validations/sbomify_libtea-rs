//! Static bearer token set with `ClientBuilder::bearer_token`: sent only where
//! an exchanged token would be, never exchanged or refreshed.

use std::path::PathBuf;
use std::time::Duration;

use libtea_client::{ApiKey, BearerToken, CacheConfig, Client, ClientBuilder, ClientError, Limits};
use libtea_core::{DestinationPolicy, ProductId, Tei};
use url::Url;
use wiremock::matchers::{header, method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

const PRODUCT_ID: &str = "2ff3ae7c-8eab-4e0b-9b8b-1a0c4c4c1c2d";
const ARTIFACT_ID: &str = "11111111-1111-4111-8111-111111111111";
const TOKEN: &str = "static-access-token";

fn limits() -> Limits {
    Limits::default()
        .with_initial_backoff(Duration::ZERO)
        .with_max_retries(0)
        .with_request_timeout(Duration::from_secs(5))
        .with_connect_timeout(Duration::from_secs(2))
}

fn allow(servers: &[&MockServer]) -> DestinationPolicy {
    let mut policy =
        DestinationPolicy::allow_origin(&Url::parse(&servers[0].uri()).unwrap()).unwrap();
    for server in &servers[1..] {
        policy = policy
            .and_allow(&Url::parse(&server.uri()).unwrap())
            .unwrap();
    }
    policy
}

fn builder(servers: &[&MockServer]) -> ClientBuilder {
    Client::builder()
        .limits(limits())
        .destination_policy(allow(servers))
}

fn client(servers: &[&MockServer]) -> Client {
    builder(servers)
        .bearer_token(BearerToken::new(TOKEN))
        .build()
        .unwrap()
}

fn product_json() -> String {
    format!(
        r#"{{"uuid":"{PRODUCT_ID}","name":"Widget","identifiers":[{{"idType":"PURL","idValue":"pkg:generic/widget@1"}}]}}"#
    )
}

fn product_path() -> String {
    format!("/v1.0.0/product/{PRODUCT_ID}")
}

fn challenge() -> ResponseTemplate {
    ResponseTemplate::new(401).insert_header("www-authenticate", "Bearer realm=\"tea\"")
}

/// Any `POST .../token` is a failure: a static token is never exchanged.
async fn forbid_token_exchange(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path_regex("/token$"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(server)
        .await;
}

async fn authorization_headers(server: &MockServer) -> Vec<Option<String>> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| {
            request
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        })
        .collect()
}

#[tokio::test]
async fn the_token_is_sent_on_api_calls_without_an_exchange() {
    let server = MockServer::start().await;
    forbid_token_exchange(&server).await;
    Mock::given(method("GET"))
        .and(path(product_path()))
        .and(header("authorization", format!("Bearer {TOKEN}")))
        .respond_with(ResponseTemplate::new(200).set_body_raw(product_json(), "application/json"))
        .with_priority(1)
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(product_path()))
        .respond_with(challenge())
        .with_priority(2)
        .expect(0)
        .mount(&server)
        .await;
    let service = client(&[&server]).service(&server.uri(), "1.0.0").unwrap();
    for _ in 0..2 {
        let product = service
            .get_product(ProductId::parse(PRODUCT_ID).unwrap())
            .await
            .unwrap();
        assert_eq!(product.name, "Widget");
    }
    assert_eq!(
        authorization_headers(&server).await,
        vec![Some(format!("Bearer {TOKEN}")); 2],
        "the first request already carries the token"
    );
}

fn external_artifact(url: &str) -> libtea_core::Artifact {
    let body = serde_json::json!({
        "uuid": ARTIFACT_ID,
        "version": 1,
        "type": "BOM",
        "createdDate": "2024-01-01T00:00:00Z",
        "formats": [{
            "mediaType": "application/octet-stream",
            "url": url,
            "checksums": [{
                "algType": "SHA-256",
                // SHA-256 of "tea".
                "algValue": "2f7e3b2a3d3f8d1d8a2e6b0e3d1d5b47f2cc1a8bcd3a4f0b6a2b5c5c6b9d4c3a"
            }]
        }]
    });
    libtea_core::parse_artifact(body.to_string().as_bytes()).unwrap()
}

#[tokio::test]
async fn the_token_is_not_sent_to_external_artifact_urls() {
    let api = MockServer::start().await;
    let files = MockServer::start().await;
    forbid_token_exchange(&api).await;
    forbid_token_exchange(&files).await;
    for server in [&api, &files] {
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw("tea", "application/octet-stream"),
            )
            .mount(server)
            .await;
    }
    let service = client(&[&api, &files])
        .service(&api.uri(), "1.0.0")
        .unwrap();
    // Another origin, a path on the API origin outside the versioned prefix,
    // and even a URL under the prefix: an external `url` is a third-party
    // fetch and never gets the token.
    let urls = [
        format!("{}/v1.0.0/artifact/{ARTIFACT_ID}/1/download", files.uri()),
        format!("{}/files/{ARTIFACT_ID}", api.uri()),
        format!("{}/v1.0.0/artifact/{ARTIFACT_ID}/1/download", api.uri()),
    ];
    for url in &urls {
        let mut sink = Vec::new();
        // The checksum does not match; integrity is not what is tested here.
        let _ = service
            .download_format_to_writer(
                &external_artifact(url),
                "application/octet-stream",
                &mut sink,
            )
            .await;
    }
    assert_eq!(authorization_headers(&files).await, vec![None]);
    assert_eq!(authorization_headers(&api).await, vec![None, None]);
}

#[tokio::test]
async fn a_cross_origin_redirect_drops_the_token() {
    let api = MockServer::start().await;
    let other = MockServer::start().await;
    forbid_token_exchange(&api).await;
    forbid_token_exchange(&other).await;
    Mock::given(method("GET"))
        .and(path(product_path()))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{}{}", other.uri(), product_path())),
        )
        .expect(1)
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path(product_path()))
        .respond_with(ResponseTemplate::new(200).set_body_raw(product_json(), "application/json"))
        .expect(1)
        .mount(&other)
        .await;
    let product = client(&[&api, &other])
        .service(&api.uri(), "1.0.0")
        .unwrap()
        .get_product(ProductId::parse(PRODUCT_ID).unwrap())
        .await
        .unwrap();
    assert_eq!(product.name, "Widget");
    assert_eq!(
        authorization_headers(&api).await,
        vec![Some(format!("Bearer {TOKEN}"))]
    );
    assert_eq!(authorization_headers(&other).await, vec![None]);
}

#[tokio::test]
async fn a_bearer_challenge_is_an_authentication_error_without_a_retry() {
    let server = MockServer::start().await;
    forbid_token_exchange(&server).await;
    Mock::given(method("GET"))
        .and(path(product_path()))
        .respond_with(challenge().insert_header(
            "www-authenticate",
            "Bearer realm=\"tea\", error=\"invalid_token\"",
        ))
        .expect(1)
        .mount(&server)
        .await;
    let error = client(&[&server])
        .service(&server.uri(), "1.0.0")
        .unwrap()
        .get_product(ProductId::parse(PRODUCT_ID).unwrap())
        .await
        .unwrap_err();
    assert!(
        matches!(error, ClientError::AuthenticationRequired),
        "{error:?}"
    );
    assert!(!error.to_string().contains(TOKEN));
}

fn invalid_message(result: Result<Client, ClientError>) -> String {
    match result {
        Err(ClientError::Model(libtea_core::ModelError::Invalid(message))) => message,
        Err(other) => panic!("unexpected error: {other:?}"),
        Ok(_) => panic!("build must fail"),
    }
}

#[test]
fn an_api_key_and_a_bearer_token_are_mutually_exclusive() {
    let message = invalid_message(
        Client::builder()
            .api_key(ApiKey::new("id", "secret"))
            .bearer_token(BearerToken::new(TOKEN))
            .build(),
    );
    assert!(message.contains("mutually exclusive"), "{message}");
    assert!(!message.contains(TOKEN));
    assert!(!message.contains("secret"));
    // The order the setters are called in does not matter.
    invalid_message(
        Client::builder()
            .bearer_token(BearerToken::new(TOKEN))
            .api_key(ApiKey::new("id", "secret"))
            .build(),
    );
}

#[test]
fn an_unusable_token_is_rejected_without_echoing_it() {
    for bad in ["", "   ", "line\nbreak-token-value"] {
        let message = invalid_message(
            Client::builder()
                .bearer_token(BearerToken::new(bad))
                .build(),
        );
        assert!(message.contains("bearer_token"), "{message}");
        assert!(!message.contains("break-token-value"));
    }
}

#[test]
fn debug_redacts_the_token() {
    let text = format!("{:?}", BearerToken::new(TOKEN));
    assert!(!text.contains(TOKEN), "{text}");
    assert!(text.contains("<redacted>"), "{text}");
}

async fn mount_discovery(server: &MockServer, expect_token: bool) {
    Mock::given(method("GET"))
        .and(path("/.well-known/tea"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "schemaVersion": 1,
            "endpoints": [{"url": server.uri(), "versions": ["1.0.0"], "priority": 1}]
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1.0.0/discovery"))
        .and(header("authorization", format!("Bearer {TOKEN}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!([{
                "productReleaseUuid": "d4d9f54a-abcf-11ee-ac79-1a52914d44b1",
                "servers": [{"rootUrl": server.uri(), "versions": ["1.0.0"]}]
            }])),
        )
        .with_priority(1)
        .expect(u64::from(expect_token))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1.0.0/discovery"))
        .respond_with(challenge())
        .with_priority(2)
        .expect(u64::from(!expect_token))
        .mount(server)
        .await;
}

async fn discover(server: &MockServer, allow_discovered: bool) -> Result<usize, ClientError> {
    let tei = Tei::parse("tei://example.com/uuid/d4d9f54a-abcf-11ee-ac79-1a52914d44b1").unwrap();
    builder(&[server])
        .bearer_token(BearerToken::new(TOKEN))
        .allow_discovered_credentials(allow_discovered)
        .well_known_fetch_url(Url::parse(&format!("{}/.well-known/tea", server.uri())).unwrap())
        .build()
        .unwrap()
        .discover(&tei)
        .await
        .map(|found| found.len())
}

#[tokio::test]
async fn a_discovered_origin_gets_the_token_only_when_allowed() {
    let denied = MockServer::start().await;
    forbid_token_exchange(&denied).await;
    mount_discovery(&denied, false).await;
    let error = discover(&denied, false).await.unwrap_err();
    assert!(
        matches!(error, ClientError::AuthenticationRequired),
        "{error:?}"
    );
    assert!(authorization_headers(&denied)
        .await
        .iter()
        .all(Option::is_none));

    let allowed = MockServer::start().await;
    forbid_token_exchange(&allowed).await;
    mount_discovery(&allowed, true).await;
    assert_eq!(discover(&allowed, true).await.unwrap(), 1);
    // The well-known document is not under the API prefix.
    assert_eq!(authorization_headers(&allowed).await[0], None);
}

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn authenticated_cache_entries_are_scoped_to_the_token() {
    let server = MockServer::start().await;
    forbid_token_exchange(&server).await;
    Mock::given(method("GET"))
        .and(path(product_path()))
        .respond_with(ResponseTemplate::new(200).set_body_raw(product_json(), "application/json"))
        .mount(&server)
        .await;
    let dir = Dir(
        std::env::temp_dir().join(format!("libtea-static-bearer-cache-{}", std::process::id()))
    );
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let cache = dir.0.join("cache");
    let fetch = |token: Option<&'static str>| {
        let mut builder =
            builder(&[&server]).cache(CacheConfig::new(&cache).with_authenticated(true));
        if let Some(token) = token {
            builder = builder.bearer_token(BearerToken::new(token));
        }
        let service = builder
            .build()
            .unwrap()
            .service(&server.uri(), "1.0.0")
            .unwrap();
        async move {
            service
                .get_product(ProductId::parse(PRODUCT_ID).unwrap())
                .await
                .unwrap();
        }
    };
    fetch(Some(TOKEN)).await;
    fetch(Some("another-token")).await;
    fetch(None).await;
    let entries = std::fs::read_dir(cache.join("v1"))
        .unwrap()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "entry"))
        .count();
    assert_eq!(entries, 3, "each token, and no token, has its own entry");
    // Only the first request of each client carried no validator.
    let requests = server.received_requests().await.unwrap();
    assert!(requests
        .iter()
        .all(|request| !request.headers.contains_key("if-none-match")));
    for entry in std::fs::read_dir(cache.join("v1")).unwrap().flatten() {
        let bytes = std::fs::read(entry.path()).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains(TOKEN));
    }
}

#[tokio::test]
async fn an_api_key_id_cannot_alias_a_bearer_cache_scope() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(product_path()))
        .respond_with(ResponseTemplate::new(200).set_body_raw(product_json(), "application/json"))
        .expect(1)
        .mount(&server)
        .await;
    let dir = Dir(std::env::temp_dir().join(format!("libtea-review-scope-{}", std::process::id())));
    let cache = dir.0.join("cache");
    let first = builder(&[&server])
        .cache(CacheConfig::new(&cache).with_authenticated(true))
        .bearer_token(BearerToken::new(TOKEN))
        .build()
        .unwrap();
    first
        .service(&server.uri(), "1.0.0")
        .unwrap()
        .get_product(ProductId::parse(PRODUCT_ID).unwrap())
        .await
        .unwrap();
    let other = builder(&[&server])
        .cache(CacheConfig::new(&cache).with_authenticated(true))
        .offline(true)
        .api_key(ApiKey::new(
            format!("\0bearer-token\0{TOKEN}"),
            "unrelated-secret",
        ))
        .build()
        .unwrap();
    let result = other
        .service(&server.uri(), "1.0.0")
        .unwrap()
        .get_product(ProductId::parse(PRODUCT_ID).unwrap())
        .await;
    assert!(
        matches!(result, Err(ClientError::Offline)),
        "different auth mode reused cached bearer response: {result:?}"
    );
}
