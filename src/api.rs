use std::sync::Arc;

use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{header, Request, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use serde::Deserialize;
use tower::ServiceExt;
use tower_http::services::ServeFile;
use uuid::Uuid;

use cutbot_harness::providers::{ModelRequest, RunBudget};
use crate::{app::AppState, domain::{AudioKind, DemoRequest, MarkerRequest}};

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/app.js", get(javascript))
        .route("/styles.css", get(stylesheet))
        .route("/favicon.svg", get(favicon))
        .route("/favicon.ico", get(|| async { StatusCode::NO_CONTENT }))
        .route("/api/health", get(health))
        .route("/api/providers", get(providers))
        .route("/api/model/generate", post(generate_model))
        .route("/api/bootstrap", get(bootstrap))
        .route("/api/project/demo", post(generate_demo))
        .route("/api/project/sync/effectcraft", post(sync_effectcraft))
        .route("/api/project/marker", post(add_marker))
        .route("/api/project/open/{engine}", post(open_native))
        .route("/api/project/artifact/{role}", get(artifact))
        .route("/api/library/upload", post(upload_audio))
        .route("/api/library/{id}", delete(delete_audio))
        .route("/api/library/{id}/media", get(audio))
        .route("/api/cutecube/animations", get(cutecube_animations))
        .layer(DefaultBodyLimit::max(256 * 1024 * 1024))
        .with_state(state)
}

async fn index() -> Html<&'static str> { Html(include_str!("../web/index.html")) }
async fn javascript() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], include_str!("../web/app.js"))
}
async fn stylesheet() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], include_str!("../web/styles.css"))
}
async fn favicon() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "image/svg+xml")], include_str!("../web/favicon.svg"))
}

async fn health(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(state.health())
}

async fn providers(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(state.provider_statuses())
}

#[derive(Deserialize)]
struct GenerateRequest {
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    task: Option<String>,
    #[serde(flatten)]
    request: ModelRequest,
    #[serde(default)]
    budget: RunBudget,
}

async fn generate_model(
    State(state): State<Arc<AppState>>,
    Json(request): Json<GenerateRequest>,
) -> Result<impl IntoResponse, AppError> {
    Ok(Json(state.generate_model(request.provider.as_deref(), request.task.as_deref(), request.request, request.budget).await?))
}

async fn bootstrap(State(state): State<Arc<AppState>>) -> Result<impl IntoResponse, AppError> {
    Ok(Json(state.bootstrap().await?))
}

async fn generate_demo(
    State(state): State<Arc<AppState>>,
    Json(request): Json<DemoRequest>,
) -> Result<impl IntoResponse, AppError> {
    Ok(Json(state.generate_demo(request).await?))
}

async fn sync_effectcraft(State(state): State<Arc<AppState>>) -> Result<impl IntoResponse, AppError> {
    Ok(Json(state.sync_effectcraft().await?))
}

async fn add_marker(
    State(state): State<Arc<AppState>>,
    Json(request): Json<MarkerRequest>,
) -> Result<impl IntoResponse, AppError> {
    Ok(Json(state.add_marker(request).await?))
}

#[derive(Deserialize)]
struct OpenParams { engine: String }

async fn open_native(
    State(state): State<Arc<AppState>>,
    Path(params): Path<OpenParams>,
) -> Result<impl IntoResponse, AppError> {
    Ok(Json(serde_json::json!({"message":state.open_native(&params.engine).await?})))
}

async fn artifact(
    State(state): State<Arc<AppState>>,
    Path(role): Path<String>,
    request: Request<Body>,
) -> Result<Response, AppError> {
    let path = state.artifact_path(&role).await?;
    file_response(request, path).await
}

#[derive(Deserialize)]
struct UploadQuery {
    kind: AudioKind,
    name: String,
    #[serde(default)]
    tags: String,
    extension: String,
}

async fn upload_audio(
    State(state): State<Arc<AppState>>,
    Query(query): Query<UploadQuery>,
    body: axum::body::Bytes,
) -> Result<impl IntoResponse, AppError> {
    let tags = query.tags.split(',').map(str::to_owned).collect();
    let item = state.upload_audio(query.kind, query.name, tags, query.extension, &body).await?;
    Ok(Json(item))
}

async fn delete_audio(
    State(state): State<Arc<AppState>>,
    Path(id): Path<Uuid>,
) -> Result<impl IntoResponse, AppError> {
    state.delete_audio(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn audio(
    State(state): State<Arc<AppState>>,
    Path(id): Path<Uuid>,
    request: Request<Body>,
) -> Result<Response, AppError> {
    let path = state.audio_path(id).await?;
    file_response(request, path).await
}

#[derive(Deserialize)]
struct CuteCubeQuery { #[serde(default)] query: String }

async fn cutecube_animations(
    State(state): State<Arc<AppState>>,
    Query(query): Query<CuteCubeQuery>,
) -> Result<impl IntoResponse, AppError> {
    Ok(Json(state.cutecube_animations(&query.query).await?))
}

async fn file_response(request: Request<Body>, path: std::path::PathBuf) -> Result<Response, AppError> {
    let response = ServeFile::new(path).oneshot(request).await;
    match response {
        Ok(response) => Ok(response.map(Body::new)),
        Err(error) => match error {},
    }
}

struct AppError {
    status: StatusCode,
    message: String,
}

impl<E: Into<anyhow::Error>> From<E> for AppError {
    fn from(error: E) -> Self {
        let error = error.into();
        let message = error.to_string();
        let status = if message.contains("not found") || message.contains("no current project") {
            StatusCode::NOT_FOUND
        } else if message.contains("unknown") || message.contains("not configured") || message.contains("cannot") || message.contains("outside") {
            StatusCode::BAD_REQUEST
        } else {
            StatusCode::INTERNAL_SERVER_ERROR
        };
        Self { status, message }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.status, Json(serde_json::json!({"error":self.message}))).into_response()
    }
}
