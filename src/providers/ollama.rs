use serde_json::{json, Value};

use super::{config::ProviderConfig, http::{apply_extra, ResolvedAuth}, types::{ContentBlock, GenerationUsage, ModelRequest, Role}, ProviderError, ToolCall};

pub fn build(
    config: &ProviderConfig,
    request: &ModelRequest,
    model: &str,
    auth: &ResolvedAuth,
) -> Result<super::http::HttpSpec, ProviderError> {
    let messages = request.messages.iter().map(|message| -> Result<Value, ProviderError> {
        let role = match message.role { Role::System => "system", Role::User => "user", Role::Assistant => "assistant" };
        let text = message.content.iter().filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()), _ => None,
        }).collect::<Vec<_>>().join("\n");
        let images = message.content.iter().map(|block| -> Result<Option<String>, ProviderError> {
            match block {
                ContentBlock::ImageBase64(media) => Ok(Some(media.data.clone())),
                ContentBlock::ImageUrl { url } => {
                    let data = url.strip_prefix("data:").and_then(|data| data.split_once(",").map(|(_,data)| data.to_owned()))
                        .ok_or_else(|| ProviderError::Capability("Ollama image input requires a data URL or image_base64; remote URLs are not fetched implicitly".into()))?;
                    Ok(Some(data))
                }
                _ => Ok(None),
            }
        }).collect::<Result<Vec<_>,_>>()?.into_iter().flatten().collect::<Vec<_>>();
        let mut value = json!({"role":role,"content":text});
        if !images.is_empty() { value["images"] = images.into(); }
        Ok(value)
    }).collect::<Result<Vec<_>,_>>()?;
    let mut body = json!({"model":model,"messages":messages,"stream":false});
    let object = body.as_object_mut().unwrap();
    if !request.instructions.as_deref().unwrap_or_default().is_empty() {
        object["messages"].as_array_mut().unwrap().insert(0, json!({"role":"system","content":request.instructions}));
    }
    if !request.tools.is_empty() {
        object.insert("tools".into(), request.tools.iter().map(|tool| json!({
            "type":"function","function":{"name":tool.name,"description":tool.description,"parameters":tool.parameters}
        })).collect());
    }
    if let Some(schema) = &request.response_schema { object.insert("format".into(), schema.clone()); }
    if let Some(reasoning) = &request.reasoning {
        object.insert("think".into(), (reasoning.effort.is_some() || reasoning.budget_tokens.is_some()).into());
    }
    let mut options = serde_json::Map::new();
    if let Some(max_tokens) = request.max_output_tokens { options.insert("num_predict".into(), max_tokens.into()); }
    if let Some(temperature) = request.temperature { options.insert("temperature".into(), temperature.into()); }
    if !options.is_empty() { object.insert("options".into(), options.into()); }
    apply_extra(object, &request.extra)?;
    let headers = match auth.optional_api_key() {
        Some(key) => vec![("authorization".into(), format!("Bearer {key}"))],
        None => vec![],
    };
    Ok(super::http::HttpSpec {
        url: format!("{}/api/chat", config.base_url()), headers, body,
        parser: super::http::ResponseParser::Ollama,
    })
}

pub fn parse(value: &Value) -> Result<(String, Vec<ToolCall>, GenerationUsage, Option<String>), ProviderError> {
    let message = &value["message"];
    let calls = message["tool_calls"].as_array().into_iter().flatten().map(|call| {
        Ok(ToolCall {
            id: call["function"]["name"].as_str().unwrap_or_default().into(),
            name: call["function"]["name"].as_str().unwrap_or_default().into(),
            arguments: if call["function"]["arguments"].is_string() {
                serde_json::from_str(call["function"]["arguments"].as_str().unwrap_or("null"))
                    .map_err(|error| ProviderError::Decode(format!("Ollama tool arguments are invalid: {error}")))?
            } else {
                call["function"]["arguments"].clone()
            },
        })
    }).collect::<Result<Vec<_>, ProviderError>>()?;
    let usage = GenerationUsage {
        input_tokens: value["prompt_eval_count"].as_u64(),
        output_tokens: value["eval_count"].as_u64(),
        cached_input_tokens: None,
        reasoning_tokens: None,
    };
    Ok((message["content"].as_str().unwrap_or_default().into(), calls, usage, value["done_reason"].as_str().map(str::to_owned)))
}
