//! Multi-upstream live city guide example using WASI 0.3 (`p3`) async.
//!
//! # Statelessness Audit (`ephemeral` & `shared` Safe)
//!
//! This cell contains **ZERO** request-scoped global or `static` mutable state (`OnceLock`,
//! `Mutex`, `Atomic*`, or `thread_local!`). All runtime configuration is read per request from
//! `std::env::var` and the inbound [`Request`], so the exact same compiled `.wasm` binary can
//! switch between `execution.mode = "ephemeral"` and `execution.mode = "shared"` purely via
//! `cell.json` through the local development command.
//!
//! # Live Multi-Upstream Async Pipeline (Zero API Keys Required)
//!
//! 1. **Stage 1 (concurrent)**:
//!    - Open-Meteo Geocoding API (`GEOCODE_BASE_URL`, default `https://geocoding-api.open-meteo.com`)
//!    - Frankfurter Live FX API (`FX_BASE_URL`, default `https://api.frankfurter.dev`)
//! 2. **Stage 2 (concurrent fan-out via `cells_sdk::http::send_all`)**:
//!    - Open-Meteo Live Weather API (`WEATHER_BASE_URL`, default `https://api.open-meteo.com`)
//!    - Photon Live OSM Museums (`PLACES_BASE_URL`, default `https://photon.komoot.io`, `tourism:museum`)
//!    - Photon Live OSM Parks (`leisure:park`, when `category` is `all` or `park`)
//!    - Wikipedia Live Geosearch (`LANDMARK_BASE_URL`, default `https://en.wikipedia.org`)
//! 3. **Stage 3 (in-Wasm CPU aggregation & ranking)**:
//!    - Deduplicate OSM way/node duplicates, compute exact Haversine distance from city center,
//!      attach nearest real landmark, apply filters/ranking/pagination, and emit structured JSON.

use cells_sdk::http::{self, HttpError, OutboundRequest, OutboundResponse};
use cells_sdk::{Method, Request, Response};
use serde::{Deserialize, Serialize};

const DEFAULT_GEOCODE_BASE_URL: &str = "https://geocoding-api.open-meteo.com";
const DEFAULT_FX_BASE_URL: &str = "https://api.frankfurter.dev";
const DEFAULT_WEATHER_BASE_URL: &str = "https://api.open-meteo.com";
const DEFAULT_PLACES_BASE_URL: &str = "https://photon.komoot.io";
const DEFAULT_LANDMARK_BASE_URL: &str = "https://en.wikipedia.org";
const DEFAULT_UPSTREAM_TIMEOUT_MS: u64 = 6_000;
const USER_AGENT: &str = "cells-city-guide/0.1";
const EARTH_RADIUS_KM: f64 = 6_371.008_8;
const CITY_BBOX_DELTA_DEG: f64 = 0.45;

#[derive(Debug, Clone)]
struct UpstreamConfig {
    geocode_base: String,
    fx_base: String,
    weather_base: String,
    places_base: String,
    landmark_base: String,
    upstream_mode: &'static str,
    timeout_ms: u64,
    auth_token: Option<String>,
    env_tag: Option<String>,
}

impl UpstreamConfig {
    fn from_env() -> Self {
        let geocode_env = non_empty_env("GEOCODE_BASE_URL");
        let fx_env = non_empty_env("FX_BASE_URL");
        let weather_env = non_empty_env("WEATHER_BASE_URL");
        let places_env = non_empty_env("PLACES_BASE_URL");
        let landmark_env = non_empty_env("LANDMARK_BASE_URL");

        let upstream_mode = if geocode_env.is_none()
            && fx_env.is_none()
            && weather_env.is_none()
            && places_env.is_none()
            && landmark_env.is_none()
        {
            "live"
        } else {
            "custom"
        };

        let timeout_ms = non_empty_env("UPSTREAM_TIMEOUT_MS")
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|v| *v > 0)
            .unwrap_or(DEFAULT_UPSTREAM_TIMEOUT_MS);

        Self {
            geocode_base: trim_trailing_slash(
                geocode_env.as_deref().unwrap_or(DEFAULT_GEOCODE_BASE_URL),
            ),
            fx_base: trim_trailing_slash(fx_env.as_deref().unwrap_or(DEFAULT_FX_BASE_URL)),
            weather_base: trim_trailing_slash(
                weather_env.as_deref().unwrap_or(DEFAULT_WEATHER_BASE_URL),
            ),
            places_base: trim_trailing_slash(
                places_env.as_deref().unwrap_or(DEFAULT_PLACES_BASE_URL),
            ),
            landmark_base: trim_trailing_slash(
                landmark_env.as_deref().unwrap_or(DEFAULT_LANDMARK_BASE_URL),
            ),
            upstream_mode,
            timeout_ms,
            auth_token: non_empty_env("UPSTREAM_AUTH_TOKEN"),
            env_tag: non_empty_env("CITY_ENV_TAG"),
        }
    }

    fn build_get(&self, url: String, timeout_ms: u64) -> OutboundRequest {
        let mut req = OutboundRequest::get(url)
            .header("user-agent", USER_AGENT.as_bytes().to_vec())
            .header("accept", b"application/json".to_vec())
            .timeout_ms(timeout_ms);
        // Attach optional secret upstream auth token without ever echoing it in responses/logs.
        if let Some(token) = self.auth_token.as_deref() {
            req = req.header("x-upstream-token", token.as_bytes().to_vec());
        }
        req
    }
}

fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn trim_trailing_slash(url: &str) -> String {
    url.trim_end_matches('/').to_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlaceCategoryFilter {
    All,
    Museum,
    Park,
}

impl PlaceCategoryFilter {
    fn parse(raw: Option<&str>) -> Result<Self, &'static str> {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            None | Some("all") => Ok(Self::All),
            Some("museum") => Ok(Self::Museum),
            Some("park") => Ok(Self::Park),
            Some(_) => Err("invalid category; expected 'all', 'museum', or 'park'"),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Museum => "museum",
            Self::Park => "park",
        }
    }

    fn include_museums(self) -> bool {
        matches!(self, Self::All | Self::Museum)
    }

    fn include_parks(self) -> bool {
        matches!(self, Self::All | Self::Park)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortMode {
    Relevance,
    DistanceAsc,
    NameAsc,
}

impl SortMode {
    fn parse(raw: Option<&str>) -> Result<Self, &'static str> {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            None | Some("relevance") => Ok(Self::Relevance),
            Some("distance_asc") => Ok(Self::DistanceAsc),
            Some("name_asc") => Ok(Self::NameAsc),
            Some(_) => Err("invalid sort; expected 'relevance', 'distance_asc', or 'name_asc'"),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Relevance => "relevance",
            Self::DistanceAsc => "distance_asc",
            Self::NameAsc => "name_asc",
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SearchInput {
    city: Option<String>,
    q: Option<String>,
    district: Option<String>,
    max_distance_km: Option<f64>,
    category: Option<String>,
    sort: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
}

#[derive(Debug, Clone)]
struct NormalizedQuery {
    city: String,
    q: Option<String>,
    district: Option<String>,
    max_distance_km: Option<f64>,
    category: PlaceCategoryFilter,
    sort: SortMode,
    limit: usize,
    offset: usize,
}

impl NormalizedQuery {
    fn from_input(input: SearchInput) -> Result<Self, &'static str> {
        let city = match input.city {
            None => "Tokyo".to_owned(),
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err("parameter 'city' must not be empty");
                }
                trimmed.to_owned()
            }
        };

        if let Some(dist) = input.max_distance_km
            && (!dist.is_finite() || dist < 0.0)
        {
            return Err("parameter 'max_distance_km' must be a non-negative finite number");
        }

        let category = PlaceCategoryFilter::parse(input.category.as_deref())?;
        let sort = SortMode::parse(input.sort.as_deref())?;
        let limit = input.limit.unwrap_or(10).clamp(1, 50);
        let offset = input.offset.unwrap_or(0);

        let q = clean_opt(input.q);
        let district = clean_opt(input.district);

        Ok(Self {
            city,
            q,
            district,
            max_distance_km: input.max_distance_km,
            category,
            sort,
            limit,
            offset,
        })
    }
}

// ----------------------------------------------------------------------------
// Upstream response schemas
// ----------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct GeocodePayload {
    #[serde(default)]
    results: Vec<GeocodeCandidate>,
}

#[derive(Debug, Clone, Deserialize)]
struct GeocodeCandidate {
    name: String,
    latitude: f64,
    longitude: f64,
    #[serde(default)]
    country: Option<String>,
    #[serde(default)]
    country_code: Option<String>,
    #[serde(default)]
    admin1: Option<String>,
    #[serde(default)]
    timezone: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct FxRates {
    #[serde(rename = "CNY", skip_serializing_if = "Option::is_none")]
    cny: Option<f64>,
    #[serde(rename = "EUR", skip_serializing_if = "Option::is_none")]
    eur: Option<f64>,
    #[serde(rename = "GBP", skip_serializing_if = "Option::is_none")]
    gbp: Option<f64>,
    #[serde(rename = "JPY", skip_serializing_if = "Option::is_none")]
    jpy: Option<f64>,
    #[serde(rename = "KRW", skip_serializing_if = "Option::is_none")]
    krw: Option<f64>,
    #[serde(rename = "SGD", skip_serializing_if = "Option::is_none")]
    sgd: Option<f64>,
}

impl FxRates {
    fn count(&self) -> usize {
        [self.cny, self.eur, self.gbp, self.jpy, self.krw, self.sgd]
            .into_iter()
            .filter(Option::is_some)
            .count()
    }
}

#[derive(Debug, Deserialize)]
struct FxPayload {
    base: String,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    rates: FxRates,
}

#[derive(Debug, Deserialize)]
struct WeatherPayload {
    current: Option<WeatherCurrent>,
}

#[derive(Debug, Deserialize)]
struct WeatherCurrent {
    #[serde(default)]
    time: Option<String>,
    #[serde(default)]
    temperature_2m: Option<f64>,
    #[serde(default)]
    apparent_temperature: Option<f64>,
    #[serde(default)]
    relative_humidity_2m: Option<u8>,
    #[serde(default)]
    wind_speed_10m: Option<f64>,
    #[serde(default)]
    weather_code: Option<u16>,
}

#[derive(Debug, Deserialize)]
struct PhotonPayload {
    #[serde(default)]
    features: Vec<PhotonFeature>,
}

#[derive(Debug, Deserialize)]
struct PhotonFeature {
    #[serde(default)]
    properties: PhotonProperties,
    geometry: Option<PhotonGeometry>,
}

#[derive(Debug, Default, Deserialize)]
struct PhotonProperties {
    #[serde(default)]
    osm_type: Option<String>,
    #[serde(default)]
    osm_id: Option<i64>,
    #[serde(default)]
    osm_value: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    street: Option<String>,
    #[serde(default)]
    housenumber: Option<String>,
    #[serde(default)]
    locality: Option<String>,
    #[serde(default)]
    district: Option<String>,
    #[serde(default)]
    city: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    country: Option<String>,
    #[serde(default)]
    countrycode: Option<String>,
    #[serde(default)]
    postcode: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PhotonGeometry {
    #[serde(default)]
    coordinates: Vec<f64>,
}

#[derive(Debug, Deserialize)]
struct WikiPayload {
    query: Option<WikiQueryBlock>,
}

#[derive(Debug, Deserialize)]
struct WikiQueryBlock {
    #[serde(default)]
    geosearch: Vec<WikiGeosearchItem>,
}

#[derive(Debug, Deserialize)]
struct WikiGeosearchItem {
    title: String,
    lat: f64,
    lon: f64,
}

// ----------------------------------------------------------------------------
// Internal aggregation & output models
// ----------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct RawPlace {
    osm_type: Option<String>,
    osm_id: Option<i64>,
    name: String,
    category: String,
    street: Option<String>,
    district: Option<String>,
    locality: Option<String>,
    city: Option<String>,
    state: Option<String>,
    country: Option<String>,
    country_code: Option<String>,
    postcode: Option<String>,
    latitude: f64,
    longitude: f64,
}

#[derive(Debug, Clone)]
struct Landmark {
    title: String,
    source: &'static str,
    latitude: f64,
    longitude: f64,
}

#[derive(Debug, Clone, Serialize)]
struct ResolvedCity {
    name: String,
    country: Option<String>,
    country_code: Option<String>,
    admin1: Option<String>,
    timezone: Option<String>,
    latitude: f64,
    longitude: f64,
}

#[derive(Debug, Clone, Serialize)]
struct WeatherSnapshot {
    #[serde(skip_serializing_if = "Option::is_none")]
    observed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature_c: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    apparent_temperature_c: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    relative_humidity_pct: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wind_speed_kmh: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    weather_code: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    condition: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
struct FxSnapshot {
    base: String,
    date: Option<String>,
    rates: FxRates,
}

#[derive(Debug, Clone, Serialize)]
struct NearestLandmark {
    title: String,
    source: &'static str,
    distance_km: f64,
}

#[derive(Debug, Clone, Serialize)]
struct PlaceItem {
    osm_id: Option<String>,
    name: String,
    category: String,
    address: Option<String>,
    district: Option<String>,
    city: Option<String>,
    country: Option<String>,
    country_code: Option<String>,
    postcode: Option<String>,
    latitude: f64,
    longitude: f64,
    distance_km: f64,
    nearest_landmark: Option<NearestLandmark>,
    relevance_score: f64,
}

#[derive(Debug, Clone, Serialize)]
struct UpstreamStatus {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    count: Option<usize>,
}

impl UpstreamStatus {
    fn ok(status: u16, count: usize) -> Self {
        Self {
            ok: true,
            status: Some(status),
            error: None,
            count: Some(count),
        }
    }

