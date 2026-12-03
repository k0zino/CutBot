use std::{future::Future, sync::Arc, time::Duration};

use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Path, Query, State},
    http::{header, HeaderMap, HeaderValue, Request, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post, put},
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tower::ServiceExt;
use tower_http::services::ServeFile;
use uuid::Uuid;

use cutbot_harness::{edit_ops::{EditBatch, MAX_BATCH_BYTES}, providers::{ModelRequest, RunBudget}};
use crate::{
    adapters::{filmcraft_live::{LiveError, TransportRequest}, photocraft, whisper}, app::AppState,
    covers::{self, CoverError}, domain::{Actor, AudioKind, Bootstrap, DemoRequest, MarkerRequest, ProjectTarget, StateError},
    edits::{self, EditError}, handoffs, project_media, prompts::{self, PromptError}, rough_cut::{self, RoughCutError},
    subtitles::{self, SubtitleError},
};

#[derive(Clone, Copy)]
struct DesktopSurface(bool);

const DESKTOP_SESSION_HEADER: &str = "x-cutbot-desktop-session";

pub fn router(state: Arc<AppState>, writes: Arc<Semaphore>, desktop_key: Option<HeaderValue>) -> Router {
    let router = Router::new()
        .route("/", get(index))
        .route("/app.js", get(app_script))
        .route("/project-bin.js", get(|| async { javascript(include_str!("../web/project-bin.js")) }))
        .route("/assistant.js", get(|| async { javascript(include_str!("../web/assistant.js")) }))
        .route("/api/projects/{project_id}/assistant", get(assistant_history).post(ask_assistant).delete(clear_assistant)
            .layer(DefaultBodyLimit::max(48 * 1024)))
        .route("/native-view.js", get(native_view_script))
        .route("/subtitles.js", get(subtitles_script))
        .route("/covers.js", get(covers_script))
        .route("/styles.css", get(stylesheet))
        .route("/favicon.svg", get(favicon))
        .route("/favicon.ico", get(|| async { StatusCode::NO_CONTENT }))
        .route("/api/health", get(health))
        .route("/api/providers", get(providers))
        .route("/api/services", get(services))
        .route("/services.js", get(|| async { javascript(include_str!("../web/services.js")) }))
        .route("/api/model/generate", post(generate_model))
        .route("/api/bootstrap", get(bootstrap))
        .route("/api/project/demo", post(generate_demo))
        .route("/api/projects", post(create_project).layer(DefaultBodyLimit::max(4096)))
        .route("/api/projects/{project_id}/media", post(import_media)
            .layer(DefaultBodyLimit::max(project_media::MAX_FILE + 65536)))
        .route("/api/projects/{project_id}/thumbnail/{role}", get(media_thumbnail))
        .route("/api/projects/{project_id}/proxy/{role}", get(media_proxy))
        .route("/api/rough-cuts", post(plan_rough_cut).layer(DefaultBodyLimit::max(rough_cut::MAX_UPLOAD + 1024 * 1024)))
        .route("/api/projects/{project_id}/pending-cut", get(pending_cut))
        .route("/api/rough-cuts/{id}", get(get_rough_cut))
        .route("/api/rough-cuts/{id}/samples/{source}/{frame}", get(rough_cut_sample))
        .route("/api/rough-cuts/{id}/frames/{source}/{frame}", get(rough_cut_frame))
        .route("/api/rough-cuts/{id}/proposal", post(submit_rough_cut).layer(DefaultBodyLimit::max(4096)))
        .route("/api/rough-cuts/{id}/apply", post(apply_rough_cut).layer(DefaultBodyLimit::max(4096)))
        .route("/api/motion/plan", get(motion_plan))
        .route("/api/projects/{project_id}/revision", get(project_revision))
        .route("/api/projects/{project_id}/inspect/{engine}", get(inspect_workspace))
        .route("/api/projects/{project_id}/edit-ops", get(edit_context).post(apply_edit_ops)
            .layer(DefaultBodyLimit::max(MAX_BATCH_BYTES)))
        .route("/api/projects/{project_id}/effectcraft/title", post(edit_title))
        .route("/api/projects/{project_id}/sync/effectcraft", post(sync_effectcraft))
        .route("/api/projects/{project_id}/marker", post(add_marker))
        .route("/api/projects/{project_id}/open/{engine}", post(open_native))
        .route("/api/projects/{project_id}/artifact/{role}", get(artifact))
        .route("/api/projects/{project_id}/handoff/{format}", get(handoff_file).post(prepare_handoff)
            .layer(DefaultBodyLimit::max(4096)))
        .route("/api/projects/{project_id}/covers", get(list_covers).post(create_cover).layer(DefaultBodyLimit::max(4096)))
        .route("/api/projects/{project_id}/covers/{id}/open", post(open_cover).layer(DefaultBodyLimit::max(4096)))
        .route("/api/projects/{project_id}/covers/{id}/export", post(export_cover).layer(DefaultBodyLimit::max(4096)))
        .route("/api/projects/{project_id}/covers/{id}/file/{kind}", get(cover_file))
        .route("/api/library/upload", post(upload_audio))
        .route("/api/library/{id}", delete(delete_audio))
        .route("/api/library/{id}/media", get(audio))
        .route("/api/prompts", get(list_prompts).post(create_prompt).layer(DefaultBodyLimit::max(32 * 1024)))
        .route("/api/prompts/{id}", put(update_prompt).delete(delete_prompt).layer(DefaultBodyLimit::max(32 * 1024)))
        .route("/api/subtitles", get(list_subtitles).post(transcribe).layer(DefaultBodyLimit::max(whisper::MAX_UPLOAD)))
        .route("/api/subtitles/{id}", get(get_subtitles).put(save_subtitles).delete(delete_subtitles).layer(DefaultBodyLimit::max(2 * 1024 * 1024)))
        .route("/api/subtitles/{id}/audio", get(subtitle_audio))
        .route("/api/subtitles/{id}/srt", get(subtitle_srt))
        .route("/api/cutecube/health", get(check_cutecube))
        .route("/api/cutecube/animations", get(cutecube_animations));
    let desktop = desktop_key.is_some();
    let router = if desktop {
        router
            .route("/api/services", post(update_services).layer(DefaultBodyLimit::max(48 * 1024)))
            .route("/api/projects/{project_id}/live", post(start_live))
            .route("/api/projects/{project_id}/live/{session_id}/frame", get(live_frame))
            .route("/api/projects/{project_id}/live/{session_id}/timeline", get(live_timeline))
            .route("/api/projects/{project_id}/live/{session_id}/transport", post(live_transport))
    } else { router };
    let router = router.layer(DefaultBodyLimit::max(256 * 1024 * 1024))
        .layer(Extension(writes))
        .layer(Extension(DesktopSurface(desktop)))
        .with_state(state);
    if let Some(key) = desktop_key {
        router.layer(middleware::from_fn(move |mut request: Request<Body>, next: Next| {
            let authorized = request.headers_mut().remove(DESKTOP_SESSION_HEADER).as_ref() == Some(&key);
            async move {
                if !authorized { return StatusCode::UNAUTHORIZED.into_response(); }
                next.run(request).await
            }
        }))
    } else {
        router
    }
}

