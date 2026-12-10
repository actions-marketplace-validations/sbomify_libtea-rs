//! Server conformance checks: run a TEA 1.0.0 server through the consumer API and report what it
//! got right, as py-libtea's `libtea.conformance` does.
//!
//! [`run`] calls the server through a [`Service`] and returns one [`CheckResult`] per check in
//! [`CHECKS`], in order. Earlier checks record the UUIDs they find in the [`Context`] (a product,
//! its release, a component, its release, an artifact), so later checks reach the whole graph from
//! one TEI, or from whatever the server lists. A check that has nothing to work with is
//! [`CheckStatus::Skip`]ped with the reason.
//!
//! The checks are py-libtea's, for TEA 1.x, under the same names, so results compare across the
//! two SDKs. Passing them does not make a server conformant: they check what this client can
//! observe through the consumer API.
//!
//! Parsing is the client's own: every response a check reads went through the same validation as
//! any other call, so a server that names a field in `snake_case` or sends a malformed UUID fails
//! the check that read it.

use libtea_core::enums::{CollectionSort, ProductSort, ReleaseSort};
use libtea_core::{
    ArtifactId, ComponentId, ComponentReleaseId, ListParams, Page, ProductId, ProductReleaseId,
};

use crate::{CleFetch, ClientError, Service};

/// The outcome of one check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CheckStatus {
    /// The server did what the check expects.
    Pass,
    /// It did not.
    Fail,
    /// The check had nothing to work with (no data on the server, or an optional feature the
    /// server does not implement).
    Skip,
    /// Allowed, but not recommended.
    Warn,
}

impl CheckStatus {
    /// `pass`, `fail`, `skip` or `warn`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Skip => "skip",
            Self::Warn => "warn",
        }
    }
}

/// One check's result.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckResult {
    /// The check's name, one of [`CHECKS`].
    pub name: &'static str,
    /// Its outcome.
    pub status: CheckStatus,
    /// Why, in a sentence.
    pub message: String,
}

impl CheckResult {
    fn new(name: &'static str, status: CheckStatus, message: impl Into<String>) -> Self {
        Self {
            name,
            status,
            message: message.into(),
        }
    }
}

/// What a run starts from, and what its checks find along the way.
///
/// Give a TEI ([`Context::with_tei`]) so the run starts from a known release; without one it
/// starts from whatever the server lists. Any UUID set before the run is used instead of one a
/// check would find.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Context {
    /// The TEI to discover.
    pub tei: Option<String>,
    /// A product.
    pub product: Option<ProductId>,
    /// A product release.
    pub product_release: Option<ProductReleaseId>,
    /// A component.
    pub component: Option<ComponentId>,
    /// A component release.
    pub component_release: Option<ComponentReleaseId>,
    /// An artifact.
    pub artifact: Option<ArtifactId>,
    /// Every UUID the checks read, in order.
    pub collected: Vec<String>,
}

impl Context {
    /// A context that starts from `tei`.
    #[must_use]
    pub fn with_tei(tei: impl Into<String>) -> Self {
        Self {
            tei: Some(tei.into()),
            ..Self::default()
        }
    }

    fn collect(&mut self, uuid: impl ToString) {
        self.collected.push(uuid.to_string());
    }
}

/// Every check [`run`] makes, in order.
pub const CHECKS: [&str; 28] = [
    "discovery",
    "discovery_404",
    "list_products",
    "search_products",
    "get_product",
    "get_product_404",
    "product_releases",
    "list_product_releases",
    "search_product_releases",
    "get_product_release",
    "product_release_collection_latest",
    "product_release_collections",
    "product_release_collection_version",
    "get_component",
    "component_releases",
    "component_release",
    "component_release_collections",
    "get_artifact",
    "artifact_formats_required",
    "product_cle",
    "product_release_cle",
    "component_cle",
    "component_release_cle",
    "cle_event_ordering",
    "uuid_format",
    "pagination_fields",
    "pagination_token",
    "camel_case_fields",
];

/// The CLE checks: the only ones a server without lifecycle data skips.
pub const CLE_CHECKS: [&str; 5] = [
    "product_cle",
    "product_release_cle",
    "component_cle",
    "component_release_cle",
    "cle_event_ordering",
];

/// A UUID no TEA server has: the zero UUID.
const ZERO_UUID: &str = "00000000-0000-0000-0000-000000000000";
/// Empty pages followed (TEA 1.x pages may be empty and still have more) before giving up.
const MAX_EMPTY_PAGES: usize = 10;

