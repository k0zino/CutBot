//! FilmCraft's active Program panel, not a CutBot render or a second engine.
use std::{io::ErrorKind, path::{Path, PathBuf}, process::Stdio, time::Duration};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{fs, io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader}, net::{TcpListener, TcpStream}, process::{Child, Command}, sync::Mutex, time};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{config::Config, domain::{ProjectStatus, ProjectTarget, StateError}, store::Store};

const MAX_REPLY: usize = 16 * 1024 * 1024;
const MAX_PNG: usize = 20 * 1024 * 1024;
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

#[derive(Debug, thiserror::Error)]
pub enum LiveError {
    #[error("未找到 FilmCraft 桌面程序。请检查 FILMCRAFT_DESKTOP。")]
    Unavailable,
    #[error("未能启动 FilmCraft 实时会话。请检查桌面程序、显示环境与版本。")]
    Startup,
    #[error("另一个工程的预览副本仍在 FilmCraft 打开。请先关闭那个原生窗口。")]
    Occupied,
    #[error("已打开的 FilmCraft 副本来自 R{base}，原件已到 R{current}。请保存并关闭旧副本，再打开新会话。")]
    StaleCopy { base: u64, current: u64 },
    #[error("此 FilmCraft 实时会话已结束。可以重新打开预览。")]
    Closed,
    #[error("FilmCraft 已切换工程或另存为。CutBot 已停止读取这个会话。")]
    Switched,
    #[error("暂时取不到 Program 画面。请在 FilmCraft 显示 Program（节目）面板，不要最小化窗口。")]
    FrameUnavailable,
    #[error("FilmCraft 尚未确认此操作。请检查原生窗口状态。")]
    NoReceipt,
    #[error("请求的播放位置不在当前 FilmCraft 时间线内。")]
    SeekOutside,
    #[error("FilmCraft 活动序列刚刚改变，请在新序列上重试。")]
    SequenceChanged,
}