async fn index() -> impl IntoResponse {
    const CSP: &str = "default-src 'self'; img-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'";
    ([(header::CONTENT_SECURITY_POLICY, CSP)], Html(include_str!("../web/index.html")))
}
async fn app_script() -> impl IntoResponse {
    javascript(include_str!("../web/app.js"))
}
async fn native_view_script() -> impl IntoResponse {
    javascript(include_str!("../web/native-view.js"))
}
async fn subtitles_script() -> impl IntoResponse {
    javascript(include_str!("../web/subtitles.js"))
}
async fn covers_script() -> impl IntoResponse {
    javascript(include_str!("../web/covers.js"))
}
fn javascript(source: &'static str) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], source)
}
async fn stylesheet() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], include_str!("../web/styles.css"))
}
async fn favicon() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "image/svg+xml")], include_str!("../web/favicon.svg"))
}

async fn health(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    ([(header::CACHE_CONTROL, "no-store")], Json(state.health()))
}

async fn providers(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(state.provider_statuses())
}

async fn services(State(state): State<Arc<AppState>>, Extension(desktop): Extension<DesktopSurface>) -> impl IntoResponse {
    let mut view = state.services.view(desktop.0);
    if desktop.0 && let Ok(binary) = std::env::current_exe() {
        view["mcp"] = serde_json::json!({"command":binary, "args":["mcp"], "env":{
            "CUTBOT_ROOT":state.config.root, "CUTBOT_DATA_DIR":state.config.data_dir,
        }});
    }
    ([(header::CACHE_CONTROL, "no-store")], Json(view))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ServiceChange {
    revision: u64,
    change: crate::services::Change,
}

async fn update_services(
    State(state): State<Arc<AppState>>, Extension(writes): Extension<Arc<Semaphore>>,
    body: Result<Json<ServiceChange>, axum::extract::rejection::JsonRejection>,
) -> Result<StatusCode, AppError> {
    let Json(input) = body.map_err(|_| crate::services::Invalid("服务设置格式无效"))?;
    complete_write(writes, async move {
        let _guard = state.store.lock_writes().await?;
        state.services.change(input.revision, input.change).await
    }).await?;
    Ok(StatusCode::NO_CONTENT)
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

async fn assistant_history(
    State(state): State<Arc<AppState>>, Path(id): Path<Uuid>,
) -> Result<impl IntoResponse, AppError> {
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(crate::assistant::history(&state, id).await?)))
}

