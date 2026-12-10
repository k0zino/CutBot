//! Build a new FilmCraft project from checked placements, never from model commands.

use std::{collections::BTreeSet, path::{Path, PathBuf}};

use anyhow::Context;
use serde::{Serialize,Deserialize};
use serde_json::{Value, json};
use tempfile::TempPath;
use tokio::fs;

use super::{
    filmcraft::{self, render_encoded, sequence_spec},
    media::ExportSpec,
    process::{run_json, run_json_lines},
};
use crate::config::Config;

use crate::time::TICKS_PER_SECOND;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Framing { Fit, Fill }

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    pub framing: Framing,
    pub x: u8,
    pub y: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub frame: i64,
    pub x: u8,
    pub y: u8,
}

impl Layout {
    pub fn centered(framing: Framing) -> Self { Self {framing, x:50, y:50} }

    // Percentages follow CSS object-position. Only spatial transforms use
    // floating point. Time and the placement of every clip stay in ticks.
    fn transform(self, spec: ExportSpec, source: &Movie) -> (f64, [f64;2]) {
        let (w,h) = (f64::from(spec.width),f64::from(spec.height));
        let (sw,sh) = (f64::from(source.width),f64::from(source.height));
        let scale = if self.framing==Framing::Fill { (w/sw).max(h/sh) } else { (w/sw).min(h/sh) };
        let align = |axis:f64, source:f64, pct:u8| axis/2.0+(axis-source*scale)*(f64::from(pct)/100.0-0.5);
        (100.0*scale,[align(w,sw,self.x),align(h,sh,self.y)])
    }
}

fn parse_position(s: &str) -> Option<[f64;2]> {
    let (x,y)=s.strip_prefix("Vec2(Vec2 { x: ")?.strip_suffix(" })")?.split_once(", y: ")?;
    Some([x.parse().ok()?,y.parse().ok()?])
}

pub struct Movie {
    pub path: PathBuf,
    pub has_audio: bool,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy)]
pub struct Placement {
    pub source: usize,
    pub start: i64,
    pub source_in: i64,
    pub duration: i64,
}

pub struct Audio {
    pub clip: Placement,
    pub gain: i32,
}

pub struct Text<'a> {
    pub text: &'a str,
    pub position: &'a str,
    pub start: i64,
    pub duration: i64,
}

pub struct Assembly<'a> {
    pub name: &'a str,
    pub sources: &'a [Movie],
    pub clips: &'a [Placement],
    pub voice: Option<&'a [Audio]>,
    pub music: &'a [Audio],
    pub titles: &'a [Text<'a>],
    pub layouts: &'a [Layout],
    pub pans: &'a [&'a [Point]],
    pub spec: ExportSpec,
    pub encoding: filmcraft::Encoding,
}

