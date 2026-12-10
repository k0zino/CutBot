//! Disposable local indexes. Include the content, analysis version and clock
//! in the address. A missed or corrupt cache entry must never block an edit.
use super::*;

fn path(state: &AppState, hash: &str, kind: &str) -> PathBuf {
    let id = Sha256::digest(format!("{hash}-{kind}").as_bytes());
    state.config.data_dir.join("media-index-v1").join(format!("{id:x}.index"))
}

fn stamp(file: &Path, data: &[u8]) -> [u8;32] {
    let mut h = Sha256::new();
    h.update(file.file_name().unwrap().as_encoded_bytes());
    h.update(data);
    h.finalize().into()
}

const LIMIT: u64 = 8 * 1024 * 1024;

async fn get<T: serde::de::DeserializeOwned>(file: &Path) -> Option<T> {
    let meta = fs::symlink_metadata(file).await.ok()?;
    if !meta.is_file() || meta.len() > LIMIT { return None; }
    let bytes = fs::read(file).await.ok()?;
    let data = bytes.get(32..)?;
    if bytes[..32] != stamp(file, data) { return None; }
    serde_json::from_slice(data).ok()
}

async fn put<T: Serialize>(file: &Path, index: &T) {
    let Ok(data) = serde_json::to_vec(index) else { return; };
    if data.len() as u64 + 32 > LIMIT { return; }
    let mut bytes = Vec::with_capacity(data.len()+32);
    bytes.extend_from_slice(&stamp(file, &data));
    bytes.extend_from_slice(&data);
    let _ = crate::store::atomic_write(file, &bytes).await;
}

#[derive(Deserialize)]
struct Video {
    shots: Vec<Shot>,
    peaks: Vec<i64>,
    frames: Vec<i64>,
    jpg: Vec<String>,
}

pub(super) async fn video(state:&AppState, dir:&Path, number:usize, s:&mut Source, rate:RationalRate) -> anyhow::Result<()> {
    let file = path(state, &s.sha256, &format!("video-{}-{}",rate.num,rate.den));
    let mut images = None;
    if let Some(v) = get::<Video>(&file).await {
        if !v.shots.is_empty() && v.frames.len()==v.jpg.len() && (1..=48).contains(&v.frames.len())
            && v.frames.iter().all(|&f|(0..s.frames).contains(&f)) {
            if let Ok(jpg) = v.jpg.iter().map(|x|STANDARD.decode(x)).collect::<Result<Vec<_>,_>>() {
                s.shots=v.shots;
                s.motion_frames=v.peaks;
                s.sample_frames=v.frames;
                s.analysis_reused=true;
                images=Some(jpg);
            }
        }
    }
    let images = if let Some(images) = images { images } else {
        let input=source_path(dir,number,&s.extension);
        (s.shots,s.motion_frames) = rough_cut_media::scan(&state.config,&input,s.frames,rate).await.unwrap_or_default();
        s.sample_frames = rough_cut_media::planner_frames(s.frames,&s.shots,&s.motion_frames,rate);
        let jpg=rough_cut_media::thumbnails(&state.config,&input,&s.sample_frames,dir,rate).await
            .map_err(|_| RoughCutError::Input("无法从其中一个视频抽取样帧"))?;
        if !s.shots.is_empty() {
            put(&file, &json!({"shots":s.shots,"peaks":s.motion_frames,"frames":s.sample_frames,
                "jpg":jpg.iter().map(|b|STANDARD.encode(b)).collect::<Vec<_>>()})).await;
        }
        jpg
    };
    for (&f, jpg) in s.sample_frames.iter().zip(images) {
        fs::write(sample_path(dir,number,f),jpg).await?;
    }
    Ok(())
}

pub(super) async fn levels(state:&AppState, dir:&Path, scratch:&Path, number:usize, s:&Source, rate:RationalRate)
    -> anyhow::Result<Vec<f64>> {
    let file=path(state,&s.sha256,&format!("rms-{}-{}",rate.num,rate.den));
    // Store exact bits including -inf for silent frames.
    if let Some(bits)=get::<Vec<u64>>(&file).await.filter(|v|v.len()==s.frames as usize) {
        return Ok(bits.into_iter().map(f64::from_bits).collect());
    }
    let pcm=whisper::extract_audio(&state.config,&source_path(dir,number,&s.extension),
        &scratch.join("meter.wav")).await.map_err(SubtitleError::from)?;
    let levels=review::rms(&pcm,s.frames,rate);
    put(&file,&levels.iter().map(|v|v.to_bits()).collect::<Vec<_>>()).await;
    Ok(levels)
}

// Speech offsets are in milliseconds, independent of the timeline rate.
// No transcript cache lookup or write without fresh opt-in on this request.
pub(super) async fn asr_key(state:&AppState, enabled:bool) -> Option<String> {
    if !enabled {return None;}
    let cfg=&state.config;
    let cli=verified_hash(&fs::canonicalize(cfg.whisper_cli.as_ref()?).await.ok()?).await.ok()?;
    let model=verified_hash(&fs::canonicalize(cfg.whisper_model.as_ref()?).await.ok()?).await.ok()?;
    Some(format!("asr-auto-{cli}-{model}"))
}

pub(super) async fn speech(state:&AppState, engine:&LocalWhisper<'_>, scratch:&Path, input:&Path,
    hash:&str, key:Option<&str>) -> anyhow::Result<(whisper::Speech,i64)> {
    let file=key.map(|key|path(state,hash,key));
    if let Some(file)=&file {
        if let Some(result)=get(file).await {return Ok(result);}
    }
    let wave=scratch.join("dialogue.wav");
    let pcm=whisper::extract_audio(&state.config,input,&wave).await.map_err(SubtitleError::from)?;
    let ticks=RationalRate::per_second(whisper::SAMPLE_RATE).ticks_for_frames((pcm.len()/2) as i64)?;
    let speech=engine.transcribe(&wave,scratch,"auto").await.map_err(SubtitleError::from)?;
    if let Some(file)=file {
        let lines=speech.transcription.iter().map(|l|json!({"text":l.text,
            "offsets":{"from":l.offsets.from,"to":l.offsets.to}})).collect::<Vec<_>>();
        put(&file,&(json!({"result":{"language":speech.result.language},"transcription":lines}),ticks)).await;
    }
    Ok((speech,ticks))
}