impl LiveError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unavailable => "live_unavailable",
            Self::Startup => "live_startup",
            Self::Occupied => "live_occupied",
            Self::StaleCopy { .. } => "live_stale_copy",
            Self::Closed => "live_closed",
            Self::Switched => "live_switched",
            Self::FrameUnavailable => "live_frame_unavailable",
            Self::NoReceipt => "live_no_receipt",
            Self::SeekOutside => "live_seek_outside",
            Self::SequenceChanged => "live_sequence_changed",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct LiveStatus {
    pub session_id: Uuid,
    pub project_id: Uuid,
    pub base_revision: u64,
    pub native_revision: u64,
    pub active_sequence: u64,
    pub playhead_ticks: i64,
    pub playing: bool,
    pub dirty: bool,
    pub selected_clips: Vec<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransportRequest {
    pub expected_sequence: u64,
    pub transport: Transport,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Transport {
    Seek { ticks: i64 },
    Play,
    Pause,
}

#[derive(Default)]
pub struct LiveFilmCraft(Mutex<Option<Session>>);

struct Session {
    id: Uuid,
    target: ProjectTarget,
    copy: PathBuf,
    scratch: PathBuf,
    child: Child,
    control: Control,
}

struct Control {
    port: u16,
    key: Zeroizing<String>,
}

#[derive(Serialize)]
struct ControlRequest<'a> {
    id: u8,
    token: &'a str,
    method: &'a str,
    params: Value,
}

impl LiveFilmCraft {
    pub async fn start(&self, config: &Config, store: &Store, target: ProjectTarget) -> anyhow::Result<LiveStatus> {
        let mut active = self.0.lock().await;
        clear_exited(&mut active)?;
        let desktop = config.filmcraft.desktop.as_deref().ok_or(LiveError::Unavailable)?;
        let id = Uuid::new_v4();
        let copy = {
            let guard = store.lock_reads().await?;
            let project = store.project(target.project_id).await?;
            if project.revision != target.expected_revision {
                return Err(StateError::RevisionConflict { project_id: project.id, expected: target.expected_revision, current: project.revision }.into());
            }
            if project.status != ProjectStatus::Ready { return Err(StateError::ProjectNotReady(project.id).into()); }
            if let Some(session) = active.as_ref() {
                if session.target.project_id != target.project_id { return Err(LiveError::Occupied.into()); }
                let base = session.target.expected_revision;
                if base != project.revision { return Err(LiveError::StaleCopy { base, current: project.revision }.into()); }
                drop(guard);
                return session.status().await;
            }
            let source = project.native.filmcraft.ok_or(LiveError::Unavailable)?.path;
            let source = fs::canonicalize(source).await?;
            // A sibling copy keeps relative media references intact. FilmCraft is the only writer
            // of this copy; no native save ever updates the enrolled project or CutBot revision.
            let copy = source.with_file_name(format!("cutbot-preview-{id}.fcproj"));
            fs::copy(&source, &copy).await?;
            copy
        };
        let scratch = store.live_dir().join(id.to_string());
        fs::create_dir_all(&scratch).await?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&scratch, std::fs::Permissions::from_mode(0o700)).await?;
        }
        let scratch = fs::canonicalize(scratch).await?;
        let control = Control::new().await?;
        let mut command = Command::new(desktop);
        command.arg("--no-recover").arg("--data-dir").arg(&scratch)
            .arg("--control").arg(control.port.to_string()).arg(&copy)
            .env("FILMCRAFT_CONTROL_TOKEN", control.key.as_str())
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        // Disconnecting CutBot must not close a user's editor or discard unsaved changes.
        #[cfg(unix)]
        command.process_group(0);
        let child = match command.spawn() {
            Ok(child) => child,
            Err(_) => {
                let _ = fs::remove_file(&copy).await;
                return Err(LiveError::Startup.into());
            }
        };
        *active = Some(Session { id, target, copy, scratch, child, control });
        // The socket can accept requests before the document is loaded.
        let ready = async {
            while let Some(session) = active.as_mut() {
                if session.child.try_wait()?.is_some() { break; }
                match session.status().await {
                    Ok(status) => return Ok(status),
                    Err(error) if matches!(error.downcast_ref::<LiveError>(), Some(LiveError::NoReceipt | LiveError::Switched)) => (),
                    Err(error) => return Err(error),
                }
                time::sleep(Duration::from_millis(150)).await;
            }
            Err(LiveError::Startup.into())
        };
        time::timeout(Duration::from_secs(12), ready).await.map_err(|_| LiveError::Startup)?
    }

    pub async fn frame(&self, project: Uuid, id: Uuid) -> anyhow::Result<(LiveStatus, Vec<u8>)> {
        let mut active = self.0.lock().await;
        let session = select(&mut active, project, id)?;
        session.project().await?;
        let file = session.scratch.join(format!("program-{}.png", Uuid::new_v4()));
        let result = async {
            let receipt = session.control.request("ui.screenshot", json!({"panel":"Program","path":file}), Duration::from_secs(11))
                .await.map_err(|_| LiveError::FrameUnavailable)?;
            let size_ok = receipt["width"].as_u64().is_some_and(|n| n > 0) && receipt["height"].as_u64().is_some_and(|n| n > 0);
            if receipt["path"].as_str().map(Path::new) != Some(file.as_path()) || !size_ok {
                return Err(LiveError::FrameUnavailable.into());
            }
            let mut png = Vec::new();
            fs::File::open(&file).await?.take((MAX_PNG + 1) as u64).read_to_end(&mut png).await?;
            if png.len() > MAX_PNG || !png.starts_with(PNG_SIGNATURE) { return Err(LiveError::FrameUnavailable.into()); }
            // Recheck the active document after capture, not just when the socket first connects.
            let status = session.status().await?;
            Ok((status, png))
        }.await;
        let _ = fs::remove_file(file).await;
        result
    }

    pub async fn timeline(&self, project: Uuid, id: Uuid) -> anyhow::Result<Value> {
        let mut active = self.0.lock().await;
        let session = select(&mut active, project, id)?;
        session.project().await?;
        let sequence = session.control.execute("sequence.inspect", json!({})).await?;
        let status = session.status().await?;
        if sequence["id"].as_u64() != Some(status.active_sequence) { return Err(LiveError::NoReceipt.into()); }
        Ok(json!({"status":status,"sequence":sequence}))
    }

    pub async fn transport(&self, project: Uuid, id: Uuid, request: TransportRequest) -> anyhow::Result<LiveStatus> {
        let mut active = self.0.lock().await;
        let session = select(&mut active, project, id)?;
        let expected = Some(request.expected_sequence);
        if session.project().await?["activeSequence"].as_u64() != expected { return Err(LiveError::SequenceChanged.into()); }
        match request.transport {
            Transport::Seek { ticks } => {
                let sequence = session.control.execute("sequence.inspect", json!({})).await?;
                if sequence["id"].as_u64() != expected { return Err(LiveError::SequenceChanged.into()); }
                let end = sequence["duration"].as_i64().ok_or(LiveError::NoReceipt)?;
                if !(0..=end).contains(&ticks) { return Err(LiveError::SeekOutside.into()); }
                // The adapter exposes transport only. This upstream release has no atomic
                // project/sequence precondition on commands and must not receive edit writes.
                if session.project().await?["activeSequence"].as_u64() != expected { return Err(LiveError::SequenceChanged.into()); }
                let receipt = session.control.execute("playhead.set", json!({"time":ticks})).await?;
                // FilmCraft snaps to a sequence frame. Validate the native tick receipt, not
                // equality to the unsnapped pointer position sent by the workbench.
                let landed = receipt["time"].as_i64().filter(|time| (0..=end).contains(time)).ok_or(LiveError::NoReceipt)?;
                let status = session.status().await?;
                if sequence["id"].as_u64() != Some(status.active_sequence) || (!status.playing && status.playhead_ticks != landed) {
                    return Err(LiveError::NoReceipt.into());
                }
                Ok(status)
            }
            Transport::Play | Transport::Pause => {
                let playing = matches!(request.transport, Transport::Play);
                let command = if playing { "play" } else { "stop" };
                let receipt = session.control.request("ui.playback", json!({"action":command}), Duration::from_secs(2)).await?;
                if receipt["playing"].as_bool() != Some(playing) { return Err(LiveError::NoReceipt.into()); }
                let status = session.status().await?;
                if Some(status.active_sequence) != expected { return Err(LiveError::SequenceChanged.into()); }
                Ok(status)
            }
        }
    }
}