async fn ask_assistant(
    State(state): State<Arc<AppState>>, Path(id): Path<Uuid>, Json(request): Json<crate::assistant::Request>,
) -> Result<impl IntoResponse, AppError> {
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(crate::assistant::ask(&state, id, request).await?)))
}

async fn clear_assistant(
    State(state): State<Arc<AppState>>, Path(id): Path<Uuid>, Json(request): Json<RevisionPrecondition>,
) -> Result<impl IntoResponse, AppError> {
    Ok(Json(crate::assistant::clear(&state, id, request.expected_revision).await?))
}

#[derive(Deserialize)]
struct PendingCut { external: bool }

async fn pending_cut(
    State(state): State<Arc<AppState>>, Path(id): Path<Uuid>, Query(query): Query<PendingCut>,
) -> Result<impl IntoResponse, AppError> {
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(rough_cut::pending(&state, id, query.external).await?)))
}

async fn plan_rough_cut(
    State(state): State<Arc<AppState>>, form: Multipart,
) -> Result<impl IntoResponse, AppError> {
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(rough_cut::plan(&state, form).await?)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewProject { name: String }

async fn create_project(
    State(state): State<Arc<AppState>>, Extension(writes): Extension<Arc<Semaphore>>, Json(request): Json<NewProject>,
) -> Result<impl IntoResponse, AppError> {
    let project = complete_write(writes, async move { project_media::create(&state, request.name).await }).await?;
    Ok((StatusCode::CREATED, Json(project)))
}

async fn import_media(
    State(state): State<Arc<AppState>>, Extension(writes): Extension<Arc<Semaphore>>,
    Path(id): Path<Uuid>, form: Multipart,
) -> Result<impl IntoResponse, AppError> {
    state.store.project(id).await?;
    let item = complete_write(writes, async move { project_media::import(&state, id, form).await }).await?;
    Ok(Json(item))
}

async fn media_thumbnail(
    State(state): State<Arc<AppState>>, Path((id, role)): Path<(Uuid, String)>, request: Request<Body>,
) -> Result<Response, AppError> {
    file_response(request, project_media::thumbnail(&state, id, &role).await?).await
}

async fn media_proxy(
    State(state): State<Arc<AppState>>, Path((id, role)): Path<(Uuid, String)>, request: Request<Body>,
) -> Result<Response, AppError> {
    file_response(request, project_media::proxy(&state, id, &role).await?).await
}

async fn get_rough_cut(
    State(state): State<Arc<AppState>>, Path(id): Path<Uuid>,
) -> Result<impl IntoResponse, AppError> {
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(rough_cut::get(&state, id).await?)))
}

async fn rough_cut_sample(
    State(state): State<Arc<AppState>>, Path((id, source, frame)): Path<(Uuid, usize, i64)>,
) -> Result<impl IntoResponse, AppError> {
    Ok(([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "no-store")],
        rough_cut::sample(&state, id, source, frame).await?))
}

async fn rough_cut_frame(
    State(state): State<Arc<AppState>>, Path((id, source, frame)): Path<(Uuid, usize, i64)>,
) -> Result<impl IntoResponse, AppError> {
    Ok(([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "no-store")],
        rough_cut::inspect_frame(&state, id, source, frame).await?))
}

async fn submit_rough_cut(
    State(state): State<Arc<AppState>>, Path(id): Path<Uuid>, Json(proposal): Json<rough_cut::Proposal>,
) -> Result<impl IntoResponse, AppError> {
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(rough_cut::submit(&state, id, proposal).await?)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfirmRoughCut {
    expected_revision: u64,
    #[serde(default)]
    confirmed: bool,
}

async fn apply_rough_cut(
    State(state): State<Arc<AppState>>, Extension(writes): Extension<Arc<Semaphore>>,
    Path(id): Path<Uuid>, Json(request): Json<ConfirmRoughCut>,
) -> Result<impl IntoResponse, AppError> {
    let project = complete_write(writes, async move {
        rough_cut::apply(&state, id, request.expected_revision, request.confirmed).await
    }).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(project)))
}

#[derive(Deserialize)]
struct ProjectSelection { project_id: Option<Uuid> }

#[derive(Serialize)]
struct BootstrapResponse {
    #[serde(flatten)]
    workspace: Bootstrap,
    live_filmcraft: bool,
}

