mod adapters;
mod api;
mod app;
mod config;
mod covers;
mod domain;
mod dialogue;
mod edits;
mod engines;
mod handoffs;
mod history;
mod mcp;
mod motion;
mod narration;
mod presets;
mod project_media;
mod prompts;
mod rough_cut;
mod assistant;
mod services;
mod store;
mod subtitles;
mod time;

use std::{io::Write, sync::Arc};

use app::AppState;
use axum::http::HeaderValue;
use tokio::{io::{AsyncBufReadExt, AsyncReadExt, BufReader}, net::TcpListener, sync::Semaphore};
use config::Config;
use cutbot_harness::{edit_ops::{EditBatch, MAX_BATCH_BYTES}, providers};
use domain::{Actor, DemoRequest, ProjectTarget};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().map(String::as_str).unwrap_or("serve");
    let config = Config::from_env().await?;

    if command == "doctor" {
        let mut report = serde_json::to_value(config.health())?;
        for (name, engine) in [("filmcraft", &config.filmcraft), ("effectcraft", &config.effectcraft), ("photocraft", &config.photocraft), ("gimp", &config.gimp)] {
            if let Some(version) = &engine.health.version { report[format!("{name}_version")] = version.clone().into(); }
        }
        report["providers"] = serde_json::to_value(services::Services::load(&config).await?.registry().statuses())?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    if command == "mcp" {
        let state = AppState::new(config).await?;
        mcp::serve(state).await?;
        return Ok(());
    }

    if command == "providers" || command == "provider-check" {
        let state = AppState::new(config).await?;
        let statuses = state.provider_statuses();
        if command == "provider-check" {
            let id = args.get(1).ok_or_else(|| anyhow::anyhow!("provider-check requires a provider id"))?;
            let status = statuses.into_iter().find(|status| &status.id == id)
                .ok_or_else(|| anyhow::anyhow!("unknown provider {id}"))?;
            println!("{}", serde_json::to_string_pretty(&status)?);
        } else {
            println!("{}", serde_json::to_string_pretty(&statuses)?);
        }
        return Ok(());
    }

    if command == "model" {
        let provider = args.get(1).ok_or_else(|| anyhow::anyhow!("model requires PROVIDER MODEL PROMPT"))?;
        let model = args.get(2).ok_or_else(|| anyhow::anyhow!("model requires PROVIDER MODEL PROMPT"))?;
        let prompt = args.get(3..).map(|parts| parts.join(" ")).filter(|prompt| !prompt.is_empty())
            .ok_or_else(|| anyhow::anyhow!("model requires PROVIDER MODEL PROMPT"))?;
        let state = AppState::new(config).await?;
        let response = state.generate_model(
            Some(provider),
            None,
            providers::ModelRequest::prompt(model, prompt),
            providers::RunBudget::single_call(4096),
        ).await?;
        println!("{}", serde_json::to_string_pretty(&response)?);
        return Ok(());
    }

    if command == "animations" {
        let state = AppState::new(config).await?;
        let query = args.get(1).map(String::as_str).unwrap_or("");
        println!("{}", serde_json::to_string_pretty(&state.cutecube_animations(query).await?)?);
        return Ok(());
    }

    if command == "demo" {
        let state = AppState::new(config).await?;
        let mut request = DemoRequest::default();
        let mut index = 1;
        while index < args.len() {
            match args[index].as_str() {
                "--preset" => { index += 1; request.preset_id = args.get(index).cloned().unwrap_or_default(); }
                "--name" => { index += 1; request.name = args.get(index).cloned().unwrap_or_default(); }
                "--title" => { index += 1; request.title = args.get(index).cloned().unwrap_or_default(); }
                "--cutecube" => request.use_cutecube = true,
                unknown => anyhow::bail!("unknown demo option: {unknown}"),
            }
            index += 1;
        }
        let manifest = state.generate_demo(request).await?;
        println!("{}", serde_json::to_string_pretty(&manifest)?);
        return Ok(());
    }

    if command == "sync" {
        let target = parse_sync_target(&args[1..])?;
        let state = AppState::new(config).await?;
        let manifest = state.sync_effectcraft_as(target, Actor::Human).await?;
        println!("{}", serde_json::to_string_pretty(&manifest)?);
        return Ok(());
    }

    if command == "recover-edit" {
        let [id, rev, flag] = &args[1..] else {
            anyhow::bail!("usage: cutbot-harness recover-edit PROJECT_ID BASE_REVISION --confirm-native-closed");
        };
        if flag != "--confirm-native-closed" { return Err(edits::EditError::ConfirmNativeClosed.into()); }
        let target = ProjectTarget{project_id:uuid::Uuid::parse_str(id)?, expected_revision:rev.parse()?};
        store::Store::new(config.data_dir.clone()).recover_edit(target).await?;
        println!("{}", serde_json::json!({"restored_revision":target.expected_revision}));
        return Ok(());
    }

    if command == "edit-context" {
        let [project_id] = &args[1..] else { anyhow::bail!("usage: cutbot-harness edit-context PROJECT_ID"); };
        let store = store::Store::new(config.data_dir.clone());
        store.init().await?;
        let context = edits::context(&config, &store, uuid::Uuid::parse_str(project_id)?).await?;
        println!("{}", serde_json::to_string_pretty(&context)?);
        return Ok(());
    }

    if command == "apply-edit-ops" {
        let [path, flag] = &args[1..] else { anyhow::bail!("usage: cutbot-harness apply-edit-ops BATCH.json --confirm-native-closed"); };
        if flag != "--confirm-native-closed" { return Err(edits::EditError::ConfirmNativeClosed.into()); }
        let mut bytes = Vec::new();
        tokio::fs::File::open(path).await?.take((MAX_BATCH_BYTES + 1) as u64).read_to_end(&mut bytes).await?;
        anyhow::ensure!(bytes.len() <= MAX_BATCH_BYTES, "EditBatch is larger than {MAX_BATCH_BYTES} bytes");
        let batch: EditBatch = serde_json::from_slice(&bytes)?;
        let store = store::Store::new(config.data_dir.clone());
        store.init().await?;
        let receipt = edits::apply(&config, &store, batch, Actor::Human, true).await?;
        println!("{}", serde_json::to_string_pretty(&receipt)?);
        return Ok(());
    }

    if command == "serve-desktop" {
        return serve_desktop(config).await;
    }

    if command != "serve" {
        anyhow::bail!("usage: cutbot-harness [serve [--port 8787] | mcp | demo [--preset ID] [--cutecube] | sync --project-id ID --expected-revision REV | recover-edit PROJECT_ID BASE_REVISION --confirm-native-closed | edit-context PROJECT_ID | apply-edit-ops BATCH.json --confirm-native-closed | animations [QUERY] | providers | provider-check ID | model PROVIDER MODEL PROMPT | doctor]");
    }
    let port = args.windows(2).find(|pair| pair[0] == "--port").map(|pair| &pair[1])
        .and_then(|port| port.parse::<u16>().ok())
        .or_else(|| std::env::var("CUTBOT_PORT").ok()?.parse().ok()).unwrap_or(8787);
    let state = AppState::new(config).await?;
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    println!("CutBot harness → http://{}", listener.local_addr()?);
    println!("root → {}", state.config.root.display());
    println!("data → {}", state.config.data_dir.display());
    axum::serve(listener, api::router(state, Arc::new(Semaphore::new(1)), None)).await?;
    Ok(())
}