pub struct StagedCut {
    pub native: TempPath,
    pub preview: PathBuf,
    pub export: PathBuf,
    pub verified: VerifiedCut,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct VerifiedCut {
    pub sequence_id: u64,
    pub duration_ticks: i64,
    pub duration_frames: i64,
    pub video_clip_ids: Vec<u64>,
    pub source_audio_clip_ids: Vec<u64>,
    pub voice_ids: Vec<u64>,
    pub music_ids: Vec<u64>,
    pub title_ids: Vec<u64>,
}

pub async fn stage(config: &Config, project_dir: &Path, scratch: &Path, input: Assembly<'_>) -> anyhow::Result<StagedCut> {
    let cli = config.filmcraft_cli()?;
    let duration = input.spec.rate.ticks_for_frames(input.spec.frames)?;
    let working = scratch.join("timeline.fcproj");
    let project = path_arg(&working)?;
    run_json(cli, &["--save-as".into(), project.clone(), "exec".into(), "file.newProject".into(),
        json!({"name":input.name}).to_string()]).await?;
    let video_tracks = 1 + usize::from(!input.titles.is_empty());
    let sequence = run_json(cli, &["--project".into(), project.clone(), "--save".into(), "exec".into(), "file.newSequence".into(),
        json!({"name":"Main","width":input.spec.width,"height":input.spec.height,"fps":input.spec.rate.as_f64(),
            "video":video_tracks,"audio":2}).to_string()]).await?;
    let sequence_id = native_id(&sequence["sequence"])?;

    let paths: Vec<_> = input.sources.iter().map(|movie| movie.path.as_path())
        .collect();
    let mut args = vec!["--project".into(), project.clone(), "--save".into(), "import".into()];
    for path in &paths { args.push(path_arg(path)?); }
    let imported = run_json(cli, &args).await?;
    let ids = imported["items"].as_array().context("FilmCraft returned no import IDs")?;
    anyhow::ensure!(ids.len() == paths.len() && imported["errors"].as_array().is_some_and(Vec::is_empty),
        "FilmCraft did not import each source");
    let tree = run_json(cli, &["--project".into(), project.clone(), "inspect".into(), "project".into()]).await?;
    anyhow::ensure!(tree["activeSequence"] == sequence_id, "new sequence is not active");
    let nodes = tree["root"]["children"].as_array().context("FilmCraft did not return a media bin")?;
    let mut assets = Vec::new();
    for (index, (id, path)) in ids.iter().zip(paths).enumerate() {
        let id = native_id(id)?;
        let item_type = if input.sources[index].width > 0 { "Movie" } else { "Audio" };
        let name = path.file_name().and_then(|name| name.to_str()).context("missing source filename")?;
        let node = nodes.iter().find(|node| node["item"] == id && node["name"] == name && node["type"] == item_type)
            .context("FilmCraft imported the wrong source")?;
        let ticks = node["duration"].as_i64().filter(|&value| value > 0).context("imported source is empty")?;
        assets.push((id, ticks));
    }
    anyhow::ensure!(assets.iter().map(|&(id, _)| id).collect::<BTreeSet<_>>().len() == assets.len(), "duplicate import ID");

    let mut steps = Vec::new();
    let mut expected = Vec::new();
    for clip in input.clips {
        let &(item, available) = assets.get(clip.source).context("unrecognized source")?;
        anyhow::ensure!(clip.source_in + clip.duration <= available, "source is shorter than its planned range in FilmCraft");
        let audio = input.voice.is_none() && input.sources[clip.source].has_audio;
        expected.push((clip, item, audio));
        steps.push(("timeline.place", json!({"item":item,"track":"V1","audioTrack":"A1","time":clip.start,
            "sourceIn":clip.source_in,"duration":clip.duration,"audio":audio,"matchSequence":false,"insert":false})));
    }
    let sound = [input.voice.unwrap_or_default(),input.music];
    for (i,track) in sound.iter().enumerate() {
        for cue in *track {
            let c = cue.clip;
            let (item,available) = assets[c.source];
            anyhow::ensure!(c.source_in + c.duration <= available,"short audio source");
            let track = if i == 0 { "A1" } else { "A2" };
            steps.push(("timeline.place", json!({"item":item,"track":track,
                "video":false,"audio":true,"time":c.start,"duration":c.duration,"sourceIn":c.source_in})));
        }
    }
    // graphics.newText only accepts seconds. Create temporary one-second
    // clips past the edit, then move and trim on the exact integer clock.
    for (i,t) in input.titles.iter().enumerate() {
        let (w,h) = (input.spec.width,input.spec.height);
        let size = (w.min(h) / if t.position=="center" {11} else {16})
            .min(w*86/(100*t.text.chars().count() as u32)).max(1);
        let y = h * match t.position {"top"=>16, "center"=>52, _=>88} / 100;
        let font = if cfg!(target_os="windows") { "Microsoft YaHei" }
            else if cfg!(target_os="macos") { "PingFang SC" } else { "Noto Sans CJK SC" };
        steps.push(("graphics.newText",json!({"newClip":true,"track":1,"seconds":1,
            "time":duration+(i as i64+2)*TICKS_PER_SECOND,"text":t.text,"font":font,"size":size,"position":[w/2,y]})));
    }
    let script = scratch.join("assembly.jsonl");
    let placed = execute(cli, &project, &script, &steps, true).await?;
    let mut video_ids = Vec::new();
    let mut audio_ids = Vec::new();
    for ((_, _, audio), result) in expected.iter().zip(&placed) {
        let clips = result["clips"].as_array().context("FilmCraft did not return placed clips")?;
        anyhow::ensure!(clips.len() == 1 + usize::from(*audio), "FilmCraft returned the wrong number of linked clips");
        video_ids.push(native_id(&clips[0])?);
        audio_ids.push(if *audio { Some(native_id(&clips[1])?) } else { None });
    }
    let mut remaining = placed[expected.len()..].iter();
    let mut sound_ids = [Vec::new(), Vec::new()];
    for (i,track) in sound.iter().enumerate() {
        for _ in *track {
            let result = remaining.next().context("missing sound placement")?;
            let clips = result["clips"].as_array().filter(|cs|cs.len()==1).context("unexpected sound clips")?;
            sound_ids[i].push(native_id(&clips[0])?);
        }
    }
    let title_ids = remaining.map(|v|native_id(&v["clip"])).collect::<anyhow::Result<Vec<_>>>()?;
    anyhow::ensure!(title_ids.len()==input.titles.len(),"missing text graphics");

    // Keep the published copy next to its registered path, so relative footage
    // references resolve identically before and after publication.
    let native = tempfile::Builder::new().prefix(".rough-cut-").suffix(".fcproj").tempfile_in(project_dir)?.into_temp_path();
    let destination = path_arg(&native)?;
    anyhow::ensure!(input.layouts.len()==video_ids.len(), "missing shot layout");
    let mut steps = Vec::new();
    for (mode,command) in [(Framing::Fit,"clip.fitToFrame"),(Framing::Fill,"clip.fillFrame")] {
        let ids = video_ids.iter().zip(input.layouts).filter(|(_,layout)|layout.framing==mode)
            .map(|(&id,_)|id).collect::<Vec<_>>();
        if !ids.is_empty() {steps.push((command,json!({"clips":ids})));}
    }
    let sizing_steps = steps.len();
    let mut animations=Vec::new();
    for (i,layout) in input.layouts.iter().enumerate() {
        let clip=&input.clips[i];
        let mut keys=Vec::new();
        if let Some(points)=input.pans.get(i).filter(|points|!points.is_empty()) {
            let first=Point{frame:0,x:layout.x,y:layout.y};
            for key in std::iter::once(&first).chain(points.iter()) {
                let offset=input.spec.rate.ticks_for_frames(key.frame)?;
                let (_,pos)=Layout{x:key.x,y:key.y,..*layout}.transform(input.spec,&input.sources[clip.source]);
                steps.push(("effects.setParam",json!({"clip":video_ids[i],"effect":"motion","param":"position",
                    "keyframe":true,"time":clip.start+offset,"value":pos})));
                keys.push((clip.source_in+offset,pos));
            }
        } else if layout.x!=50 || layout.y!=50 {
            let (_,pos)=layout.transform(input.spec,&input.sources[input.clips[i].source]);
            steps.push(("effects.setParam",json!({"clip":video_ids[i],"effect":"motion","param":"position","value":pos})));
        }
        animations.push(keys);
    }
    for (track,ids) in sound.iter().zip(&sound_ids) {
        for (cue,id) in track.iter().zip(ids) {
            steps.push(("clip.audioGain",json!({"clips":[id],"mode":"set","db":cue.gain})));
        }
    }
    let initial = if !title_ids.is_empty() { filmcraft::inspect(config,&working).await? } else { Value::Null };
    for (t,id) in input.titles.iter().zip(&title_ids) {
        let placed_ticks=initial["video"][1]["items"].as_array().into_iter().flatten()
            .find(|c|c["clip"]==*id).and_then(|c|c["duration"].as_i64()).context("missing graphic duration")?;
        steps.push(("timeline.move",json!({"moves":[{"clip":id,"track":"V2","time":t.start}],"insert":false})));
        if t.duration != placed_ticks {
            steps.push(("timeline.trim",json!({"clip":id,"mode":"regular","edge":"out","delta":t.duration-placed_ticks})));
        }
        steps.push(("graphics.set",json!({"clip":id,"props":{"align":"center","fill_color":"#ffffff",
            "stroke":true,"stroke_color":"#101010","stroke_width":(input.spec.width.min(input.spec.height)/320).max(1),"shadow":true}})));
    }
    steps.push(("file.saveCopy", json!({"path":destination})));
    let saved = execute(cli, &project, &script, &steps, false).await?;
    let bytes = fs::metadata(&native).await?.len();
    anyhow::ensure!(bytes > 0 && saved.last().is_some_and(|result| result["bytes"] == bytes && result["path"] == destination),
        "FilmCraft did not save a native project copy");
    let sequence = filmcraft::inspect(config, &native).await?;
    anyhow::ensure!(sequence["id"] == sequence_id && sequence_spec(&sequence)? == (input.spec, duration),
        "saved sequence dimensions, rate or duration do not match the plan");
    let video = track_items(&sequence["video"], video_tracks)?;
    let audio = track_items(&sequence["audio"], 2)?;
    anyhow::ensure!(video[0].len() == expected.len() && audio[0].len() == audio_ids.iter().flatten().count() + sound_ids[0].len()
        && audio[1].len() == sound_ids[1].len(), "saved tracks do not have the expected clips");
    let mut partners = audio[0].iter();
    // The CLI inspect response reports only a key count. Read the saved native
    // copy for the actual media-time keys. No writes use this representation.
    let project_tree:Value = if animations.iter().any(|keys|!keys.is_empty()) {
        serde_json::from_slice(&fs::read(&native).await?)?
    } else { Value::Null };
    let scales = saved[..sizing_steps].iter().flat_map(|v|v["clips"].as_array().into_iter().flatten()).collect::<Vec<_>>();
    for (i, &(placement, item, _)) in expected.iter().enumerate() {
        let clip = &video[0][i];
        verify_clip(clip, video_ids[i], item, placement.start, placement.source_in, placement.duration)?;
        let fitted = scales.iter().find(|scale| scale["clip"] == video_ids[i]).and_then(|scale| scale["scale"].as_f64());
        let motion = clip["effects"].as_array().into_iter().flatten().find(|effect| effect["effect"] == "motion")
            .context("missing motion transform")?;
        let actual = motion["params"]["scale"]["value"].as_str()
            .and_then(|value| value.strip_prefix("Float(")?.strip_suffix(')')?.parse::<f64>().ok());
        anyhow::ensure!(fitted.zip(actual).is_some_and(|(fit, saved)| fit > 0.0 && (fit - saved).abs() < 0.01),
            "FilmCraft did not save the fitted clip scale");
        let source = &input.sources[placement.source];
        let (wanted,pos) = input.layouts[i].transform(input.spec,source);
        let saved = motion["params"]["position"]["value"].as_str().and_then(parse_position);
        anyhow::ensure!(actual.is_some_and(|scale| (scale-wanted).abs() < 0.02)
            && motion["params"]["position"]["keyframes"]==animations[i].len()
            && (!animations[i].is_empty() || saved.is_some_and(|p|(p[0]-pos[0]).abs()<0.1 && (p[1]-pos[1]).abs()<0.1)),
            "motion transform does not match the planned composition");
        if !animations[i].is_empty() {
            let seq=&project_tree["project"]["items"][sequence_id.to_string()]["kind"]["Sequence"];
            let item=&seq["video_tracks"][0]["items"][i];
            let effect=item["effects"].as_array().into_iter().flatten()
                .find(|fx|fx["effect"]=="motion" && fx["enabled"]==true).context("missing saved motion")?;
            let keys=effect["params"]["position"]["keyframes"].as_array().context("missing crop animation")?;
            anyhow::ensure!(item["id"]==video_ids[i] && keys.len()==animations[i].len(),"crop key count mismatch");
            for (key,(time,pos)) in keys.iter().zip(&animations[i]) {
                let v=&key["value"]["Vec2"];
                anyhow::ensure!(key["time"]==*time && key["interp"]=="Linear"
                    && v["x"].as_f64().is_some_and(|x|(x-pos[0]).abs()<0.1)
                    && v["y"].as_f64().is_some_and(|y|(y-pos[1]).abs()<0.1),"crop key mismatch");
            }
        }
        if let Some(id) = audio_ids[i] {
            let audio_clip = partners.next().context("missing source audio")?;
            verify_clip(audio_clip, id, item, placement.start, placement.source_in, placement.duration)?;
            anyhow::ensure!(audio_clip["gainDb"].as_f64()==Some(0.0), "unexpected linked gain");
            anyhow::ensure!(clip["link"].as_u64().is_some() && clip["link"] == audio_clip["link"], "source audio is not linked");
        } else {
            anyhow::ensure!(clip["link"].is_null(), "silent video has an unexpected linked clip");
        }
    }
    for (i,track) in sound.iter().enumerate() {
        for ((cue,id),saved) in track.iter().zip(&sound_ids[i]).zip(audio[i]) {
            let c = cue.clip;
            verify_clip(saved,*id,assets[c.source].0,c.start,c.source_in,c.duration)?;
            anyhow::ensure!(saved["gainDb"].as_f64()==Some(f64::from(cue.gain)) && saved["link"].is_null(),
                "sound gain or link mismatch");
        }
    }
    if !title_ids.is_empty() {
        anyhow::ensure!(video[1].len()==title_ids.len(),"unexpected title track");
        let queries = title_ids.iter().map(|id|("graphics.list",json!({"clip":id}))).collect::<Vec<_>>();
        let graphics = execute(cli,&destination,&script,&queries,false).await?;
        for (i,t) in input.titles.iter().enumerate() {
            let c = &video[1][i];
            let layers = graphics[i]["layers"].as_array().filter(|l|l.len()==1).context("invalid graphic")?;
            let layer = &layers[0];
            let quad = layer["quad"].as_array().filter(|q|q.len()==4).context("missing text bounds")?;
            anyhow::ensure!(c["clip"]==title_ids[i] && c["enabled"]==true && c["start"]==t.start && c["duration"]==t.duration
                && layer["enabled"]==true && layer["text"]==t.text && quad.iter().all(|p|
                    p[0].as_f64().is_some_and(|x|(0.0..=f64::from(input.spec.width)).contains(&x))
                    && p[1].as_f64().is_some_and(|y|(0.0..=f64::from(input.spec.height)).contains(&y))),
                "title or bounds mismatch");
        }
    }
    let source_audio_clip_ids = audio_ids.into_iter().flatten().collect::<Vec<_>>();
    let [voice_ids,music_ids] = sound_ids;
    let clip_ids = video_ids.iter().chain(&source_audio_clip_ids).chain(&voice_ids).chain(&music_ids).chain(&title_ids);
    anyhow::ensure!(clip_ids.collect::<BTreeSet<_>>().len() == video[0].len()+title_ids.len()+audio[0].len()+audio[1].len(),
        "non-unique clip IDs");
    let preview = scratch.join("preview.png");
    let export = scratch.join("final.mp4");
    render_encoded(config, &native, &preview, &export, input.spec, duration,input.encoding).await?;
    Ok(StagedCut { native, preview, export, verified: VerifiedCut {
        sequence_id, duration_ticks: duration, duration_frames: input.spec.frames, video_clip_ids: video_ids,
        source_audio_clip_ids, voice_ids, music_ids, title_ids,
    } })
}

pub(super) async fn execute(cli: &Path, project: &str, script: &Path, steps: &[(&str, Value)], save: bool) -> anyhow::Result<Vec<Value>> {
    let mut bytes = Vec::new();
    for (id, params) in steps {
        serde_json::to_writer(&mut bytes, &json!({"id":id,"params":params}))?;
        bytes.push(b'\n');
    }
    fs::write(script, bytes).await?;
    let mut args = vec!["--project".into(), project.into()];
    if save { args.push("--save".into()); }
    args.extend(["run".into(), path_arg(script)?]);
    let receipts = run_json_lines(cli, &args).await?;
    anyhow::ensure!(receipts.len() == steps.len(), "FilmCraft returned incomplete assembly receipts");
    receipts.into_iter().zip(steps).enumerate().map(|(index, (receipt, (id, _)))| {
        anyhow::ensure!(receipt["ok"] == true && receipt["id"] == *id && receipt["line"] == index + 1,
            "FilmCraft did not execute assembly step {}", index + 1);
        receipt.get("result").cloned().context("FilmCraft returned no assembly result")
    }).collect()
}

fn track_items(tracks: &Value, count: usize) -> anyhow::Result<Vec<&[Value]>> {
    let tracks = tracks.as_array().filter(|tracks| tracks.len() == count).context("unexpected track count")?;
    tracks.iter().map(|track| {
        anyhow::ensure!(track["enabled"] == true && track["muted"] == false && track["locked"] == false,
            "saved track is not enabled and editable");
        track["items"].as_array().map(Vec::as_slice).context("FilmCraft did not return track items")
    }).collect()
}

fn verify_clip(clip: &Value, id: u64, item: u64, start: i64, source_in: i64, duration: i64) -> anyhow::Result<()> {
    anyhow::ensure!(clip["clip"] == id && clip["item"] == item && clip["start"] == start && clip["end"] == start + duration
        && clip["sourceIn"] == source_in && clip["sourceOut"] == source_in + duration && clip["enabled"] == true
        && clip["reverse"] == false && clip["speed"].as_f64() == Some(1.0), "saved clip does not match the requested source range");
    Ok(())
}

fn native_id(value: &Value) -> anyhow::Result<u64> {
    value.as_u64().filter(|&id| id > 0).context("invalid FilmCraft ID")
}

fn path_arg(path: &Path) -> anyhow::Result<String> {
    Ok(path.to_str().context("FilmCraft requires a Unicode path")?.into())
}