async fn bootstrap(
    State(state): State<Arc<AppState>>,
    Extension(desktop): Extension<DesktopSurface>,
    Query(selection): Query<ProjectSelection>,
) -> Result<impl IntoResponse, AppError> {
    Ok(Json(BootstrapResponse {
        workspace: state.bootstrap(selection.project_id).await?,
        live_filmcraft: desktop.0 && state.config.filmcraft.desktop.is_some(),
    }))
}

async fn project_revision(
    State(state): State<Arc<AppState>>,
    Path(project_id): Path<Uuid>,
) -> Result<impl IntoResponse, AppError> {
    let revision = match state.store.lock_reads().await {
        Ok(_guard) => Some(state.store.project(project_id).await?.revision),
        Err(error) if matches!(error.downcast_ref::<StateError>(), Some(StateError::Busy)) => None,
        Err(error) => return Err(error.into()),
    };
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(serde_json::json!({"revision":revision}))))
}

async fn inspect_workspace(
    State(state): State<Arc<AppState>>,
    Path((project_id, engine)): Path<(Uuid, String)>,
) -> Result<impl IntoResponse, AppError> {
    let view = tokio::time::timeout(Duration::from_secs(15), state.inspect_workspace(project_id, &engine))
        .await.map_err(|_| anyhow::anyhow!("native inspection timed out"))??;
    Ok(Json(view))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MotionQuery {
    preset_id: String,
    scene: crate::motion::Scene,
}

async fn motion_plan(
    State(state): State<Arc<AppState>>,
    Query(query): Query<MotionQuery>,
) -> Result<impl IntoResponse, AppError> {
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(state.motion_plan(&query.preset_id, query.scene).await?)))
}

async fn generate_demo(
    State(state): State<Arc<AppState>>,
    Extension(writes): Extension<Arc<Semaphore>>,
    Json(request): Json<DemoRequest>,
) -> Result<impl IntoResponse, AppError> {
    Ok(Json(complete_write(writes, async move { state.generate_demo(request).await }).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevisionPrecondition { expected_revision: u64 }

async fn start_live(
    State(state): State<Arc<AppState>>,
    Extension(writes): Extension<Arc<Semaphore>>,
    Path(project_id): Path<Uuid>,
    Json(request): Json<RevisionPrecondition>,
) -> Result<impl IntoResponse, AppError> {
    let target = ProjectTarget { project_id, expected_revision: request.expected_revision };
    Ok(Json(complete_write(writes, async move { state.live_filmcraft.start(&state.config, &state.store, target).await }).await?))
}

async fn live_frame(
    State(state): State<Arc<AppState>>,
    Path((project_id, session_id)): Path<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, AppError> {
    let (status, png) = state.live_filmcraft.frame(project_id, session_id).await?;
    let mut response = ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "no-store")], png).into_response();
    let metadata = serde_json::to_string(&status).map_err(anyhow::Error::from)?;
    response.headers_mut().insert("x-cutbot-live-state", HeaderValue::from_str(&metadata).map_err(anyhow::Error::from)?);
    Ok(response)
}

async fn live_timeline(
    State(state): State<Arc<AppState>>,
    Path((project_id, session_id)): Path<(Uuid, Uuid)>,
) -> Result<impl IntoResponse, AppError> {
    let timeline = state.live_filmcraft.timeline(project_id, session_id).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(timeline)))
}

