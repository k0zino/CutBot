use serde_json::{json, Value};

use super::{config::ProviderConfig, http::{apply_extra, ResolvedAuth}, types::{ContentBlock, GenerationUsage, Message, ModelRequest, Role}, ProviderError, ToolCall};

pub fn build(
    config: &ProviderConfig,
    request: &ModelRequest,
    model: &str,
    auth: &ResolvedAuth,
) -> Result<super::http::HttpSpec, ProviderError> {
    if request.response_schema.is_some() {
        return Err(ProviderError::Capability("Anthropic adapter uses tool calls or an outer JSON-only planner for structured output; native response_schema is not assumed".into()));
    }
    let mut body = json!({
        "model": model,
        "max_tokens": request.max_output_tokens.unwrap_or(4096),
        "messages": request.messages.iter().filter(|message| message.role != Role::System).map(message_json).collect::<Result<Vec<_>,_>>()?,
    });
    let object = body.as_object_mut().unwrap();
    let system = request.instructions.iter().map(|text| text.clone())
        .chain(request.messages.iter().filter(|message| message.role == Role::System).map(message_text))
        .collect::<Vec<_>>().join("\n\n");
    if !system.is_empty() {
        if request.cache_key.is_some() {
            object.insert("system".into(), json!([{
                "type":"text", "text":system, "cache_control":{"type":"ephemeral"}
            }]));
        } else {
            object.insert("system".into(), system.into());
        }
    }
    if let Some(temperature) = request.temperature {
        object.insert("temperature".into(), temperature.into());
    }
    if !request.tools.is_empty() {
        object.insert("tools".into(), request.tools.iter().map(|tool| json!({
            "name":tool.name,"description":tool.description,"input_schema":tool.parameters
        })).collect());
    }
    if let Some(reasoning) = &request.reasoning {
        if let Some(budget) = reasoning.budget_tokens {
            object.insert("thinking".into(), json!({"type":"enabled","budget_tokens":budget}));
        } else {
            return Err(ProviderError::InvalidRequest("Anthropic reasoning requires budget_tokens".into()));
        }
    }
    apply_extra(object, &request.extra)?;
    Ok(super::http::HttpSpec {
        url: format!("{}/v1/messages", config.base_url()),
        headers: vec![
            ("x-api-key".into(), auth.api_key()?.into()),
            ("anthropic-version".into(), "2023-06-01".into()),
        ],
        body,
        parser: super::http::ResponseParser::Anthropic,
    })
}

fn message_json(message: &Message) -> Result<Value, ProviderError> {
    let role = if message.role == Role::Assistant { "assistant" } else { "user" };
    let content = message.content.iter().map(|block| match block {
        ContentBlock::Text { text } => json!({"type":"text","text":text}),
        ContentBlock::ImageUrl { url } => json!({"type":"image","source":{"type":"url","url":url}}),
        ContentBlock::ImageBase64(media) => json!({"type":"image","source":{"type":"base64","media_type":media.media_type,"data":media.data}}),
    }).collect::<Vec<_>>();
    Ok(json!({"role":role,"content":content}))
}

fn message_text(message: &Message) -> String {
    message.content.iter().filter_map(|block| match block {
        ContentBlock::Text { text } => Some(text.as_str()), _ => None,
    }).collect::<Vec<_>>().join("\n")
}

pub fn parse(value: &Value) -> Result<(String, Vec<ToolCall>, GenerationUsage, Option<String>), ProviderError> {
    let mut text = String::new();
    let mut calls = Vec::new();
    for block in value["content"].as_array().into_iter().flatten() {
        match block["type"].as_str() {
            Some("text") => {
                if let Some(part) = block["text"].as_str() { text.push_str(part); }
            }
            Some("tool_use") => calls.push(ToolCall {
                id: block["id"].as_str().unwrap_or_default().into(),
                name: block["name"].as_str().unwrap_or_default().into(),
                arguments: block["input"].clone(),
            }),
            _ => {}
        }
    }
    let usage = GenerationUsage {
        input_tokens: value["usage"]["input_tokens"].as_u64(),
        output_tokens: value["usage"]["output_tokens"].as_u64(),
        cached_input_tokens: value["usage"]["cache_read_input_tokens"].as_u64(),
        reasoning_tokens: None,
    };
    Ok((text, calls, usage, value["stop_reason"].as_str().map(str::to_owned)))
}
