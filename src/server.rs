use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use tower::ServiceExt;
use tower_http::services::ServeFile;

use crate::index::{BuildEntry, Index};
use crate::los;
use crate::sidecar;

#[derive(Clone)]
pub struct AppState {
    pub index: Arc<RwLock<Index>>,
    pub builds_dir: PathBuf,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/{device}/{rom_type}/{incr}", get(api_v1))
        // The real v2 endpoint requested by the stock Updater.
        .route("/api/v2/devices/{device}/builds", get(api_v2_device_builds))
        // Official Flask config sets `strict_slashes = False`.
        .route(
            "/api/v2/devices/{device}/builds/",
            get(api_v2_device_builds),
        )
        // Keep the older custom v2 route working for existing clients.
        .route("/api/v2/{device}/{rom_type}/{incr}", get(api_v2))
        .route(
            "/oem/{oem}/{codename}/{build_date}/{filename}",
            get(download),
        )
        .route(
            "/oem/{oem}/{codename}/{build_date}/{filename}/changelog",
            get(changelog),
        )
        .with_state(state)
}

fn not_found() -> Response {
    (StatusCode::NOT_FOUND, "not found").into_response()
}

fn server_error(err: impl std::fmt::Display) -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response()
}

#[derive(Debug, Default, Deserialize)]
struct LosQuery {
    /// Only return builds newer than this UNIX timestamp.
    after: Option<i64>,
    /// Only return builds with this `ro.lineage.build.version`.
    version: Option<String>,
}

/// Newest first, matching the official backend's sort order.
fn sort_builds(builds: &mut [BuildEntry]) {
    builds.sort_by(|a, b| {
        los::datetime(b)
            .cmp(&los::datetime(a))
            .then_with(|| a.filename.cmp(&b.filename))
    });
}

/// Every indexed build for a codename, regardless of release type. The stock
/// Updater fetches this and filters `type` client-side.
fn device_builds(state: &AppState, device: &str) -> Vec<BuildEntry> {
    let index = state.index.read().unwrap();
    let mut builds: Vec<BuildEntry> = index
        .values()
        .flatten()
        .filter(|b| b.codename.eq_ignore_ascii_case(device))
        .cloned()
        .collect();
    sort_builds(&mut builds);
    builds
}

/// The LineageOS API has no OEM segment, so gather every build for the
/// codename and filter by release type (`romtype`), case-insensitively.
fn los_builds(state: &AppState, device: &str, rom_type: &str, query: &LosQuery) -> Vec<BuildEntry> {
    let mut builds = device_builds(state, device);
    builds.retain(|b| los::matches_type(b, rom_type));
    builds.retain(|b| {
        query
            .version
            .as_deref()
            .map(|v| b.version == v)
            .unwrap_or(true)
    });
    builds.retain(|b| {
        query
            .after
            .map(|after| los::datetime(b) > after)
            .unwrap_or(true)
    });
    builds
}

/// Real v2 updater endpoint: `GET /api/v2/devices/{device}/builds`.
///
/// Returns all release types for the device as a top-level array, exactly like
/// `download.lineageos.org`. The client compares each build's `type` against
/// `ro.lineage.releasetype` itself.
async fn api_v2_device_builds(
    State(state): State<AppState>,
    AxumPath(device): AxumPath<String>,
) -> Response {
    let updates: Vec<los::Update> = device_builds(&state, &device)
        .iter()
        .map(los::update_from_entry)
        .collect();
    Json(updates).into_response()
}

/// Current LineageOS Updater shape: top-level array with nested `files[]`.
async fn api_v2(
    State(state): State<AppState>,
    AxumPath((device, rom_type, _incr)): AxumPath<(String, String, String)>,
    Query(query): Query<LosQuery>,
) -> Response {
    let builds = los_builds(&state, &device, &rom_type, &query);
    let updates: Vec<los::Update> = builds.iter().map(los::update_from_entry).collect();
    Json(updates).into_response()
}

/// Legacy LineageOS v1 shape, for older Updater clients.
async fn api_v1(
    State(state): State<AppState>,
    AxumPath((device, rom_type, _incr)): AxumPath<(String, String, String)>,
    Query(query): Query<LosQuery>,
) -> Response {
    let builds = los_builds(&state, &device, &rom_type, &query);
    let response = los::LegacyResponse {
        response: builds.iter().map(los::legacy_from_entry).collect(),
    };
    Json(response).into_response()
}