    fn err(status: Option<u16>, error: impl Into<String>) -> Self {
        Self {
            ok: false,
            status,
            error: Some(error.into()),
            count: None,
        }
    }
}

#[derive(Debug, Serialize)]
struct FiltersSummary<'a> {
    city: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    q: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    district: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_distance_km: Option<f64>,
    category: &'a str,
    sort: &'a str,
}

#[derive(Debug, Default, Clone, Serialize)]
struct UpstreamsSummary {
    #[serde(skip_serializing_if = "Option::is_none")]
    geocode: Option<UpstreamStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fx: Option<UpstreamStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    weather: Option<UpstreamStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    museums: Option<UpstreamStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parks: Option<UpstreamStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    landmarks: Option<UpstreamStatus>,
}

#[derive(Debug, Serialize)]
struct SearchResponse<'a> {
    cell: &'a str,
    abi: &'static str,
    upstream_mode: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    env_tag: Option<&'a str>,
    owner: Option<&'a str>,
    request_id: Option<&'a str>,
    city: ResolvedCity,
    #[serde(skip_serializing_if = "Option::is_none")]
    weather: Option<WeatherSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fx: Option<FxSnapshot>,
    upstreams: UpstreamsSummary,
    filters: FiltersSummary<'a>,
    total: usize,
    returned: usize,
    offset: usize,
    limit: usize,
    items: Vec<PlaceItem>,
}

#[derive(Debug, Serialize)]
struct HealthBody<'a> {
    status: &'static str,
    cell: &'a str,
    abi: &'static str,
    upstream_mode: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    env_tag: Option<&'a str>,
    owner: Option<&'a str>,
    request_id: Option<&'a str>,
}

#[derive(Debug, Serialize)]
struct ErrorBody<'a> {
    error: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    upstreams: Option<UpstreamsSummary>,
}

// ----------------------------------------------------------------------------
// Handler entrypoint
// ----------------------------------------------------------------------------

async fn handle(req: Request) -> Response {
    let cfg = UpstreamConfig::from_env();

    match req.path() {
        "/" | "/health" => Response::json(
            200,
            &HealthBody {
                status: "ok",
                cell: req.cell().unwrap_or("city-guide"),
                abi: "p3",
                upstream_mode: cfg.upstream_mode,
                env_tag: cfg.env_tag.as_deref(),
                owner: req.owner(),
                request_id: req.request_id(),
            },
        )
        .with_header("x-cell-demo", "city-guide"),
        "/search" => {
            let input = match req.method() {
                Method::Get => parse_query_params(&req),
                Method::Post => {
                    if req.body().is_empty() {
                        Ok(SearchInput::default())
                    } else {
                        req.json::<SearchInput>()
                            .map_err(|_| "invalid JSON body for city guide search")
                    }
                }
                _ => {
                    return Response::json(
                        405,
                        &ErrorBody {
                            error: "method not allowed; use GET or POST /search",
                            upstreams: None,
                        },
                    );
                }
            };

            let normalized = match input.and_then(NormalizedQuery::from_input) {
                Ok(q) => q,
                Err(msg) => {
                    return Response::json(
                        400,
                        &ErrorBody {
                            error: msg,
                            upstreams: None,
                        },
                    );
                }
            };

            execute_live_search(&req, &cfg, normalized).await
        }
        _ => Response::json(
            404,
            &ErrorBody {
                error: "unknown endpoint; use GET /health or GET|POST /search",
                upstreams: None,
            },
        ),
    }
}

