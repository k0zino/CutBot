use serde_json::{json, Value};

use super::{config::{Protocol, ProviderConfig}, http::{apply_extra, ResolvedAuth}, types::{ContentBlock, GenerationUsage, ModelRequest, Role}, ProviderError, ToolCall};

pub fn build(
    config: &ProviderConfig,
    request: &ModelRequest,
    model: &str,
    auth: &ResolvedAuth,
) -> Result<super::http::HttpSpec, ProviderError> {
    let vertex = config.protocol == Protocol::VertexGemini;
    let url = if vertex {
        let base = config.base_url.as_deref().filter(|url| !url.is_empty()).map(|url| url.trim_end_matches('/')).map(str::to_owned).unwrap_or_else(|| {
            format!("https://{}-aiplatform.googleapis.com", config.location.as_deref().unwrap_or_default())
        });
        format!(
            "{}/v1/projects/{}/locations/{}/publishers/google/models/{}:generateContent",
            base,
            config.project.as_deref().unwrap_or_default(),
            config.location.as_deref().unwrap_or_default(),
            model,
        )
    } else {
        format!("{}/models/{}:generateContent", config.base_url(), model)
    };
    let headers = if vertex {
        vec![("authorization".into(), format!("Bearer {}", auth.access_token()?))]
    } else {
        vec![("x-goog-api-key".into(), auth.api_key()?.into())]
    };
    let mut generation = serde_json::Map::new();
    if let Some(max_tokens) = request.max_output_tokens { generation.insert("maxOutputTokens".into(), max_tokens.into()); }
    if let Some(temperature) = request.temperature { generation.insert("temperature".into(), temperature.into()); }
    if let Some(schema) = &request.response_schema {
        generation.insert("responseMimeType".into(), "application/json".into());
        generation.insert("responseSchema".into(), schema.clone());
    }
    if let Some(reasoning) = &request.reasoning {
        if let Some(budget) = reasoning.budget_tokens {
            generation.insert("thinkingConfig".into(), json!({"thinkingBudget":budget}));
        }
    }
    let contents = request.messages.iter().filter(|message| message.role != Role::System).map(|message| -> Result<Value, ProviderError> {
        let role = if message.role == Role::Assistant { "model" } else { "user" };
        let parts = message.content.iter().map(|block| -> Result<Value, ProviderError> {
            Ok(match block {
                ContentBlock::Text { text } => json!({"text":text}),
                ContentBlock::ImageUrl { url } => json!({"fileData":{"mimeType":image_mime_from_url(url)?,"fileUri":url}}),
                ContentBlock::ImageBase64(media) => json!({"inlineData":{"mimeType":media.media_type,"data":media.data}}),
            })
        }).collect::<Result<Vec<_>,_>>()?;
        Ok(json!({"role":role,"parts":parts}))
    }).collect::<Result<Vec<_>,_>>()?;
    let mut body = json!({"contents":contents});
    let object = body.as_object_mut().unwrap();
    if !generation.is_empty() { object.insert("generationConfig".into(), generation.into()); }
    let system = request.instructions.iter().map(|text| text.clone())
        .chain(request.messages.iter().filter(|message| message.role == Role::System).map(|message| {
            message.content.iter().filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()), _ => None,
            }).collect::<Vec<_>>().join("\n")
        }))
        .collect::<Vec<_>>().join("\n\n");
    if !system.is_empty() {
        object.insert("systemInstruction".into(), json!({"parts":[{"text":system}]}));
    }
    if !request.tools.is_empty() {
        object.insert("tools".into(), json!([{"functionDeclarations":request.tools.iter().map(|tool| json!({
            "name":tool.name,"description":tool.description,"parameters":tool.parameters
        })).collect::<Vec<_>>()}]));
    }
    apply_extra(object, &request.extra)?;
    Ok(super::http::HttpSpec { url, headers, body, parser: super::http::ResponseParser::Gemini })
}

fn image_mime_from_url(url: &str) -> Result<&'static str, ProviderError> {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    if path.ends_with(".png") { return Ok("image/png"); }
    if path.ends_with(".jpg") || path.ends_with(".jpeg") { return Ok("image/jpeg"); }
    if path.ends_with(".webp") { return Ok("image/webp"); }
    Err(ProviderError::InvalidRequest("Gemini remote image URL must end in .png, .jpg, .jpeg or .webp; otherwise use image_base64 with an explicit media_type".into()))
}

pub fn parse(value: &Value) -> Result<(String, Vec<ToolCall>, GenerationUsage, Option<String>), ProviderError> {
    let candidate = value["candidates"].as_array().and_then(|candidates| candidates.first())
        .ok_or_else(|| ProviderError::Decode("Gemini response has no candidates".into()))?;
    let mut text = String::new();
    let mut calls = Vec::new();
    for part in candidate["content"]["parts"].as_array().into_iter().flatten() {
        if let Some(part_text) = part["text"].as_str() { text.push_str(part_text); }
        if part["functionCall"].is_object() {
            calls.push(ToolCall {
                id: part["functionCall"]["name"].as_str().unwrap_or_default().into(),
                name: part["functionCall"]["name"].as_str().unwrap_or_default().into(),
                arguments: part["functionCall"]["args"].clone(),
            });
        }
    }
    let usage = GenerationUsage {
        input_tokens: value["usageMetadata"]["promptTokenCount"].as_u64(),
        output_tokens: value["usageMetadata"]["candidatesTokenCount"].as_u64(),
        cached_input_tokens: value["usageMetadata"]["cachedContentTokenCount"].as_u64(),
        reasoning_tokens: value["usageMetadata"]["thoughtsTokenCount"].as_u64(),
    };
    Ok((text, calls, usage, candidate["finishReason"].as_str().map(str::to_owned)))
}
