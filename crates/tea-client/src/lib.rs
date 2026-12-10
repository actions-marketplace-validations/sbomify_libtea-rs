//! Async consumer client for the Transparency Exchange API 1.0.0.
//!
//! **Independent implementation.** Not an official CycloneDX project release.
//! Not a conformance certificate. Checksum
//! [`libtea_core::IntegrityOutcome::Verified`] means declared digests matched
//! **decoded** artifact bytes only — it is **not** publisher authenticity and
//! not cryptographic signature verification. See [`signature`].
//!
//! Transport uses rustls. Certificate verification stays enabled. Discovery
//! and artifact URLs are checked against [`libtea_core::DestinationPolicy`] before each
//! connection, including addresses returned by DNS.
//!
//! **Proxies:** `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` (and lowercase forms)
//! are honored by default. Through a proxy the DNS-based destination checks
//! are **not** enforced, because the proxy, not this client, resolves the
//! hostname; scheme, userinfo, literal-IP, and redirect checks still apply.
//! [`ClientBuilder::ignore_env_proxies`] connects directly and keeps the DNS
//! checks.
//!
//! **Weak checksums:** a match on SHA-1 checksums only is
//! [`libtea_core::IntegrityOutcome::Weak`] and the download fails with
//! [`ClientError::Integrity`], unless [`ClientBuilder::allow_weak_checksums`]
//! is set.
//!
//! Token refresh is single-flight per origin on a [`Client`]: one async lock
//! per API origin serializes `POST /token` for that origin; other origins do
//! not wait for it. For a same-origin burst of resource `401`s with no usable
//! cached bearer, waiters coalesce to **one** `POST /token`: they reuse the
//! stored bearer after a success, and waiters that queued during a failed
//! exchange return its failure. A waiter that finds a just-stored token
//! already expired (very short lifetime) exchanges again. `POST /token` is
//! bounded by [`Limits::request_timeout`]. This is a per-burst bound, not a
//! process-wide exactly-once guarantee (see `docs/auth.md`).

//!
//! The crate README follows; its Rust snippets are compiled as doctests.
//!
#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod cache;
pub mod conformance;
mod download;
mod error;
pub mod page_stream;
mod service;
pub mod signature;
mod transport;

// `url::Url` appears in `ClientBuilder::well_known_fetch_url`; see the semver note in `libtea-core`.
pub use url;

/// The whole of `libtea-core` (types such as `Tei`, `ListParams`,
/// `DestinationPolicy`), so a project that only uses this client needs no direct
/// `libtea-core` dependency. It is the same crate: a type here is the type
/// `libtea-core` exports, and this crate always uses the same `libtea-core`
/// version as its own. A breaking release of `libtea-core` is a breaking release
/// of this crate.
///
/// ```
/// use libtea_client::core::Tei;
///
/// let tei = Tei::parse("tei://example.com/uuid/2ff3ae7c-8eab-4e0b-9b8b-1a0c4c4c1c2d").unwrap();
/// // The same type `libtea-core` exports.
/// let same: &libtea_core::Tei = &tei;
/// assert_eq!(same, &tei);
/// ```
pub use libtea_core as core;

pub use cache::{cache_clear, cache_stat, CacheConfig, CacheStats};
pub use download::{FileDownload, FileDownloadOptions, StreamedDownload};
pub use error::ClientError;
pub use page_stream::{follow_pages, FollowedPage, PageFollowLimits, PageFollowStop};
pub use service::{ArtifactFetch, CleFetch, DownloadedArtifact, Service, SignatureFetch};
pub use signature::{
    detect_signature_format, FormatOnlyVerifier, SignatureFormat, SignatureVerification,
    SignatureVerifier, SignatureVerifyOutcome, SignedContent, VerifyRequest,
};
pub use transport::{ApiKey, BearerToken, Client, ClientBuilder, Limits};

use libtea_core::{tea_error_code, DiscoveryInfo, ProductReleaseId, Tei, WellKnownDocument};
use url::Url;

use crate::transport::{header_str, map_api_error, operation_url, Call, CONTENT_TYPE_HEADER};

impl ResolvedRelease {
    /// Build a resolved release, for example from a cached discovery result.
    #[must_use]
    pub fn new(
        product_release: ProductReleaseId,
        root_url: impl Into<String>,
        api_version: impl Into<String>,
    ) -> Self {
        Self {
            product_release,
            root_url: root_url.into(),
            api_version: api_version.into(),
        }
    }
}

