//! Grok Build's questions (`_x.ai/ask_user_question`).
//!
//! Measured 2026-11-16 on Windows `grok 1.0.70`: `ask_user_question` does not
//! use `elicitation/create`. The shell asks the client with this method and
//! waits. Answering method-not-found fails the tool ("Failed to reach the
//! client for user question"). The questions carry no id. An accepted answer
//! is `{outcome: "accepted", answers: {<question text>: [<labels>]}}`. A typed
//! answer is `["Other"]` with the text in `annotations[<question>].notes`.
//! Dismissing is `{outcome: "cancelled"}`, and that completes the tool.
//! On 1.0.77 a single-choice question sends `multiSelect: null`. That is the
//! same as leaving the field out. Plan mode's Skip interview is the dialog's
//! Skip (`decline` → `{outcome: "skip_interview"}`). Chat about this is an
//! accept with no selected option and a clarification
//! (`{outcome: "chat_about_this"}`; the typed words are not forwarded).
//! Cancel stays `{outcome: "cancelled"}`. Outside plan mode, decline is still
//! that dismiss.

use std::collections::HashSet;

use serde_json::{Map, Value, json};
use synchord_protocol::{
    InputChoice, InputField, InputFieldKind, RpcRequest, UserInputAction, UserInputResponse,
};

use super::AcpSession;

pub(super) const METHOD: &str = "_x.ai/ask_user_question";
const MAX_QUESTIONS: usize = 4;
const MAX_OPTIONS: usize = 32;

/// The dialog, or nothing when the catalog cannot be shown as sent.
pub(super) fn form(params: &Value) -> Option<(String, Vec<InputField>)> {
    if !mode_ok(params) {
        return None;
    }
    let questions = params.get("questions")?.as_array()?;
    if questions.is_empty() || questions.len() > MAX_QUESTIONS {
        return None;
    }
    let mut seen_text = HashSet::new();
    let mut fields = Vec::new();
    for (index, question) in questions.iter().enumerate() {
        let asked = line(question.get("question"), 8_192)?;
        if !seen_text.insert(asked.clone()) {
            return None;
        }
        let multi = flag(question, "multiSelect", "multi_select")?;
        let options = question.get("options")?.as_array()?;
        if options.is_empty() || options.len() > MAX_OPTIONS {
            return None;
        }
        let mut seen_label = HashSet::new();
        let mut choices = Vec::new();
        for option in options {
            let label = line(option.get("label"), 512)?;
            if !seen_label.insert(label.clone()) {
                return None;
            }
            choices.push(InputChoice {
                value: label.clone(),
                label,
                description: line(option.get("description"), 4_096).unwrap_or_default(),
                preview: line(option.get("preview"), 8_192),
            });
        }
        let id = format!("question_{index}");
        fields.push(InputField {
            id: id.clone(),
            label: crate::tool_text::truncate_line(&asked, 1_024),
            description: String::new(),
            kind: if multi {
                InputFieldKind::MultiSelect
            } else {
                InputFieldKind::SingleSelect
            },
            required: true,
            choices,
            minimum: None,
            maximum: None,
            min_length: None,
            max_length: None,
            alternative_to: None,
            min_items: None,
            max_items: None,
        });
        fields.push(InputField {
            id: format!("{id}_custom"),
            label: "Other".to_owned(),
            description: "Your own answer".to_owned(),
            kind: InputFieldKind::Text,
            required: false,
            choices: Vec::new(),
            minimum: None,
            maximum: None,
            min_length: None,
            max_length: Some(4_096),
            alternative_to: Some(id),
            min_items: None,
            max_items: None,
        });
    }
    let title = if questions.len() == 1 {
        fields[0].label.clone()
    } else {
        "Questions".to_owned()
    };
    Some((title, fields))
}