fn clear_exited(active: &mut Option<Session>) -> anyhow::Result<()> {
    if let Some(session) = active.as_mut() {
        if session.child.try_wait()?.is_some() { *active = None; }
    }
    Ok(())
}

fn select(active: &mut Option<Session>, project: Uuid, id: Uuid) -> anyhow::Result<&Session> {
    clear_exited(active)?;
    Ok(active.as_ref().filter(|session| session.target.project_id == project && session.id == id).ok_or(LiveError::Closed)?)
}

impl Session {
    async fn project(&self) -> anyhow::Result<Value> {
        let project = self.control.execute("project.inspect", json!({})).await?;
        if project["path"].as_str().map(Path::new) != Some(self.copy.as_path()) {
            return Err(LiveError::Switched.into());
        }
        Ok(project)
    }

    async fn status(&self) -> anyhow::Result<LiveStatus> {
        let state = self.control.request("ui.inspect", json!({}), Duration::from_secs(2)).await?;
        let project = self.project().await?;
        let active_sequence = state["activeSequence"].as_u64().ok_or(LiveError::NoReceipt)?;
        if project["activeSequence"].as_u64() != Some(active_sequence) { return Err(LiveError::NoReceipt.into()); }
        Ok(LiveStatus {
            session_id: self.id,
            project_id: self.target.project_id,
            base_revision: self.target.expected_revision,
            native_revision: project["revision"].as_u64().ok_or(LiveError::NoReceipt)?,
            active_sequence,
            playhead_ticks: state["playhead"].as_i64().ok_or(LiveError::NoReceipt)?,
            playing: state["playback"]["playing"].as_bool().ok_or(LiveError::NoReceipt)?,
            dirty: project["dirty"].as_bool().ok_or(LiveError::NoReceipt)?,
            // Keep the per-frame response header bounded even with Select All.
            selected_clips: state["selection"].as_array().into_iter().flatten().filter_map(Value::as_u64).take(32).collect(),
        })
    }
}

impl Control {
    async fn new() -> anyhow::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        Ok(Self { port: listener.local_addr()?.port(), key: Zeroizing::new(format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())) })
    }

    async fn execute(&self, command: &str, params: Value) -> anyhow::Result<Value> {
        self.request("engine.execute", json!({"command":command,"params":params}), Duration::from_secs(2)).await
    }

    async fn request(&self, method: &str, params: Value, deadline: Duration) -> anyhow::Result<Value> {
        // Never propagate raw control responses or socket diagnostics: the authenticated request
        // is not exposed to the renderer, CLI arguments, project files or logs.
        let result = time::timeout(deadline, async {
            let mut stream = TcpStream::connect(("127.0.0.1", self.port)).await?;
            stream.set_nodelay(true)?;
            let mut data = Zeroizing::new(serde_json::to_vec(&ControlRequest { id: 1, token: self.key.as_str(), method, params })?);
            data.push(b'\n');
            stream.write_all(&data).await?;
            let mut line = Vec::new();
            BufReader::new(stream).take((MAX_REPLY + 1) as u64).read_until(b'\n', &mut line).await?;
            if line.len() > MAX_REPLY || line.last() != Some(&b'\n') { return Err(std::io::Error::from(ErrorKind::InvalidData).into()); }
            let mut reply: Value = serde_json::from_slice(&line)?;
            if reply["id"] != 1 || reply["ok"] != true || reply.get("error").is_some() { return Err(anyhow::anyhow!("control command rejected")); }
            reply.as_object_mut().and_then(|reply| reply.remove("result")).ok_or_else(|| anyhow::anyhow!("control command missing result"))
        }).await;
        match result {
            Ok(Ok(value)) => Ok(value),
            _ => Err(LiveError::NoReceipt.into()),
        }
    }
}