/// A product release selected from `/discovery`, with the server and version to call next.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ResolvedRelease {
    /// Product release UUID.
    pub product_release: ProductReleaseId,
    /// API root without a version prefix.
    pub root_url: String,
    /// Exact advertised version string.
    pub api_version: String,
}

/// For each release from `/discovery`, the server and version to call next.
pub(crate) fn resolve_releases(
    releases: Vec<DiscoveryInfo>,
    supported: &libtea_core::SupportedApi,
) -> Result<Vec<ResolvedRelease>, ClientError> {
    let mut resolved = Vec::with_capacity(releases.len());
    for release in releases {
        let server = release.select_server(supported)?;
        let chosen = server.into_iter().next().ok_or_else(|| {
            ClientError::Model(libtea_core::ModelError::Invalid(
                "discovery returned no usable server".into(),
            ))
        })?;
        resolved.push(ResolvedRelease {
            product_release: release.product_release,
            root_url: chosen.root_url,
            api_version: chosen.version,
        });
    }
    Ok(resolved)
}

impl Client {
    /// Resolve a TEI through `.well-known/tea` and `/discovery`.
    ///
    /// A TEA 404 from `/discovery` stops the search and returns
    /// [`ClientError::Unresolved`]. It is not treated as a missing route and
    /// it is not evidence that no updates exist. `401` and `403` do not fail
    /// over to another endpoint.
    ///
    /// # Errors
    ///
    /// Returns an error when the TEI cannot be resolved or discovery attempts
    /// are exhausted.
    pub async fn discover(&self, tei: &Tei) -> Result<Vec<ResolvedRelease>, ClientError> {
        let (candidates, mut attempts) = self.well_known_candidates(&tei.well_known_url()).await?;
        let mut last_stage_error = ClientError::DiscoveryFailed {
            stage: "api",
            attempts,
        };
        for candidate in candidates {
            if attempts >= self.inner.limits.max_discovery_attempts {
                return Err(ClientError::DiscoveryFailed {
                    stage: "api",
                    attempts,
                });
            }
            attempts += 1;
            let (_, prefix) = self.candidate_base(&candidate)?;
            let discovery_url = operation_url(&prefix, "discovery", &[("tei", tei.as_str())])?;
            let response = self
                .inner
                .send(Call {
                    method: reqwest::Method::GET,
                    url: discovery_url,
                    api_prefix: Some(prefix.clone()),
                    artifact: false,
                    body: None,
                    content_type: None,
                    basic_auth: false,
                    if_none_match: None,
                    if_modified_since: None,
                    max_body: self.inner.limits.max_json_bytes,
                })
                .await;
            let response = match response {
                Ok(response) => response,
                Err(
                    error @ (ClientError::AuthenticationRequired
                    | ClientError::Forbidden
                    | ClientError::Token { .. }),
                ) => return Err(error),
                Err(error) => {
                    last_stage_error = error;
                    self.inner.backoff(attempts).await;
                    continue;
                }
            };
            if response.status.as_u16() == 401 || response.status.as_u16() == 403 {
                return Err(map_api_error(&response));
            }
            if response.status.as_u16() == 404 {
                if let Some(error) = tea_error_code(
                    header_str(&response.headers, CONTENT_TYPE_HEADER),
                    &response.body,
                ) {
                    let message = libtea_core::TeaErrorBody::parse(&response.body)
                        .ok()
                        .and_then(|body| body.message);
                    return Err(ClientError::Unresolved {
                        error: libtea_core::escape_control_chars(&error),
                        message: message.map(|text| libtea_core::escape_control_chars(&text)),
                    });
                }
                last_stage_error = map_api_error(&response);
                self.inner.backoff(attempts).await;
                continue;
            }
            if !response.status.is_success() {
                last_stage_error = map_api_error(&response);
                self.inner.backoff(attempts).await;
                continue;
            }
            let parsed = if self.inner.supported.is_lenient() {
                DiscoveryInfo::parse_list_lenient(&response.body)
            } else {
                DiscoveryInfo::parse_list(&response.body)
            };
            let releases = match parsed {
                Ok(releases) => releases,
                Err(error) => {
                    last_stage_error = ClientError::Model(error);
                    self.inner.backoff(attempts).await;
                    continue;
                }
            };
            return resolve_releases(releases, &self.inner.supported);
        }
        Err(last_stage_error)
    }