async fn serve_desktop(config: Config) -> anyhow::Result<()> {
    // The launcher sends one ephemeral key over its private stdin pipe, never argv or environment.
    // Closing that pipe (including when the launcher dies) releases this listener.
    let mut input = BufReader::new(tokio::io::stdin()).lines();
    let key = input.next_line().await?.ok_or_else(|| anyhow::anyhow!("missing desktop session"))?;
    anyhow::ensure!(key.len() == 64 && key.bytes().all(|byte| byte.is_ascii_hexdigit()), "invalid desktop session");
    let mut key = HeaderValue::from_str(&key)?;
    key.set_sensitive(true);
    let state = AppState::new(config).await?;
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let writes = Arc::new(Semaphore::new(1));
    let router = api::router(state, writes.clone(), Some(key));
    println!("CUTBOT_DESKTOP_READY {}", listener.local_addr()?.port());
    std::io::stdout().flush()?;
    axum::serve(listener, router).with_graceful_shutdown(async move {
        let _ = input.next_line().await;
    }).await?;
    let _idle = writes.acquire().await?;
    Ok(())
}

fn parse_sync_target(args: &[String]) -> anyhow::Result<ProjectTarget> {
    let mut project_id = None;
    let mut expected_revision = None;
    let mut args = args.iter().map(String::as_str);
    while let Some(flag) = args.next() {
        let value = args.next().ok_or_else(|| anyhow::anyhow!("missing value for {flag}"))?;
        match flag {
            "--project-id" if project_id.is_none() => project_id = Some(uuid::Uuid::parse_str(value)?),
            "--expected-revision" if expected_revision.is_none() => expected_revision = Some(value.parse::<u64>()?),
            _ => anyhow::bail!("unknown or repeated sync option: {flag}"),
        }
    }
    match (project_id, expected_revision) {
        (Some(project_id), Some(expected_revision @ 1..)) => Ok(ProjectTarget { project_id, expected_revision }),
        _ => anyhow::bail!("usage: cutbot-harness sync --project-id ID --expected-revision REV (REV must be positive)"),
    }
}
