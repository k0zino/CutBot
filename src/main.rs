mod adapters;
mod api;
mod app;
mod config;
mod covers;
mod database;
mod domain;
mod edit_ops;
mod engine_budget;
mod engines;
mod handoffs;
mod mcp;
mod media_proxy;
mod motion;
mod moments;
mod native_state;
mod presets;
mod prompts;
mod project_compile;
mod project_render;
mod qa;
mod jobs;
mod store;
mod subtitles;
mod time;

use std::{io::Write, sync::Arc};

use app::AppState;
use axum::http::HeaderValue;
use tokio::{io::{AsyncBufReadExt, BufReader}, net::TcpListener, sync::Semaphore};
use config::Config;
use cutbot_harness::providers;
use domain::{Actor, DemoRequest, ProjectTarget};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().map(String::as_str).unwrap_or("serve");
    let config = Config::from_env().await?;

    if command == "doctor" {
        let mut report = serde_json::to_value(config.health())?;
        for (name, engine) in [("filmcraft", &config.filmcraft), ("effectcraft", &config.effectcraft), ("photocraft", &config.photocraft)] {
            if let Some(version) = &engine.health.version { report[format!("{name}_version")] = version.clone().into(); }
        }
        report["providers"] = serde_json::to_value(providers::ProviderRegistry::load(&config.root).await?.statuses())?;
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

    if command == "project-export" {
        let [_, id] = args.as_slice() else {
            anyhow::bail!("usage: cutbot-harness project-export PROJECT_ID");
        };
        let id = uuid::Uuid::parse_str(id)?;
        let state = AppState::new(config).await?;
        let package = state.store.project_package(id).await?;
        println!("{}", serde_json::to_string_pretty(&package)?);
        return Ok(());
    }

    if command == "qa" {
        anyhow::ensure!((3..=4).contains(&args.len()), "usage: cutbot-harness qa PROJECT_ID EXPECTED_REVISION [SUBTITLE_ID]");
        let target = ProjectTarget { project_id: args[1].parse()?, expected_revision: args[2].parse()? };
        let subtitle = args.get(3).map(|id| id.parse()).transpose()?;
        let state = AppState::new(config).await?;
        let report = tokio::time::timeout(std::time::Duration::from_secs(jobs::DEFAULT_TIMEOUT), qa::inspect(&state, target, subtitle)).await??;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    if matches!(command, "media-probe" | "media-proxy") {
        anyhow::ensure!(args.len() == 4, "usage: cutbot-harness {command} PROJECT_ID EXPECTED_REVISION source_video|preview_video");
        let target = ProjectTarget { project_id: args[1].parse()?, expected_revision: args[2].parse()? };
        let role = serde_json::from_value(serde_json::Value::String(args[3].clone()))?;
        let state = AppState::new(config).await?;
        let operation = async {
            if command == "media-probe" {
                Ok::<_, anyhow::Error>(serde_json::to_value(media_proxy::probe(&state, target, role).await?)?)
            } else {
                Ok(serde_json::to_value(media_proxy::prepare(&state, target, role).await?)?)
            }
        };
        let report = tokio::time::timeout(std::time::Duration::from_secs(120), operation).await??;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    if command == "serve-desktop" {
        return serve_desktop(config).await;
    }

    if command != "serve" {
        anyhow::bail!("usage: cutbot-harness [serve | mcp | demo | sync | project-export | qa | media-probe | media-proxy | animations | providers | provider-check | model | doctor]");
    }
    let port = args.windows(2).find(|pair| pair[0] == "--port").map(|pair| &pair[1])
        .and_then(|port| port.parse::<u16>().ok())
        .or_else(|| std::env::var("CUTBOT_PORT").ok()?.parse().ok()).unwrap_or(8787);
    let state = AppState::new(config).await?;
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    tokio::spawn(jobs::worker(state.clone()));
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
    tokio::spawn(jobs::worker(state.clone()));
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