/// Resolves a request to a known build file, rejecting anything that is not in
/// the index or that escapes the builds directory.
fn resolve_known(
    state: &AppState,
    oem: &str,
    codename: &str,
    build_date: &str,
    filename: &str,
) -> Option<PathBuf> {
    {
        let index = state.index.read().ok()?;
        let builds = index.get(&(oem.to_string(), codename.to_string()))?;
        if !builds
            .iter()
            .any(|b| b.build_date == build_date && b.filename == filename)
        {
            return None;
        }
    }

    let root = state.builds_dir.canonicalize().ok()?;
    let path = root
        .join(oem)
        .join(codename)
        .join(build_date)
        .join(filename);
    let path = path.canonicalize().ok()?;
    if !path.starts_with(&root) || !path.is_file() {
        return None;
    }
    Some(path)
}

async fn download(
    State(state): State<AppState>,
    AxumPath((oem, codename, build_date, filename)): AxumPath<(String, String, String, String)>,
    req: Request,
) -> Response {
    let Some(path) = resolve_known(&state, &oem, &codename, &build_date, &filename) else {
        return not_found();
    };

    // ServeFile handles Range requests; creating it per request lets the path
    // depend on the indexed build. Its error type is `Infallible`.
    let res = ServeFile::new(path)
        .oneshot(req)
        .await
        .expect("ServeFile is infallible");
    res.map(Body::new)
}

