const SUPPORTED_TOOL_SCHEMA_KEYS: &[&str] = &[
    "type",
    "properties",
    "required",
    "additionalProperties",
    "enum",
    "description",
    "items",
    "maxItems",
    "minimum",
    "maximum",
    "minLength",
    "maxLength",
    "oneOf",
];

pub(super) fn tool_arguments_match(schema: &Value, arguments: &Value) -> bool {
    tool_arguments_error(schema, arguments).is_none()
}

use serde_json::Value;

/// Only names from the registered schema and numeric indices may appear in a correction.
pub(super) fn tool_arguments_error(schema: &Value, arguments: &Value) -> Option<String> {
    if !arguments.is_object() || !schema.is_object() {
        return Some("arguments must be an object".into());
    }
    value_error(arguments, schema)
}

pub(super) fn supported_host_tool_schema(schema: &serde_json::Value) -> bool {
    let Some(object) = schema.as_object() else {
        return false;
    };
    if object
        .keys()
        .any(|key| !SUPPORTED_TOOL_SCHEMA_KEYS.contains(&key.as_str()))
    {
        return false;
    }
    if let Some(schema_type) = object.get("type") {
        let valid_type = |value: &serde_json::Value| {
            matches!(
                value.as_str(),
                Some("object" | "string" | "boolean" | "integer" | "number" | "array" | "null")
            )
        };
        let valid = schema_type.as_array().map_or_else(
            || valid_type(schema_type),
            |types| !types.is_empty() && types.iter().all(valid_type),
        );
        if !valid {
            return false;
        }
    }
    if object.contains_key("minimum") || object.contains_key("maximum") {
        let (Some(min), Some(max)) = (
            object.get("minimum").and_then(Value::as_i64),
            object.get("maximum").and_then(Value::as_i64),
        ) else {
            return false;
        };
        if object.get("type").and_then(Value::as_str) != Some("integer") || min > max {
            return false;
        }
    }
    if (object.contains_key("minLength") || object.contains_key("maxLength"))
        && !object.get("type").is_some_and(|kind| {
            kind.as_str() == Some("string")
                || kind
                    .as_array()
                    .is_some_and(|types| types.iter().any(|value| value.as_str() == Some("string")))
        })
    {
        return false;
    }
    if let Some(properties) = object.get("properties") {
        let Some(properties) = properties.as_object() else {
            return false;
        };
        if !properties.values().all(supported_host_tool_schema) {
            return false;
        }
    }
    if let Some(items) = object.get("items")
        && !supported_host_tool_schema(items)
    {
        return false;
    }
    if let Some(variants) = object.get("oneOf") {
        let Some(variants) = variants.as_array() else {
            return false;
        };
        if variants.is_empty() || !variants.iter().all(supported_host_tool_schema) {
            return false;
        }
    }
    if let Some(minimum) = object.get("minLength")
        && minimum.as_u64().is_none()
    {
        return false;
    }
    if let Some(maximum) = object.get("maxLength")
        && maximum.as_u64().is_none()
    {
        return false;
    }
    if let Some(maximum) = object.get("maxItems")
        && maximum.as_u64().is_none()
    {
        return false;
    }
    if let (Some(minimum), Some(maximum)) = (
        object.get("minLength").and_then(serde_json::Value::as_u64),
        object.get("maxLength").and_then(serde_json::Value::as_u64),
    ) && minimum > maximum
    {
        return false;
    }
    if object
        .get("description")
        .is_some_and(|value| !value.is_string())
    {
        return false;
    }
    if object
        .get("additionalProperties")
        .is_some_and(|value| !value.is_boolean())
    {
        return false;
    }
    if object.get("required").is_some_and(|value| {
        !value
            .as_array()
            .is_some_and(|items| items.iter().all(serde_json::Value::is_string))
    }) {
        return false;
    }
    if object.get("enum").is_some_and(|value| !value.is_array()) {
        return false;
    }
    true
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
    use super::{supported_host_tool_schema, tool_arguments_error, tool_arguments_match};

    #[test]
    fn discovery_errors_give_the_range_for_only_the_invalid_field() {
        use serde_json::json;
        for tool in crate::tools::targetable_tool_schemas()
            .into_iter()
            .filter(|tool| matches!(tool.name.as_str(), "project.grep" | "project.glob"))
        {
            let schema = &tool.schema;
            assert!(supported_host_tool_schema(schema));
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
        }
        let schema = crate::project_list_dir::schema().schema;
        assert!(supported_host_tool_schema(&schema));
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
        assert!(!supported_host_tool_schema(
            &json!({"type":"integer","minimum":5,"maximum":1})
        ));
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
    fn host_tool_schema_accepts_and_enforces_max_items() {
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
        assert!(supported_host_tool_schema(&schema));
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
        let malformed = serde_json::json!({
            "type": "array",
            "maxItems": -1
        });
        assert!(!supported_host_tool_schema(&malformed));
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

        assert!(supported_host_tool_schema(&schema));
        assert!(tool_arguments_match(
            &schema,
            &serde_json::json!({"cursor": null})
        ));
        assert!(tool_arguments_match(
            &schema,
            &serde_json::json!({"cursor": {"offset": 12}})
        ));
        assert!(!tool_arguments_match(
            &schema,
            &serde_json::json!({"cursor": "not a cursor"})
        ));
        assert!(!tool_arguments_match(
            &schema,
            &serde_json::json!({"cursor": {"offset": "12"}})
        ));
        assert!(!tool_arguments_match(
            &schema,
            &serde_json::json!({"cursor": {"offset": 12, "extra": true}})
        ));
    }
}