fn parse_query_params(req: &Request) -> Result<SearchInput, &'static str> {
    let max_distance_km = match req.query_param("max_distance_km") {
        Some(raw) if !raw.trim().is_empty() => Some(
            raw.trim()
                .parse::<f64>()
                .map_err(|_| "invalid max_distance_km; expected a number")?,
        ),
        _ => None,
    };
    let limit = match req.query_param("limit") {
        Some(raw) if !raw.trim().is_empty() => Some(
            raw.trim()
                .parse::<usize>()
                .map_err(|_| "invalid limit; expected an integer")?,
        ),
        _ => None,
    };
    let offset = match req.query_param("offset") {
        Some(raw) if !raw.trim().is_empty() => Some(
            raw.trim()
                .parse::<usize>()
                .map_err(|_| "invalid offset; expected an integer")?,
        ),
        _ => None,
    };

    Ok(SearchInput {
        city: req.query_param("city"),
        q: req.query_param("q"),
        district: req.query_param("district"),
        max_distance_km,
        category: req.query_param("category"),
        sort: req.query_param("sort"),
        limit,
        offset,
    })
}

async fn execute_live_search(
    req: &Request,
    cfg: &UpstreamConfig,
    query: NormalizedQuery,
) -> Response {
    let mut upstreams = UpstreamsSummary::default();

    // ------------------------------------------------------------------------
    // Stage 1: Concurrent geocoding (required) + live FX rates (optional)
    // ------------------------------------------------------------------------
    let geocode_url = format!(
        "{}/v1/search?name={}&count=3&language=en&format=json",
        cfg.geocode_base,
        url_encode(&query.city)
    );
    let fx_url = format!(
        "{}/v1/latest?base=USD&symbols=JPY,CNY,EUR,GBP,KRW,SGD",
        cfg.fx_base
    );

    let stage1 = http::send_all(vec![
        cfg.build_get(geocode_url, cfg.timeout_ms),
        cfg.build_get(fx_url, cfg.timeout_ms),
    ])
    .await;

    let mut stage1_iter = stage1.into_iter();
    let geocode_res = stage1_iter
        .next()
        .unwrap_or_else(|| Err(HttpError::Network("missing geocode response".to_owned())));
    let fx_res = stage1_iter
        .next()
        .unwrap_or_else(|| Err(HttpError::Network("missing fx response".to_owned())));

    let fx_snapshot = match parse_json_upstream::<FxPayload>(fx_res) {
        Ok((status, payload)) => {
            upstreams.fx = Some(UpstreamStatus::ok(status, payload.rates.count()));
            Some(FxSnapshot {
                base: payload.base,
                date: payload.date,
                rates: payload.rates,
            })
        }
        Err(status_err) => {
            upstreams.fx = Some(status_err);
            None
        }
    };

    let city = match parse_json_upstream::<GeocodePayload>(geocode_res) {
        Ok((status, payload)) => {
            upstreams.geocode = Some(UpstreamStatus::ok(status, payload.results.len()));
            let Some(top) = payload.results.into_iter().next() else {
                return Response::json(
                    404,
                    &ErrorBody {
                        error: "city not found in geocoding upstream",
                        upstreams: Some(upstreams),
                    },
                )
                .with_header("x-cell-demo", "city-guide");
            };
            ResolvedCity {
                name: top.name,
                country: top.country,
                country_code: top.country_code,
                admin1: top.admin1,
                timezone: top.timezone,
                latitude: top.latitude,
                longitude: top.longitude,
            }
        }
        Err(status_err) => {
            upstreams.geocode = Some(status_err);
            return Response::json(
                502,
                &ErrorBody {
                    error: "geocoding upstream failed",
                    upstreams: Some(upstreams),
                },
            )
            .with_header("x-cell-demo", "city-guide");
        }
    };

    // ------------------------------------------------------------------------
    // Stage 2: Concurrent weather + museums + parks + Wikipedia fan-out
    // ------------------------------------------------------------------------
    let photon_query = query.q.as_deref().unwrap_or(city.name.as_str());
    let encoded_photon_q = url_encode(photon_query);

    #[derive(Clone, Copy)]
    enum Stage2Kind {
        Weather,
        Museums,
        Parks,
        WikiLandmarks,
    }

    let mut stage2_kinds = Vec::with_capacity(4);
    let mut stage2_reqs = Vec::with_capacity(4);

    let lat_s = format_coord5(city.latitude);
    let lon_s = format_coord5(city.longitude);
    let bbox = format!(
        "{},{},{},{}",
        format_coord5((city.longitude - CITY_BBOX_DELTA_DEG).clamp(-180.0, 180.0)),
        format_coord5((city.latitude - CITY_BBOX_DELTA_DEG).clamp(-90.0, 90.0)),
        format_coord5((city.longitude + CITY_BBOX_DELTA_DEG).clamp(-180.0, 180.0)),
        format_coord5((city.latitude + CITY_BBOX_DELTA_DEG).clamp(-90.0, 90.0)),
    );

    {
        let weather_url = format!(
            "{}/v1/forecast?latitude={lat_s}&longitude={lon_s}&current=temperature_2m,apparent_temperature,relative_humidity_2m,wind_speed_10m,weather_code&timezone=auto",
            cfg.weather_base
        );
        stage2_kinds.push(Stage2Kind::Weather);
        stage2_reqs.push(cfg.build_get(weather_url, cfg.timeout_ms));
    }

    if query.category.include_museums() {
        let url = format!(
            "{}/api/?q={encoded_photon_q}&osm_tag=tourism:museum&lat={lat_s}&lon={lon_s}&bbox={bbox}&limit=25",
            cfg.places_base
        );
        stage2_kinds.push(Stage2Kind::Museums);
        stage2_reqs.push(cfg.build_get(url, cfg.timeout_ms));
    }

    if query.category.include_parks() {
        let url = format!(
            "{}/api/?q={encoded_photon_q}&osm_tag=leisure:park&lat={lat_s}&lon={lon_s}&bbox={bbox}&limit=20",
            cfg.places_base
        );
        stage2_kinds.push(Stage2Kind::Parks);
        stage2_reqs.push(cfg.build_get(url, cfg.timeout_ms));
    }

    {
        // Percent-encode `|` as `%7C` for strict RFC 3986 URI compatibility.
        let wiki_url = format!(
            "{}/w/api.php?action=query&list=geosearch&gscoord={lat_s}%7C{lon_s}&gsradius=3000&gslimit=12&format=json",
            cfg.landmark_base
        );
        stage2_kinds.push(Stage2Kind::WikiLandmarks);
        stage2_reqs.push(cfg.build_get(wiki_url, cfg.timeout_ms));
    }

    let stage2_resps = http::send_all(stage2_reqs).await;

    let mut weather_snapshot = None;
    let mut raw_places = Vec::new();
    let mut landmarks = Vec::new();
    let mut museums_ok = false;
    let mut parks_ok = false;

    for (kind, resp) in stage2_kinds.into_iter().zip(stage2_resps) {
        match kind {
            Stage2Kind::Weather => match parse_json_upstream::<WeatherPayload>(resp) {
                Ok((status, payload)) => {
                    if let Some(cur) = payload.current {
                        upstreams.weather = Some(UpstreamStatus::ok(status, 1));
                        weather_snapshot = Some(WeatherSnapshot {
                            observed_at: cur.time,
                            temperature_c: cur.temperature_2m,
                            apparent_temperature_c: cur.apparent_temperature,
                            relative_humidity_pct: cur.relative_humidity_2m,
                            wind_speed_kmh: cur.wind_speed_10m,
                            weather_code: cur.weather_code,
                            condition: cur.weather_code.map(weather_code_label),
                        });
                    } else {
                        upstreams.weather = Some(UpstreamStatus::err(
                            Some(status),
                            "missing 'current' weather object",
                        ));
                    }
                }
                Err(status_err) => {
                    upstreams.weather = Some(status_err);
                }
            },
            Stage2Kind::Museums => match parse_json_upstream::<PhotonPayload>(resp) {
                Ok((status, payload)) => {
                    let parsed = extract_photon_places(payload, "museum");
                    upstreams.museums = Some(UpstreamStatus::ok(status, parsed.len()));
                    raw_places.extend(parsed);
                    museums_ok = true;
                }
                Err(status_err) => {
                    upstreams.museums = Some(status_err);
                }
            },
            Stage2Kind::Parks => match parse_json_upstream::<PhotonPayload>(resp) {
                Ok((status, payload)) => {
                    let parsed = extract_photon_places(payload, "park");
                    upstreams.parks = Some(UpstreamStatus::ok(status, parsed.len()));
                    raw_places.extend(parsed);
                    parks_ok = true;
                }
                Err(status_err) => {
                    upstreams.parks = Some(status_err);
                }
            },
            Stage2Kind::WikiLandmarks => match parse_json_upstream::<WikiPayload>(resp) {
                Ok((status, payload)) => {
                    let items = payload
                        .query
                        .map(|q| q.geosearch)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|item| !item.title.trim().is_empty())
                        .map(|item| Landmark {
                            title: item.title,
                            source: "wikipedia",
                            latitude: item.lat,
                            longitude: item.lon,
                        })
                        .collect::<Vec<_>>();
                    upstreams.landmarks = Some(UpstreamStatus::ok(status, items.len()));
                    landmarks = items;
                }
                Err(status_err) => {
                    upstreams.landmarks = Some(status_err);
                }
            },
        }
    }

    let primary_ok = match query.category {
        PlaceCategoryFilter::All => museums_ok || parks_ok,
        PlaceCategoryFilter::Museum => museums_ok,
        PlaceCategoryFilter::Park => parks_ok,
    };
    if !primary_ok {
        return Response::json(
            502,
            &ErrorBody {
                error: "places upstream failed",
                upstreams: Some(upstreams),
            },
        )
        .with_header("x-cell-demo", "city-guide");
    }

    // ------------------------------------------------------------------------
    // Stage 3: Deduplication, Haversine ranking, landmark enrichment & paging
    // ------------------------------------------------------------------------
    let (total, items) = aggregate_and_rank_places(&city, raw_places, &landmarks, &query);
    let returned = items.len();

    Response::json(
        200,
        &SearchResponse {
            cell: req.cell().unwrap_or("city-guide"),
            abi: "p3",
            upstream_mode: cfg.upstream_mode,
            env_tag: cfg.env_tag.as_deref(),
            owner: req.owner(),
            request_id: req.request_id(),
            city,
            weather: weather_snapshot,
            fx: fx_snapshot,
            upstreams,
            filters: FiltersSummary {
                city: &query.city,
                q: query.q.as_deref(),
                district: query.district.as_deref(),
                max_distance_km: query.max_distance_km,
                category: query.category.as_str(),
                sort: query.sort.as_str(),
            },
            total,
            returned,
            offset: query.offset,
            limit: query.limit,
            items,
        },
    )
    .with_header("x-cell-demo", "city-guide")
}