async fn changelog(
    State(state): State<AppState>,
    AxumPath((oem, codename, build_date, filename)): AxumPath<(String, String, String, String)>,
) -> Response {
    let Some(path) = resolve_known(&state, &oem, &codename, &build_date, &filename) else {
        return not_found();
    };

    match sidecar::changelog(&path) {
        Ok(Some(text)) => {
            ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text).into_response()
        }
        Ok(None) => (StatusCode::NOT_FOUND, "no changelog").into_response(),
        Err(err) => server_error(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    use ::zip::write::SimpleFileOptions;
    use axum::body::to_bytes;
    use axum::http::Request as HttpRequest;

    const NIGHTLY: &str = "lineage-24.0-20261202-nightly-LH7n-signed.zip";
    const SNAPSHOT: &str = "lineage-24.0-20261202-snapshot-LH7n-signed.zip";

    fn write_ota_zip(dir: &std::path::Path, filename: &str) {
        let path = dir.join(filename);
        let file = fs::File::create(&path).unwrap();
        let mut writer = ::zip::ZipWriter::new(file);
        writer
            .start_file(
                "META-INF/com/android/metadata",
                SimpleFileOptions::default(),
            )
            .unwrap();
        writer
            .write_all(
                b"ota-type=AB\npre-device=LH7n\npost-build=lineage/LH7n/LH7n:14/AP2A.240905.003/20261202\npost-timestamp=1796169600\npost-sdk-level=36\npost-security-patch-level=2026-06-01\nota-property-files=payload.bin:0:100\n",
            )
            .unwrap();
        writer.finish().unwrap();
    }

    fn setup() -> (tempfile::TempDir, Router) {
        let dir = tempfile::tempdir().unwrap();

        let date_dir = dir.path().join("tecno").join("LH7n").join("20261202");
        fs::create_dir_all(&date_dir).unwrap();
        write_ota_zip(&date_dir, NIGHTLY);
        write_ota_zip(&date_dir, SNAPSHOT);
        fs::write(
            date_dir.join(format!("{NIGHTLY}.changelog")),
            "hello changelog",
        )
        .unwrap();

        let cfg = crate::config::Config {
            base_url: "http://localhost:8080".into(),
            port: 8080,
            fh_base_url: None,
            builds_dir: dir.path().to_path_buf(),
        };
        let index = crate::index::scan(dir.path(), &cfg);
        let state = AppState {
            index: Arc::new(RwLock::new(index)),
            builds_dir: dir.path().to_path_buf(),
        };
        (dir, router(state))
    }

    fn get(uri: &str) -> HttpRequest<Body> {
        HttpRequest::builder().uri(uri).body(Body::empty()).unwrap()
    }

    async fn json<T: serde::de::DeserializeOwned>(res: Response) -> T {
        let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn serves_lineageos_v2_and_v1() {
        let (_dir, app) = setup();

        // Current v2 shape.
        let res = app
            .clone()
            .oneshot(get("/api/v2/LH7n/nightly/anything"))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let updates: Vec<los::Update> = json(res).await;
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].rom_type, "nightly");
        assert_eq!(updates[0].version, "24.0");
        assert_eq!(updates[0].files.len(), 1);
        let file = &updates[0].files[0];
        assert_eq!(file.filename, NIGHTLY);
        assert!(!file.sha256.is_empty());
        assert!(file.url.contains("/oem/tecno/LH7n/20261202/"));
        assert_eq!(file.os_patch_level.as_deref(), Some("2026-06-01"));
        assert_eq!(file.os_sdk_level, Some(36));
        assert_eq!(
            file.ota_property_files.as_deref(),
            Some("payload.bin:0:100")
        );

        // A second romtype in the same date directory is filtered separately.
        let res = app
            .clone()
            .oneshot(get("/api/v2/LH7n/snapshot/0"))
            .await
            .unwrap();
        let updates: Vec<los::Update> = json(res).await;
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].files[0].filename, SNAPSHOT);

        // `after` excludes builds at or below the timestamp.
        let res = app
            .clone()
            .oneshot(get("/api/v2/LH7n/nightly/0?after=1796169600"))
            .await
            .unwrap();
        let updates: Vec<los::Update> = json(res).await;
        assert!(updates.is_empty());

        // Unknown type is an empty array, not 404.
        let res = app
            .clone()
            .oneshot(get("/api/v2/LH7n/bogus/0"))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let updates: Vec<los::Update> = json(res).await;
        assert!(updates.is_empty());

        // Legacy v1 shape.
        let res = app.oneshot(get("/api/v1/LH7n/nightly/0")).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let legacy: los::LegacyResponse = json(res).await;
        assert_eq!(legacy.response.len(), 1);
        assert_eq!(legacy.response[0].filename, NIGHTLY);
        assert_eq!(legacy.response[0].romtype, "nightly");
        assert_eq!(legacy.response[0].version, "24.0");
    }

    #[tokio::test]
    async fn serves_real_v2_device_builds() {
        let (_dir, app) = setup();

        let res = app
            .clone()
            .oneshot(get("/api/v2/devices/LH7n/builds"))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let updates: Vec<los::Update> = json(res).await;

        // Both release types are returned; the client filters by `type`.
        assert_eq!(updates.len(), 2);
        assert_eq!(updates[0].rom_type, "nightly");
        assert_eq!(updates[1].rom_type, "snapshot");
        assert_eq!(updates[0].date, "2026-12-02");
        assert_eq!(updates[0].datetime, 1_796_169_600);
        assert_eq!(updates[0].version, "24.0");

        let file = &updates[0].files[0];
        assert_eq!(file.filename, NIGHTLY);
        assert_eq!(file.rom_type, "nightly");
        assert_eq!(file.date, "2026-12-02");
        assert_eq!(file.datetime, 1_796_169_600);
        assert_eq!(file.filepath, format!("/oem/tecno/LH7n/20261202/{NIGHTLY}"));
        assert!(!file.sha256.is_empty());
        assert!(file.sha1.as_deref().is_some_and(|s| !s.is_empty()));

        // Device lookup is case-insensitive, like the rest of the API.
        let res = app
            .clone()
            .oneshot(get("/api/v2/devices/lh7n/builds"))
            .await
            .unwrap();
        let updates: Vec<los::Update> = json(res).await;
        assert_eq!(updates.len(), 2);

        // Unknown device is an empty array, not 404.
        let res = app
            .oneshot(get("/api/v2/devices/nosuchdevice/builds"))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let updates: Vec<los::Update> = json(res).await;
        assert!(updates.is_empty());
    }

    #[tokio::test]
    async fn serves_full_download_and_ranges() {
        let (dir, app) = setup();
        let path = dir
            .path()
            .join("tecno")
            .join("LH7n")
            .join("20261202")
            .join(NIGHTLY);
        let expected = fs::read(&path).unwrap();
        let uri = format!("/oem/tecno/LH7n/20261202/{NIGHTLY}");

        let res = app.clone().oneshot(get(&uri)).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        assert_eq!(&body[..], &expected[..]);

        let req = HttpRequest::builder()
            .uri(&uri)
            .header(header::RANGE, "bytes=0-9")
            .body(Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
        let body = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        assert_eq!(&body[..], &expected[..10]);

        let res = app
            .oneshot(get("/oem/tecno/LH7n/20261202/not-a-real-build.zip"))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn serves_changelog_sidecar() {
        let (_dir, app) = setup();
        let uri = format!("/oem/tecno/LH7n/20261202/{NIGHTLY}/changelog");
        let res = app.clone().oneshot(get(&uri)).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = to_bytes(res.into_body(), usize::MAX).await.unwrap();
        assert_eq!(&body[..], b"hello changelog");

        let uri = format!("/oem/tecno/LH7n/20261202/{SNAPSHOT}/changelog");
        let res = app.oneshot(get(&uri)).await.unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }
}
