use serde_json::Value;

pub(super) fn tool_arguments_match(schema: &Value, arguments: &Value) -> bool {
    tool_arguments_error(schema, arguments).is_none()
}

/// Only names from the registered schema and numeric indices may appear in a correction.
pub(super) fn tool_arguments_error(schema: &Value, arguments: &Value) -> Option<String> {
    if !arguments.is_object() || !schema.is_object() {
        return Some("arguments must be an object".into());
    }
    value_error(arguments, schema)
}

fn value_error(value: &Value, schema: &Value) -> Option<String> {
    if let Some(variants) = schema.get("oneOf")
        && !variants.as_array().is_some_and(|variants| {
            variants
                .iter()
                .filter(|variant| value_error(value, variant).is_none())
                .count()
                == 1
        })
    {
        return Some("use exactly one supported argument combination".into());
    }
    if let Some(values) = schema.get("enum").and_then(Value::as_array)
        && !values.contains(value)
    {
        let listed: Vec<_> = values.iter().map(Value::to_string).collect();
        return Some(format!("use one of {}", listed.join(", ")));
    }
    if let (Some(min), Some(max)) = (
        schema.get("minimum").and_then(Value::as_i64),
        schema.get("maximum").and_then(Value::as_i64),
    ) && !value.as_i64().is_some_and(|n| (min..=max).contains(&n))
    {
        return Some(format!("use an integer from {min} to {max}"));
    }
    let matches_kind = |kind: &str| match kind {
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
        "number" => value.is_number(),
        "object" => value.is_object(),
        "array" => value.is_array(),
        "null" => value.is_null(),
        _ => false,
    };
    if let Some(kind) = schema.get("type") {
        match kind {
            Value::String(name) if matches_kind(name) => {}
            Value::Array(kinds) if kinds.iter().filter_map(Value::as_str).any(matches_kind) => {}
            _ => return Some(format!("expected {kind}")),
        }
    }
    match value {
        Value::Object(fields) => {
            if let Some(required) = schema.get("required") {
                let Some(required) = required.as_array() else {
                    return Some("invalid required fields in tool schema".into());
                };
                for name in required.iter().filter_map(Value::as_str) {
                    if !fields.contains_key(name) {
                        let hint = if name == "project_id" {
                            ". Get it from list_projects"
                        } else {
                            ""
                        };
                        return Some(format!("`{name}` is required{hint}"));
                    }
                }
            }
            if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
                for (name, item) in fields {
                    if let Some(property) = properties.get(name) {
                        if let Some(reason) = value_error(item, property) {
                            return Some(format!("`{name}`: {reason}"));
                        }
                    } else if schema.get("additionalProperties").and_then(Value::as_bool)
                        == Some(false)
                    {
                        return Some(format!(
                            "unsupported field. Use only {}",
                            properties.keys().cloned().collect::<Vec<_>>().join(", ")
                        ));
                    }
                }
            }
        }
        Value::Array(items) => {
            if let Some(maximum) = schema.get("maxItems").and_then(Value::as_u64)
                && items.len() as u64 > maximum
            {
                return Some(format!("use at most {maximum} items"));
            }
            if let Some(item_schema) = schema.get("items") {
                for (index, item) in items.iter().enumerate() {
                    if let Some(reason) = value_error(item, item_schema) {
                        return Some(format!("[{index}]: {reason}"));
                    }
                }
            }
        }
        Value::String(text) => {
            let length = text.chars().count() as u64;
            if let Some(min) = schema.get("minLength").and_then(Value::as_u64)
                && length < min
            {
                return Some(format!("use at least {min} characters"));
            }
            if let Some(max) = schema.get("maxLength").and_then(Value::as_u64)
                && length > max
            {
                return Some(format!("use at most {max} characters"));
            }
        }
        _ => {}
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{tool_arguments_error, tool_arguments_match};

    /// `value_error` silently ignores a keyword or shape it does not read. MCP schemas are not
    /// ours; every schema Hull writes must stay within what is enforced.
    #[test]
    fn hull_schemas_use_supported_keywords() {
        let data = tempfile::tempdir().unwrap();
        let project = hull_core::ProjectId::new();
        let registered = crate::tools::host_tool_registrations(project, data.path())
            .into_iter()
            .chain([
                crate::ask_user::tool_registration().unwrap(),
                crate::ask_user::withdraw::tool_registration().unwrap(),
                crate::todo::tool_registration().unwrap(),
            ])
            .map(|registration| registration.schema().clone());
        for tool in registered
            .chain(crate::tools::host::tool_schemas())
            .chain([crate::tools::skill_install::schema()])
        {
            assert_supported(&tool.name, &tool.schema);
        }
    }

    fn assert_supported(tool: &str, schema: &serde_json::Value) {
        use serde_json::Value;
        let object = schema.as_object().expect(tool);
        let types: Vec<_> = match object.get("type") {
            Some(Value::Array(types)) => types.iter().map(Value::as_str).collect(),
            kind => kind.into_iter().map(Value::as_str).collect(),
        };
        for kind in &types {
            assert!(
                matches!(
                    kind,
                    Some("object" | "string" | "boolean" | "integer" | "number" | "array" | "null")
                ),
                "{tool}: {schema}"
            );
        }
        for (key, value) in object {
            let valid = match key.as_str() {
                "type" => !types.is_empty(),
                "description" => value.is_string(),
                "additionalProperties" => value.is_boolean(),
                "required" => value
                    .as_array()
                    .is_some_and(|names| names.iter().all(Value::is_string)),
                "enum" => value.is_array(),
                "maxItems" => value.is_u64(),
                "minLength" | "maxLength" => value.is_u64() && types.contains(&Some("string")),
                // Enforced only as a pair on an integer.
                "minimum" | "maximum" => {
                    types == [Some("integer")]
                        && object.get("minimum").and_then(Value::as_i64)
                            <= object.get("maximum").and_then(Value::as_i64)
                        && object.contains_key("minimum")
                        && value.is_i64()
                }
                "properties" => value.as_object().is_some_and(|properties| {
                    properties
                        .values()
                        .for_each(|property| assert_supported(tool, property));
                    true
                }),
                "items" => {
                    assert_supported(tool, value);
                    true
                }
                "oneOf" => value.as_array().is_some_and(|variants| {
                    variants
                        .iter()
                        .for_each(|variant| assert_supported(tool, variant));
                    !variants.is_empty()
                }),
                _ => false,
            };
            assert!(valid, "{tool}: unsupported `{key}` in {schema}");
        }
        if let (Some(min), Some(max)) = (object.get("minLength"), object.get("maxLength")) {
            assert!(min.as_u64() <= max.as_u64(), "{tool}: {schema}");
        }
    }

    #[test]
    fn discovery_errors_give_the_range_for_only_the_invalid_field() {
        use serde_json::json;
        for tool in crate::tools::targetable_tool_schemas()
            .into_iter()
            .filter(|tool| matches!(tool.name.as_str(), "project.grep" | "project.glob"))
        {
            let schema = &tool.schema;
            for limit in [0, 500] {
                assert_eq!(
                    tool_arguments_error(schema, &json!({"pattern":".", "head_limit":limit}))
                        .unwrap(),
                    "`head_limit`: use an integer from 1 to 250"
                );
            }
            assert!(tool_arguments_match(
                schema,
                &json!({"pattern":".", "head_limit":250})
            ));
            assert!(!tool_arguments_match(schema, &json!({"pattern":""})));
        }
        let schema = crate::project_list_dir::schema().schema;
        assert_eq!(
            tool_arguments_error(&schema, &json!({"path":".","depth":10,"max_entries":500}))
                .unwrap(),
            "`depth`: use an integer from 1 to 5"
        );
        assert!(tool_arguments_match(
            &schema,
            &json!({"depth":5,"max_entries":500,"offset":500})
        ));
        assert_eq!(
            tool_arguments_error(&schema, &json!({"path":42})).unwrap(),
            r#"`path`: expected "string""#
        );
        assert_eq!(
            tool_arguments_error(&json!({"enum":["run","start"]}), &json!({})).unwrap(),
            r#"use one of "run", "start""#
        );
    }

    #[test]
    fn argument_errors_name_a_safe_field_and_never_its_value() {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {"project_id": {"type": "string"}},
            "required": ["project_id"],
            "additionalProperties": false
        });
        assert_eq!(
            tool_arguments_error(&schema, &serde_json::json!({})),
            Some("`project_id` is required. Get it from list_projects".into())
        );
        assert_eq!(
            tool_arguments_error(&schema, &serde_json::json!({"project_id": 1})),
            Some(r#"`project_id`: expected "string""#.into())
        );
        let message = tool_arguments_error(
            &schema,
            &serde_json::json!({"project_id": "project", "unexpected": "secret"}),
        )
        .unwrap();
        assert_eq!(message, "unsupported field. Use only project_id");
        assert!(!message.contains("unexpected"));
        assert!(!message.contains("secret"));
    }

    #[test]
    fn max_items_is_enforced() {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "evidence": {
                    "type": "array",
                    "maxItems": 2,
                    "items": {"type": "string"}
                }
            },
            "required": ["evidence"],
            "additionalProperties": false
        });
        assert!(tool_arguments_match(
            &schema,
            &serde_json::json!({"evidence": ["one", "two"]})
        ));
        assert!(!tool_arguments_match(
            &schema,
            &serde_json::json!({"evidence": ["one", "two", "three"]})
        ));

        assert_eq!(
            tool_arguments_error(&schema, &serde_json::json!({"evidence":["ok",42]})).unwrap(),
            r#"`evidence`: [1]: expected "string""#
        );
    }

    #[test]
    fn nullable_object_properties_accept_objects_and_null_but_reject_invalid_values() {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {
                "cursor": {
                    "type": ["object", "null"],
                    "properties": {"offset": {"type": "integer"}},
                    "required": ["offset"],
                    "additionalProperties": false
                }
            },
            "additionalProperties": false
        });

        for (cursor, accepted) in [
            (serde_json::json!(null), true),
            (serde_json::json!({"offset": 12}), true),
            (serde_json::json!("not a cursor"), false),
            (serde_json::json!({"offset": "12"}), false),
            (serde_json::json!({"offset": 12, "extra": true}), false),
        ] {
            let arguments = serde_json::json!({ "cursor": cursor });
            assert_eq!(
                tool_arguments_match(&schema, &arguments),
                accepted,
                "{arguments}"
            );
        }
    }
}