fn parse_json_upstream<T: serde::de::DeserializeOwned>(
    res: Result<OutboundResponse, HttpError>,
) -> Result<(u16, T), UpstreamStatus> {
    let resp = res.map_err(|err| UpstreamStatus::err(None, format!("{}: {err}", err.kind())))?;
    let status = resp.status();
    if !resp.is_success() {
        return Err(UpstreamStatus::err(
            Some(status),
            format!("upstream returned HTTP {status}"),
        ));
    }
    let parsed = resp
        .json::<T>()
        .map_err(|err| UpstreamStatus::err(Some(status), format!("invalid JSON payload: {err}")))?;
    Ok((status, parsed))
}

fn extract_photon_places(payload: PhotonPayload, default_category: &str) -> Vec<RawPlace> {
    let mut out = Vec::with_capacity(payload.features.len());
    for feat in payload.features {
        let Some(geom) = feat.geometry else {
            continue;
        };
        if geom.coordinates.len() < 2 {
            continue;
        }
        let lon = geom.coordinates[0];
        let lat = geom.coordinates[1];
        if !lat.is_finite() || !lon.is_finite() {
            continue;
        }
        let props = feat.properties;
        let Some(name) = props
            .name
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
        else {
            continue;
        };
        let street = match (props.street, props.housenumber) {
            (Some(s), Some(num)) if !s.trim().is_empty() && !num.trim().is_empty() => {
                Some(format!("{} {}", s.trim(), num.trim()))
            }
            (Some(s), _) if !s.trim().is_empty() => Some(s.trim().to_owned()),
            _ => None,
        };
        let category = props
            .osm_value
            .as_deref()
            .map(str::trim)
            .filter(|v| *v == "museum" || *v == "park")
            .unwrap_or(default_category)
            .to_owned();

        out.push(RawPlace {
            osm_type: props.osm_type,
            osm_id: props.osm_id,
            name,
            category,
            street,
            district: clean_opt(props.district),
            locality: clean_opt(props.locality),
            city: clean_opt(props.city),
            state: clean_opt(props.state),
            country: clean_opt(props.country),
            country_code: clean_opt(props.countrycode),
            postcode: clean_opt(props.postcode),
            latitude: lat,
            longitude: lon,
        });
    }
    out
}

