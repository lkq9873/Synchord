//! Bounded, ephemeral user questions. Vendor schemas stay on this side of RPC.
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};
use synchord_protocol::{
    InputChoice, InputField, InputFieldKind as Kind, InputRequestId, RpcClient, SessionId, TurnId,
    UserInputAction as Action, UserInputDismissNotification, UserInputRequest, UserInputResponse,
};
use tokio::sync::{Mutex, oneshot};

#[derive(Clone, Default)]
pub struct Inputs(Arc<Mutex<InputState>>);
#[derive(Default)]
struct InputState {
    active: Option<TurnId>,
    pending: HashMap<String, (InputRequestId, oneshot::Sender<()>)>,
}
pub struct Pending {
    key: String,
    request: UserInputRequest,
    cancel: oneshot::Receiver<()>,
}
struct DismissOnDrop {
    inputs: Inputs,
    desktop: RpcClient,
    key: String,
    id: InputRequestId,
    armed: bool,
}
impl Drop for DismissOnDrop {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let inputs = self.inputs.clone();
        let desktop = self.desktop.clone();
        let key = self.key.clone();
        let id = self.id.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                inputs.dismiss(&desktop, &key, &id).await;
            });
        }
    }
}
impl Inputs {
    pub async fn begin(&self, turn: TurnId) {
        let mut state = self.0.lock().await;
        for (_, (_, cancel)) in state.pending.drain() {
            let _ = cancel.send(());
        }
        state.active = Some(turn);
    }
    pub async fn cancel_all(&self) {
        let mut state = self.0.lock().await;
        state.active = None;
        for (_, (_, cancel)) in state.pending.drain() {
            let _ = cancel.send(());
        }
    }
    pub async fn cancel(&self, key: &str) {
        if let Some((_, cancel)) = self.0.lock().await.pending.remove(key) {
            let _ = cancel.send(());
        }
    }
    /// The Agent's keys of the questions still waiting on the user.
    pub async fn pending_keys(&self) -> Vec<String> {
        self.0.lock().await.pending.keys().cloned().collect()
    }
    pub async fn prepare(
        &self,
        key: String,
        session_id: SessionId,
        turn_id: TurnId,
        title: String,
        fields: Vec<InputField>,
    ) -> Option<Pending> {
        self.prepare_for(key, session_id, Some(turn_id), title, fields)
            .await
    }
    /// A question about the conversation rather than a turn's. A turn that
    /// begins withdraws it, as it does every question still open.
    pub async fn prepare_unbound(
        &self,
        key: String,
        session_id: SessionId,
        title: String,
        fields: Vec<InputField>,
    ) -> Option<Pending> {
        self.prepare_for(key, session_id, None, title, fields).await
    }
    async fn prepare_for(
        &self,
        key: String,
        session_id: SessionId,
        turn_id: Option<TurnId>,
        title: String,
        fields: Vec<InputField>,
    ) -> Option<Pending> {
        let mut state = self.0.lock().await;
        // A turn's question only while that turn is the one running.
        if turn_id
            .as_ref()
            .is_some_and(|turn| state.active.as_ref() != Some(turn))
            || state.pending.len() >= 16
            || state.pending.contains_key(&key)
        {
            return None;
        }
        let (sender, cancel) = oneshot::channel();
        let input_id = InputRequestId::new();
        state
            .pending
            .insert(key.clone(), (input_id.clone(), sender));
        Some(Pending {
            key,
            cancel,
            request: UserInputRequest {
                input_id,
                session_id,
                turn_id,
                title,
                fields,
                asked_by: None,
                subagent: None,
                url: None,
                clarifies: false,
            },
        })
    }
    pub async fn ask(&self, desktop: &RpcClient, pending: Pending) -> UserInputResponse {
        self.ask_if_active(desktop, pending)
            .await
            .unwrap_or_else(cancelled)
    }
    /// None means the Agent or session lifecycle withdrew the question.
    pub async fn ask_if_active(
        &self,
        desktop: &RpcClient,
        pending: Pending,
    ) -> Option<UserInputResponse> {
        let request = &pending.request;
        let mut guard = DismissOnDrop {
            inputs: self.clone(),
            desktop: desktop.clone(),
            key: pending.key.clone(),
            id: request.input_id.clone(),
            armed: true,
        };
        let result = tokio::select! {
            biased;
            _ = pending.cancel => None,
            result = desktop.call("input.request", serde_json::to_value(request).expect("input serializes")) => {
                Some(result.ok().and_then(|v| serde_json::from_value::<UserInputResponse>(v).ok()).filter(|response| match &response.clarification {
                    Some(words) => valid_clarification(request.clarifies, response, words),
                    None => valid_response(&request.fields, response),
                }).unwrap_or_else(cancelled))
            }
        };
        self.dismiss(desktop, &pending.key, &request.input_id).await;
        guard.armed = false;
        result
    }
    async fn dismiss(&self, desktop: &RpcClient, key: &str, id: &InputRequestId) {
        let mut state = self.0.lock().await;
        if state
            .pending
            .get(key)
            .is_some_and(|(current, _)| current == id)
        {
            state.pending.remove(key);
        }
        drop(state);
        let notice = UserInputDismissNotification {
            input_id: id.clone(),
        };
        let _ = desktop
            .notify(
                "input.dismiss",
                serde_json::to_value(notice).expect("input dismiss notification serializes"),
            )
            .await;
    }
}
impl Pending {
    /// The Agent takes a reply in the person's own words instead of answers.
    pub fn clarifiable(mut self) -> Self {
        self.request.clarifies = true;
        self
    }

