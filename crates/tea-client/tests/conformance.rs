//! Server conformance checks against fake TEA servers: one that gets everything right, one that
//! gets a lot wrong, and an empty one.

use std::time::Duration;

use libtea_client::conformance::{self, CheckResult, CheckStatus, Context, CHECKS, CLE_CHECKS};
use libtea_client::{Client, Limits, Service};
use libtea_core::DestinationPolicy;
use serde_json::{json, Value};
use url::Url;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const P: &str = "2ff3ae7c-8eab-4e0b-9b8b-1a0c4c4c1c2d";
const P2: &str = "3aa4bf8d-9fbc-5f1c-ac9c-2b1d5d5d2d3e";
const R: &str = "4bb5c09e-afcd-4a2d-8d0d-3c2e6e6e3e4f";
const C: &str = "5cc6d1af-b0de-4b3e-9e1e-4d3f7f7f4f50";
const CR: &str = "6dd7e2b0-c1ef-4c4f-af2f-5e408080a561";
const A: &str = "7ee8f3c1-d2f0-4d50-b030-6f519191b672";
const ZERO: &str = "00000000-0000-0000-0000-000000000000";
const TEI: &str = "tei://tea.example.com/uuid/4bb5c09e-afcd-4a2d-8d0d-3c2e6e6e3e4f";
const PURL: &str = "pkg:maven/com.example/demo";

fn service(server: &MockServer) -> Service {
    Client::builder()
        .limits(
            Limits::default()
                .with_initial_backoff(Duration::ZERO)
                .with_max_retries(0)
                .with_request_timeout(Duration::from_secs(5)),
        )
        .destination_policy(
            DestinationPolicy::allow_origin(&Url::parse(&server.uri()).unwrap()).unwrap(),
        )
        .build()
        .unwrap()
        .service(&server.uri(), "1.0.0")
        .unwrap()
}

fn tea_404(code: &str) -> ResponseTemplate {
    ResponseTemplate::new(404).set_body_json(json!({"error": code}))
}

async fn get(server: &MockServer, at: &str, response: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path(format!("/v1.0.0/{at}")))
        .respond_with(response)
        .with_priority(5)
        .mount(server)
        .await;
}

/// A mock matching one query parameter. `pageToken` mocks win over the others (a follow-up page
/// request carries `pageSize` too).
async fn get_with(server: &MockServer, at: &str, query: (&str, &str), response: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path(format!("/v1.0.0/{at}")))
        .and(query_param(query.0, query.1))
        .respond_with(response)
        .with_priority(if query.0 == "pageToken" { 1 } else { 2 })
        .mount(server)
        .await;
}

/// A mock that wins over the graph's (an override in a test).
async fn get_first(server: &MockServer, at: &str, response: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path(format!("/v1.0.0/{at}")))
        .respond_with(response)
        .with_priority(3)
        .mount(server)
        .await;
}

fn ok(body: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(body)
}

fn page(results: Value, next: Option<&str>) -> Value {
    json!({"hasNext": next.is_some(), "nextPageToken": next, "results": results})
}

fn product(uuid: &str) -> Value {
    json!({"uuid": uuid, "name": "com.example:demo", "identifiers": [{"idType": "PURL", "idValue": PURL}]})
}

fn collection(belongs_to: &str, artifacts: Value) -> Value {
    json!({
        "uuid": R, "version": 1, "createdDate": "2024-01-01T00:00:00Z", "belongsTo": belongs_to,
        "updateReason": {"type": "INITIAL_RELEASE"}, "artifacts": artifacts
    })
}

fn artifact(formats: Value) -> Value {
    json!({"uuid": A, "version": 1, "name": "application.cdx.json", "type": "BOM",
           "createdDate": "2024-01-01T00:00:00Z", "formats": formats})
}

fn release() -> Value {
    json!({"uuid": R, "product": P, "version": "1.0.0", "createdDate": "2024-01-01T00:00:00Z",
           "identifiers": [{"idType": "PURL", "idValue": format!("{PURL}@1.0.0")}],
           "components": [{"uuid": C, "release": CR}]})
}

fn component_release() -> Value {
    json!({"uuid": CR, "component": C, "version": "1.0.0", "createdDate": "2024-01-01T00:00:00Z"})
}

