//! Actual child generation metadata, not the parent's configured model or
//! SubagentSpec's requested model/tier. No prompt or raw metadata is projected.
use super::Child;
use serde_json::Value;

pub(super) fn observe(child: &mut Child, body: &Value) {
    let update = &body["generatorMetadatasUpdate"];
    let (Some(indices), Some(metadata)) = (
        update["indices"].as_array(),
        update["generatorMetadatas"].as_array(),
    ) else {
        return;
    };
    if indices.len() != metadata.len() {
        return;
    }
    for (index, meta) in indices.iter().zip(metadata) {
        let Some(index) = index.as_u64().and_then(|n| u32::try_from(n).ok()) else {
            continue;
        };
        if child.model_index.is_some_and(|last| index < last) {
            continue;
        }
        let Some(chat) = meta.get("chatModel") else {
            continue;
        };
        let label = |key| {
            chat.get(key)
                .and_then(Value::as_str)
                .and_then(|s| super::words(s, 512))
        };
        child.model = label("responseModelFull")
            .or_else(|| label("responseModel"))
            .or_else(|| label("modelDisplayName"))
            .or_else(|| {
                label("model").filter(|s| s != "MODEL_UNSPECIFIED" && s != "MODEL_UNKNOWN")
            });
        child.reasoning_effort = chat
            .pointer("/completionConfig/thinkingLevel")
            .and_then(Value::as_i64)
            .map(|level| format!("thinkingLevel={level}"));
        child.model_index = Some(index);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn last_child_generation_wins_without_parent_or_requested_model_inference() {
        let mut child = Child::new(None);
        observe(
            &mut child,
            &json!({"metadata":{"subagentSpec":{"model":"REQUESTED"}},"model":"PARENT"}),
        );
        assert!(child.model.is_none());
        let frame = |index, chat: Value| json!({"generatorMetadatasUpdate":{"indices":[index],"generatorMetadatas":[{"chatModel":chat}]}});
        observe(
            &mut child,
            &frame(
                4,
                json!({"responseModelFull":"actual-child","modelDisplayName":"Display","completionConfig":{"thinkingLevel":2},"systemPrompt":"PRIVATE"}),
            ),
        );
        assert_eq!(child.model.as_deref(), Some("actual-child"));
        assert_eq!(child.reasoning_effort.as_deref(), Some("thinkingLevel=2"));
        observe(&mut child, &frame(1, json!({"model":"OLD"})));
        assert_eq!(child.model.as_deref(), Some("actual-child"));
        observe(
            &mut child,
            &frame(5, json!({"modelDisplayName":"new-native-label"})),
        );
        assert_eq!(child.model.as_deref(), Some("new-native-label"));
        assert!(
            child.reasoning_effort.is_none(),
            "no effort borrowed from the older model"
        );
        observe(&mut child, &frame(6, json!({"model":"MODEL_UNSPECIFIED"})));
        assert!(child.model.is_none());
    }
}