fn clean_opt(val: Option<String>) -> Option<String> {
    val.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn aggregate_and_rank_places(
    city: &ResolvedCity,
    raw_places: Vec<RawPlace>,
    landmarks: &[Landmark],
    query: &NormalizedQuery,
) -> (usize, Vec<PlaceItem>) {
    let mut seen_osm: Vec<(String, i64)> = Vec::new();
    let mut seen_name_coords: Vec<(String, f64, f64)> = Vec::new();

    let q_lower = query.q.as_deref().map(str::to_ascii_lowercase);
    let district_lower = query.district.as_deref().map(str::to_ascii_lowercase);

    let mut ranked = Vec::new();
    for place in raw_places {
        if let (Some(osm_type), Some(osm_id)) = (&place.osm_type, place.osm_id) {
            let key = (osm_type.clone(), osm_id);
            if seen_osm.contains(&key) {
                continue;
            }
            seen_osm.push(key);
        }

        // Deduplicate co-located OSM Node/Way duplicates with the same normalized name (<= 500m).
        let norm_name = place.name.to_ascii_lowercase();
        if seen_name_coords.iter().any(|(n, lat, lon)| {
            *n == norm_name && haversine_km(*lat, *lon, place.latitude, place.longitude) <= 0.5
        }) {
            continue;
        }
        seen_name_coords.push((norm_name, place.latitude, place.longitude));

        match query.category {
            PlaceCategoryFilter::Museum if place.category != "museum" => continue,
            PlaceCategoryFilter::Park if place.category != "park" => continue,
            _ => {}
        }

        let distance_km = round2(haversine_km(
            city.latitude,
            city.longitude,
            place.latitude,
            place.longitude,
        ));
        if let Some(max_dist) = query.max_distance_km
            && distance_km > max_dist
        {
            continue;
        }

        let district_display = place.district.clone().or_else(|| place.locality.clone());
        let address = format_address(&place);
        let nearest_landmark = find_nearest_landmark(place.latitude, place.longitude, landmarks);

        if let Some(dist_q) = district_lower.as_deref() {
            let matches_district = [
                place.district.as_deref(),
                place.locality.as_deref(),
                place.city.as_deref(),
                place.street.as_deref(),
            ]
            .iter()
            .flatten()
            .any(|field| field.to_ascii_lowercase().contains(dist_q));
            if !matches_district {
                continue;
            }
        }

        if let Some(kw) = q_lower.as_deref() {
            // Photon indexes multilingual OSM tags (`name:en`, `alt_name`, etc.), so keep
            // non-ASCII names already matched by Photon while strictly filtering pure-ASCII rows.
            let matches_kw = !place.name.is_ascii()
                || place.name.to_ascii_lowercase().contains(kw)
                || address
                    .as_deref()
                    .is_some_and(|a| a.to_ascii_lowercase().contains(kw))
                || district_display
                    .as_deref()
                    .is_some_and(|d| d.to_ascii_lowercase().contains(kw))
                || nearest_landmark
                    .as_ref()
                    .is_some_and(|l| l.title.to_ascii_lowercase().contains(kw));
            if !matches_kw {
                continue;
            }
        }

        let relevance_score = compute_relevance_score(
            &place,
            distance_km,
            address.is_some(),
            nearest_landmark.as_ref(),
            q_lower.as_deref(),
        );

        let osm_id = match (&place.osm_type, place.osm_id) {
            (Some(t), Some(id)) => Some(format!("{t}:{id}")),
            (None, Some(id)) => Some(id.to_string()),
            _ => None,
        };

        ranked.push(PlaceItem {
            osm_id,
            name: place.name,
            category: place.category,
            address,
            district: district_display,
            city: place.city.or_else(|| place.state.clone()),
            country: place.country,
            country_code: place.country_code,
            postcode: place.postcode,
            latitude: round5(place.latitude),
            longitude: round5(place.longitude),
            distance_km,
            nearest_landmark,
            relevance_score,
        });
    }

    match query.sort {
        SortMode::DistanceAsc => ranked.sort_by(|a, b| {
            a.distance_km.total_cmp(&b.distance_km).then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
        }),
        SortMode::NameAsc => ranked.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| a.distance_km.total_cmp(&b.distance_km))
        }),
        SortMode::Relevance => ranked.sort_by(|a, b| {
            b.relevance_score
                .total_cmp(&a.relevance_score)
                .then_with(|| a.distance_km.total_cmp(&b.distance_km))
                .then_with(|| {
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase())
                })
        }),
    }

    let total = ranked.len();
    let items = ranked
        .into_iter()
        .skip(query.offset)
        .take(query.limit)
        .collect();
    (total, items)
}

