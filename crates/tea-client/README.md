# libtea-client

Independent async Rust client for the [CycloneDX Transparency Exchange API](https://github.com/CycloneDX/transparency-exchange-api).

**Independent implementation.** Not an official CycloneDX project. No conformance
certification. No default trust: signatures are verified only under public keys the caller
supplies (feature `signature-keys`). Checksum
`IntegrityOutcome::Verified` is **not** publisher authenticity.

Implemented against Transparency Exchange API commit
`962a0228af1bfcc1232ac3f79239317ff33fdb04`. The TEA specification is still beta.

This crate depends on `libtea-core` 0.2.0. It does not depend on the CLI.

```toml
[dependencies]
libtea-client = "0.2.0"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

The snippet below uses `libtea-core` types such as `ListParams`, which `libtea-client` re-exports as `libtea_client::core` (from 0.1.5; before that, add `libtea-core` to your dependencies), and `tokio` (`#[tokio::main]`), which it does not re-export.

Edition 2021. MSRV 1.89. License Apache-2.0. TLS uses rustls. Certificate verification stays enabled. The default destination policy allows HTTPS to public addresses.

**MSRV.** The minimum supported Rust version is 1.89 for 0.2.0. Policy: the latest stable release minus about four releases; it is raised only in minor releases, and every raise is listed in the `CHANGELOG.md`. Dependencies use plain caret ranges and `Cargo.lock` is committed, so MSRV is verified with the committed lock file (`cargo +1.89.0 test --workspace --all-targets --locked`).

This snippet is compiled as a doctest but marked `no_run`, because it would contact a network host. Other examples that build are `examples/filter_by_identifier_type.rs` and `examples/paginate_components.rs`.

```rust,no_run
use libtea_client::Client;
use libtea_client::core::enums::IdentifierType;
use libtea_client::core::ListParams;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Client::builder().build()?;
    let service = client.service("https://api.example.com", "1.0.0")?;
    let query = ListParams::default().with_id_type(IdentifierType::ComplianceDocument);
    let page = service.query_components(&query).await?;
    println!("{} components", page.results.len());
    Ok(())
}
```

To reach a server from its domain alone, without a TEI or a known API base, `Client::connect_well_known` (**Experimental**) reads `https://{domain}/.well-known/tea`, tries the advertised endpoints in the order `Client::discover` uses, and returns a `Service` for the first one that answers a `GET /products?pageSize=1` probe. A `401` or `403` counts as an answer; a transport error, a timeout, a `5xx`, a `404` that is not a TEA error or a body that is not a product page moves on to the next endpoint, within `Limits::max_discovery_attempts`. The domain must be a valid TEI domain name.

```rust,no_run
use libtea_client::Client;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Client::builder().build()?;
    let service = client.connect_well_known("example.com").await?;
    println!("{} v{}", service.root(), service.api_version());
    Ok(())
}
```

`ListParams::default()` leaves every field unset and does not require the sort type to implement `Default`. `ListParams`, `Limits`, and `PageFollowLimits` are `#[non_exhaustive]`: build them from `default()` with the `with_*` setters. Pagination is caller-managed: copy `next_page_token` into `page_token` and keep the other fields. A local HTTP origin needs `DestinationPolicy::allow_origin` for that origin only.

**Following pages and bulk fetches (Experimental).** Each list method has a `follow_` counterpart (`follow_query_products`, `follow_list_product_releases`, `follow_query_product_releases`, `follow_list_product_release_collections` and the four component ones) that returns a stream of `FollowedPage`s. It sends `next_page_token` back with the caller's other parameters, fetches one page at a time as the stream is polled, and stops at `PageFollowLimits` (32 pages and 10 000 items by default) or when the server repeats a token; the last page says why in `stop` (`PageFollowStop`). An error is yielded once and ends the stream. `get_products`, `get_product_releases`, `get_component_releases` and `get_latest_artifacts` fetch a list of ids concurrently, at most `Limits::max_in_flight` at a time and through the client's shared request limiter, and return one `Result` per id in the order of the ids, so one missing id does not hide the others. Collect them into `Result<Vec<_>, _>` to stop at the first error in input order instead. The snippet also uses `futures-util` (`TryStreamExt`).

```rust,no_run
use futures_util::TryStreamExt;
use libtea_client::core::{ListParams, ProductId};
use libtea_client::{Client, PageFollowLimits, PageFollowStop};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Client::builder().build()?;
    let service = client.service("https://api.example.com", "1.0.0")?;
    let limits = PageFollowLimits::default().with_max_pages(10);
    let pages: Vec<_> = service
        .follow_query_products(&ListParams::default(), limits)
        .try_collect()
        .await?;
    if pages.last().and_then(|page| page.stop.as_ref()) != Some(&PageFollowStop::Exhausted) {
        eprintln!("stopped early: the list may be incomplete");
    }
    let ids: Vec<ProductId> = pages
        .iter()
        .flat_map(|page| page.page.results.iter().map(|product| product.uuid))
        .collect();
    for (id, product) in ids.iter().zip(service.get_products(&ids).await) {
        match product {
            Ok(product) => println!("{id}\t{}", product.name),
            Err(error) => eprintln!("{id}: {error}"),
        }
    }
    Ok(())
}
```

Environment proxies (`HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`) are honored by default. Through a proxy the DNS-based destination checks are **not** enforced, because the proxy resolves the hostname; `ClientBuilder::ignore_env_proxies(true)` connects directly and keeps them.

**Authentication.** `ClientBuilder::api_key(ApiKey::new(id, secret))` exchanges an API key at `POST /token` when a resource answers `401` with a `Bearer` challenge. A caller that already holds an access token issued out of band sets `ClientBuilder::bearer_token(BearerToken::new(token))` instead; it is sent as `Authorization: Bearer` from the first request and never exchanged or refreshed, so a `401` with a `Bearer` challenge fails with `ClientError::AuthenticationRequired`. Setting both is a build error. Either credential goes only to requests under the versioned API prefix of an origin passed to `Client::service` (or of a discovered origin with `allow_discovered_credentials(true)`), never to artifact or signature URLs or to a redirect off that prefix. `Debug` redacts the secret and the token. See `docs/auth.md`.

```rust,no_run
use libtea_client::{BearerToken, Client};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let token = std::env::var("TEA_ACCESS_TOKEN")?;
    let client = Client::builder()
        .bearer_token(BearerToken::new(token))
        .build()?;
    let _service = client.service("https://api.example.com", "1.0.0")?;
    Ok(())
}
```

A match on SHA-1 checksums only is `IntegrityOutcome::Weak`, not `Verified`, and the download fails unless `ClientBuilder::allow_weak_checksums(true)` is set.

`libtea_client::url` re-exports the `url` crate used in `ClientBuilder::well_known_fetch_url`; a major-version bump of `url` is a breaking change of this crate (see the semver note in `libtea-core`).

By default the client requires an advertised API version equal to a supported one (1.0.0). `ClientBuilder::lenient_versions(true)` also accepts `1` / `1.0` and any *stable* version with the same major (pre-releases only on an exact match), for servers that advertise those forms; exact matches are always tried before same-major ones. **Risk:** the models were checked against the 1.0.0 schemas only, so a server that matches on version may still send responses this client misreads. Leave it off unless you need it.

Checksum `IntegrityOutcome::Verified` covers decoded artifact bytes only. It does not establish publisher authenticity. With the `signature-keys` feature, `signature::KeyVerifier` checks raw Ed25519 and ECDSA P-256 detached signatures over the decoded bytes under `PublicKey`s the caller supplies, and nothing else; OpenPGP, CMS and Sigstore verification are not implemented. Without the feature, signature downloads are not cryptographically interpreted.

The workspace guide is at <https://github.com/Mehrn0ush/libtea-rs>.
