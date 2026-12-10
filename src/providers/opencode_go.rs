//! OpenCode Go's System One endpoint for typed visual decisions.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    ContentBlock, GenerationUsage, ModelRequest, ProviderConfig, ProviderError, ToolCall,
    http::{HttpSpec, ResolvedAuth, ResponseParser},
};

pub fn supports_decision_vision(model: &str) -> bool {
    matches!(model, "gemini-decision-1" | "gpt-6-luna-decision")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    instructions: String,
    criteria: BTreeMap<String, String>,
    output: BTreeMap<String, String>,
}

pub fn build(config: &ProviderConfig, request: &ModelRequest, model: &str, auth: &ResolvedAuth) -> Result<HttpSpec, ProviderError> {
    if !supports_decision_vision(model) {
        return Err(ProviderError::Capability("select an OpenCode Go visual Decision model".into()));
    }
    if request.response_schema.is_some() || !request.tools.is_empty() || request.reasoning.is_some() {
        return Err(ProviderError::Capability("OpenCode Go Decision supports typed choices".into()));
    }
    let choice = request.extra.get("decision_choice").filter(|_| request.extra.len() == 1)
        .ok_or_else(|| ProviderError::Capability("OpenCode Go Decision requires a typed choice request".into()))?;
    let choice: Choice = serde_json::from_value(choice.clone())
        .map_err(|_| ProviderError::InvalidRequest("invalid decision choice".into()))?;
    if !(2..=20).contains(&choice.output.len()) || !(2..=20).contains(&choice.criteria.len()) || choice.instructions.trim().is_empty() {
        return Err(ProviderError::InvalidRequest("a decision needs 2–20 choices and instructions".into()));
    }
    let mut state = Vec::new();
    for block in request.messages.iter().flat_map(|message| &message.content) {
        match block {
            ContentBlock::Text { text } => state.push(json!({"type":"text","text":text})),
            ContentBlock::ImageBase64(media) => state.push(json!({
                "type":"image_url","image_url":{"url":format!("data:{};base64,{}",media.media_type,media.data)}
            })),
            ContentBlock::ImageUrl { .. } => return Err(ProviderError::InvalidRequest("provide sampled images as base64".into())),
        }
    }
    Ok(HttpSpec {
        url: format!("{}/systemone", config.base_url()),
        headers: vec![("authorization".into(), format!("Bearer {}", auth.api_key()?)),
                      ("user-agent".into(), format!("CutBot/{}", env!("CARGO_PKG_VERSION")))],
        body: json!({
            "model":model, "state":state,
            "questions":{"edit":{"type":"choice","instructions":choice.instructions,"criteria":choice.criteria},
                "output":{"type":"choice","instructions":"根据用户的用途、样帧主体位置和素材尺寸选择成片分辨率与构图，避免不必要的裁切、留黑和放大。","criteria":choice.output}}
        }),
        parser: ResponseParser::OpenCodeGoDecision,
    })
}

pub fn parse(value: &Value) -> Result<(String, Vec<ToolCall>, GenerationUsage, Option<String>), ProviderError> {
    let answer = &value["answers"]["edit"];
    let choice = answer["choice"].as_str().filter(|choice| answer["type"] == "choice"
        && !choice.is_empty() && choice.len() <= 64 && choice.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'))
        .ok_or_else(|| ProviderError::Decode("OpenCode Go returned no valid choice".into()))?;
    let output = &value["answers"]["output"];
    let size = output["choice"].as_str().filter(|s|output["type"]=="choice"
        && s.strip_prefix("size_").is_some_and(|n|n.parse::<usize>().is_ok()))
        .ok_or_else(|| ProviderError::Decode("OpenCode Go returned no output choice".into()))?;
    let usage = &value["usage"];
    Ok((json!({"choice":choice,"output":size}).to_string(), vec![], GenerationUsage {
        input_tokens: usage["input_tokens"].as_u64(),
        output_tokens: usage["output_tokens"].as_u64(),
        ..Default::default()
    }, None))
}
