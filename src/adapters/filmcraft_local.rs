//! Apply scoped commands to a disposable native copy and verify the entire saved
//! project against the expected changes, including independent narration tracks.
use std::path::Path;

use anyhow::{Context, ensure};
use serde_json::{Value, json};
use tokio::fs;

use crate::config::Config;
use crate::{domain::StateError, store::verified_hash};
use super::{
    filmcraft::{self, Encoding, render_encoded, sequence_spec},
    filmcraft_assembly::{VerifiedCut, execute},
    filmcraft_narration::{render_mix, saved_sequence},
    media::{ExportSpec, verify_export},
    process::run,
};

pub struct Shot {
    pub id: u64,
    pub old_start: i64,
    pub new_start: i64,
    pub head: i64,
    pub tail: i64,
}

pub struct Edit<'a> {
    pub original_hash: &'a str,
    pub cut: &'a VerifiedCut,
    pub spec: ExportSpec,
    pub encoding: Encoding,
    pub shots: Vec<Shot>,
    pub gains: Vec<(u64, i32)>,
    pub titles: Vec<(u64, &'a str)>,
    pub same_audio: bool,
}

type Step = (&'static str, Value);

fn plan_shots(seq: &mut Value, shots: &[Shot], steps: &mut Vec<Step>) -> anyhow::Result<()> {
    let mut moves = Vec::new();
    for shot in shots {
        let video = seq["video_tracks"][0]["items"].as_array_mut().context("缺少主画面轨")?;
        let clip = video.iter_mut().find(|clip| clip["id"] == shot.id).context("找不到画面片段")?;
        let link = clip["link"].as_u64();
        let update = |clip: &mut Value| -> anyhow::Result<()> {
            ensure!(clip["start"] == shot.old_start, "原生片段位置和当前剪辑不符");
            clip["start"] = json!(shot.new_start);
            clip["source_in"] = json!(clip["source_in"].as_i64().context("缺少素材入点")? + shot.head);
            clip["duration"] = json!(clip["duration"].as_i64().context("缺少片段时长")? - shot.head - shot.tail);
            Ok(())
        };
        update(clip)?;
        for (edge, delta) in [("in", shot.head), ("out", -shot.tail)] {
            if delta != 0 {
                steps.push(("timeline.trim", json!({"clip":shot.id,"linked":true,"mode":"regular","edge":edge,"delta":delta})));
            }
        }
        if let Some(link) = link {
            let audio = seq["audio_tracks"][0]["items"].as_array_mut().context("缺少关联原声轨")?;
            let peer = audio.iter_mut().find(|clip| clip["link"] == link).context("找不到关联原声")?;
            update(peer)?;
            if shot.new_start != shot.old_start + shot.head {
                moves.push(json!({"clip":peer["id"],"track":"A1","time":shot.new_start}));
            }
        }
        if shot.new_start != shot.old_start + shot.head {
            moves.push(json!({"clip":shot.id,"track":"V1","time":shot.new_start}));
        }
    }
    if !moves.is_empty() { steps.push(("timeline.move", json!({"moves":moves,"linked":false,"insert":false}))); }
    Ok(())
}

pub async fn stage(config: &Config, original: &Path, old_movie: &Path, old_preview: &Path, work: &Path, edit: Edit<'_>)
    -> anyhow::Result<VerifiedCut> {
    let cli = config.filmcraft_cli()?;
    let parent = original.parent().context("缺少原生工程目录")?;
    let sibling = || tempfile::Builder::new().prefix(".local-cut-").suffix(".fcproj")
        .tempfile_in(parent).map(|f| f.into_temp_path());
    let base = sibling()?;
    fs::copy(original, &base).await?;
    if verified_hash(&base).await? != edit.original_hash { return Err(StateError::NativeConflict.into()); }
    let staged = sibling()?;
    let mut expected: Value = serde_json::from_slice(&fs::read(&base).await?)?;
    let sequence_id = edit.cut.sequence_id;
    ensure!(expected["view"]["active_sequence"] == sequence_id, "当前活动序列与已验收序列不同");
    saved_sequence(&expected, sequence_id)?;
    let sequence = &mut expected["project"]["items"][sequence_id.to_string()]["kind"]["Sequence"];
    let mut steps = Vec::new();
    plan_shots(sequence, &edit.shots, &mut steps)?;
    for &(id, gain) in &edit.gains {
        let clip = sequence["audio_tracks"][1]["items"].as_array_mut().context("缺少配乐轨")?
            .iter_mut().find(|clip| clip["id"] == id).context("找不到配乐片段")?;
        clip["gain_db"] = json!(f64::from(gain));
        steps.push(("clip.audioGain", json!({"clips":[id],"mode":"set","db":gain})));
    }
    for &(id, text) in &edit.titles {
        let clip = sequence["video_tracks"][1]["items"].as_array_mut().context("缺少文字轨")?
            .iter_mut().find(|clip| clip["id"] == id).context("找不到文字片段")?;
        let effect = clip["effects"].as_array_mut().context("缺少文字图层")?.iter_mut()
            .find(|effect| effect["params"]["text"]["value"]["Text"].is_string()).context("缺少原生文字")?;
        effect["params"]["text"]["value"]["Text"] = json!(text);
        steps.push(("graphics.setText", json!({"clip":id,"layer":0,"text":text})));
    }
    steps.push(("file.saveCopy", json!({"path":&*staged})));
    let script = work.join("commands.jsonl");
    let path_arg = |p: &Path| p.to_str().map(str::to_owned).context("FilmCraft requires a Unicode path");
    let saved_path = path_arg(&staged)?;
    let receipts = execute(cli, &path_arg(&base)?, &script, &steps, false).await?;
    for ((id, params), receipt) in steps.iter().zip(&receipts) {
        match *id {
            "timeline.trim" => ensure!(receipt["delta"] == params["delta"], "FilmCraft 调整了切点"),
            "timeline.move" => ensure!(receipt["overwritten"].as_array().is_some_and(Vec::is_empty), "移动覆盖了片段"),
            "file.saveCopy" => ensure!(receipt["path"] == saved_path && receipt["bytes"] == fs::metadata(&staged).await?.len(),
                "FilmCraft 未保存预览工程"),
            _ => (),
        }
    }
    let saved: Value = serde_json::from_slice(&fs::read(&staged).await?)?;
    ensure!(saved["project"] == expected["project"], "原生工程中出现了范围之外的变更");
    let duration = edit.spec.rate.ticks_for_frames(edit.spec.frames)?;
    let sequence = filmcraft::inspect(config, &staged).await?;
    ensure!(sequence["id"] == sequence_id && sequence_spec(&sequence)? == (edit.spec, duration),
        "缩短镜头后仍有独立配乐、旁白或文字超出画面，请保留这些片段的范围");

    let queries = edit.titles.iter().map(|(id, _)| ("graphics.list", json!({"clip":id}))).collect::<Vec<_>>();
    if !queries.is_empty() {
        let graphics = execute(cli, &saved_path, &script, &queries, false).await?;
        for ((_, text), result) in edit.titles.iter().zip(graphics) {
            let layer = &result["layers"][0];
            ensure!(layer["text"] == *text && layer["enabled"] == true
                && layer["quad"].as_array().is_some_and(|q| q.len() == 4 && q.iter().all(|p|
                    p[0].as_f64().is_some_and(|x| (0.0..=f64::from(edit.spec.width)).contains(&x))
                    && p[1].as_f64().is_some_and(|y| (0.0..=f64::from(edit.spec.height)).contains(&y)))),
                "修改后的文字超出画面");
        }
    }

    let preview = work.join("preview.png");
    let export = work.join("final.mp4");
    if edit.shots.is_empty() && edit.titles.is_empty() {
        fs::copy(old_preview, &preview).await?;
        render_mix(config, &staged, old_movie, &export, work).await?;
    } else if edit.same_audio {
        let rendered = work.join("picture.mp4");
        render_encoded(config, &staged, &preview, &rendered, edit.spec, duration, edit.encoding).await?;
        // Keep the previously verified mix when only the picture changed.
        let (video, audio, output) = (path_arg(&rendered)?, path_arg(old_movie)?, path_arg(&export)?);
        run(&config.ffmpeg, &["-v","error","-xerror","-i",&video,"-i",&audio,"-map","0:v:0","-map","1:a:0",
            "-c","copy","-movflags","+faststart","-y",&output].map(str::to_owned)).await?;
        verify_export(config, &export, edit.spec).await?;
    } else {
        render_encoded(config, &staged, &preview, &export, edit.spec, duration, edit.encoding).await?;
    }
    fs::copy(&staged, work.join("timeline.fcproj")).await?;
    Ok(VerifiedCut { duration_ticks: duration, duration_frames: edit.spec.frames, ..edit.cut.clone() })
}