fn pass(name: &'static str, message: impl Into<String>) -> CheckResult {
    CheckResult::new(name, CheckStatus::Pass, message)
}

fn fail(name: &'static str, message: impl Into<String>) -> CheckResult {
    CheckResult::new(name, CheckStatus::Fail, message)
}

fn skip(name: &'static str, message: impl Into<String>) -> CheckResult {
    CheckResult::new(name, CheckStatus::Skip, message)
}

/// Whether `error` is a TEA 404 (an `Api` 404 with a TEA error body).
fn is_tea_not_found(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Api {
            status: 404,
            tea_error: Some(_),
            ..
        }
    )
}

/// The first page with results, following `nextPageToken` past empty pages.
async fn first_nonempty_page<T, F, Fut>(mut fetch: F) -> Result<Page<T>, String>
where
    F: FnMut(Option<String>) -> Fut,
    Fut: std::future::Future<Output = Result<Page<T>, ClientError>>,
{
    let mut page = fetch(None).await.map_err(|e| e.to_string())?;
    let mut empty = 0;
    while page.results.is_empty() && page.has_next {
        empty += 1;
        if empty > MAX_EMPTY_PAGES {
            return Err(format!(
                "{MAX_EMPTY_PAGES} empty pages in a row still had hasNext set"
            ));
        }
        page = fetch(page.next_page_token.clone())
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(page)
}

fn params<S>(size: u32, token: Option<String>) -> ListParams<S> {
    let params = ListParams::default().with_page_size(size);
    match token {
        Some(t) => params.with_page_token(t),
        None => params,
    }
}

/// Run every check in [`CHECKS`] against `service`, in order.
pub async fn run(service: &Service, mut ctx: Context) -> (Vec<CheckResult>, Context) {
    let mut results = Vec::with_capacity(CHECKS.len());
    results.push(discovery(service, &mut ctx).await);
    results.push(discovery_404(service).await);
    results.push(list_products(service, &mut ctx).await);
    results.push(search_products(service, &ctx).await);
    results.push(get_product(service, &mut ctx).await);
    results.push(get_product_404(service).await);
    results.push(product_releases(service, &mut ctx).await);
    results.push(list_product_releases(service, &mut ctx).await);
    results.push(search_product_releases(service, &ctx).await);
    results.push(get_product_release(service, &mut ctx).await);
    results.push(product_release_collection_latest(service, &mut ctx).await);
    results.push(product_release_collections(service, &ctx).await);
    results.push(product_release_collection_version(service, &ctx).await);
    results.push(get_component(service, &mut ctx).await);
    results.push(component_releases(service, &mut ctx).await);
    results.push(component_release(service, &mut ctx).await);
    results.push(component_release_collections(service, &ctx).await);
    results.push(get_artifact(service, &mut ctx).await);
    results.push(artifact_formats_required(service, &ctx).await);
    results.extend(cle(service, &ctx).await);
    results.push(uuid_format(&ctx));
    results.push(pagination_fields(service).await);
    results.push(pagination_token(service).await);
    results.push(camel_case_fields(&ctx));
    debug_assert_eq!(
        results.iter().map(|r| r.name).collect::<Vec<_>>(),
        CHECKS.to_vec()
    );
    (results, ctx)
}

// --- discovery ---

async fn discovery(service: &Service, ctx: &mut Context) -> CheckResult {
    const NAME: &str = "discovery";
    let Some(tei) = ctx.tei.clone() else {
        return skip(NAME, "no TEI provided");
    };
    match service.discover_identifier(Some(&tei), None).await {
        Ok(found) if found.is_empty() => fail(NAME, "discovery returned an empty array"),
        Ok(found) => {
            ctx.product_release.get_or_insert(found[0].product_release);
            ctx.collect(found[0].product_release);
            pass(NAME, format!("discovered {} release(s)", found.len()))
        }
        Err(e) => fail(NAME, format!("discovery failed: {e}")),
    }
}

async fn discovery_404(service: &Service) -> CheckResult {
    const NAME: &str = "discovery_404";
    let tei = format!("tei://nonexistent.example.com/uuid/{ZERO_UUID}");
    match service.discover_identifier(Some(&tei), None).await {
        Err(ClientError::Unresolved { .. }) => pass(NAME, "an unknown TEI is a TEA 404"),
        Err(ClientError::Api { status: 404, .. }) => {
            fail(NAME, "an unknown TEI is a 404 without a TEA error body")
        }
        Err(e) => fail(NAME, format!("expected a TEA 404, got: {e}")),
        Ok(found) => fail(
            NAME,
            format!("expected a TEA 404, got {} release(s)", found.len()),
        ),
    }
}

// --- products ---

async fn list_products(service: &Service, ctx: &mut Context) -> CheckResult {
    const NAME: &str = "list_products";
    let page = first_nonempty_page(|token| async move {
        service
            .query_products(&params::<ProductSort>(10, token))
            .await
    })
    .await;
    match page {
        Err(e) => fail(NAME, format!("listing products failed: {e}")),
        Ok(p) if p.results.is_empty() => skip(NAME, "no products on the server"),
        Ok(p) => {
            ctx.product.get_or_insert(p.results[0].uuid);
            ctx.collect(p.results[0].uuid);
            pass(NAME, format!("listed {} product(s)", p.results.len()))
        }
    }
}

async fn search_products(service: &Service, ctx: &Context) -> CheckResult {
    const NAME: &str = "search_products";
    let Some(id) = ctx.product else {
        return skip(NAME, "no product UUID available");
    };
    let product = match service.get_product(id).await {
        Ok(p) => p,
        Err(e) => return fail(NAME, format!("getting the product failed: {e}")),
    };
    let Some(ident) = product.identifiers.first() else {
        return skip(NAME, "the product has no identifiers to search by");
    };
    let (id_type, id_value) = (ident.id_type.clone(), ident.id_value.clone());
    let page = first_nonempty_page(|token| {
        let mut query = params::<ProductSort>(10, token);
        query.id_type = Some(id_type.clone());
        query.id_value = Some(id_value.clone());
        async move { service.query_products(&query).await }
    })
    .await;
    match page {
        Err(e) => fail(NAME, format!("searching products failed: {e}")),
        Ok(p) if p.results.is_empty() => fail(NAME, "a search by a known identifier found nothing"),
        Ok(p) => pass(
            NAME,
            format!("a search by a known identifier found {}", p.results[0].uuid),
        ),
    }
}

async fn get_product(service: &Service, ctx: &mut Context) -> CheckResult {
    const NAME: &str = "get_product";
    let Some(id) = ctx.product else {
        return skip(NAME, "no product UUID available");
    };
    match service.get_product(id).await {
        Ok(p) => {
            ctx.collect(p.uuid);
            pass(NAME, format!("got product {}", p.name))
        }
        Err(e) => fail(NAME, format!("getting the product failed: {e}")),
    }
}

async fn get_product_404(service: &Service) -> CheckResult {
    const NAME: &str = "get_product_404";
    let id = ProductId::parse(ZERO_UUID).expect("the zero UUID parses");
    match service.get_product(id).await {
        Err(e) if is_tea_not_found(&e) => pass(NAME, "an unknown product is a TEA 404"),
        Err(e) => fail(NAME, format!("expected a TEA 404, got: {e}")),
        Ok(_) => fail(NAME, "expected a 404, got a product"),
    }
}

async fn product_releases(service: &Service, ctx: &mut Context) -> CheckResult {
    const NAME: &str = "product_releases";
    let Some(id) = ctx.product else {
        return skip(NAME, "no product UUID available");
    };
    let page = first_nonempty_page(|token| async move {
        service
            .list_product_releases(id, &params::<ReleaseSort>(10, token))
            .await
    })
    .await;
    match page {
        Err(e) => fail(NAME, format!("listing the product's releases failed: {e}")),
        Ok(p) if p.results.is_empty() => skip(NAME, "the product has no releases"),
        Ok(p) => {
            ctx.product_release.get_or_insert(p.results[0].uuid);
            ctx.collect(p.results[0].uuid);
            pass(NAME, format!("got {} release(s)", p.results.len()))
        }
    }
}

// --- product releases ---

async fn list_product_releases(service: &Service, ctx: &mut Context) -> CheckResult {
    const NAME: &str = "list_product_releases";
    let page = first_nonempty_page(|token| async move {
        service
            .query_product_releases(&params::<ReleaseSort>(10, token))
            .await
    })
    .await;
    match page {
        Err(e) => fail(NAME, format!("listing product releases failed: {e}")),
        Ok(p) if p.results.is_empty() => skip(NAME, "no product releases on the server"),
        Ok(p) => {
            ctx.product_release.get_or_insert(p.results[0].uuid);
            ctx.collect(p.results[0].uuid);
            pass(
                NAME,
                format!("listed {} product release(s)", p.results.len()),
            )
        }
    }
}

async fn search_product_releases(service: &Service, ctx: &Context) -> CheckResult {
    const NAME: &str = "search_product_releases";
    let Some(id) = ctx.product_release else {
        return skip(NAME, "no product release UUID available");
    };
    let release = match service.get_product_release(id).await {
        Ok(r) => r.release,
        Err(e) => return fail(NAME, format!("getting the product release failed: {e}")),
    };
    let Some(ident) = release.identifiers.as_ref().and_then(|i| i.first()) else {
        return skip(NAME, "the product release has no identifiers to search by");
    };
    let (id_type, id_value) = (ident.id_type.clone(), ident.id_value.clone());
    let page = first_nonempty_page(|token| {
        let mut query = params::<ReleaseSort>(10, token);
        query.id_type = Some(id_type.clone());
        query.id_value = Some(id_value.clone());
        async move { service.query_product_releases(&query).await }
    })
    .await;
    match page {
        Err(e) => fail(NAME, format!("searching product releases failed: {e}")),
        Ok(p) if p.results.is_empty() => fail(NAME, "a search by a known identifier found nothing"),
        Ok(p) => pass(
            NAME,
            format!("a search by a known identifier found {}", p.results[0].uuid),
        ),
    }
}

async fn get_product_release(service: &Service, ctx: &mut Context) -> CheckResult {
    const NAME: &str = "get_product_release";
    let Some(id) = ctx.product_release else {
        return skip(NAME, "no product release UUID available");
    };
    match service.get_product_release(id).await {
        Ok(r) => {
            ctx.collect(r.release.uuid);
            if let Some(c) = r.release.components.first() {
                ctx.component.get_or_insert(c.uuid);
                ctx.collect(c.uuid);
            }
            pass(NAME, format!("got release {}", r.release.version))
        }
        Err(e) => fail(NAME, format!("getting the product release failed: {e}")),
    }
}

async fn product_release_collection_latest(service: &Service, ctx: &mut Context) -> CheckResult {
    const NAME: &str = "product_release_collection_latest";
    let Some(id) = ctx.product_release else {
        return skip(NAME, "no product release UUID available");
    };
    match service.get_latest_product_release_collection(id).await {
        Ok(c) => {
            if let Some(a) = c.artifacts.first() {
                ctx.artifact.get_or_insert(a.uuid);
                ctx.collect(a.uuid);
            }
            pass(
                NAME,
                format!(
                    "got collection version {} with {} artifact(s)",
                    c.version,
                    c.artifacts.len()
                ),
            )
        }
        Err(e) => fail(NAME, format!("getting the latest collection failed: {e}")),
    }
}

async fn product_release_collections(service: &Service, ctx: &Context) -> CheckResult {
    const NAME: &str = "product_release_collections";
    let Some(id) = ctx.product_release else {
        return skip(NAME, "no product release UUID available");
    };
    match service
        .list_product_release_collections(id, &params::<CollectionSort>(10, None))
        .await
    {
        Ok(p) => pass(
            NAME,
            format!("got {} collection version(s)", p.results.len()),
        ),
        Err(e) => fail(NAME, format!("listing collections failed: {e}")),
    }
}

async fn product_release_collection_version(service: &Service, ctx: &Context) -> CheckResult {
    const NAME: &str = "product_release_collection_version";
    let Some(id) = ctx.product_release else {
        return skip(NAME, "no product release UUID available");
    };
    match service.get_product_release_collection(id, 1).await {
        Ok(c) => pass(NAME, format!("got collection version {}", c.version)),
        Err(e) if is_tea_not_found(&e) => skip(NAME, "collection version 1 not found"),
        Err(e) => fail(NAME, format!("getting collection version 1 failed: {e}")),
    }
}

// --- components ---

async fn get_component(service: &Service, ctx: &mut Context) -> CheckResult {
    const NAME: &str = "get_component";
    let Some(id) = ctx.component else {
        return skip(NAME, "no component UUID available");
    };
    match service.get_component(id).await {
        Ok(c) => {
            ctx.collect(c.uuid);
            pass(NAME, format!("got component {}", c.name))
        }
        Err(e) => fail(NAME, format!("getting the component failed: {e}")),
    }
}

async fn component_releases(service: &Service, ctx: &mut Context) -> CheckResult {
    const NAME: &str = "component_releases";
    let Some(id) = ctx.component else {
        return skip(NAME, "no component UUID available");
    };
    let page = first_nonempty_page(|token| async move {
        service
            .list_component_releases(id, &params::<ReleaseSort>(10, token))
            .await
    })
    .await;
    match page {
        Err(e) => fail(
            NAME,
            format!("listing the component's releases failed: {e}"),
        ),
        Ok(p) if p.results.is_empty() => skip(NAME, "the component has no releases"),
        Ok(p) => {
            ctx.component_release.get_or_insert(p.results[0].uuid);
            ctx.collect(p.results[0].uuid);
            pass(NAME, format!("got {} release(s)", p.results.len()))
        }
    }
}

async fn component_release(service: &Service, ctx: &mut Context) -> CheckResult {
    const NAME: &str = "component_release";
    let Some(id) = ctx.component_release else {
        return skip(NAME, "no component release UUID available");
    };
    match service.get_component_release(id).await {
        Ok(r) => {
            ctx.collect(r.release.uuid);
            if let Some(a) = r.latest_collection.artifacts.first() {
                ctx.artifact.get_or_insert(a.uuid);
                ctx.collect(a.uuid);
            }
            pass(NAME, format!("got release {}", r.release.version))
        }
        Err(e) => fail(NAME, format!("getting the component release failed: {e}")),
    }
}

async fn component_release_collections(service: &Service, ctx: &Context) -> CheckResult {
    const NAME: &str = "component_release_collections";
    let Some(id) = ctx.component_release else {
        return skip(NAME, "no component release UUID available");
    };
    match service
        .list_component_release_collections(id, &params::<CollectionSort>(10, None))
        .await
    {
        Ok(p) => pass(
            NAME,
            format!("got {} collection version(s)", p.results.len()),
        ),
        Err(e) => fail(NAME, format!("listing collections failed: {e}")),
    }
}

// --- artifacts ---

async fn get_artifact(service: &Service, ctx: &mut Context) -> CheckResult {
    const NAME: &str = "get_artifact";
    let Some(id) = ctx.artifact else {
        return skip(NAME, "no artifact UUID available");
    };
    match service.get_latest_artifact(id).await {
        Ok(a) => {
            ctx.collect(a.uuid);
            pass(
                NAME,
                format!(
                    "got artifact {}",
                    a.name.unwrap_or_else(|| a.uuid.to_string())
                ),
            )
        }
        Err(e) => fail(NAME, format!("getting the artifact failed: {e}")),
    }
}

/// py-libtea warns about an artifact without formats; this client's model rejects one (TEA 1.0.0
/// requires at least one), so here it fails. The warning remains for a parsed artifact that has
/// none, should the model ever accept that.
async fn artifact_formats_required(service: &Service, ctx: &Context) -> CheckResult {
    const NAME: &str = "artifact_formats_required";
    let Some(id) = ctx.artifact else {
        return skip(NAME, "no artifact UUID available");
    };
    match service.get_latest_artifact(id).await {
        Ok(a) if a.formats.is_empty() => {
            CheckResult::new(NAME, CheckStatus::Warn, "the artifact has no formats")
        }
        Ok(a) => pass(
            NAME,
            format!("the artifact has {} format(s)", a.formats.len()),
        ),
        Err(e) => fail(NAME, format!("getting the artifact failed: {e}")),
    }
}

// --- CLE ---

/// One CLE endpoint, by entity.
async fn cle_of(
    service: &Service,
    ctx: &Context,
    entity: usize,
) -> Option<Result<CleFetch, ClientError>> {
    Some(match entity {
        0 => service.get_product_cle(ctx.product?).await,
        1 => service.get_product_release_cle(ctx.product_release?).await,
        2 => service.get_component_cle(ctx.component?).await,
        _ => {
            service
                .get_component_release_cle(ctx.component_release?)
                .await
        }
    })
}

async fn cle(service: &Service, ctx: &Context) -> Vec<CheckResult> {
    const ENTITIES: [(&str, &str); 4] = [
        ("product_cle", "product"),
        ("product_release_cle", "product release"),
        ("component_cle", "component"),
        ("component_release_cle", "component release"),
    ];
    let mut results = Vec::new();
    let mut ordered: Option<Vec<i64>> = None;
    for (i, (name, entity)) in ENTITIES.into_iter().enumerate() {
        results.push(match cle_of(service, ctx, i).await {
            None => skip(name, format!("no {entity} UUID available")),
            Some(Ok(CleFetch::Events(cle))) => {
                if ordered.is_none() && cle.events.len() >= 2 {
                    ordered = Some(cle.events.iter().map(|e| e.id).collect());
                }
                pass(name, format!("got CLE with {} event(s)", cle.events.len()))
            }
            Some(Ok(CleFetch::NotImplemented { .. })) => skip(
                name,
                format!("the server does not implement CLE for a {entity}"),
            ),
            Some(Err(e)) if is_tea_not_found(&e) => {
                skip(name, format!("the server has no CLE for this {entity}"))
            }
            Some(Err(e)) => fail(name, format!("getting the CLE failed: {e}")),
        });
    }
    const ORDERING: &str = "cle_event_ordering";
    results.push(match ordered {
        None => skip(
            ORDERING,
            "no CLE with 2 or more events to check the order of",
        ),
        Some(ids) if ids.windows(2).all(|w| w[0] >= w[1]) => pass(
            ORDERING,
            format!(
                "CLE events are ordered by id, descending ({} events)",
                ids.len()
            ),
        ),
        Some(ids) => fail(
            ORDERING,
            format!("CLE events are not ordered by id, descending: {ids:?}"),
        ),
    });
    results
}

// --- cross-cutting ---

fn uuid_format(ctx: &Context) -> CheckResult {
    const NAME: &str = "uuid_format";
    if ctx.collected.is_empty() {
        return skip(NAME, "no UUIDs collected");
    }
    let canonical = |u: &str| {
        u.len() == 36
            && u.char_indices().all(|(i, c)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    c == '-'
                } else {
                    c.is_ascii_digit() || ('a'..='f').contains(&c)
                }
            })
    };
    let bad: Vec<&String> = ctx.collected.iter().filter(|u| !canonical(u)).collect();
    if bad.is_empty() {
        pass(
            NAME,
            format!("all {} UUIDs are canonical", ctx.collected.len()),
        )
    } else {
        fail(
            NAME,
            format!("{} UUID(s) are not canonical: {bad:?}", bad.len()),
        )
    }
}