    /// Connect to the TEA API that a domain publishes in its
    /// `.well-known/tea` document, without a TEI.
    ///
    /// **Experimental:** may change in a 0.x minor release.
    ///
    /// This is the first half of [`Client::discover`] for a bare domain:
    /// `domain` must be a valid TEI domain name
    /// ([`well_known_url_for_domain`](libtea_core::well_known_url_for_domain)),
    /// `https://{domain}/.well-known/tea` (or
    /// [`ClientBuilder::well_known_fetch_url`] when set) is fetched under the
    /// same destination policy and size limit, and the endpoints are tried in
    /// the order [`WellKnownDocument::select`] gives: highest mutually supported
    /// version, then priority. Fetching the document counts as one attempt, and
    /// all attempts are bounded by [`Limits::max_discovery_attempts`].
    ///
    /// With no TEI there is nothing to send to `/discovery`, so each candidate
    /// base is probed with `GET {root}/v{version}/products?pageSize=1`. Every
    /// TEA 1.0 server serves that operation, it reads at most one product, and
    /// the spec gives it the same `401`/`403` answers as any other operation.
    /// The base answers, and is returned, when the probe gets
    /// - a `2xx` whose body is a page of products (a `200` from a catch-all
    ///   page that is not TEA JSON does not count),
    /// - `401` or `403` (a TEA server that wants credentials), or
    /// - a `404` with a TEA error body (an authoritative TEA answer).
    ///
    /// Anything else is a non-answer and the next candidate is tried, as
    /// `discover` does: a transport error, a timeout, a `5xx` or throttling
    /// left after retries, a `404` that is not a TEA error, another status, or
    /// a body that is not a product page. A `HEAD` of the versioned prefix
    /// would be cheaper but is not an operation in the specification, so a
    /// live server may answer it with `404` or `405`.
    ///
    /// As with `discover`, the API key is sent to the candidate bases during
    /// probing only when [`ClientBuilder::allow_discovered_credentials`] is
    /// set. The base that is returned is the probed one, bound like
    /// [`Client::open`] binds a resolved release: its origin receives this
    /// client's credentials only with that opt-in, or after the caller selects
    /// it with [`Client::service`].
    /// [`Service::root`] and [`Service::api_version`] tell which candidate was
    /// chosen.
    ///
    /// # Errors
    ///
    /// - [`ClientError::Model`] when `domain` is not a valid TEI domain name,
    ///   the document is not valid, or it advertises no supported version.
    /// - [`ClientError::Policy`] when the destination policy refuses the
    ///   well-known URL or a candidate base.
    /// - [`ClientError::Token`] when the token endpoint of a candidate
    ///   rejects the API key.
    /// - [`ClientError::DiscoveryFailed`] when the document cannot be fetched
    ///   (stage `well-known`) or the attempt limit is reached (stage `api`);
    ///   when every candidate was tried, the last candidate's error.
    pub async fn connect_well_known(&self, domain: &str) -> Result<Service, ClientError> {
        let default_url = libtea_core::well_known_url_for_domain(domain).map_err(|error| {
            ClientError::Model(libtea_core::ModelError::Invalid(error.to_string()))
        })?;
        let (candidates, mut attempts) = self.well_known_candidates(&default_url).await?;
        let mut last_stage_error = ClientError::DiscoveryFailed {
            stage: "api",
            attempts,
        };
        let mut probe = libtea_core::ListParams::default();
        probe.page_size = Some(1);
        for candidate in candidates {
            if attempts >= self.inner.limits.max_discovery_attempts {
                return Err(ClientError::DiscoveryFailed {
                    stage: "api",
                    attempts,
                });
            }
            attempts += 1;
            let (root, _) = self.candidate_base(&candidate)?;
            let probe_service = Service::from_parts(self.clone(), root, candidate.version.clone())?;
            match probe_service.query_products(&probe).await {
                Ok(_)
                | Err(
                    ClientError::AuthenticationRequired
                    | ClientError::Forbidden
                    | ClientError::Api { status: 401, .. }
                    | ClientError::Api {
                        status: 404,
                        tea_error: Some(_),
                        ..
                    },
                ) => return Ok(probe_service),
                Err(error @ ClientError::Token { .. }) => return Err(error),
                Err(error) => {
                    tracing::debug!(attempts, "well-known endpoint did not answer the probe");
                    last_stage_error = error;
                    self.inner.backoff(attempts).await;
                }
            }
        }
        Err(last_stage_error)
    }

