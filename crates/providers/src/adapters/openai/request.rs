use base64::Engine as _;

use super::{
    BTreeMap, BTreeSet, ContentBlock, ProviderError, ProviderRequest, Role, Value, WireToolNames,
    json, tool_description, tool_parameters, tool_result_images, tool_result_text,
};

pub(super) fn request_body(request: &ProviderRequest, siwc: bool) -> Result<Value, ProviderError> {
    let names = WireToolNames::new(request.tools())?;
    let input = request_input(request, siwc, &names)?;
    let mut body = json!({
        "model": request.route().model,
        "input": input,
        "stream": true,
    });
    if !siwc && let Some(max_output_tokens) = request.max_output_tokens() {
        body["max_output_tokens"] = json!(max_output_tokens);
    }
    if let Some(cache_key) = request.cache_key() {
        body["prompt_cache_key"] = json!(cache_key);
    }
    if let Some(effort) = request.effort() {
        body["reasoning"] = json!({ "effort": effort.as_str(), "summary": "auto" });
    }
    if siwc {
        let instructions = request
            .messages()
            .iter()
            .filter(|message| message.role() == Role::System)
            .flat_map(hull_core::Message::content)
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        body["instructions"] = json!(if instructions.is_empty() {
            "You are a helpful assistant.".to_owned()
        } else {
            instructions
        });
    }
    if !request.tools().is_empty() {
        body["tools"] = Value::Array(
            request
                .tools()
                .iter()
                .map(|tool| {
                    json!({
                        "type": "function",
                        "name": names.wire(&tool.name),
                        "description": tool_description(tool),
                        "parameters": tool_parameters(tool),
                        "strict": false,
                    })
                })
                .collect(),
        );
    }
    Ok(body)
}

fn request_input(
    request: &ProviderRequest,
    siwc: bool,
    names: &WireToolNames,
) -> Result<Vec<Value>, ProviderError> {
    let mut input = Vec::new();
    let mut call_ids = BTreeMap::new();
    let mut provider_ids = BTreeSet::new();
    for message in request.messages() {
        for block in message.content() {
            match block {
                ContentBlock::Text { text } => {
                    if siwc && message.role() == Role::System {
                        continue;
                    }
                    input.push(json!({
                        "role": match message.role() {
                            Role::System => "system",
                            Role::HookNote => return Err(ProviderError::InvalidRequest),
                            Role::User => "user",
                            Role::Assistant => "assistant",
                            Role::Tool => return Err(ProviderError::InvalidRequest),
                        },
                        "content": text,
                    }));
                }
                ContentBlock::Image { artifact } => {
                    if message.role() != Role::User {
                        return Err(ProviderError::UnsupportedCapability);
                    }
                    let (media_type, bytes) = request.image(artifact)?;
                    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                    input.push(json!({
                        "role": "user",
                        "content": [{"type": "input_image", "image_url": format!("data:{media_type};base64,{data}")}],
                    }));
                }
                ContentBlock::File { artifact, name } => {
                    if siwc || message.role() != Role::User {
                        return Err(ProviderError::UnsupportedFile);
                    }
                    if let Some(path) = request.local_file_path(artifact) {
                        input.push(json!({"role": "user", "content": format!("Attached file {name} is available locally at {}. Use project.read_file for the relevant pages or byte ranges.", path.display())}));
                        continue;
                    }
                    let bytes = request.file(artifact)?;
                    let part = if bytes.starts_with(b"%PDF-") {
                        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                        json!({"type": "input_file", "filename": name, "file_data": format!("data:application/pdf;base64,{data}")})
                    } else if let Some(text) = ProviderRequest::file_text(bytes, name) {
                        json!({"type": "input_text", "text": text})
                    } else {
                        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                        json!({"type": "input_file", "filename": name, "file_data": format!("data:application/octet-stream;base64,{data}")})
                    };
                    input.push(json!({"role": "user", "content": [part]}));
                }
                ContentBlock::ToolCall(call) => {
                    if message.role() != Role::Assistant {
                        return Err(ProviderError::InvalidRequest);
                    }
                    let call_id = call
                        .provider_call_id()
                        .ok_or(ProviderError::InvalidRequest)?
                        .to_string();
                    if !provider_ids.insert(call_id.clone())
                        || call_ids.insert(call.id(), call_id.clone()).is_some()
                    {
                        return Err(ProviderError::InvalidRequest);
                    }
                    input.extend(call.provider_reasoning().iter().cloned());
                    input.push(json!({
                        "type": "function_call",
                        "call_id": call_id,
                        "name": call.provider_wire_name().map_or_else(|| names.wire(call.name()), str::to_owned),
                        "arguments": call.arguments().to_string(),
                    }));
                }
                ContentBlock::ToolResult(result) => {
                    if message.role() != Role::Tool {
                        return Err(ProviderError::InvalidRequest);
                    }
                    let call_id = call_ids
                        .get(&result.call_id())
                        .cloned()
                        .ok_or(ProviderError::InvalidRequest)?;
                    let mut output = vec![
                        json!({"type": "input_text", "text": tool_result_text(result.outcome())}),
                    ];
                    for artifact in tool_result_images(result.outcome()) {
                        let (media_type, bytes) = request.image(artifact)?;
                        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                        output.push(json!({"type": "input_image", "image_url": format!("data:{media_type};base64,{data}")}));
                    }
                    let output = if output.len() == 1 {
                        output[0]["text"].clone()
                    } else {
                        json!(output)
                    };
                    input.push(json!({
                        "type": "function_call_output",
                        "call_id": call_id,
                        "output": output,
                    }));
                }
            }
        }
    }

    Ok(input)
}