fn cle(ids: &[i64]) -> Value {
    let events: Vec<Value> = ids
        .iter()
        .map(|id| {
            json!({"id": id, "type": "released", "effective": "2024-01-01T00:00:00Z",
                         "published": "2024-01-01T00:00:00Z", "version": "1.0.0"})
        })
        .collect();
    json!({"events": events})
}

/// A server with one release graph: two products, a release, a component and its release, and
/// an artifact. CLE only for the product, with `cle_ids`. With `stuck`, `pageToken` never
/// advances.
async fn graph(server: &MockServer, cle_ids: &[i64], stuck: bool) {
    let formats = json!([{"mediaType": "application/vnd.cyclonedx+json",
                          "checksums": [{"algType": "SHA-256", "algValue": "a".repeat(64)}]}]);
    get_with(
        server,
        "discovery",
        ("tei", TEI),
        ok(json!([{"productReleaseUuid": R,
                   "servers": [{"rootUrl": server.uri(), "versions": ["1.0.0"], "priority": 1}]}])),
    )
    .await;
    get(
        server,
        "products",
        ok(page(json!([product(P), product(P2)]), None)),
    )
    .await;
    get_with(
        server,
        "products",
        ("pageSize", "1"),
        ok(page(json!([product(P)]), Some("t2"))),
    )
    .await;
    let second = if stuck {
        page(json!([product(P)]), Some("t2"))
    } else {
        page(json!([product(P2)]), None)
    };
    get_with(server, "products", ("pageToken", "t2"), ok(second)).await;
    get(server, &format!("product/{P}"), ok(product(P))).await;
    get(
        server,
        &format!("product/{P}/releases"),
        ok(page(json!([release()]), None)),
    )
    .await;
    get(
        server,
        "productReleases",
        ok(page(json!([release()]), None)),
    )
    .await;
    get(
        server,
        &format!("productRelease/{R}"),
        ok(json!({"uuid": R, "product": P, "version": "1.0.0", "createdDate": "2024-01-01T00:00:00Z",
                  "identifiers": [{"idType": "PURL", "idValue": format!("{PURL}@1.0.0")}],
                  "components": [{"uuid": C, "release": CR}],
                  "latestCollection": collection("PRODUCT_RELEASE", json!([artifact(formats.clone())]))})),
    )
    .await;
    let pr_collection = collection("PRODUCT_RELEASE", json!([artifact(formats.clone())]));
    get(
        server,
        &format!("productRelease/{R}/collection/latest"),
        ok(pr_collection.clone()),
    )
    .await;
    get(
        server,
        &format!("productRelease/{R}/collection/1"),
        ok(pr_collection.clone()),
    )
    .await;
    get(
        server,
        &format!("productRelease/{R}/collections"),
        ok(page(json!([pr_collection]), None)),
    )
    .await;
    get(
        server,
        &format!("component/{C}"),
        ok(json!({"uuid": C, "name": "demo-1.0.0.jar", "identifiers": []})),
    )
    .await;
    get(
        server,
        &format!("component/{C}/releases"),
        ok(page(json!([component_release()]), None)),
    )
    .await;
    let cr_collection = collection("COMPONENT_RELEASE", json!([artifact(formats.clone())]));
    let mut with_collection = component_release();
    with_collection["latestCollection"] = cr_collection.clone();
    get(
        server,
        &format!("componentRelease/{CR}"),
        ok(with_collection),
    )
    .await;
    get(
        server,
        &format!("componentRelease/{CR}/collections"),
        ok(page(json!([cr_collection]), None)),
    )
    .await;
    get(
        server,
        &format!("artifact/{A}/latest"),
        ok(artifact(formats)),
    )
    .await;
    get(server, &format!("product/{P}/cle"), ok(cle(cle_ids))).await;
    for at in [
        format!("productRelease/{R}/cle"),
        format!("component/{C}/cle"),
        format!("componentRelease/{CR}/cle"),
    ] {
        get(server, &at, tea_404("NOT_IMPLEMENTED")).await;
    }
}

fn status<'a>(results: &'a [CheckResult], name: &str) -> &'a CheckResult {
    results
        .iter()
        .find(|r| r.name == name)
        .unwrap_or_else(|| panic!("no check {name}"))
}

