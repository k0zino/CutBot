use std::{path::Path, process::{Output, Stdio}, time::Duration};

use tokio::process::Command;

/// Engine commands can legitimately take minutes, but never forever. A hung CLI must
/// not hold the data-directory write lock and the HTTP request for the whole session.
pub const ENGINE_TIMEOUT: Duration = Duration::from_secs(1800);

/// Failure of an external engine command. The `Display` text is safe to return to a
/// client, an operation log and an MCP tool result: it carries no filesystem paths and
/// no upstream stdout/stderr. The full detail goes to this process's stderr only.
#[derive(Debug, thiserror::Error)]
pub enum ProcessError {
    #[error("无法启动 {program}")]
    Spawn { program: String, detail: String },
    #[error("{program} 在 {seconds} 秒内没有结束")]
    Timeout { program: String, seconds: u64 },
    #[error("{program} 执行失败（{status}）")]
    Failed { program: String, status: String, detail: String },
    #[error("{program} 返回了无法解析的输出")]
    InvalidOutput { program: String, detail: String },
}

impl ProcessError {
    fn report(&self) {
        // stderr only: stdio MCP owns stdout, and no client should receive this text.
        match self {
            Self::Spawn { program, detail } => eprintln!("cutbot: could not start {program}: {detail}"),
            Self::Timeout { program, seconds } => eprintln!("cutbot: {program} did not finish within {seconds}s"),
            Self::Failed { program, detail, .. } => eprintln!("cutbot: {program} failed: {detail}"),
            Self::InvalidOutput { program, detail } => eprintln!("cutbot: {program} returned unusable output: {detail}"),
        }
    }
}

pub fn headless(program: &Path) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    command
}

fn program_name(program: &Path) -> String {
    program.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "engine".into())
}

pub async fn run(program: &Path, args: &[String]) -> anyhow::Result<Output> {
    run_within(program, args, ENGINE_TIMEOUT).await
}

pub async fn run_within(program: &Path, args: &[String], limit: Duration) -> anyhow::Result<Output> {
    let name = program_name(program);
    let output = match tokio::time::timeout(limit, headless(program).args(args).output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => return Err(fail(ProcessError::Spawn { program: name, detail: error.to_string() })),
        Err(_) => return Err(fail(ProcessError::Timeout { program: name, seconds: limit.as_secs() })),
    };
    if !output.status.success() {
        let detail = format!("status={} stdout={} stderr={}", output.status,
            tail(&String::from_utf8_lossy(&output.stdout)), tail(&String::from_utf8_lossy(&output.stderr)));
        return Err(fail(ProcessError::Failed { program: name, status: output.status.to_string(), detail }));
    }
    Ok(output)
}

pub async fn run_json(program: &Path, args: &[String]) -> anyhow::Result<serde_json::Value> {
    let output = run(program, args).await?;
    parse_json(program, &output.stdout)
}

pub async fn run_json_lines(program: &Path, args: &[String]) -> anyhow::Result<Vec<serde_json::Value>> {
    let output = run(program, args).await?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout.lines().filter(|line| !line.trim().is_empty()).map(|line| {
        serde_json::from_str(line).map_err(|error| {
            fail(ProcessError::InvalidOutput { program: program_name(program), detail: format!("{error}; line={}", tail(line)) })
        })
    }).collect()
}

fn parse_json(program: &Path, stdout: &[u8]) -> anyhow::Result<serde_json::Value> {
    let text = String::from_utf8_lossy(stdout);
    serde_json::from_str(text.trim()).map_err(|error| {
        fail(ProcessError::InvalidOutput { program: program_name(program), detail: format!("{error}; output={}", tail(&text)) })
    })
}

fn fail(error: ProcessError) -> anyhow::Error {
    error.report();
    error.into()
}

fn tail(value: &str) -> String {
    const MAX: usize = 4_000;
    value.chars().rev().take(MAX).collect::<String>().chars().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_hung_engine_is_bounded_and_a_failure_carries_no_paths_or_output() {
        let program = Path::new("/bin/sh");
        let hung = run_within(program, &["-c".into(), "sleep 30".into()], Duration::from_millis(150)).await.unwrap_err();
        let timeout = hung.downcast_ref::<ProcessError>().expect("typed timeout");
        assert!(matches!(timeout, ProcessError::Timeout { .. }));
        assert!(!timeout.to_string().contains("/bin/sh"));

        let failed = run_within(program, &["-c".into(), "echo secret-path >&2; exit 3".into()], Duration::from_secs(10))
            .await.unwrap_err();
        let failure = failed.downcast_ref::<ProcessError>().expect("typed failure");
        assert!(matches!(failure, ProcessError::Failed { .. }));
        let message = failure.to_string();
        assert!(!message.contains("secret-path") && !message.contains("/bin/sh"), "{message}");
    }
}