async fn live_transport(
    State(state): State<Arc<AppState>>,
    Path((project_id, session_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<TransportRequest>,
) -> Result<impl IntoResponse, AppError> {
    Ok(Json(state.live_filmcraft.transport(project_id, session_id, request).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditTitle {
    expected_revision: u64,
    expected_title: String,
    title: String,
}

async fn edit_title(
    State(state): State<Arc<AppState>>,
    Extension(writes): Extension<Arc<Semaphore>>,
    Path(project_id): Path<Uuid>,
    Json(request): Json<EditTitle>,
) -> Result<impl IntoResponse, AppError> {
    let target = ProjectTarget { project_id, expected_revision: request.expected_revision };
    Ok(Json(complete_write(writes, async move {
        state.set_effectcraft_title_as(target, Actor::Human, &request.expected_title, &request.title).await
    }).await?))
}

async fn sync_effectcraft(
    State(state): State<Arc<AppState>>,
    Extension(writes): Extension<Arc<Semaphore>>,
    Path(project_id): Path<Uuid>,
    Json(request): Json<RevisionPrecondition>,
) -> Result<impl IntoResponse, AppError> {
    let target = ProjectTarget { project_id, expected_revision: request.expected_revision };
    Ok(Json(complete_write(writes, async move { state.sync_effectcraft_as(target, Actor::Human).await }).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MarkerWrite {
    expected_revision: u64,
    name: String,
    #[serde(default)]
    comment: String,
    ticks: i64,
}

async fn add_marker(
    State(state): State<Arc<AppState>>,
    Extension(writes): Extension<Arc<Semaphore>>,
    Path(project_id): Path<Uuid>,
    Json(request): Json<MarkerWrite>,
) -> Result<impl IntoResponse, AppError> {
    let target = ProjectTarget { project_id, expected_revision: request.expected_revision };
    let marker = MarkerRequest { name: request.name, comment: request.comment, ticks: request.ticks };
    Ok(Json(complete_write(writes, async move { state.add_marker_as(target, Actor::Human, marker).await }).await?))
}

async fn edit_context(
    State(state): State<Arc<AppState>>, Path(project_id): Path<Uuid>,
) -> Result<impl IntoResponse, AppError> {
    let context = edits::context(&state.config, &state.store, project_id).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(context)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyEdits {
    batch: EditBatch,
    #[serde(default)]
    confirm_native_closed: bool,
}

async fn apply_edit_ops(
    State(state): State<Arc<AppState>>, Extension(writes): Extension<Arc<Semaphore>>,
    Path(project_id): Path<Uuid>, Json(request): Json<ApplyEdits>,
) -> Result<impl IntoResponse, AppError> {
    if request.batch.project_id != project_id {
        return Err(EditError::Invalid("EditBatch project_id must match the requested project".into()).into());
    }
    let receipt = complete_write(writes, async move {
        edits::apply(&state.config, &state.store, request.batch, Actor::Human, request.confirm_native_closed).await
    }).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(receipt)))
}

async fn open_native(
    State(state): State<Arc<AppState>>,
    Path((project_id, engine)): Path<(Uuid, String)>,
) -> Result<impl IntoResponse, AppError> {
    Ok(Json(serde_json::json!({"message":state.open_native(project_id, &engine).await?})))
}

async fn artifact(
    State(state): State<Arc<AppState>>,
    Path((project_id, role)): Path<(Uuid, String)>,
    request: Request<Body>,
) -> Result<Response, AppError> {
    let path = state.artifact_path(project_id, &role).await?;
    file_response(request, path).await
}

async fn prepare_handoff(
    State(state): State<Arc<AppState>>, Extension(writes): Extension<Arc<Semaphore>>,
    Path((project_id, format)): Path<(Uuid, handoffs::Format)>,
    Json(revision): Json<RevisionPrecondition>,
) -> Result<impl IntoResponse, AppError> {
    let target = ProjectTarget { project_id, expected_revision: revision.expected_revision };
    let prepared = complete_write(writes, async move {
        handoffs::prepare(&state.config, &state.store, target, format).await
    }).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(prepared)))
}

async fn handoff_file(
    State(state): State<Arc<AppState>>, Path((project_id, format)): Path<(Uuid, handoffs::Format)>,
    Query(revision): Query<RevisionPrecondition>, request: Request<Body>,
) -> Result<Response, AppError> {
    let _guard = state.store.lock_reads().await?;
    let target = ProjectTarget { project_id, expected_revision: revision.expected_revision };
    let project = state.store.ready_project_at(target).await?;
    let path = format.path(&state.store, &project)?;
    let mut response = file_response(request, path).await?;
    if response.status().is_success() {
        let disposition = HeaderValue::from_str(&format!("attachment; filename=\"{}\"", format.filename()))?;
        response.headers_mut().insert(header::CONTENT_DISPOSITION, disposition);
    }
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

async fn list_covers(State(state): State<Arc<AppState>>, Path(project_id): Path<Uuid>) -> Result<impl IntoResponse, AppError> {
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(covers::list(&state.store, project_id).await?)))
}

async fn create_cover(
    State(state): State<Arc<AppState>>,
    Extension(writes): Extension<Arc<Semaphore>>,
    Path(project_id): Path<Uuid>,
    Json(request): Json<covers::Create>,
) -> Result<impl IntoResponse, AppError> {
    let cover = complete_write(writes, async move { covers::create(&state, project_id, request).await }).await?;
    Ok((StatusCode::CREATED, [(header::CACHE_CONTROL, "no-store")], Json(cover)))
}

async fn open_cover(
    State(state): State<Arc<AppState>>, Path((project_id, id)): Path<(Uuid, Uuid)>, Json(()): Json<()>,
) -> Result<impl IntoResponse, AppError> {
    covers::open(&state, project_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn export_cover(
    State(state): State<Arc<AppState>>, Extension(writes): Extension<Arc<Semaphore>>,
    Path((project_id, id)): Path<(Uuid, Uuid)>, Json(request): Json<RevisionPrecondition>,
) -> Result<impl IntoResponse, AppError> {
    let cover = complete_write(writes, async move { covers::export(&state, project_id, id, request.expected_revision).await }).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(cover)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CoverFile { revision: Option<u64> }

async fn cover_file(
    State(state): State<Arc<AppState>>, Path((project_id, id, kind)): Path<(Uuid, Uuid, String)>,
    Query(query): Query<CoverFile>, request: Request<Body>,
) -> Result<Response, AppError> {
    let path = covers::file(&state.store, project_id, id, &kind, query.revision).await?;
    let mut response = file_response(request, path).await?;
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

// Track a detached write even if the requester disconnects. Desktop shutdown drains this permit.
async fn complete_write<T: Send + 'static>(
    writes: Arc<Semaphore>, job: impl Future<Output = anyhow::Result<T>> + Send + 'static,
) -> Result<T, AppError> {
    let permit = writes.try_acquire_owned().map_err(|_| StateError::Busy)?;
    Ok(tokio::spawn(async move {
        let _permit = permit;
        job.await
    }).await??)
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
    Extension(writes): Extension<Arc<Semaphore>>,
    Query(query): Query<UploadQuery>,
    body: axum::body::Bytes,
) -> Result<impl IntoResponse, AppError> {
    let tags = query.tags.split(',').map(str::to_owned).collect();
    let item = complete_write(writes, async move { state.upload_audio(query.kind, query.name, tags, query.extension, &body).await }).await?;
    Ok(Json(item))
}

async fn delete_audio(
    State(state): State<Arc<AppState>>,
    Extension(writes): Extension<Arc<Semaphore>>,
    Path(id): Path<Uuid>,
) -> Result<impl IntoResponse, AppError> {
    complete_write(writes, async move { state.delete_audio(id).await }).await?;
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

async fn list_prompts(State(state): State<Arc<AppState>>) -> Result<impl IntoResponse, AppError> {
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(state.store.prompts().await?)))
}

async fn create_prompt(
    State(state): State<Arc<AppState>>,
    Extension(writes): Extension<Arc<Semaphore>>,
    Json(draft): Json<prompts::Draft>,
) -> Result<impl IntoResponse, AppError> {
    Ok(Json(complete_write(writes, async move { prompts::save(&state.store, None, draft).await }).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PromptUpdate { expected_revision: u64, draft: prompts::Draft }

async fn update_prompt(
    State(state): State<Arc<AppState>>,
    Extension(writes): Extension<Arc<Semaphore>>,
    Path(id): Path<Uuid>,
    Json(request): Json<PromptUpdate>,
) -> Result<impl IntoResponse, AppError> {
    Ok(Json(complete_write(writes, async move { prompts::save(&state.store, Some((id, request.expected_revision)), request.draft).await }).await?))
}

async fn delete_prompt(
    State(state): State<Arc<AppState>>,
    Extension(writes): Extension<Arc<Semaphore>>,
    Path(id): Path<Uuid>,
    Json(request): Json<RevisionPrecondition>,
) -> Result<impl IntoResponse, AppError> {
    complete_write(writes, async move { prompts::delete(&state.store, id, request.expected_revision).await }).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_subtitles(State(state): State<Arc<AppState>>) -> Result<impl IntoResponse, AppError> {
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(serde_json::json!({
        "engine": whisper::status(&state.config), "reviews": subtitles::list(&state.store).await?,
    }))))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TranscribeQuery { name: String, language: String }

async fn transcribe(
    State(state): State<Arc<AppState>>,
    Query(query): Query<TranscribeQuery>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<impl IntoResponse, AppError> {
    // Requires an explicit binary upload, not a form post or a caller-supplied path/URL.
    if !headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("application/octet-stream")) {
        return Ok(StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response());
    }
    let review = subtitles::transcribe(&state.config, &state.store, query.name, &query.language, &body).await?;
    Ok((StatusCode::CREATED, [(header::CACHE_CONTROL, "no-store")], Json(review)).into_response())
}

async fn get_subtitles(State(state): State<Arc<AppState>>, Path(id): Path<Uuid>) -> Result<impl IntoResponse, AppError> {
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(subtitles::get(&state.store, id).await?)))
}

async fn save_subtitles(State(state): State<Arc<AppState>>, Path(id): Path<Uuid>, Json(update): Json<subtitles::Update>) -> Result<impl IntoResponse, AppError> {
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(subtitles::save(&state.store, id, update).await?)))
}

async fn delete_subtitles(State(state): State<Arc<AppState>>, Path(id): Path<Uuid>, Json(request): Json<RevisionPrecondition>) -> Result<impl IntoResponse, AppError> {
    subtitles::delete(&state.store, id, request.expected_revision).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn subtitle_audio(State(state): State<Arc<AppState>>, Path(id): Path<Uuid>, request: Request<Body>) -> Result<Response, AppError> {
    let mut response = file_response(request, subtitles::audio(&state.store, id).await?).await?;
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

async fn subtitle_srt(State(state): State<Arc<AppState>>, Path(id): Path<Uuid>, Query(request): Query<RevisionPrecondition>) -> Result<impl IntoResponse, AppError> {
    let srt = subtitles::srt(&state.store, id, request.expected_revision).await?;
    Ok(([
        (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        (header::CONTENT_TYPE, HeaderValue::from_static("application/x-subrip; charset=utf-8")),
        (header::CONTENT_DISPOSITION, HeaderValue::from_str(&format!("attachment; filename=\"cutbot-{id}.srt\"")).map_err(anyhow::Error::from)?),
    ], srt))
}

async fn check_cutecube(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(state.check_cutecube().await)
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
    code: Option<&'static str>,
    current_revision: Option<u64>,
}

impl<E: Into<anyhow::Error>> From<E> for AppError {
    fn from(error: E) -> Self {
        let error = error.into();
        let message = error.to_string();
        if error.is::<crate::services::Invalid>() {
            return Self { status: StatusCode::BAD_REQUEST, message, code: Some("service_invalid"), current_revision: None };
        }
        if let Some(reason) = error.downcast_ref::<crate::assistant::Error>() {
            use crate::assistant::Error::*;
            let (status, code) = match reason {
                Input(_) => (StatusCode::BAD_REQUEST, "assistant_input"),
                Stale => (StatusCode::CONFLICT, "assistant_stale"),
                InvalidReply => (StatusCode::UNPROCESSABLE_ENTITY, "assistant_reply"),
                Provider(_) => (StatusCode::BAD_GATEWAY, "assistant_provider"),
            };
            return Self { status, message, code: Some(code), current_revision: None };
        }
        if error.is::<project_media::Invalid>() {
            return Self { status: StatusCode::BAD_REQUEST, message, code: Some("invalid_media"), current_revision: None };
        }
        if let Some(state) = error.downcast_ref::<StateError>() {
            let status = if matches!(state, StateError::ProjectNotFound(_)) { StatusCode::NOT_FOUND } else { StatusCode::CONFLICT };
            let current_revision = match state {
                StateError::RevisionConflict { current, .. } => Some(*current),
                _ => None,
            };
            return Self { status, message, code: Some(state.code()), current_revision };
        }
        if let Some(edit) = error.downcast_ref::<EditError>() {
            let (status, code) = match edit {
                EditError::Invalid(_) => (StatusCode::BAD_REQUEST, "edit_ops_invalid"),
                EditError::ConfirmNativeClosed => (StatusCode::CONFLICT, "edit_confirmation_required"),
                EditError::NoAdapter => (StatusCode::UNPROCESSABLE_ENTITY, "edit_adapter_unavailable"),
                EditError::NativeChanged(_) => (StatusCode::CONFLICT, "edit_native_conflict"),
                EditError::KeyConflict => (StatusCode::CONFLICT, "edit_key_conflict"),
                EditError::Timeout => (StatusCode::GATEWAY_TIMEOUT, "edit_timeout"),
            };
            return Self { status, message, code: Some(code), current_revision: None };
        }
        if let Some(rough_cut) = error.downcast_ref::<RoughCutError>() {
            let (status, code) = match rough_cut {
                RoughCutError::Input(_) => (StatusCode::BAD_REQUEST, "rough_cut_input"),
                RoughCutError::Capability => (StatusCode::BAD_REQUEST, "rough_cut_capability"),
                RoughCutError::InvalidPlan | RoughCutError::InvalidRange => (StatusCode::UNPROCESSABLE_ENTITY, "rough_cut_invalid_plan"),
                RoughCutError::Truncated => (StatusCode::UNPROCESSABLE_ENTITY, "rough_cut_truncated"),
                RoughCutError::InvalidReview => (StatusCode::UNPROCESSABLE_ENTITY, "rough_cut_invalid_review"),
                RoughCutError::Missing => (StatusCode::NOT_FOUND, "rough_cut_missing"),
                RoughCutError::Confirmation => (StatusCode::CONFLICT, "rough_cut_confirmation_required"),
                RoughCutError::AlreadyPlanned => (StatusCode::CONFLICT, "rough_cut_already_planned"),
                RoughCutError::SourceChanged => (StatusCode::CONFLICT, "rough_cut_source_changed"),
                RoughCutError::Render => (StatusCode::BAD_GATEWAY, "rough_cut_render_failed"),
                RoughCutError::Provider(_) => (StatusCode::BAD_GATEWAY, "rough_cut_provider_failed"),
            };
            return Self { status, message, code: Some(code), current_revision: None };
        }
        if let Some(prompt) = error.downcast_ref::<PromptError>() {
            let (status, code, current_revision) = match prompt {
                PromptError::Missing => (StatusCode::NOT_FOUND, "prompt_missing", None),
                PromptError::Conflict { current } => (StatusCode::CONFLICT, "prompt_conflict", Some(*current)),
                PromptError::Invalid => (StatusCode::BAD_REQUEST, "prompt_invalid", None),
                PromptError::Selection => (StatusCode::BAD_REQUEST, "skill_selection", None),
                PromptError::Full => (StatusCode::CONFLICT, "prompt_full", None),
            };
            return Self { status, message, code: Some(code), current_revision };
        }
        if let Some(subtitle) = error.downcast_ref::<SubtitleError>() {
            use SubtitleError::*;
            let (status, code, current_revision) = match subtitle {
                Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "asr_unconfigured", None),
                InvalidSource => (StatusCode::BAD_REQUEST, "subtitle_source_invalid", None),
                Busy => (StatusCode::CONFLICT, "subtitle_busy", None),
                Full => (StatusCode::CONFLICT, "subtitle_full", None),
                Missing => (StatusCode::NOT_FOUND, "subtitle_missing", None),
                Conflict { current } => (StatusCode::CONFLICT, "subtitle_conflict", Some(*current)),
                InvalidCue | Empty => (StatusCode::BAD_REQUEST, "subtitle_invalid", None),
                Storage | Engine(whisper::Failure::Storage) => (StatusCode::INTERNAL_SERVER_ERROR, "subtitle_storage", None),
                Engine(whisper::Failure::BadAudio | whisper::Failure::TooLong) => (StatusCode::UNPROCESSABLE_ENTITY, "subtitle_media", None),
                Engine(whisper::Failure::Timeout) => (StatusCode::GATEWAY_TIMEOUT, "asr_timeout", None),
                Engine(whisper::Failure::AsrFailed) => (StatusCode::BAD_GATEWAY, "asr_failed", None),
            };
            return Self { status, message, code: Some(code), current_revision };
        }
        if let Some(cover) = error.downcast_ref::<CoverError>() {
            use CoverError::*;
            let (status, code, current_revision) = match cover {
                InvalidTitle | Engine(photocraft::Failure::Position) => (StatusCode::BAD_REQUEST, "cover_invalid", None),
                Missing => (StatusCode::NOT_FOUND, "cover_missing", None),
                Conflict { current } => (StatusCode::CONFLICT, "cover_conflict", Some(*current)),
                Desktop | Engine(photocraft::Failure::Unavailable) => (StatusCode::SERVICE_UNAVAILABLE, "cover_unavailable", None),
                Storage => (StatusCode::INTERNAL_SERVER_ERROR, "cover_storage", None),
                Engine(_) => (StatusCode::UNPROCESSABLE_ENTITY, "cover_unverified", None),
            };
            return Self { status, message, code: Some(code), current_revision };
        }
        if error.is::<crate::motion::PlanChanged>() {
            return Self { status: StatusCode::CONFLICT, message, code: Some("motion_plan_changed"), current_revision: None };
        }
        if let Some(live) = error.downcast_ref::<LiveError>() {
            let status = match live {
                LiveError::Unavailable | LiveError::Startup | LiveError::FrameUnavailable | LiveError::NoReceipt => StatusCode::SERVICE_UNAVAILABLE,
                LiveError::SeekOutside => StatusCode::BAD_REQUEST,
                _ => StatusCode::CONFLICT,
            };
            return Self { status, message, code: Some(live.code()), current_revision: None };
        }
        let status = if message.contains("not found") || message.contains("no current project") {
            StatusCode::NOT_FOUND
        } else if message.contains("unknown") || message.contains("not configured") || message.contains("cannot")
            || message.contains("outside") || message.starts_with("invalid marker") || message.starts_with("invalid title") {
            StatusCode::BAD_REQUEST
        } else {
            StatusCode::INTERNAL_SERVER_ERROR
        };
        Self { status, message, code: None, current_revision: None }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let mut body = serde_json::json!({"error":self.message});
        if let Some(code) = self.code { body["code"] = code.into(); }
        if let Some(revision) = self.current_revision { body["current_revision"] = revision.into(); }
        (self.status, Json(body)).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    #[tokio::test]
    async fn accepted_write_keeps_its_permit_after_the_request_disconnects() {
        let writes = Arc::new(Semaphore::new(1));
        let (start, started) = oneshot::channel();
        let (release, released) = oneshot::channel();
        let request = tokio::spawn(complete_write(writes.clone(), async move {
            let _ = start.send(());
            released.await?;
            Ok(())
        }));
        started.await.unwrap();
        request.abort();
        assert!(matches!(request.await, Err(error) if error.is_cancelled()));
        assert_eq!(writes.available_permits(), 0);
        release.send(()).unwrap();
        let _finished = writes.acquire().await.unwrap();
    }
}