#[tokio::test]
async fn a_conformant_server_passes_every_check_but_cle_it_does_not_have() {
    let server = MockServer::start().await;
    graph(&server, &[2, 1], false).await;
    get_with(
        &server,
        "discovery",
        ("tei", &format!("tei://nonexistent.example.com/uuid/{ZERO}")),
        tea_404("OBJECT_UNKNOWN"),
    )
    .await;
    get(
        &server,
        &format!("product/{ZERO}"),
        tea_404("OBJECT_UNKNOWN"),
    )
    .await;

    let (results, ctx) = conformance::run(&service(&server), Context::with_tei(TEI)).await;
    assert_eq!(
        results.iter().map(|r| r.name).collect::<Vec<_>>(),
        CHECKS.to_vec()
    );
    for r in &results {
        let expected = if [
            "product_release_cle",
            "component_cle",
            "component_release_cle",
        ]
        .contains(&r.name)
        {
            CheckStatus::Skip
        } else {
            CheckStatus::Pass
        };
        assert_eq!(r.status, expected, "{}: {}", r.name, r.message);
    }
    assert!(CLE_CHECKS.contains(&"product_release_cle"));
    assert_eq!(ctx.product_release.unwrap().to_string(), R);
    assert_eq!(ctx.component_release.unwrap().to_string(), CR);
    assert_eq!(ctx.artifact.unwrap().to_string(), A);
    assert!(ctx.collected.len() >= 8);
    assert_eq!(CheckStatus::Pass.as_str(), "pass");
}

#[tokio::test]
async fn a_broken_server_fails_the_checks_it_breaks() {
    let server = MockServer::start().await;
    // CLE events out of order; 404s without a TEA error body; a page token that never advances;
    // a search that finds nothing; an artifact without formats.
    graph(&server, &[1, 2], true).await;
    get_with(
        &server,
        "discovery",
        ("tei", &format!("tei://nonexistent.example.com/uuid/{ZERO}")),
        ResponseTemplate::new(404),
    )
    .await;
    get(
        &server,
        &format!("product/{ZERO}"),
        ResponseTemplate::new(404),
    )
    .await;
    get_with(
        &server,
        "productReleases",
        ("idType", "PURL"),
        ok(page(json!([]), None)),
    )
    .await;
    get_first(
        &server,
        &format!("artifact/{A}/latest"),
        ok(artifact(json!([]))),
    )
    .await;

    let (results, _) = conformance::run(&service(&server), Context::with_tei(TEI)).await;
    for (name, expected) in [
        ("discovery", CheckStatus::Pass),
        ("discovery_404", CheckStatus::Fail),
        ("get_product_404", CheckStatus::Fail),
        ("search_product_releases", CheckStatus::Fail),
        // py-libtea warns; this client rejects an artifact without formats, so it fails.
        ("artifact_formats_required", CheckStatus::Fail),
        ("cle_event_ordering", CheckStatus::Fail),
        ("pagination_token", CheckStatus::Fail),
    ] {
        let r = status(&results, name);
        assert_eq!(r.status, expected, "{name}: {}", r.message);
    }
    assert!(status(&results, "discovery_404")
        .message
        .contains("without a TEA error body"));
}

#[tokio::test]
async fn an_empty_server_skips_what_it_has_no_data_for() {
    let server = MockServer::start().await;
    get(&server, "products", ok(page(json!([]), None))).await;
    get(&server, "productReleases", ok(page(json!([]), None))).await;
    get_with(
        &server,
        "discovery",
        ("tei", &format!("tei://nonexistent.example.com/uuid/{ZERO}")),
        tea_404("OBJECT_UNKNOWN"),
    )
    .await;
    get(
        &server,
        &format!("product/{ZERO}"),
        tea_404("OBJECT_UNKNOWN"),
    )
    .await;

    let (results, ctx) = conformance::run(&service(&server), Context::default()).await;
    for r in &results {
        let expected = match r.name {
            "discovery_404" | "get_product_404" | "pagination_fields" => CheckStatus::Pass,
            _ => CheckStatus::Skip,
        };
        assert_eq!(r.status, expected, "{}: {}", r.name, r.message);
    }
    assert!(ctx.collected.is_empty());
}

#[tokio::test]
async fn an_unreachable_server_fails_rather_than_skips() {
    let server = MockServer::start().await;
    let service = service(&server);
    drop(server);
    let (results, _) = conformance::run(&service, Context::with_tei(TEI)).await;
    for name in [
        "discovery",
        "discovery_404",
        "list_products",
        "get_product_404",
        "pagination_fields",
    ] {
        assert_eq!(status(&results, name).status, CheckStatus::Fail, "{name}");
    }
}