    /// The subagent that asks, when the question is not the Agent's own.
    pub fn asked_by_subagent(mut self, subagent: Option<String>) -> Self {
        self.request.subagent = subagent;
        self
    }

    /// An MCP server's question rather than the Agent's: a form, or a page to
    /// visit.
    pub fn asked_by_server(mut self, server: Option<String>, url: Option<String>) -> Self {
        self.request.asked_by = server
            .map(|name| name.chars().filter(|c| !c.is_control()).take(128).collect())
            .filter(|name: &String| !name.is_empty());
        self.request.url = url;
        self
    }

    /// A page to visit rather than a form.
    pub fn is_page(&self) -> bool {
        self.request.url.is_some()
    }
}

/// What an MCP server asks of the person (`elicitation/create`, as an Agent
/// relays it): a form to fill in, or, since the 2025-11-25 protocol, a page to
/// visit. `None` for anything this cannot render and validate.
pub struct Elicitation {
    pub title: String,
    pub fields: Vec<InputField>,
    pub url: Option<String>,
}

pub fn elicitation(params: &Value) -> Option<Elicitation> {
    if params.get("mode").and_then(Value::as_str) == Some("url") {
        let title = text(params.get("message"), 8192)?;
        let url = text(params.get("url"), 4096)?;
        // Only a page the browser can open safely leaves Synchord.
        if !url.starts_with("https://") || url.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return None;
        }
        return Some(Elicitation {
            title,
            fields: Vec::new(),
            url: Some(url),
        });
    }
    let (title, fields) = form(params)?;
    Some(Elicitation {
        title,
        fields,
        url: None,
    })
}

