//! A small, deterministic motion strategy for one FilmCraft V3 slot. No model or render during lookup.
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{adapters::cutecube::{CuteCubeClient, RenderedAnimation}, config::Config, domain::StylePreset, time::{RationalRate, TICKS_PER_SECOND}};

pub const HIGHLIGHT_START: i64 = 3 * TICKS_PER_SECOND;
pub const HIGHLIGHT_END: i64 = 6 * TICKS_PER_SECOND;

#[derive(Debug, thiserror::Error)]
#[error("已确认的 CuteCube 模板发生变化。请重新查看动效方案；没有提交渲染。")]
pub struct PlanChanged;

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Scene { Resources, Recipe, Custom }

impl Scene {
    fn catalog(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Resources => Some(("物品 依次浮现", "物品依次浮现")),
            Self::Recipe => Some(("九宫格 合成", "九宫格合成")),
            Self::Custom => None,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    pub id: u32,
    pub name: String,
    pub duration_ticks: i64,
    pub default_assets: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub scene: Scene,
    pub choice: Choice,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "engine", rename_all = "snake_case", deny_unknown_fields)]
pub enum Choice {
    CuteCube { candidate: Candidate },
    EffectCraft { text: String },
}

#[derive(Serialize)]
pub struct Plan {
    pub scene: Scene,
    pub start_ticks: i64,
    pub end_ticks: i64,
    pub candidate: Option<Candidate>,
    pub reason: String,
}

pub fn check_slot(preset: &StylePreset) -> anyhow::Result<()> {
    let rate = preset.canvas.frame_rate;
    anyhow::ensure!(preset.duration_ticks()? >= HIGHLIGHT_END
        && [HIGHLIGHT_START, HIGHLIGHT_END].into_iter().all(|ticks| rate.frames_for_ticks(ticks).is_ok()),
        "此预设没有对齐到整帧的 3–6 秒亮点槽位");
    Ok(())
}

fn cube_fps(preset: &StylePreset) -> Option<u32> {
    let fps = u32::try_from(preset.canvas.frame_rate.frames_for_ticks(TICKS_PER_SECOND).ok()?).ok()?;
    ([24, 25, 30, 50, 60].contains(&fps)
        && [540, 720, 1080, 1440, 2160].contains(&preset.canvas.height)
        && u64::from(preset.canvas.width) * 9 == u64::from(preset.canvas.height) * 16).then_some(fps)
}

async fn find(client: &CuteCubeClient, scene: Scene, fps: u32) -> anyhow::Result<Result<Candidate, &'static str>> {
    let Some((query, name)) = scene.catalog() else { return Ok(Err("自定义说明没有既定的模板用途，使用 EffectCraft 更合适。")); };
    let result = client.list_animations(query).await?;
    let items = result["items"].as_array().ok_or_else(|| anyhow::anyhow!("invalid CuteCube catalog page"))?;
    // A substring match from the catalog is not enough. Start with two known use cases,
    // check exact names, free status, editable resource defaults and actual output length.
    let mut reason = "目录里没有与此用途吻合的模板。";
    for summary in items.iter().filter(|item| item["name"] == name).take(3) {
        if summary["free"] != true {
            reason = "有同用途模板，但未确认免费；不使用付费模板。";
            continue;
        }
        let Some(id) = summary["id"].as_u64().and_then(|id| u32::try_from(id).ok()).filter(|id| *id > 0) else { continue; };
        let detail = client.animation(id).await?;
        match qualifies(&detail, id, scene, name, fps) {
            Ok(candidate) => return Ok(Ok(candidate)),
            Err(message) => reason = message,
        }
    }
    Ok(Err(reason))
}

