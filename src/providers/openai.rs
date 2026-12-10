use serde_json::{json, Map, Value};

use super::{config::{Protocol, ProviderConfig}, http::{apply_extra, ResolvedAuth}, types::{ContentBlock, Message, ModelRequest, Role}, ProviderError};

pub fn build(
    config: &ProviderConfig,
    request: &ModelRequest,
    model: &str,
    auth: &ResolvedAuth,
) -> Result<super::http::HttpSpec, ProviderError> {
    let responses = config.protocol == Protocol::OpenAiResponses;
    let azure = config.protocol == Protocol::AzureOpenAi;
    let url = if azure {
        format!("{}/openai/deployments/{}/chat/completions?api-version={}", config.base_url(), config.deployment.as_deref().unwrap_or_default(), config.api_version.as_deref().unwrap_or_default())
    } else {
        format!("{}/{}", config.base_url(), if responses { "responses" } else { "chat/completions" })
    };
    let key = if config.protocol == Protocol::OpenAiCompatible {
        auth.optional_api_key()
    } else {
        Some(auth.api_key()?)
    };
    let mut headers = match (azure, key) {
        (true, Some(key)) => vec![("api-key".into(), key.into())],
        (false, Some(key)) => vec![("authorization".into(), format!("Bearer {key}"))],
        (false, None) => vec![],
        (true, None) => return Err(ProviderError::Authentication("Azure API key is not configured".into())),
    };
    if config.id.starts_with("magpie-") {
        // The local Magpie gateway takes any caller key; the name is how its
        // Usage page attributes CutBot's calls. It is not a credential.
        if key.is_none() {
            headers.push(("authorization".into(), format!("Bearer {}", super::magpie::CLIENT_NAME)));
        }
        if let Some(session) = request.cache_key.as_deref()
            .filter(|session| !session.is_empty() && session.len() <= 128 && !session.chars().any(char::is_control))
        {
            headers.push(("x-magpie-session".into(), session.into()));
        }
    }
    if config.base_url() == "https://opencode.ai/inference/go/openai/v1" {
        if config.id == "opencode-go-chat" && Some(model) != config.default_model.as_deref() {
            return Err(ProviderError::Capability("请为其他模型单独配置其支持的能力".into()));
        }
        headers.push(("user-agent".into(), concat!("CutBot/", env!("CARGO_PKG_VERSION")).into()));
        let session = request.cache_key.as_deref().and_then(|s| uuid::Uuid::parse_str(s).ok())
            .unwrap_or_else(uuid::Uuid::new_v4);
        headers.push(("x-opencode-session".into(), session.to_string()));
    }
    let mut body = if responses {
        json!({
            "model": model,
            "input": request.messages.iter().map(|message| responses_message(message)).collect::<Result<Vec<_>,_>>()?,
        })
    } else {
        json!({
            "model": model,
            "messages": chat_messages(request)?,
        })
    };
    let object = body.as_object_mut().unwrap();
    if let Some(instructions) = &request.instructions {
        if responses {
            object.insert("instructions".into(), Value::String(instructions.clone()));
        } else {
            object["messages"].as_array_mut().unwrap().insert(0, json!({"role":"system","content":instructions}));
        }
    }
    if let Some(max_tokens) = request.max_output_tokens {
        object.insert(if responses { "max_output_tokens" } else { "max_tokens" }.into(), max_tokens.into());
    }
    if let Some(temperature) = request.temperature {
        object.insert("temperature".into(), temperature.into());
    }
    if !request.tools.is_empty() {
        object.insert("tools".into(), if responses {
            Value::Array(request.tools.iter().map(|tool| json!({
                "type":"function", "name":tool.name, "description":tool.description, "parameters":tool.parameters
            })).collect())
        } else {
            Value::Array(request.tools.iter().map(|tool| json!({
                "type":"function", "function":{"name":tool.name,"description":tool.description,"parameters":tool.parameters}
            })).collect())
        });
    }
    if let Some(schema) = &request.response_schema {
        object.insert(if responses { "text" } else { "response_format" }.into(), if responses {
            json!({"format":{"type":"json_schema","name":"cutbot_response","strict":true,"schema":schema}})
        } else {
            json!({"type":"json_schema","json_schema":{"name":"cutbot_response","strict":true,"schema":schema}})
        });
    }
    if let Some(reasoning) = &request.reasoning {
        if responses {
            let mut value = Map::new();
            if let Some(effort) = &reasoning.effort { value.insert("effort".into(), effort.clone().into()); }
            object.insert("reasoning".into(), value.into());
        } else if let Some(effort) = &reasoning.effort {
            object.insert("reasoning_effort".into(), effort.clone().into());
        }
    }
    if responses {
        if let Some(cache_key) = &request.cache_key {
            object.insert("prompt_cache_key".into(), cache_key.clone().into());
        }
    }
    apply_extra(object, &request.extra)?;
    Ok(super::http::HttpSpec {
        url, headers, body,
        parser: if responses { super::http::ResponseParser::OpenAiResponses } else { super::http::ResponseParser::OpenAiChat },
    })
}

