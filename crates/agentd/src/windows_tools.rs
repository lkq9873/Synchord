//! The Windows tool's definition and operations: other apps' windows, read
//! and operated through UI Automation by the desktop on Windows
//! (`electron/host/windowsTools.ts`); `desktop_tools` runs them.
use serde_json::{Map, Value, json};
use synchord_protocol::WindowsOperation;

pub(crate) const NAME: &str = "synchord_windows";

pub(crate) fn definition() -> Value {
    json!({"name":NAME,"description":
        "Use the user's other Windows apps through UI Automation, without the mouse or keyboard. List the open windows; inspect one to read its controls (names, values, states) with references; click a control (its default action: press, toggle, select or expand); replace an editable control's text; press keys in a control, or in whatever has the focus in a window, for controls type and click cannot reach; or capture a window as an image. Depending on the conversation's permission mode, an operation may first wait for the user's approval. Window ids come from list and references from the latest inspect; do not invent either. Synchord's own windows, sign-in prompts and password fields are off limits.",
        "inputSchema":{"type":"object","properties":{
            "action":{"type":"string","enum":["list","inspect","click","type","press","screenshot"]},
            "window":{"type":"string","maxLength":24,"description":"Required for inspect and screenshot, and for press without a reference; copy from list."},
            "reference":{"type":"string","maxLength":40,"description":"Required for click and type, and for press into one control; copy from inspect."},
            "text":{"type":"string","maxLength":4096,"description":"Required for type; replaces the control's text."},
            "keys":{"type":"string","maxLength":256,"description":"Required for press: characters as they are, keys in braces -- {Enter}, {Tab}, {Escape}, {Backspace}, {Delete}, {Up}, {Home}, {F5}, {Ctrl+S}, {Alt+F}, {Shift+Tab} -- and {{ or }} for a brace. They reach the app as window messages, so its window is not brought forward; some apps ignore Ctrl or Shift shortcuts sent this way, so inspect afterwards to see what changed."}
        },"required":["action"],"additionalProperties":false}})
}

/// A call's operation. Only the fields its action takes are read: a model
/// that also passes the window with a click has not asked for anything else.
pub(crate) fn operation(arguments: Value) -> Result<WindowsOperation, String> {
    let action = arguments["action"].as_str().unwrap_or_default();
    let fields: &[&str] = match action {
        "inspect" | "screenshot" => &["window"],
        "click" => &["reference"],
        "type" => &["reference", "text"],
        // A control's keys go to the control, whatever window was also named.
        "press"
            if arguments
                .get("reference")
                .is_some_and(|value| !value.is_null()) =>
        {
            &["reference", "keys"]
        }
        "press" => &["window", "keys"],
        _ => &[],
    };
    let mut kept = Map::new();
    kept.insert("action".into(), arguments["action"].clone());
    for field in fields {
        if let Some(value) = arguments.get(*field) {
            kept.insert((*field).into(), value.clone());
        }
    }
    let operation: WindowsOperation = serde_json::from_value(Value::Object(kept))
        .map_err(|error| format!("Invalid Windows operation: {error}"))?;
    let window =
        |id: &str| !id.is_empty() && id.len() <= 24 && id.bytes().all(|byte| byte.is_ascii_digit());
    let reference = |reference: &str| {
        !reference.is_empty()
            && reference.len() <= 40
            && reference
                .bytes()
                .all(|byte| byte.is_ascii_digit() || byte == b':')
    };
    let valid = match &operation {
        WindowsOperation::List => true,
        WindowsOperation::Inspect { window: id } | WindowsOperation::Screenshot { window: id } => {
            window(id)
        }
        WindowsOperation::Click { reference: named } => reference(named),
        WindowsOperation::Type {
            reference: named,
            text,
        } => reference(named) && text.chars().count() <= 4096,
        WindowsOperation::Press {
            reference: named,
            window: id,
            keys,
        } => {
            let target = match (named, id) {
                (Some(named), None) => reference(named),
                (None, Some(id)) => window(id),
                _ => false,
            };
            target && !keys.is_empty() && keys.chars().count() <= 256
        }
    };
    if !valid {
        return Err(
            "The Windows operation's window id, reference or text is not valid; copy them from list and inspect."
                .into(),
        );
    }
    Ok(operation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_operation_takes_the_fields_its_action_needs() {
        assert!(matches!(
            operation(json!({"action": "list"})),
            Ok(WindowsOperation::List)
        ));
        assert!(matches!(
            operation(json!({"action": "click", "reference": "3:7", "window": "853090"})),
            Ok(WindowsOperation::Click { reference }) if reference == "3:7"
        ));
        assert!(matches!(
            operation(json!({"action": "type", "reference": "3:2", "text": "你好"})),
            Ok(WindowsOperation::Type { reference, text }) if reference == "3:2" && text == "你好"
        ));
        assert!(matches!(
            operation(json!({"action": "screenshot", "window": "853090"})),
            Ok(WindowsOperation::Screenshot { window }) if window == "853090"
        ));
        // Keys for a control go to it, even when its window is named too.
        assert!(matches!(
            operation(json!({"action": "press", "reference": "3:2", "window": "853090", "keys": "hi{Enter}"})),
            Ok(WindowsOperation::Press { reference: Some(reference), window: None, keys })
                if reference == "3:2" && keys == "hi{Enter}"
        ));
        assert!(matches!(
            operation(json!({"action": "press", "window": "853090", "keys": "{Alt+F}"})),
            Ok(WindowsOperation::Press { reference: None, window: Some(window), .. }) if window == "853090"
        ));
    }

    #[test]
    fn an_invented_or_missing_target_is_refused() {
        for arguments in [
            json!({"action": "inspect"}),
            json!({"action": "inspect", "window": "Notepad"}),
            json!({"action": "click", "reference": "the OK button"}),
            json!({"action": "type", "reference": "3:2"}),
            json!({"action": "type", "reference": "3:2", "text": "x".repeat(4097)}),
            json!({"action": "press", "keys": "{Enter}"}),
            json!({"action": "press", "window": "853090", "keys": ""}),
            json!({"action": "press", "window": "853090", "keys": "x".repeat(257)}),
            json!({"action": "close", "window": "1"}),
        ] {
            assert!(operation(arguments.clone()).is_err(), "{arguments}");
        }
    }
}