pub fn cancelled() -> UserInputResponse {
    UserInputResponse {
        action: Action::Cancel,
        values: BTreeMap::new(),
        clarification: None,
    }
}
fn text(value: Option<&Value>, max: usize) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|s| s.len() <= max && !s.contains('\0'))
        .map(str::to_owned)
}
fn bound(value: Option<&Value>) -> Option<usize> {
    value?.as_u64().and_then(|v| usize::try_from(v).ok())
}
fn choices(value: &Value) -> Option<Vec<InputChoice>> {
    let values = value
        .get("oneOf")
        .or_else(|| value.get("anyOf"))
        .or_else(|| value.get("enum"))?
        .as_array()?;
    if values.is_empty() || values.len() > 32 {
        return None;
    }
    let mut seen = HashSet::new();
    values
        .iter()
        .enumerate()
        .map(|(i, option)| {
            let key = text(
                if option.is_string() {
                    Some(option)
                } else {
                    option.get("const")
                },
                512,
            )?;
            if !seen.insert(key.clone()) {
                return None;
            }
            let label = text(option.get("title"), 512)
                .or_else(|| text(value.get("enumNames").and_then(|v| v.get(i)), 512))
                .unwrap_or_else(|| key.clone());
            Some(InputChoice {
                value: key,
                label,
                description: text(option.get("description"), 4096).unwrap_or_default(),
                preview: None,
            })
        })
        .collect()
}
/// Reject constraints we cannot render and validate; never silently weaken them.
pub fn form(params: &Value) -> Option<(String, Vec<InputField>)> {
    if params.to_string().len() > 65536 {
        return None;
    }
    if params.get("mode").and_then(Value::as_str).unwrap_or("form") != "form" {
        return None;
    }
    let title = text(params.get("message"), 8192)?;
    let schema = params.get("requestedSchema")?;
    if schema.get("type")?.as_str()? != "object" {
        return None;
    }
    let properties = schema.get("properties")?.as_object()?;
    if properties.len() > 16 {
        return None;
    }
    let required: Vec<&str> = match schema.get("required") {
        Some(v) => v
            .as_array()?
            .iter()
            .map(Value::as_str)
            .collect::<Option<_>>()?,
        None => vec![],
    };
    if required.iter().any(|id| !properties.contains_key(*id)) {
        return None;
    }
    let allowed = [
        "type",
        "properties",
        "required",
        "additionalProperties",
        "$schema",
        "title",
        "description",
        "_meta",
    ];
    if schema
        .as_object()?
        .keys()
        .any(|key| !allowed.contains(&key.as_str()))
    {
        return None;
    }
    let fields = properties
        .iter()
        .map(|(id, property)| {
            if id.is_empty()
                || id.len() > 128
                || ["__proto__", "constructor", "prototype"].contains(&id.as_str())
            {
                return None;
            }
            let allowed = [
                "type",
                "title",
                "description",
                "default",
                "enum",
                "enumNames",
                "oneOf",
                "items",
                "minLength",
                "maxLength",
                "minimum",
                "maximum",
                "minItems",
                "maxItems",
                "_meta",
            ];
            if property
                .as_object()?
                .keys()
                .any(|key| !allowed.contains(&key.as_str()))
            {
                return None;
            }
            let (kind, options) = match property.get("type")?.as_str()? {
                "string" => {
                    if property.get("enum").is_some() || property.get("oneOf").is_some() {
                        (Kind::SingleSelect, choices(property)?)
                    } else {
                        (Kind::Text, vec![])
                    }
                }
                "array" => (Kind::MultiSelect, choices(property.get("items")?)?),
                "boolean" => (Kind::Boolean, vec![]),
                "number" => (Kind::Number, vec![]),
                "integer" => (Kind::Integer, vec![]),
                _ => return None,
            };
            for key in ["minLength", "maxLength", "minItems", "maxItems"] {
                if property.get(key).is_some() && bound(property.get(key)).is_none() {
                    return None;
                }
            }
            for key in ["minimum", "maximum"] {
                if property.get(key).is_some()
                    && property.get(key).and_then(Value::as_f64).is_none()
                {
                    return None;
                }
            }
            let min_length = bound(property.get("minLength"));
            let max_length = bound(property.get("maxLength"));
            if min_length.is_some_and(|n| n > 4096) || max_length.is_some_and(|n| n > 4096) {
                return None;
            }
            Some(InputField {
                id: id.clone(),
                label: text(property.get("title"), 1024).unwrap_or_else(|| id.clone()),
                description: text(property.get("description"), 8192).unwrap_or_default(),
                kind,
                required: required.contains(&id.as_str()),
                choices: options,
                minimum: property.get("minimum").and_then(Value::as_f64),
                maximum: property.get("maximum").and_then(Value::as_f64),
                min_length,
                max_length,
                alternative_to: property
                    .pointer("/_meta/_askUserQuestionCustomAnswer/questionId")
                    .and_then(Value::as_str)
                    .filter(|_| {
                        property
                            .pointer("/_meta/_askUserQuestionCustomAnswer/isCustomAnswer")
                            .and_then(Value::as_bool)
                            == Some(true)
                    })
                    .map(str::to_owned),
                min_items: bound(property.get("minItems")),
                max_items: bound(property.get("maxItems")),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    if fields.iter().any(|f| {
        f.alternative_to.as_ref().is_some_and(|id| {
            f.kind != Kind::Text
                || !fields.iter().any(|primary| {
                    &primary.id == id
                        && primary.alternative_to.is_none()
                        && matches!(primary.kind, Kind::SingleSelect | Kind::MultiSelect)
                })
        })
    }) {
        return None;
    }
    Some((title, fields))
}
/// The longest reply in the person's own words Muse Code takes.
pub const CLARIFICATION_LIMIT: usize = 500;

/// A reply in the person's own words: offered, accepted with no answers, not
/// empty, and within Muse Code's limit.
fn valid_clarification(offered: bool, response: &UserInputResponse, words: &str) -> bool {
    offered
        && response.action == Action::Accept
        && response.values.is_empty()
        && !words.trim().is_empty()
        && words.chars().count() <= CLARIFICATION_LIMIT
}

pub fn valid_response(fields: &[InputField], response: &UserInputResponse) -> bool {
    if response.action != Action::Accept {
        return response.values.is_empty();
    }
    if response.values.len() > fields.len()
        || response
            .values
            .keys()
            .any(|id| !fields.iter().any(|f| &f.id == id))
    {
        return false;
    }
    fields.iter().all(|field| {
        if fields.iter().any(|alternative| {
            alternative.alternative_to.as_deref() == Some(field.id.as_str())
                && response
                    .values
                    .get(&alternative.id)
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
        }) {
            return true;
        }
        let Some(value) = response.values.get(&field.id) else {
            return !field.required;
        };
        match field.kind {
            Kind::Text => value.as_str().is_some_and(|v| {
                v.len() <= 16384
                    && v.chars().count() <= field.max_length.unwrap_or(4096)
                    && v.chars().count() >= field.min_length.unwrap_or(0)
                    && (!field.required || !v.trim().is_empty())
            }),
            Kind::SingleSelect => value
                .as_str()
                .is_some_and(|v| field.choices.iter().any(|o| o.value == v)),
            Kind::MultiSelect => value.as_array().is_some_and(|values| {
                values.len() <= field.max_items.unwrap_or(32)
                    && values.len() >= field.min_items.unwrap_or(usize::from(field.required))
                    && values.iter().enumerate().all(|(i, v)| {
                        !values[..i].contains(v)
                            && v.as_str()
                                .is_some_and(|s| field.choices.iter().any(|o| o.value == s))
                    })
            }),
            Kind::Boolean => value.is_boolean(),
            Kind::Number | Kind::Integer => value.as_f64().is_some_and(|n| {
                n.is_finite()
                    && (field.kind != Kind::Integer || n.fract() == 0.0)
                    && field.minimum.is_none_or(|m| n >= m)
                    && field.maximum.is_none_or(|m| n <= m)
            }),
        }
    })
}
/// Convert the two native question catalogs into the same bounded form.
pub fn questions(params: &Value, claude: bool) -> Option<(String, Vec<InputField>)> {
    let questions = params.get("questions")?.as_array()?;
    if questions.is_empty() || questions.len() > 4 {
        return None;
    }
    let mut properties = serde_json::Map::new();
    for (index, question) in questions.iter().enumerate() {
        if question.get("isSecret").and_then(Value::as_bool) == Some(true) {
            return None;
        }
        let id = if claude {
            format!("question_{index}")
        } else {
            text(question.get("id"), 100)?
        };
        let options = question
            .get("options")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let options = options.iter().map(|option| Some(json!({"const":text(option.get("label"),512)?,"title":text(option.get("label"),512)?,"description":text(option.get("description"),4096).unwrap_or_default()}))).collect::<Option<Vec<_>>>()?;
        let mut field = json!({"type":"string", "title":text(question.get("header"),1024).unwrap_or_default(), "description":text(question.get("question"),8192)?});
        let has_options = !options.is_empty();
        if has_options {
            if question.get("multiSelect").and_then(Value::as_bool) == Some(true) {
                field["type"] = json!("array");
                field["items"] = json!({"anyOf":options});
            } else {
                field["oneOf"] = json!(options);
            }
        }
        if properties.insert(id.clone(), field).is_some() {
            return None;
        }
        if (claude || question.get("isOther").and_then(Value::as_bool) == Some(true))
            && has_options
            && properties.insert(
                format!("{id}_custom"),
                json!({"type":"string","title":"Other","description":"Your own answer", "_meta":{"_askUserQuestionCustomAnswer":{"questionId":id,"isCustomAnswer":true}}}),
            ).is_some()
        {
            return None;
        }
    }
    form(
        &json!({"mode":"form","message":"","requestedSchema":{"type":"object","properties":properties}}),
    )
}
pub fn answer_map(params: &Value, response: &UserInputResponse, claude: bool) -> Value {
    let mut result = serde_json::Map::new();
    if response.action != Action::Accept {
        return Value::Object(result);
    }
    for (index, question) in params
        .get("questions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let id = if claude {
            format!("question_{index}")
        } else {
            question
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let custom = response
            .values
            .get(&format!("{id}_custom"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty());
        let values: Vec<String> = if let Some(custom) = custom {
            vec![custom.to_owned()]
        } else {
            match response.values.get(&id) {
                Some(Value::String(s)) if !s.is_empty() => vec![s.clone()],
                Some(Value::Array(values)) => values
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
                _ => vec![],
            }
        };
        if values.is_empty() {
            continue;
        }
        if claude {
            result.insert(
                question
                    .get("question")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                json!(values.join(", ")),
            );
        } else {
            result.insert(id, json!({"answers":values}));
        }
    }
    Value::Object(result)
}

pub fn muse_questions(params: &Value) -> Option<(String, Vec<InputField>)> {
    let mut normalized = params.clone();
    for question in normalized.get_mut("questions")?.as_array_mut()? {
        let mode = question.pointer("/selection/mode")?.as_str()?;
        if !["single", "multiple"].contains(&mode) {
            return None;
        }
        question["multiSelect"] = json!(mode == "multiple");
        question["isOther"] = json!(true);
    }
    let (title, mut fields) = questions(&normalized, false)?;
    for field in &mut fields {
        if field.alternative_to.is_some() {
            field.max_length = Some(500);
        } else {
            let question = params["questions"]
                .as_array()?
                .iter()
                .find(|q| q["id"].as_str() == Some(&field.id))?;
            field.required = true;
            if field.kind == Kind::MultiSelect {
                field.min_items =
                    Some(bound(question.pointer("/selection/minSelections")).unwrap_or(1));
                field.max_items = Some(
                    bound(question.pointer("/selection/maxSelections"))
                        .unwrap_or(field.choices.len()),
                );
                if field.min_items? > field.max_items? || field.max_items? > field.choices.len() {
                    return None;
                }
            }
            if field.kind == Kind::Text {
                field.max_length = Some(500);
            }
        }
    }
    Some((title, fields))
}
pub fn muse_answers(params: &Value, response: &UserInputResponse) -> Option<Value> {
    if response.action != Action::Accept {
        return None;
    }
    let mut answers = Vec::new();
    for question in params.get("questions")?.as_array()? {
        let id = question.get("id")?.as_str()?;
        let answer = if let Some(custom) = response
            .values
            .get(&format!("{id}_custom"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            json!({"questionId":id,"freeText":custom})
        } else {
            let value = response.values.get(id)?;
            if value.is_array() {
                json!({"questionId":id,"selectedLabels":value})
            } else if question.get("options")?.as_array()?.is_empty() {
                json!({"questionId":id,"freeText":value})
            } else {
                json!({"questionId":id,"selectedLabel":value})
            }
        };
        answers.push(answer);
    }
    Some(json!(answers))
}
#[cfg(test)]
mod tests {
    use super::*;
    use synchord_protocol::{RpcInbound, connect_rpc};
    fn fixture() -> Value {
        json!({"mode":"form","message":"Choose a format","requestedSchema":{"type":"object","properties":{"format":{"type":"string","oneOf":[{"const":"summary","title":"Summary"},{"const":"detail","title":"Detail"}]},"count":{"type":"integer","minimum":1,"maximum":3}},"required":["format"]}})
    }
    #[test]
    fn phone_broker_validation_agrees_with_rust() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/phone-input-validation.json"
        ))
        .unwrap();
        let fields: Vec<InputField> = serde_json::from_value(fixture["fields"].clone()).unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let response: UserInputResponse =
                serde_json::from_value(case["response"].clone()).unwrap();
            let valid = match &response.clarification {
                Some(words) => {
                    valid_clarification(case["clarifies"].as_bool().unwrap(), &response, words)
                }
                None => valid_response(&fields, &response),
            };
            assert_eq!(valid, case["valid"].as_bool().unwrap(), "{case}");
        }
    }
    #[test]
    fn form_validation_enforces_choices_required_bounds_and_decline() {
        let (_, fields) = form(&fixture()).unwrap();
        for (values, valid) in [
            (json!({}), false),
            (json!({"format":"summary"}), true),
            (json!({"format":"other"}), false),
            (json!({"format":"detail","count":2}), true),
            (json!({"format":"detail","count":2.5}), false),
            (json!({"format":"detail","count":4}), false),
            (json!({"format":"detail","injected":true}), false),
        ] {
            let response = UserInputResponse {
                action: Action::Accept,
                values: serde_json::from_value(values).unwrap(),
                clarification: None,
            };
            assert_eq!(valid_response(&fields, &response), valid);
        }
        assert!(valid_response(&fields, &cancelled()));
        let mut response = cancelled();
        response.values.insert("format".into(), json!("summary"));
        assert!(!valid_response(&fields, &response));
    }
    #[test]
    fn unsupported_forms_and_oversized_catalogs_are_refused() {
        for patch in [
            json!({"type":"object","properties":{}}),
            json!({"type":"string","pattern":"secret.*"}),
            json!({"type":"string","format":"password"}),
            json!({"type":"string","minLength":"bad"}),
        ] {
            let mut v = fixture();
            v["requestedSchema"]["properties"]["format"] = patch;
            assert!(form(&v).is_none());
        }
        let mut v = fixture();
        v["mode"] = json!("url");
        assert!(form(&v).is_none());
        let mut v = fixture();
        v["message"] = json!("x".repeat(65537));
        assert!(form(&v).is_none());
    }
    #[test]
    fn vendor_answers_preserve_custom_and_multi_select_semantics() {
        for claude in [false, true] {
            let q = json!({"questions":[{"id":"style","header":"Style","question":"Which style?","isOther":true,"multiSelect":true,"options":[{"label":"A"},{"label":"B"}]}]});
            let (_, fields) = questions(&q, claude).unwrap();
            let id = if claude { "question_0" } else { "style" };
            let response = UserInputResponse {
                action: Action::Accept,
                values: BTreeMap::from([
                    (id.into(), json!(["A", "B"])),
                    (format!("{id}_custom"), json!("C")),
                ]),
                clarification: None,
            };
            assert!(valid_response(&fields, &response));
            assert_eq!(
                answer_map(&q, &response, claude),
                if claude {
                    json!({"Which style?":"C"})
                } else {
                    json!({"style":{"answers":["C"]}})
                }
            );
            assert_eq!(answer_map(&q, &cancelled(), claude), json!({}));
        }
    }
    #[test]
    fn muse_requires_every_answer_and_limits_custom_text_without_id_collisions() {
        let question = json!({"questions":[{"id":"style_custom","header":"Style","question":"Which?","selection":{"mode":"multiple","minSelections":1,"maxSelections":2},"options":[{"label":"A"},{"label":"B"}]}]});
        let (_, fields) = muse_questions(&question).unwrap();
        for (values, valid) in [
            (json!({}), false),
            (json!({"style_custom":["A","B"]}), true),
            (json!({"style_custom":["A","A"]}), false),
            (json!({"style_custom_custom":"C"}), true),
            (json!({"style_custom_custom":"x".repeat(501)}), false),
        ] {
            let response = UserInputResponse {
                action: Action::Accept,
                values: serde_json::from_value(values).unwrap(),
                clarification: None,
            };
            assert_eq!(valid_response(&fields, &response), valid);
        }
        let response = UserInputResponse {
            action: Action::Accept,
            values: BTreeMap::from([("style_custom_custom".into(), json!("C"))]),
            clarification: None,
        };
        assert_eq!(
            muse_answers(&question, &response),
            Some(json!([{"questionId":"style_custom","freeText":"C"}]))
        );
        let mut collision = question.clone();
        let mut next = question["questions"][0].clone();
        next["id"] = json!("style_custom_custom");
        collision["questions"].as_array_mut().unwrap().push(next);
        assert!(muse_questions(&collision).is_none());
    }
    #[tokio::test]
    async fn dropping_an_sdk_callback_dismisses_the_desktop_wait() {
        let inputs = Inputs::default();
        let turn = TurnId::new();
        inputs.begin(turn.clone()).await;
        let pending = inputs
            .prepare("drop".into(), SessionId::new(), turn, "Test".into(), vec![])
            .await
            .unwrap();
        let (a, b) = tokio::io::duplex(16384);
        let (ar, aw) = tokio::io::split(a);
        let (br, bw) = tokio::io::split(b);
        let (agent, _) = connect_rpc(ar, aw);
        let (_desktop, mut inbox) = connect_rpc(br, bw);
        let owned = inputs.clone();
        let task = tokio::spawn(async move { owned.ask(&agent, pending).await });
        assert!(matches!(inbox.recv().await, Some(RpcInbound::Request(_))));
        task.abort();
        let _ = task.await;
        let Some(RpcInbound::Notification(n)) =
            tokio::time::timeout(std::time::Duration::from_secs(1), inbox.recv())
                .await
                .unwrap()
        else {
            panic!("dismiss")
        };
        assert_eq!(n.method, "input.dismiss");
        assert!(inputs.0.lock().await.pending.is_empty());
    }
    #[tokio::test]
    async fn cancellation_wins_before_delivery_and_reused_ids_keep_their_owner() {
        let inputs = Inputs::default();
        let turn = TurnId::new();
        let session = SessionId::new();
        inputs.begin(turn.clone()).await;
        let first = inputs
            .prepare(
                "same".into(),
                session.clone(),
                turn.clone(),
                "First".into(),
                vec![],
            )
            .await
            .unwrap();
        inputs.cancel_all().await;
        assert!(
            inputs
                .prepare(
                    "late".into(),
                    session.clone(),
                    turn.clone(),
                    "Late".into(),
                    vec![]
                )
                .await
                .is_none()
        );
        let next = TurnId::new();
        inputs.begin(next.clone()).await;
        let second = inputs
            .prepare("same".into(), session, next, "Second".into(), vec![])
            .await
            .unwrap();
        let (a, b) = tokio::io::duplex(16384);
        let (ar, aw) = tokio::io::split(a);
        let (br, bw) = tokio::io::split(b);
        let (agent, _) = connect_rpc(ar, aw);
        let (_desktop, mut inbox) = connect_rpc(br, bw);
        assert_eq!(inputs.ask(&agent, first).await.action, Action::Cancel);
        assert_eq!(inputs.0.lock().await.pending.len(), 1);
        assert!(matches!(
            inbox.recv().await,
            Some(RpcInbound::Notification(_))
        ));
        inputs.cancel_all().await;
        assert_eq!(inputs.ask(&agent, second).await.action, Action::Cancel);
    }
    #[tokio::test]
    async fn real_reverse_rpc_accepts_only_valid_answers_and_dismisses() {
        let inputs = Inputs::default();
        let turn = TurnId::new();
        inputs.begin(turn.clone()).await;
        let (title, fields) = form(&fixture()).unwrap();
        let pending = inputs
            .prepare("1".into(), SessionId::new(), turn, title, fields)
            .await
            .unwrap();
        let (a, b) = tokio::io::duplex(65536);
        let (ar, aw) = tokio::io::split(a);
        let (br, bw) = tokio::io::split(b);
        let (agent, _) = connect_rpc(ar, aw);
        let (desktop, mut inbox) = connect_rpc(br, bw);
        let task = tokio::spawn(async move { inputs.ask(&agent, pending).await });
        let RpcInbound::Request(request) = inbox.recv().await.unwrap() else {
            panic!("input request")
        };
        assert_eq!(request.method, "input.request");
        desktop
            .respond_success(
                request.id,
                json!({"action":"accept","values":{"format":"summary"}}),
            )
            .await
            .unwrap();
        assert_eq!(task.await.unwrap().values["format"], json!("summary"));
        let RpcInbound::Notification(n) = inbox.recv().await.unwrap() else {
            panic!("dismiss")
        };
        assert_eq!(n.method, "input.dismiss");
    }

    #[test]
    fn an_mcp_page_is_shown_only_when_it_is_safe_to_open() {
        let page = |url: &str| {
            elicitation(&json!({"mode":"url","message":"Sign in","url":url,"elicitationId":"e"}))
        };
        let asked = page("https://example.com/login?x=1").unwrap();
        assert_eq!(asked.title, "Sign in");
        assert!(asked.fields.is_empty());
        assert_eq!(asked.url.as_deref(), Some("https://example.com/login?x=1"));
        for refused in [
            "http://example.com",
            "javascript:alert(1)",
            "https://a b",
            "file:///etc/passwd",
        ] {
            assert!(page(refused).is_none(), "{refused}");
        }
        // A form stays a form.
        let form = elicitation(&json!({"mode":"form","message":"Pick","requestedSchema":{"type":"object","properties":{"x":{"type":"string"}}}})).unwrap();
        assert!(form.url.is_none());
        assert_eq!(form.fields.len(), 1);
    }
}