fn responses_message(message: &Message) -> Result<Value, ProviderError> {
    let role = match message.role { Role::System => "system", Role::User => "user", Role::Assistant => "assistant" };
    let content = message.content.iter().map(|block| match block {
        ContentBlock::Text { text } => Ok(json!({"type":if message.role == Role::Assistant { "output_text" } else { "input_text" },"text":text})),
        ContentBlock::ImageUrl { url } => Ok(json!({"type":"input_image","image_url":url})),
        ContentBlock::ImageBase64(media) => Ok(json!({"type":"input_image","image_url":format!("data:{};base64,{}",media.media_type,media.data)})),
    }).collect::<Result<Vec<_>, ProviderError>>()?;
    Ok(json!({"role":role,"content":content}))
}

fn chat_messages(request: &ModelRequest) -> Result<Vec<Value>, ProviderError> {
    request.messages.iter().map(|message| {
        let role = match message.role { Role::System => "system", Role::User => "user", Role::Assistant => "assistant" };
        let content = message.content.iter().map(|block| match block {
            ContentBlock::Text { text } => json!({"type":"text","text":text}),
            ContentBlock::ImageUrl { url } => json!({"type":"image_url","image_url":{"url":url}}),
            ContentBlock::ImageBase64(media) => json!({"type":"image_url","image_url":{"url":format!("data:{};base64,{}",media.media_type,media.data)}}),
        }).collect::<Vec<_>>();
        Ok(json!({"role":role,"content":content}))
    }).collect()
}

pub fn parse_responses(value: &Value) -> Result<(String, Vec<super::ToolCall>, super::GenerationUsage, Option<String>), ProviderError> {
    let mut text = String::new();
    let mut calls = Vec::new();
    for item in value["output"].as_array().into_iter().flatten() {
        match item["type"].as_str() {
            Some("message") => {
                for content in item["content"].as_array().into_iter().flatten() {
                    if matches!(content["type"].as_str(), Some("output_text" | "text")) {
                        if let Some(part) = content["text"].as_str() { text.push_str(part); }
                    }
                }
            }
            Some("function_call") => calls.push(super::ToolCall {
                id: item["call_id"].as_str().or_else(|| item["id"].as_str()).unwrap_or_default().into(),
                name: item["name"].as_str().unwrap_or_default().into(),
                arguments: parse_arguments(item["arguments"].as_str().unwrap_or("null"))?,
            }),
            _ => {}
        }
    }
    if text.is_empty() {
        if let Some(part) = value["output_text"].as_str() { text = part.into(); }
    }
    let usage = super::GenerationUsage {
        input_tokens: value["usage"]["input_tokens"].as_u64(),
        output_tokens: value["usage"]["output_tokens"].as_u64(),
        cached_input_tokens: value["usage"]["input_tokens_details"]["cached_tokens"].as_u64(),
        reasoning_tokens: value["usage"]["output_tokens_details"]["reasoning_tokens"].as_u64(),
    };
    Ok((text, calls, usage, value["status"].as_str().map(str::to_owned)))
}

pub fn parse_chat(value: &Value) -> Result<(String, Vec<super::ToolCall>, super::GenerationUsage, Option<String>), ProviderError> {
    let choice = value["choices"].as_array().and_then(|choices| choices.first())
        .ok_or_else(|| ProviderError::Decode("chat response has no choices".into()))?;
    let message = &choice["message"];
    let text = if let Some(text) = message["content"].as_str() {
        text.to_owned()
    } else {
        message["content"].as_array().into_iter().flatten()
            .filter_map(|part| part["text"].as_str()).collect()
    };
    let calls = message["tool_calls"].as_array().into_iter().flatten().map(|call| {
        Ok(super::ToolCall {
            id: call["id"].as_str().unwrap_or_default().into(),
            name: call["function"]["name"].as_str().unwrap_or_default().into(),
            arguments: parse_arguments(call["function"]["arguments"].as_str().unwrap_or("null"))?,
        })
    }).collect::<Result<Vec<_>, ProviderError>>()?;
    let usage = super::GenerationUsage {
        input_tokens: value["usage"]["prompt_tokens"].as_u64(),
        output_tokens: value["usage"]["completion_tokens"].as_u64(),
        cached_input_tokens: value["usage"]["prompt_tokens_details"]["cached_tokens"].as_u64(),
        reasoning_tokens: value["usage"]["completion_tokens_details"]["reasoning_tokens"].as_u64(),
    };
    Ok((text, calls, usage, choice["finish_reason"].as_str().map(str::to_owned)))
}

fn parse_arguments(source: &str) -> Result<Value, ProviderError> {
    serde_json::from_str(source).map_err(|error| ProviderError::Decode(format!("tool call arguments are not JSON: {error}")))
}
