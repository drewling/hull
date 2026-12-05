pub(super) fn cursor_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "description": "The next_cursor from the preceding task result page, unchanged.",
        "oneOf": [scan_cursor_schema(), text_cursor_schema()]
    })
}

/// Keeps project-lead v3 cursors unchanged while requiring the Hull run attempt in v4.
pub(super) fn host_cursor_schema() -> serde_json::Value {
    let mut schema = cursor_schema();
    if let Some(variants) = schema
        .get_mut("oneOf")
        .and_then(serde_json::Value::as_array_mut)
    {
        for variant in variants {
            let Some(object) = variant.as_object_mut() else {
                continue;
            };
            if let Some(properties) = object
                .get_mut("properties")
                .and_then(serde_json::Value::as_object_mut)
            {
                if let Some(version) = properties.get_mut("version") {
                    *version = serde_json::json!({"type":"integer", "enum":[4]});
                }
                properties.insert(
                    "caller_attempt".into(),
                    serde_json::json!({"type":"integer", "minimum":1}),
                );
            }
            if let Some(required) = object
                .get_mut("required")
                .and_then(serde_json::Value::as_array_mut)
            {
                required.push(serde_json::json!("caller_attempt"));
            }
        }
    }
    schema
}

fn scan_cursor_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "phase": {"type":"string", "enum":["scan"]},
            "version": {"type":"integer", "enum":[3]},
            "project": {"type":"string", "minLength":1},
            "task": {"type":"string", "minLength":1},
            "caller_run": {"type":"string", "minLength":1},
            "caller_owner": {"type":"string", "minLength":1},
            "target_run": {"type":"string", "minLength":1},
            "high_water_sequence": {"type":"integer"},
            "next_sequence": {"type":"integer"},
            "mac": {"type":"string", "minLength":43, "maxLength":43}
        },
        "required": ["phase", "version", "project", "task", "caller_run", "caller_owner", "target_run", "high_water_sequence", "next_sequence", "mac"],
        "additionalProperties": false
    })
}

fn text_cursor_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "phase": {"type":"string", "enum":["text"]},
            "version": {"type":"integer", "enum":[3]},
            "project": {"type":"string", "minLength":1},
            "task": {"type":"string", "minLength":1},
            "caller_run": {"type":"string", "minLength":1},
            "caller_owner": {"type":"string", "minLength":1},
            "target_run": {"type":"string", "minLength":1},
            "high_water_sequence": {"type":"integer"},
            "sequence": {"type":"integer"},
            "message": {"type":"string", "minLength":1},
            "serialized_length": {"type":"integer"},
            "text_length": {"type":"integer"},
            "text_offset": {"type":"integer"},
            "mac": {"type":"string", "minLength":43, "maxLength":43}
        },
        "required": ["phase", "version", "project", "task", "caller_run", "caller_owner", "target_run", "high_water_sequence", "sequence", "message", "serialized_length", "text_length", "text_offset", "mac"],
        "additionalProperties": false
    })
}