    /// The well-known stage shared by [`Client::discover`] and
    /// [`Client::connect_well_known`]: fetch the document from `default_url`
    /// (or the configured override) and order its endpoints. Returns the
    /// candidates and the attempts used so far.
    async fn well_known_candidates(
        &self,
        default_url: &str,
    ) -> Result<(Vec<libtea_core::version::SelectedEndpoint>, u32), ClientError> {
        let attempts = 1u32;
        let well_known_url = match &self.inner.well_known_override {
            Some(url) => url.clone(),
            None => Url::parse(default_url).map_err(|_| {
                ClientError::Model(libtea_core::ModelError::Invalid(
                    "well-known URL is not valid".into(),
                ))
            })?,
        };
        let document = match self.fetch_well_known(&well_known_url).await {
            Ok(document) => document,
            Err(error) => {
                tracing::debug!(attempts, "well-known discovery failed");
                return Err(match error {
                    ClientError::Transport(_) | ClientError::Timeout | ClientError::TooLarge => {
                        ClientError::DiscoveryFailed {
                            stage: "well-known",
                            attempts,
                        }
                    }
                    other => other,
                });
            }
        };
        Ok((document.select(&self.inner.supported)?, attempts))
    }

    /// Check a selected endpoint against the destination policy and return its
    /// root and versioned API prefix. The root's origin is authorized for the
    /// API key only when discovered credentials are allowed.
    fn candidate_base(
        &self,
        candidate: &libtea_core::version::SelectedEndpoint,
    ) -> Result<(Url, Url), ClientError> {
        let root = Url::parse(&candidate.root_url).map_err(|_| {
            ClientError::Model(libtea_core::ModelError::Invalid(
                "discovery root URL".into(),
            ))
        })?;
        self.inner.policy.check_url(&root)?;
        if self.inner.allow_discovered_credentials {
            self.authorize_origin(&root)?;
        }
        let prefix = Url::parse(&libtea_core::versioned_api_prefix(
            root.as_str().trim_end_matches('/'),
            &candidate.version,
        )?)
        .map_err(|_| {
            ClientError::Model(libtea_core::ModelError::Invalid(
                "versioned discovery URL".into(),
            ))
        })?;
        Ok((root, prefix))
    }

    /// Open a service for a resolved release.
    ///
    /// # Errors
    ///
    /// Returns an error when the selected base URL is not allowed.
    /// Opening a discovered release does not authorize its origin to receive
    /// the API key unless [`ClientBuilder::allow_discovered_credentials`] is set
    /// or the caller has already selected that origin with [`Client::service`].
    pub fn open(&self, release: &ResolvedRelease) -> Result<Service, ClientError> {
        let root = libtea_core::parse_api_base(&release.root_url)?;
        self.inner.policy.check_url(&root)?;
        let version = if self.inner.supported.is_lenient() {
            libtea_core::ApiVersion::parse_lenient(&release.api_version)?
        } else {
            libtea_core::ApiVersion::parse(&release.api_version)?
        };
        if self.inner.allow_discovered_credentials {
            self.authorize_origin(&root)?;
        }
        Service::from_parts(self.clone(), root, version.as_str().to_owned())
    }

    async fn fetch_well_known(&self, url: &Url) -> Result<WellKnownDocument, ClientError> {
        self.inner.policy.check_url(url)?;
        let response = self
            .inner
            .send(Call {
                method: reqwest::Method::GET,
                url: url.clone(),
                api_prefix: None,
                artifact: false,
                body: None,
                content_type: None,
                basic_auth: false,
                if_none_match: None,
                if_modified_since: None,
                max_body: self.inner.limits.max_discovery_bytes,
            })
            .await?;
        if !response.status.is_success() {
            return Err(map_api_error(&response));
        }
        Ok(if self.inner.supported.is_lenient() {
            WellKnownDocument::parse_lenient(&response.body)?
        } else {
            WellKnownDocument::parse(&response.body)?
        })
    }
}
#[cfg(doctest)]
mod non_exhaustive_guards;
