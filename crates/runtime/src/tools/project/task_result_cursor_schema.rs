pub(super) fn cursor_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "description": "The next_cursor from the preceding task result page, unchanged.",
        "oneOf": [scan_cursor_schema(), text_cursor_schema()]
    })
}

fn scan_cursor_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "phase": {"type":"string", "enum":["scan"]},
            "version": {"type":"integer", "enum":[1]},
            "project": {"type":"string", "minLength":1},
            "task": {"type":"string", "minLength":1},
            "caller_run": {"type":"string", "minLength":1},
            "caller_owner": {"type":"string", "minLength":1},
            "target_run": {"type":"string", "minLength":1},
            "high_water_sequence": {"type":"integer"},
            "next_sequence": {"type":"integer"},
            "candidate": {
                "oneOf": [
                    {"type":"null"},
                    {
                        "type":"object",
                        "properties": {
                            "row_id": {"type":"integer"},
                            "sequence": {"type":"integer"},
                            "message": {"type":"string", "minLength":1},
                            "serialized_length": {"type":"integer"},
                            "text_length": {"type":"integer"},
                            "text_scan_offset": {"type":"integer"}
                        },
                        "required": ["row_id", "sequence", "message", "serialized_length", "text_length", "text_scan_offset"],
                        "additionalProperties": false
                    }
                ]
            },
            "mac": {"type":"string", "minLength":43, "maxLength":43}
        },
        "required": ["phase", "version", "project", "task", "caller_run", "caller_owner", "target_run", "high_water_sequence", "next_sequence", "candidate", "mac"],
        "additionalProperties": false
    })
}

fn text_cursor_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "phase": {"type":"string", "enum":["text"]},
            "version": {"type":"integer", "enum":[1]},
            "project": {"type":"string", "minLength":1},
            "task": {"type":"string", "minLength":1},
            "caller_run": {"type":"string", "minLength":1},
            "caller_owner": {"type":"string", "minLength":1},
            "target_run": {"type":"string", "minLength":1},
            "high_water_sequence": {"type":"integer"},
            "sequence": {"type":"integer"},
            "message": {"type":"string", "minLength":1},
            "row_id": {"type":"integer"},
            "serialized_length": {"type":"integer"},
            "text_length": {"type":"integer"},
            "text_offset": {"type":"integer"},
            "mac": {"type":"string", "minLength":43, "maxLength":43}
        },
        "required": ["phase", "version", "project", "task", "caller_run", "caller_owner", "target_run", "high_water_sequence", "sequence", "message", "row_id", "serialized_length", "text_length", "text_offset", "mac"],
        "additionalProperties": false
    })
}
