const SUPPORTED_TOOL_SCHEMA_KEYS: &[&str] = &[
    "type",
    "properties",
    "required",
    "additionalProperties",
    "enum",
    "description",
    "items",
    "maxItems",
    "minLength",
    "maxLength",
    "oneOf",
];

pub(super) fn tool_arguments_match(
    schema: &serde_json::Value,
    arguments: &serde_json::Value,
) -> bool {
    let Some(argument_object) = arguments.as_object() else {
        return false;
    };
    let Some(schema_object) = schema.as_object() else {
        return false;
    };
    if let Some(variants) = schema_object.get("oneOf") {
        let Some(variants) = variants.as_array() else {
            return false;
        };
        if variants
            .iter()
            .filter(|variant| tool_arguments_match(variant, arguments))
            .count()
            != 1
        {
            return false;
        }
    }
    if schema_object.get("type").is_some_and(|kind| match kind {
        serde_json::Value::String(kind) => kind != "object",
        serde_json::Value::Array(kinds) => {
            !kinds.iter().any(|kind| kind.as_str() == Some("object"))
        }
        _ => true,
    }) {
        return false;
    }
    if let Some(required) = schema_object.get("required") {
        let Some(required) = required.as_array() else {
            return false;
        };
        if required
            .iter()
            .filter_map(serde_json::Value::as_str)
            .any(|key| !argument_object.contains_key(key))
        {
            return false;
        }
    }
    let properties = schema_object
        .get("properties")
        .and_then(serde_json::Value::as_object);
    if let Some(properties) = properties {
        for (name, value) in argument_object {
            match properties.get(name) {
                Some(property_schema) if value_matches_schema(value, property_schema) => {}
                Some(_) => return false,
                None if schema_object
                    .get("additionalProperties")
                    .and_then(serde_json::Value::as_bool)
                    == Some(false) =>
                {
                    return false;
                }
                None => {}
            }
        }
    }
    true
}

/// A safe correction for rejected arguments. It includes schema field names, never values.
pub(super) fn tool_arguments_error(
    schema: &serde_json::Value,
    arguments: &serde_json::Value,
) -> String {
    let Some(arguments) = arguments.as_object() else {
        return "arguments must be an object".into();
    };
    let Some(schema) = schema.as_object() else {
        return "arguments do not match this tool's schema".into();
    };
    if let Some(name) = schema
        .get("required")
        .and_then(serde_json::Value::as_array)
        .and_then(|required| {
            required
                .iter()
                .filter_map(serde_json::Value::as_str)
                .find(|name| !arguments.contains_key(*name))
        })
    {
        return format!("`{name}` is required");
    }
    let properties = schema
        .get("properties")
        .and_then(serde_json::Value::as_object);
    if schema
        .get("additionalProperties")
        .and_then(serde_json::Value::as_bool)
        == Some(false)
        && let Some(name) = arguments
            .keys()
            .find(|name| !properties.is_some_and(|properties| properties.contains_key(*name)))
    {
        let _ = name;
        return "an unsupported field is present".into();
    }
    if let Some(properties) = properties
        && let Some((name, _)) = arguments.iter().find(|(name, value)| {
            properties
                .get(*name)
                .is_some_and(|property| !value_matches_schema(value, property))
        })
    {
        return format!("`{name}` has the wrong type or format");
    }
    "arguments conflict; use exactly one supported argument combination".into()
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

fn value_matches_schema(value: &serde_json::Value, schema: &serde_json::Value) -> bool {
    if let Some(variants) = schema.get("oneOf") {
        return variants.as_array().is_some_and(|variants| {
            variants
                .iter()
                .filter(|variant| value_matches_schema(value, variant))
                .count()
                == 1
        });
    }
    if let Some(values) = schema.get("enum").and_then(serde_json::Value::as_array)
        && !values.contains(value)
    {
        return false;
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
    let type_matches = match schema.get("type") {
        Some(serde_json::Value::String(kind)) => matches_kind(kind),
        Some(serde_json::Value::Array(kinds)) => kinds
            .iter()
            .filter_map(serde_json::Value::as_str)
            .any(matches_kind),
        Some(_) => false,
        None => true,
    };
    if !type_matches {
        return false;
    }
    match schema.get("type").and_then(serde_json::Value::as_str) {
        Some("string") => string_length_matches(value, schema),
        Some("object") => tool_arguments_match(schema, value),
        Some("array") => array_items_match(value, schema),
        _ => {
            let Some(kinds) = schema.get("type").and_then(serde_json::Value::as_array) else {
                return true;
            };
            if value.is_string() && kinds.iter().any(|kind| kind == "string") {
                string_length_matches(value, schema)
            } else if value.is_object() && kinds.iter().any(|kind| kind == "object") {
                tool_arguments_match(schema, value)
            } else if value.is_array() && kinds.iter().any(|kind| kind == "array") {
                array_items_match(value, schema)
            } else {
                true
            }
        }
    }
}

fn array_items_match(value: &serde_json::Value, schema: &serde_json::Value) -> bool {
    let Some(items) = value.as_array() else {
        return false;
    };
    if schema
        .get("maxItems")
        .and_then(serde_json::Value::as_u64)
        .is_some_and(|maximum| items.len() as u64 > maximum)
    {
        return false;
    }
    schema.get("items").is_none_or(|item_schema| {
        items
            .iter()
            .all(|item| value_matches_schema(item, item_schema))
    })
}

fn string_length_matches(value: &serde_json::Value, schema: &serde_json::Value) -> bool {
    let Some(text) = value.as_str() else {
        return false;
    };
    let character_count = text.chars().count() as u64;
    schema
        .get("minLength")
        .and_then(serde_json::Value::as_u64)
        .is_none_or(|minimum| character_count >= minimum)
        && schema
            .get("maxLength")
            .and_then(serde_json::Value::as_u64)
            .is_none_or(|maximum| character_count <= maximum)
}

#[cfg(test)]
mod tests {
    use super::{supported_host_tool_schema, tool_arguments_error, tool_arguments_match};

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
            "`project_id` is required"
        );
        assert_eq!(
            tool_arguments_error(&schema, &serde_json::json!({"project_id": 1})),
            "`project_id` has the wrong type or format"
        );
        let message = tool_arguments_error(
            &schema,
            &serde_json::json!({"project_id": "project", "unexpected": "secret"}),
        );
        assert_eq!(message, "an unsupported field is present");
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