fn format_address(place: &RawPlace) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in [
        place.street.as_deref(),
        place.locality.as_deref(),
        place.district.as_deref(),
        place.city.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if !parts
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(part))
        {
            parts.push(part);
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(", "))
    }
}

fn find_nearest_landmark(lat: f64, lon: f64, landmarks: &[Landmark]) -> Option<NearestLandmark> {
    landmarks
        .iter()
        .map(|lm| {
            let dist = haversine_km(lat, lon, lm.latitude, lm.longitude);
            (lm, dist)
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(lm, dist)| NearestLandmark {
            title: lm.title.clone(),
            source: lm.source,
            distance_km: round2(dist),
        })
}

fn compute_relevance_score(
    place: &RawPlace,
    distance_km: f64,
    has_address: bool,
    nearest_landmark: Option<&NearestLandmark>,
    q_lower: Option<&str>,
) -> f64 {
    let mut score = 60.0;
    score += 30.0 / (1.0 + distance_km * 0.25);
    if has_address {
        score += 4.0;
    }
    if place.postcode.is_some() {
        score += 2.0;
    }
    if let Some(lm) = nearest_landmark {
        score += 4.0 / (1.0 + lm.distance_km);
    }
    if let Some(kw) = q_lower
        && place.name.to_ascii_lowercase().contains(kw)
    {
        score += 15.0;
    }
    round2(score)
}

fn weather_code_label(code: u16) -> &'static str {
    match code {
        0 => "Clear sky",
        1..=3 => "Partly cloudy",
        45 | 48 => "Fog",
        51..=57 => "Drizzle",
        61..=67 | 80..=82 => "Rain",
        71..=77 | 85 | 86 => "Snow",
        95..=99 => "Thunderstorm",
        _ => "Unknown",
    }
}

fn format_coord5(val: f64) -> String {
    let scaled = (val * 100_000.0).round() as i64;
    let sign = if scaled < 0 { "-" } else { "" };
    let abs = scaled.unsigned_abs();
    let whole = abs / 100_000;
    let frac = abs % 100_000;
    format!("{sign}{whole}.{frac:05}")
}

/// Exact great-circle distance between two WGS-84 coordinates in kilometers.
fn haversine_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let d_lat = (lat2 - lat1).to_radians();
    let d_lon = (lon2 - lon1).to_radians();
    let a = (d_lat / 2.0).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (d_lon / 2.0).sin().powi(2);
    let c = 2.0 * a.sqrt().clamp(0.0, 1.0).asin();
    EARTH_RADIUS_KM * c
}

fn round2(val: f64) -> f64 {
    (val * 100.0).round() / 100.0
}

fn round5(val: f64) -> f64 {
    (val * 100_000.0).round() / 100_000.0
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for &b in input.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                out.push('%');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0f) as usize] as char);
            }
        }
    }
    out
}

cells_sdk::export!(handle);

#[cfg(test)]
mod tests {
    use super::*;
    use cells_sdk::Headers;

    #[test]
    fn url_encode_handles_spaces_pipes_and_utf8() {
        assert_eq!(url_encode("Tokyo Station"), "Tokyo%20Station");
        assert_eq!(url_encode("35.6895|139.6917"), "35.6895%7C139.6917");
        assert_eq!(url_encode("京都"), "%E4%BA%AC%E9%83%BD");
        assert_eq!(url_encode("a-b_c.d~1"), "a-b_c.d~1");
        assert_eq!(format_coord5(35.6895), "35.68950");
        assert_eq!(format_coord5(-8.4), "-8.40000");
    }

    #[test]
    fn haversine_and_weather_labels_match_expected_values() {
        assert_eq!(
            round2(haversine_km(35.6895, 139.6917, 35.6895, 139.6917)),
            0.0
        );
        // Shinjuku (35.6895, 139.69171) -> Tokyo Station (35.6812, 139.7671) is ~6.87 km.
        let km = haversine_km(35.6895, 139.69171, 35.6812, 139.7671);
        assert!(
            (6.5..=7.3).contains(&km),
            "expected ~6.87 km between Shinjuku and Tokyo Station, got {km}"
        );
        assert_eq!(weather_code_label(0), "Clear sky");
        assert_eq!(weather_code_label(2), "Partly cloudy");
        assert_eq!(weather_code_label(61), "Rain");
    }