async fn pagination_fields(service: &Service) -> CheckResult {
    const NAME: &str = "pagination_fields";
    match service
        .query_products(&params::<ProductSort>(10, None))
        .await
    {
        Ok(p) if p.results.len() > 10 => fail(
            NAME,
            format!("pageSize=10 returned {} results", p.results.len()),
        ),
        Ok(p) => pass(
            NAME,
            format!(
                "pageSize respected ({} result(s) for pageSize=10)",
                p.results.len()
            ),
        ),
        Err(e) => fail(NAME, format!("listing products failed: {e}")),
    }
}

async fn pagination_token(service: &Service) -> CheckResult {
    const NAME: &str = "pagination_token";
    let first = match service
        .query_products(&params::<ProductSort>(1, None))
        .await
    {
        Ok(p) => p,
        Err(e) => return fail(NAME, format!("listing products failed: {e}")),
    };
    let (true, Some(token)) = (first.has_next, first.next_page_token.clone()) else {
        return skip(NAME, "fewer than two products on the server");
    };
    let second = match service
        .query_products(&params::<ProductSort>(1, Some(token.clone())))
        .await
    {
        Ok(p) => p,
        Err(e) => return fail(NAME, format!("following nextPageToken failed: {e}")),
    };
    if second.has_next && second.next_page_token.as_deref() == Some(token.as_str()) {
        return fail(
            NAME,
            "pageToken did not advance: page 2 repeated page 1's nextPageToken",
        );
    }
    let repeated: Vec<_> = second
        .results
        .iter()
        .filter(|p| first.results.iter().any(|q| q.uuid == p.uuid))
        .map(|p| p.uuid.to_string())
        .collect();
    if repeated.is_empty() {
        pass(NAME, "pageToken advanced to a different page")
    } else {
        fail(
            NAME,
            format!("pageToken did not advance: page 2 repeated {repeated:?}"),
        )
    }
}

fn camel_case_fields(ctx: &Context) -> CheckResult {
    const NAME: &str = "camel_case_fields";
    if ctx.collected.is_empty() {
        skip(
            NAME,
            "no data read from the server to confirm camelCase fields",
        )
    } else {
        pass(
            NAME,
            "camelCase confirmed: every response parsed with the camelCase field names",
        )
    }
}
