mod adapters;
mod api;
mod app;
mod config;
mod domain;
mod mcp;
mod presets;
mod store;

use app::AppState;
use config::Config;
use cutbot_harness::providers;
use domain::DemoRequest;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().map(String::as_str).unwrap_or("serve");
    let config = Config::from_env()?;

    if command == "doctor" {
        let state = AppState::new(config).await?;
        let mut report = serde_json::to_value(state.health())?;
        if let Some(path) = &state.config.filmcraft_cli {
            report["filmcraft_version"] = serde_json::Value::String(adapters::process::version(path).await);
        }
        if let Some(path) = &state.config.effectcraft_cli {
            report["effectcraft_version"] = serde_json::Value::String(adapters::process::version(path).await);
        }
        report["providers"] = serde_json::to_value(state.provider_statuses())?;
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
        let state = AppState::new(config).await?;
        let manifest = state.sync_effectcraft().await?;
        println!("{}", serde_json::to_string_pretty(&manifest)?);
        return Ok(());
    }

    if command != "serve" {
        anyhow::bail!("usage: cutbot-harness [serve [--port 8787] | mcp | demo [--preset ID] [--cutecube] | sync | animations [QUERY] | providers | provider-check ID | model PROVIDER MODEL PROMPT | doctor]");
    }
    let port = args.windows(2).find(|pair| pair[0] == "--port").map(|pair| &pair[1])
        .and_then(|port| port.parse::<u16>().ok())
        .or_else(|| std::env::var("CUTBOT_PORT").ok()?.parse().ok()).unwrap_or(8787);
    let state = AppState::new(config).await?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    println!("CutBot harness → http://{}", listener.local_addr()?);
    println!("root → {}", state.config.root.display());
    println!("data → {}", state.config.data_dir.display());
    axum::serve(listener, api::router(state)).await?;
    Ok(())
}
