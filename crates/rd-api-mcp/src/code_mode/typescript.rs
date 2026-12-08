//! TypeScript declarations of the tools, written from their JSON Schemas (RD-1540-07).
//!
//! `describe_tools` answers these instead of the schemas: a model writes the program against a
//! signature, and a signature is a fraction of the schema's size. Generated from the published
//! schema of each tool rather than kept by hand, so a parameter added to a tool is in its
//! declaration the moment it is in its schema; `tests::every_declaration_matches_its_schema`
//! holds that for every tool.
//!
//! What the schemas `schemars` writes contain is covered: `type` (one or a list), `properties`
//! with `required`, `items` and `prefixItems`, `additionalProperties`, `enum`, `const`,
//! `anyOf`/`oneOf`/`allOf` and `$ref` into `$defs`. Anything else reads as `unknown`, which is
//! true if unhelpful; a reference deeper than [`MAX_DEPTH`] does too, so a recursive type ends.

use rmcp::model::Tool;
use serde_json::{Map, Value};

/// How many references deep a type is written out before it is `unknown`.
const MAX_DEPTH: usize = 6;

/// The declaration of one tool: its description as a comment, and a function from its arguments
/// to a promise of its answer.
pub(crate) fn declaration(tool: &Tool) -> String {
    let input = Value::Object((*tool.input_schema).clone());
    let output = tool
        .output_schema
        .as_ref()
        .map(|schema| Value::Object((**schema).clone()));
    let args = type_of(&input, &input, 0, 0);
    let optional = input.as_object().is_none_or(|map| required(map).is_empty());
    let answer = output.as_ref().map_or_else(
        || "unknown".to_owned(),
        |schema| type_of(schema, schema, 0, 0),
    );
    let mut text = String::new();
    if let Some(description) = tool.description.as_deref() {
        text.push_str(&comment(description, 0));
    }
    text.push_str(&format!(
        "declare function {}(args{}: {args}): Promise<{answer}>;",
        tool.name,
        if optional { "?" } else { "" }
    ));
    text
}

