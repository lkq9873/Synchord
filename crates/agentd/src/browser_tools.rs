//! The browser tool's definition and operations; `desktop_tools` runs them.
use serde_json::{Value, json};
use synchord_protocol::BrowserOperation;

pub(crate) const NAME: &str = "synchord_browser";

pub(crate) fn definition() -> Value {
    json!({"name":NAME,"description":
        "Use this conversation's embedded Synchord browser. Open an HTTP(S) page, inspect its text and element references, click or replace text in an inspected element, or capture the visible page. Depending on the conversation's permission mode, an operation may first wait for the user's approval. References expire after navigation, another inspection, stop or takeover. Do not invent references. The user must show the Browser panel for layout and screenshots. No arbitrary scripts, other conversations, uploads or downloads.",
        "inputSchema":{"type":"object","properties":{
            "action":{"type":"string","enum":["open","inspect","click","type","screenshot"]},
            "url":{"type":"string","maxLength":4096,"description":"Required for open."},
            "reference":{"type":"string","maxLength":80,"description":"Required for click and type; copy from inspect."},
            "text":{"type":"string","maxLength":4096,"description":"Required for type; replaces the field value."}
        },"required":["action"],"additionalProperties":false}})
}

pub(crate) fn operation(arguments: Value) -> Result<BrowserOperation, String> {
    let operation: BrowserOperation = serde_json::from_value(arguments)
        .map_err(|error| format!("Invalid browser operation: {error}"))?;
    let valid = match &operation {
        BrowserOperation::Open { url } => !url.is_empty() && url.len() <= 4096,
        BrowserOperation::Click { reference } => !reference.is_empty() && reference.len() <= 80,
        BrowserOperation::Type { reference, text } => {
            !reference.is_empty() && reference.len() <= 80 && text.chars().count() <= 4096
        }
        _ => true,
    };
    if !valid {
        return Err("The browser operation exceeds its input limit.".into());
    }
    Ok(operation)
}