fn qualifies(detail: &Value, id: u32, scene: Scene, name: &str, fps: u32) -> Result<Candidate, &'static str> {
    if detail["id"] != id || detail["name"] != name || detail["free"] != true {
        return Err("模板用途或授权与搜索结果不一致。");
    }
    let invalid = "模板未提供可核验的帧数或帧率。";
    let frames = detail["frames"].as_i64().filter(|n| (1..=100_000).contains(n)).ok_or(invalid)?;
    let source_fps = detail["fps"].as_u64().filter(|n| (1..=240).contains(n)).ok_or(invalid)?;
    let output_rate = RationalRate::per_second(fps);
    let fps = i64::from(fps);
    // CuteCube's documented renderer rounds output frames to nearest. Never truncate an
    // over-long template or append freeze frames just to get it into the slot.
    let output_frames = RationalRate::per_second(source_fps as u32)
        .rescale_frames_nearest(frames, output_rate).map_err(|_| invalid)?;
    if !(fps..=3 * fps).contains(&output_frames) { return Err("这条模板不在 1–3 秒的可用时长内；不裁掉它的动作。"); }
    if scene == Scene::Recipe {
        return Err("配方需要按实际素材重建；此版本不把目录的默认配方当成你的配方。");
    }
    let defaults = &detail["valuesSchema"]["properties"];
    let default_assets = ["item0", "item1", "item2"].iter().map(|key| {
        defaults[key]["default"].as_str().filter(|value| !value.is_empty() && value.len() <= 100).map(str::to_owned)
            .ok_or("没有读到三件资源的默认素材，不能判断是否适合。")
    }).collect::<Result<Vec<_>, _>>()?;
    let duration_ticks = output_rate.ticks_for_frames(output_frames).map_err(|_| invalid)?;
    Ok(Candidate { id, name: name.to_owned(), duration_ticks, default_assets })
}

pub async fn plan(config: &Config, preset: &StylePreset, scene: Scene) -> anyhow::Result<Plan> {
    check_slot(preset)?;
    let result = match (scene.catalog(), cube_fps(preset), config.cutecube.clone()) {
        (None, _, _) => Err("自定义说明没有既定模板用途，直接用 EffectCraft 制作可编辑提示。"),
        (_, None, _) => Err("此预设的画幅或帧率不适合 CuteCube。"),
        (_, _, None) => Err("未配置 CuteCube，仍可用 EffectCraft 创建亮点动效。"),
        (_, Some(fps), Some(config)) => find(&CuteCubeClient::new(config), scene, fps).await
            .unwrap_or(Err("暂时无法读取 CuteCube 目录，未提交渲染。")),
    };
    let (candidate, reason) = match result {
        Ok(candidate) => (Some(candidate), "找到用途和时长都符合的免费模板；请先核对三件默认素材。"),
        Err(reason) => (None, reason),
    };
    Ok(Plan { scene, start_ticks: HIGHLIGHT_START, end_ticks: HIGHLIGHT_END, candidate, reason: reason.into() })
}

pub async fn render_confirmed(config: &Config, preset: &StylePreset, scene: Scene, candidate: &Candidate) -> anyhow::Result<RenderedAnimation> {
    check_slot(preset)?;
    let fps = cube_fps(preset).ok_or_else(|| anyhow::anyhow!("当前预设与 CuteCube 输出不兼容"))?;
    let client = CuteCubeClient::new(config.cutecube.clone().ok_or_else(|| anyhow::anyhow!("未配置 CuteCube"))?);
    let current = find(&client, scene, fps).await?;
    if current.as_ref().ok() != Some(candidate) { return Err(PlanChanged.into()); }
    let rendered = client.render(&config.data_dir, candidate.id, preset.canvas.height, fps).await?;
    anyhow::ensure!(rendered.duration_ticks()? == Some(candidate.duration_ticks), "CuteCube 返回的渲染时长与确认方案不符");
    Ok(rendered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejects_paid_or_unfitting_templates_and_checks_defaults() {
        let mut detail = json!({"id":34,"name":"物品依次浮现","free":true,"frames":147,"fps":60,
            "valuesSchema":{"properties":{"item0":{"default":"gold_ingot"},"item1":{"default":"diamond"},"item2":{"default":"iron_ingot"}}}});
        let matches = |detail: &Value| qualifies(detail, 34, Scene::Resources, "物品依次浮现", 30);
        assert_eq!(matches(&detail).unwrap().duration_ticks, 626_572_800_000);
        detail["frames"] = json!(181);
        assert!(matches(&detail).is_err());
        detail["frames"] = json!(147);
        detail["free"] = json!(false);
        assert!(matches(&detail).is_err());
        detail["free"] = json!(true);
        detail["valuesSchema"]["properties"]["item2"] = Value::Null;
        assert!(matches(&detail).is_err());
    }
}