    #[test]
    fn parses_photon_deduplicates_way_and_node_matches_landmarks_and_sorts() {
        let photon_json = r#"{
          "type": "FeatureCollection",
          "features": [
            {
              "type": "Feature",
              "properties": {
                "osm_type": "W",
                "osm_id": 217617810,
                "osm_value": "museum",
                "name": "Tokyo National Museum",
                "street": "Ueno Park",
                "district": "Taito",
                "city": "Tokyo",
                "country": "Japan",
                "countrycode": "JP",
                "postcode": "110-8712"
              },
              "geometry": { "type": "Point", "coordinates": [139.7765, 35.7188] }
            },
            {
              "type": "Feature",
              "properties": {
                "osm_type": "N",
                "osm_id": 919584925,
                "osm_value": "museum",
                "name": "Tokyo National Museum",
                "district": "Taito",
                "city": "Tokyo"
              },
              "geometry": { "type": "Point", "coordinates": [139.7764, 35.7191] }
            },
            {
              "type": "Feature",
              "properties": {
                "osm_type": "W",
                "osm_id": 30519438,
                "osm_value": "museum",
                "name": "Mori Art Museum",
                "street": "Roppongi",
                "district": "Minato",
                "city": "Tokyo",
                "country": "Japan",
                "countrycode": "JP",
                "postcode": "106-6150"
              },
              "geometry": { "type": "Point", "coordinates": [139.7292, 35.6604] }
            },
            {
              "type": "Feature",
              "properties": {
                "osm_type": "N",
                "osm_id": 999,
                "osm_value": "park",
                "name": "Shinjuku Gyoen",
                "district": "Shinjuku",
                "city": "Tokyo"
              },
              "geometry": { "type": "Point", "coordinates": [139.7100, 35.6852] }
            }
          ]
        }"#;

        let payload: PhotonPayload = serde_json::from_str(photon_json).unwrap();
        let places = extract_photon_places(payload, "museum");
        assert_eq!(places.len(), 4);

        let city = ResolvedCity {
            name: "Tokyo".to_owned(),
            country: Some("Japan".to_owned()),
            country_code: Some("JP".to_owned()),
            admin1: Some("Tokyo".to_owned()),
            timezone: Some("Asia/Tokyo".to_owned()),
            latitude: 35.6895,
            longitude: 139.69171,
        };
        let landmarks = vec![
            Landmark {
                title: "Tokyo Tower".to_owned(),
                source: "wikipedia",
                latitude: 35.65858,
                longitude: 139.74543,
            },
            Landmark {
                title: "Tokyo Metropolitan Government Building".to_owned(),
                source: "wikipedia",
                latitude: 35.6896,
                longitude: 139.6921,
            },
        ];

        // Deduplication reduces 4 raw entries -> 3 unique places, sorted by distance_asc.
        let query = NormalizedQuery::from_input(SearchInput {
            city: Some("Tokyo".to_owned()),
            sort: Some("distance_asc".to_owned()),
            limit: Some(10),
            ..SearchInput::default()
        })
        .unwrap();
        let (total, items) = aggregate_and_rank_places(&city, places.clone(), &landmarks, &query);
        assert_eq!(total, 3);
        assert_eq!(items[0].name, "Shinjuku Gyoen");
        assert_eq!(
            items[0].nearest_landmark.as_ref().unwrap().title,
            "Tokyo Metropolitan Government Building"
        );
        assert_eq!(items[1].name, "Mori Art Museum");
        assert_eq!(
            items[1].nearest_landmark.as_ref().unwrap().title,
            "Tokyo Tower"
        );
        assert_eq!(items[2].name, "Tokyo National Museum");

        // Filter by district + max_distance_km + category + pagination.
        let filtered_q = NormalizedQuery::from_input(SearchInput {
            city: Some("Tokyo".to_owned()),
            district: Some("minato".to_owned()),
            max_distance_km: Some(10.0),
            category: Some("museum".to_owned()),
            sort: Some("name_asc".to_owned()),
            limit: Some(5),
            offset: Some(0),
            ..SearchInput::default()
        })
        .unwrap();
        let (f_total, f_items) = aggregate_and_rank_places(&city, places, &landmarks, &filtered_q);
        assert_eq!(f_total, 1);
        assert_eq!(f_items[0].name, "Mori Art Museum");
    }

    #[test]
    fn validates_query_parameters_and_serves_health_endpoint() {
        assert!(
            NormalizedQuery::from_input(SearchInput {
                city: Some("   ".to_owned()),
                ..SearchInput::default()
            })
            .is_err()
        );
        assert!(
            NormalizedQuery::from_input(SearchInput {
                category: Some("stadium".to_owned()),
                ..SearchInput::default()
            })
            .is_err()
        );
        assert!(
            NormalizedQuery::from_input(SearchInput {
                max_distance_km: Some(-1.0),
                ..SearchInput::default()
            })
            .is_err()
        );

        let health_req = Request::new(
            Method::Get,
            "/health",
            None,
            None,
            Headers::new(),
            Vec::new(),
        );
        let resp = futures::executor::block_on(handle(health_req));
        assert_eq!(resp.status(), 200);
        let parsed: serde_json::Value = serde_json::from_slice(resp.body()).unwrap();
        assert_eq!(parsed["status"], "ok");
        assert_eq!(parsed["abi"], "p3");
        assert_eq!(parsed["upstream_mode"], "live");

        let bad_post = Request::new(
            Method::Post,
            "/search",
            None,
            None,
            Headers::new(),
            b"{invalid json".to_vec(),
        );
        let bad_resp = futures::executor::block_on(handle(bad_post));
        assert_eq!(bad_resp.status(), 400);
    }
}
