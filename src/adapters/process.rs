use std::{path::Path, process::{Output, Stdio}};

use tokio::process::Command;

pub async fn run(program: &Path, args: &[String]) -> anyhow::Result<Output> {
    let output = Command::new(program).args(args).stdin(Stdio::null()).kill_on_drop(true).output().await.map_err(|error| {
        anyhow::anyhow!("failed to start {}: {error}", program.display())
    })?;
    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!(
            "{} exited with {}\nstdout: {}\nstderr: {}",
            program.display(),
            output.status,
            tail(&stdout),
            tail(&stderr),
        );
    }
    Ok(output)
}

pub async fn run_json(program: &Path, args: &[String]) -> anyhow::Result<serde_json::Value> {
    let output = run(program, args).await?;
    let stdout = String::from_utf8(output.stdout)?;
    serde_json::from_str(stdout.trim()).map_err(|error| {
        anyhow::anyhow!("{} returned invalid JSON: {error}; output={}", program.display(), tail(&stdout))
    })
}

pub async fn run_json_lines(program: &Path, args: &[String]) -> anyhow::Result<Vec<serde_json::Value>> {
    let output = run(program, args).await?;
    let stdout = String::from_utf8(output.stdout)?;
    stdout.lines().filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).map_err(Into::into)).collect()
}

pub async fn version(program: &Path) -> String {
    match run(program, &["--version".into()]).await {
        Ok(output) => String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        Err(error) => error.to_string(),
    }
}

fn tail(value: &str) -> String {
    const MAX: usize = 4_000;
    value.chars().rev().take(MAX).collect::<String>().chars().rev().collect()
}