/// What Grok's shell deserializes. A dismiss is `cancelled`, not an error.
///
/// Measured on WSL `grok 1.0.77`: plan mode's Skip interview is
/// `{outcome: "skip_interview"}` and Grok stops asking and finishes from
/// what it has. Chat about this is `{outcome: "chat_about_this"}` and Grok
/// asks, in the next message, what to clarify. Neither carries the person's
/// paragraph. Decline is the dialog's Skip button; cancel stays a dismiss.
pub(super) fn reply(params: &Value, response: &UserInputResponse) -> Value {
    if response.action != UserInputAction::Accept {
        if response.action == UserInputAction::Decline && plan_mode(params) {
            return json!({"outcome": "skip_interview"});
        }
        return json!({"outcome": "cancelled"});
    }
    if plan_mode(params)
        && response.values.is_empty()
        && response
            .clarification
            .as_ref()
            .is_some_and(|text| !text.trim().is_empty())
    {
        return json!({"outcome": "chat_about_this"});
    }
    let Some(questions) = params.get("questions").and_then(Value::as_array) else {
        return json!({"outcome": "cancelled"});
    };
    let mut answers = Map::new();
    let mut annotations = Map::new();
    for (index, question) in questions.iter().enumerate() {
        let Some(asked) = question.get("question").and_then(Value::as_str) else {
            continue;
        };
        let id = format!("question_{index}");
        let notes = response
            .values
            .get(&format!("{id}_custom"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        let allowed: HashSet<&str> = question
            .get("options")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|option| option.get("label").and_then(Value::as_str))
            .collect();
        let selected: Vec<String> = match response.values.get(&id) {
            Some(Value::String(label)) if allowed.contains(label.as_str()) => vec![label.clone()],
            Some(Value::Array(labels)) => labels
                .iter()
                .filter_map(Value::as_str)
                .filter(|label| allowed.contains(label))
                .map(str::to_owned)
                .collect(),
            _ => Vec::new(),
        };
        let labels = if selected.is_empty() {
            if notes.is_some() {
                vec!["Other".to_owned()]
            } else {
                continue;
            }
        } else {
            selected
        };
        let mut note = Map::new();
        if labels.len() == 1
            && labels[0] != "Other"
            && let Some(preview) = preview_of(question, &labels[0])
        {
            note.insert("preview".to_owned(), json!(preview));
        }
        if let Some(notes) = notes {
            note.insert("notes".to_owned(), json!(notes));
        }
        if !note.is_empty() {
            annotations.insert(asked.to_owned(), Value::Object(note));
        }
        answers.insert(asked.to_owned(), json!(labels));
    }
    if answers.is_empty() {
        return json!({"outcome": "cancelled"});
    }
    let mut body = json!({"outcome": "accepted", "answers": answers});
    if !annotations.is_empty() {
        body["annotations"] = Value::Object(annotations);
    }
    body
}

fn preview_of(question: &Value, label: &str) -> Option<String> {
    question
        .get("options")
        .and_then(Value::as_array)?
        .iter()
        .find(|option| option.get("label").and_then(Value::as_str) == Some(label))
        .and_then(|option| line(option.get("preview"), 8_192))
}

fn plan_mode(params: &Value) -> bool {
    params.get("mode").and_then(Value::as_str) == Some("plan")
}

fn mode_ok(params: &Value) -> bool {
    match params.get("mode") {
        None => true,
        Some(Value::String(mode)) => mode == "default" || mode == "plan",
        Some(_) => false,
    }
}

/// Missing or JSON null is false. Anything else that is not a boolean
/// cannot be shown. 1.0.77 sends `multiSelect: null` for one choice.
fn flag(question: &Value, camel: &str, snake: &str) -> Option<bool> {
    match question.get(camel).or_else(|| question.get(snake)) {
        None | Some(Value::Null) => Some(false),
        Some(Value::Bool(value)) => Some(*value),
        Some(_) => None,
    }
}

fn line(value: Option<&Value>, max: usize) -> Option<String> {
    let text = value?.as_str()?;
    if text.is_empty()
        || text.len() > max
        || text.chars().any(char::is_control)
        || text.trim().is_empty()
    {
        return None;
    }
    Some(text.to_owned())
}

impl AcpSession {
    /// Ask, off the inbox loop, and answer Grok with its own envelope.
    pub(super) async fn grok_ask_user_question(&self, request: RpcRequest) {
        let ours = request.params.get("sessionId").and_then(Value::as_str)
            == Some(self.acp_session_id.as_ref());
        if !ours {
            let _ = self
                .acp
                .respond_error(
                    request.id,
                    -32602,
                    "This question is for a different Grok Build session".to_owned(),
                )
                .await;
            return;
        }
        let Some((title, fields)) = form(&request.params) else {
            let _ = self
                .acp
                .respond_error(
                    request.id,
                    -32602,
                    "Synchord could not show this question".to_owned(),
                )
                .await;
            return;
        };
        let turn = self.current_turn.lock().await.clone();
        let plan = plan_mode(&request.params);
        let pending = match turn {
            Some(turn) => self
                .inputs
                .prepare(
                    serde_json::to_string(&request.id).unwrap_or_default(),
                    self.id().await,
                    turn,
                    title,
                    fields,
                )
                .await
                .map(|pending| if plan { pending.clarifiable() } else { pending }),
            None => None,
        };
        let Some(pending) = pending else {
            let _ = self
                .acp
                .respond_success(request.id, json!({"outcome": "cancelled"}))
                .await;
            return;
        };
        let params = request.params.clone();
        let session = self.clone();
        tokio::spawn(async move {
            let response = session.inputs.ask(&session.desktop, pending).await;
            let _ = session
                .acp
                .respond_success(request.id, reply(&params, &response))
                .await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn letter() -> Value {
        json!({
            "sessionId": "sess",
            "toolCallId": "call-1",
            "mode": "default",
            "questions": [{
                "multiSelect": false,
                "question": "Which letter?",
                "options": [
                    {"label": "A", "description": "Letter A", "preview": "sketch"},
                    {"label": "B", "description": "Letter B"}
                ]
            }]
        })
    }

    fn accept(values: Value) -> UserInputResponse {
        UserInputResponse {
            action: UserInputAction::Accept,
            values: serde_json::from_value(values).unwrap(),
            clarification: None,
        }
    }

    #[test]
    fn the_live_letter_question_accepts_one_label() {
        let params = letter();
        let (title, fields) = form(&params).unwrap();
        assert_eq!(title, "Which letter?");
        assert_eq!(fields[0].id, "question_0");
        assert_eq!(fields[0].kind, InputFieldKind::SingleSelect);
        assert_eq!(fields[0].choices[0].value, "A");
        assert_eq!(fields[0].choices[0].preview.as_deref(), Some("sketch"));
        assert_eq!(fields[0].choices[1].preview, None);
        assert_eq!(fields[1].alternative_to.as_deref(), Some("question_0"));
        let response = accept(json!({"question_0": "A"}));
        assert!(crate::user_input::valid_response(&fields, &response));
        assert_eq!(
            reply(&params, &response),
            json!({
                "outcome": "accepted",
                "answers": {"Which letter?": ["A"]},
                "annotations": {"Which letter?": {"preview": "sketch"}}
            })
        );
    }

    #[test]
    fn a_typed_answer_is_other_with_notes() {
        let params = letter();
        let (_, fields) = form(&params).unwrap();
        let response = accept(json!({"question_0_custom": " C "}));
        assert!(crate::user_input::valid_response(&fields, &response));
        assert_eq!(
            reply(&params, &response),
            json!({
                "outcome": "accepted",
                "answers": {"Which letter?": ["Other"]},
                "annotations": {"Which letter?": {"notes": "C"}}
            })
        );
    }

    #[test]
    fn several_labels_stay_a_list_and_notes_stay_beside_them() {
        let params = json!({
            "questions": [{
                "question": "Which?",
                "multi_select": true,
                "options": [{"label": "A", "description": ""}, {"label": "B", "description": "Bee"}]
            }]
        });
        let (title, fields) = form(&params).unwrap();
        assert_eq!(title, "Which?");
        assert_eq!(fields[0].kind, InputFieldKind::MultiSelect);
        let response = accept(json!({"question_0": ["B", "A"], "question_0_custom": "also"}));
        assert!(crate::user_input::valid_response(&fields, &response));
        assert_eq!(
            reply(&params, &response),
            json!({
                "outcome": "accepted",
                "answers": {"Which?": ["B", "A"]},
                "annotations": {"Which?": {"notes": "also"}}
            })
        );
    }

    #[test]
    fn two_questions_use_their_own_text_as_the_key() {
        let params = json!({
            "mode": "plan",
            "questions": [
                {"question": "First?", "options": [{"label": "A", "description": "Ay"}]},
                {"question": "Second?", "options": [{"label": "B", "description": "Bee"}]}
            ]
        });
        let (title, fields) = form(&params).unwrap();
        assert_eq!(title, "Questions");
        assert_eq!(fields[2].id, "question_1");
        let response = accept(json!({"question_0": "A", "question_1": "B"}));
        assert_eq!(
            reply(&params, &response),
            json!({"outcome": "accepted", "answers": {"First?": ["A"], "Second?": ["B"]}})
        );
    }

    #[test]
    fn plan_mode_skip_and_chat_are_not_a_dismiss() {
        let mut params = letter();
        params["mode"] = json!("plan");
        let decline = UserInputResponse {
            action: UserInputAction::Decline,
            values: Default::default(),
            clarification: None,
        };
        assert_eq!(
            reply(&params, &decline),
            json!({"outcome": "skip_interview"})
        );
        let cancel = UserInputResponse {
            action: UserInputAction::Cancel,
            values: Default::default(),
            clarification: None,
        };
        assert_eq!(reply(&params, &cancel), json!({"outcome": "cancelled"}));
        let chat = UserInputResponse {
            action: UserInputAction::Accept,
            values: Default::default(),
            clarification: Some("Talk about A.".to_owned()),
        };
        assert_eq!(reply(&params, &chat), json!({"outcome": "chat_about_this"}));
        assert_eq!(
            reply(&letter(), &decline),
            json!({"outcome": "cancelled"}),
            "outside plan mode the Skip button is still a dismiss"
        );
    }

    #[test]
    fn decline_and_cancel_are_a_completed_dismiss() {
        let params = letter();
        for action in [UserInputAction::Decline, UserInputAction::Cancel] {
            let response = UserInputResponse {
                action,
                values: Default::default(),
                clarification: None,
            };
            assert_eq!(reply(&params, &response), json!({"outcome": "cancelled"}));
        }
    }

    #[test]
    fn a_catalog_that_cannot_be_shown_is_refused() {
        let mut params = letter();
        let again = params["questions"][0].clone();
        params["questions"].as_array_mut().unwrap().push(again);
        assert!(form(&params).is_none(), "duplicate question text");
        for patch in [
            json!({"mode": "interview"}),
            json!({"questions": []}),
            json!({"questions": [{"question": "Q?", "multiSelect": "yes", "options": [{"label": "A", "description": "Ay"}]}]}),
            json!({"questions": [{"question": "Q?", "options": []}]}),
            json!({"questions": [{"question": "bad\u{0000}", "options": [{"label": "A", "description": "Ay"}]}]}),
        ] {
            assert!(form(&patch).is_none(), "{patch}");
        }
        let mut many = letter();
        many["questions"] = json!([
            {"question": "1?", "options": [{"label": "A", "description": "Ay"}]},
            {"question": "2?", "options": [{"label": "A", "description": "Ay"}]},
            {"question": "3?", "options": [{"label": "A", "description": "Ay"}]},
            {"question": "4?", "options": [{"label": "A", "description": "Ay"}]},
            {"question": "5?", "options": [{"label": "A", "description": "Ay"}]}
        ]);
        assert!(form(&many).is_none());
        let mut bare = letter();
        bare.as_object_mut().unwrap().remove("mode");
        assert!(form(&bare).is_some());
    }

    #[test]
    fn a_null_multi_select_is_one_choice() {
        let params = json!({
            "sessionId": "sess",
            "toolCallId": "call-1",
            "mode": "default",
            "questions": [{
                "question": "Which letter?",
                "multiSelect": null,
                "options": [
                    {"label": "A", "description": "Letter A"},
                    {"label": "B", "description": "Letter B"}
                ]
            }]
        });
        let (title, fields) = form(&params).unwrap();
        assert_eq!(title, "Which letter?");
        assert_eq!(fields[0].kind, InputFieldKind::SingleSelect);
        assert_eq!(
            reply(&params, &accept(json!({"question_0": "A"}))),
            json!({"outcome": "accepted", "answers": {"Which letter?": ["A"]}})
        );
    }
}