/// The names an object schema requires.
fn required(schema: &Map<String, Value>) -> Vec<&str> {
    schema
        .get("required")
        .and_then(Value::as_array)
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// The TypeScript type `schema` describes, references resolved in `root`, written at `indent`.
fn type_of(schema: &Value, root: &Value, depth: usize, indent: usize) -> String {
    let map = match schema {
        Value::Bool(false) => return "never".to_owned(),
        Value::Object(map) => map,
        _ => return "unknown".to_owned(),
    };
    if let Some(reference) = map.get("$ref").and_then(Value::as_str) {
        return match resolve(reference, root) {
            Some(target) if depth < MAX_DEPTH => type_of(target, root, depth + 1, indent),
            _ => "unknown".to_owned(),
        };
    }
    if let Some(constant) = map.get("const") {
        return literal(constant);
    }
    if let Some(values) = map.get("enum").and_then(Value::as_array) {
        return union(values.iter().map(literal));
    }
    for (key, joiner) in [("anyOf", " | "), ("oneOf", " | "), ("allOf", " & ")] {
        if let Some(members) = map.get(key).and_then(Value::as_array) {
            let written = members
                .iter()
                .map(|member| type_of(member, root, depth, indent));
            return if joiner == " | " {
                union(written)
            } else {
                written.collect::<Vec<_>>().join(joiner)
            };
        }
    }
    match map.get("type") {
        Some(Value::String(kind)) => typed(kind, map, root, depth, indent),
        Some(Value::Array(kinds)) => union(
            kinds
                .iter()
                .filter_map(Value::as_str)
                .map(|kind| typed(kind, map, root, depth, indent)),
        ),
        _ if map.contains_key("properties") => object(map, root, depth, indent),
        _ => "unknown".to_owned(),
    }
}

/// One JSON type of `map`.
fn typed(
    kind: &str,
    map: &Map<String, Value>,
    root: &Value,
    depth: usize,
    indent: usize,
) -> String {
    match kind {
        "string" => "string".to_owned(),
        "integer" | "number" => "number".to_owned(),
        "boolean" => "boolean".to_owned(),
        "null" => "null".to_owned(),
        "array" => array(map, root, depth, indent),
        "object" => object(map, root, depth, indent),
        _ => "unknown".to_owned(),
    }
}

/// An array: a tuple when `prefixItems` names its places, else a list of `items`.
fn array(map: &Map<String, Value>, root: &Value, depth: usize, indent: usize) -> String {
    if let Some(places) = map.get("prefixItems").and_then(Value::as_array) {
        let written: Vec<String> = places
            .iter()
            .map(|place| type_of(place, root, depth, indent))
            .collect();
        return format!("[{}]", written.join(", "));
    }
    let item = map.get("items").map_or_else(
        || "unknown".to_owned(),
        |items| type_of(items, root, depth, indent),
    );
    format!("Array<{item}>")
}

/// An object: its properties one per line with their descriptions, `?` on the optional ones,
/// or an index signature when it names none.
fn object(map: &Map<String, Value>, root: &Value, depth: usize, indent: usize) -> String {
    let properties = map.get("properties").and_then(Value::as_object);
    let Some(properties) = properties.filter(|properties| !properties.is_empty()) else {
        return match map.get("additionalProperties") {
            Some(Value::Bool(false)) => "{}".to_owned(),
            Some(schema @ Value::Object(_)) => {
                format!(
                    "{{ [key: string]: {} }}",
                    type_of(schema, root, depth, indent)
                )
            }
            _ => "{ [key: string]: unknown }".to_owned(),
        };
    };
    let wanted = required(map);
    let inner = indent + 2;
    let pad = " ".repeat(inner);
    let mut text = String::from("{\n");
    for (name, schema) in properties {
        if let Some(description) = schema.get("description").and_then(Value::as_str) {
            text.push_str(&comment(description, inner));
        }
        let mark = if wanted.contains(&name.as_str()) {
            ""
        } else {
            "?"
        };
        text.push_str(&format!(
            "{pad}{}{mark}: {};\n",
            key(name),
            type_of(schema, root, depth, inner)
        ));
    }
    text.push_str(&" ".repeat(indent));
    text.push('}');
    text
}

/// The members of a union, each once, in their order.
fn union(members: impl Iterator<Item = String>) -> String {
    let mut seen: Vec<String> = Vec::new();
    for member in members {
        if !seen.contains(&member) {
            seen.push(member);
        }
    }
    if seen.is_empty() {
        "never".to_owned()
    } else {
        seen.join(" | ")
    }
}

/// `#/$defs/Name` (or the older `#/definitions/Name`) inside `root`.
fn resolve<'a>(reference: &str, root: &'a Value) -> Option<&'a Value> {
    let path = reference.strip_prefix('#')?;
    root.pointer(path)
}

/// A JSON value as a TypeScript literal type.
fn literal(value: &Value) -> String {
    match value {
        Value::String(_) | Value::Number(_) | Value::Bool(_) | Value::Null => value.to_string(),
        _ => "unknown".to_owned(),
    }
}

/// A property name, quoted when it is not an identifier.
pub(crate) fn key(name: &str) -> String {
    let mut characters = name.chars();
    let identifier = characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_' || first == '$')
        && characters.all(|rest| rest.is_ascii_alphanumeric() || rest == '_' || rest == '$');
    if identifier {
        name.to_owned()
    } else {
        Value::String(name.to_owned()).to_string()
    }
}

/// A documentation comment at `indent`, which no description can close early.
fn comment(text: &str, indent: usize) -> String {
    let pad = " ".repeat(indent);
    let safe = text.replace("*/", "*\\/");
    let mut written = format!("{pad}/**\n");
    for line in safe.lines() {
        written.push_str(&format!("{pad} * {line}\n"));
    }
    written.push_str(&format!("{pad} */\n"));
    written
}
