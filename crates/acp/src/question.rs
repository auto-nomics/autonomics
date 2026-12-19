use serde_json::{Value, json};

use crate::types::{
    AgentQuestion, PendingPermission, PermissionDecision, QuestionChoice, QuestionField,
    QuestionFieldKind,
};

pub(crate) fn parse_form(
    params: &Value,
    request_id: String,
    session_id: String,
    created_at: i64,
) -> Option<PendingPermission> {
    if params["mode"] != "form"
        || params["_meta"].as_object().is_some_and(|meta| {
            meta.keys()
                .any(|key| key.starts_with("cognition.ai/cloudSetup"))
        })
    {
        return None;
    }
    let schema = &params["requestedSchema"];
    if !schema["type"].is_null() && schema["type"] != "object" {
        return None;
    }
    let properties = schema["properties"].as_object()?;
    let required = match schema.get("required") {
        Some(required) if !required.is_null() => required.as_array()?.as_slice(),
        _ => &[],
    };
    if properties.is_empty()
        || properties.len() > 24
        || required
            .iter()
            .any(|key| !key.as_str().is_some_and(|key| properties.contains_key(key)))
    {
        return None;
    }
    let mut fields = properties
        .iter()
        .map(|(key, field)| parse_field(key, field, required.iter().any(|name| name == key)))
        .collect::<Option<Vec<_>>>()?;
    for field in &mut fields {
        if field
            .default
            .as_ref()
            .is_some_and(|value| !field.accepts(value))
        {
            field.default = None;
        }
    }
    Some(pending_question(
        params,
        request_id,
        session_id,
        created_at,
        params["message"].as_str()?,
        fields,
    ))
}

fn pending_question(
    params: &Value,
    request_id: String,
    session_id: String,
    created_at: i64,
    title: &str,
    fields: Vec<QuestionField>,
) -> PendingPermission {
    PendingPermission {
        request_id,
        session_id,
        turn_id: None,
        tool_call_id: params["toolCallId"].as_str().map(str::to_owned),
        title: title.to_owned(),
        kind: Some("question".into()),
        locations: Vec::new(),
        raw_input: None,
        options: Vec::new(),
        question: Some(AgentQuestion { fields }),
        question_source: None,
        created_at,
    }
}

fn parse_field(key: &str, field: &Value, required: bool) -> Option<QuestionField> {
    use QuestionFieldKind as Kind;
    let kind = match field["type"].as_str()? {
        "string" => Kind::String,
        "boolean" => Kind::Boolean,
        "number" => Kind::Number,
        "integer" => Kind::Integer,
        "array" => Kind::Array,
        _ => return None,
    };
    let choices = match &kind {
        Kind::String => parse_choices(field, "oneOf")?,
        Kind::Array => {
            let choices = parse_choices(&field["items"], "anyOf")?;
            if choices.is_empty() {
                return None;
            }
            choices
        }
        _ => Vec::new(),
    };
    let secret = field
        .pointer("/_meta/codex/isSecret")
        .and_then(Value::as_bool)
        == Some(true);
    Some(QuestionField {
        key: key.to_owned(),
        label: field["title"]
            .as_str()
            .filter(|title| !title.is_empty())
            .unwrap_or(key)
            .to_owned(),
        description: field["description"].as_str().map(str::to_owned),
        kind,
        choices,
        required,
        secret,
        default: (!secret)
            .then(|| field["default"].clone())
            .filter(|value| !value.is_null()),
        min_length: field["minLength"].as_u64(),
        max_length: field["maxLength"].as_u64(),
        minimum: field["minimum"].as_f64(),
        maximum: field["maximum"].as_f64(),
        min_items: field["minItems"].as_u64(),
        max_items: field["maxItems"].as_u64(),
    })
}

fn parse_choices(field: &Value, variant: &str) -> Option<Vec<QuestionChoice>> {
    let (choices, titled) = match (
        field.get(variant).filter(|value| !value.is_null()),
        field.get("enum").filter(|value| !value.is_null()),
    ) {
        (Some(values), _) => (values.as_array()?, true),
        (_, Some(values)) => (values.as_array()?, false),
        _ => return Some(Vec::new()),
    };
    if choices.is_empty() || choices.len() > 64 {
        return None;
    }
    choices
        .iter()
        .map(|choice| {
            let value = if titled {
                choice["const"].as_str()?
            } else {
                choice.as_str()?
            };
            Some(QuestionChoice {
                value: value.to_owned(),
                label: choice["title"].as_str().unwrap_or(value).to_owned(),
                description: choice["description"].as_str().map(str::to_owned),
            })
        })
        .collect()
}

impl QuestionField {
    fn accepts(&self, value: &Value) -> bool {
        use QuestionFieldKind as Kind;
        let listed = |value: &str| self.choices.iter().any(|choice| choice.value == value);
        match self.kind {
            Kind::String => value.as_str().is_some_and(|text| {
                let len = text.chars().count() as u64;
                (self.choices.is_empty() || listed(text))
                    && self.min_length.is_none_or(|min| len >= min)
                    && self.max_length.is_none_or(|max| len <= max)
            }),
            Kind::Boolean => value.is_boolean(),
            Kind::Number | Kind::Integer => value.as_f64().is_some_and(|number| {
                (matches!(self.kind, Kind::Number) || number.fract() == 0.0)
                    && self.minimum.is_none_or(|min| number >= min)
                    && self.maximum.is_none_or(|max| number <= max)
            }),
            Kind::Array => value.as_array().is_some_and(|values| {
                let len = values.len() as u64;
                self.min_items.is_none_or(|min| len >= min)
                    && self.max_items.is_none_or(|max| len <= max)
                    && values.iter().enumerate().all(|(index, item)| {
                        item.as_str().is_some_and(listed) && !values[..index].contains(item)
                    })
            }),
        }
    }
}

impl AgentQuestion {
    pub(crate) fn accepts(&self, content: &Value) -> bool {
        content.as_object().is_some_and(|answers| {
            answers
                .keys()
                .all(|key| self.fields.iter().any(|field| field.key == *key))
                && self.fields.iter().all(|field| {
                    answers
                        .get(&field.key)
                        .map_or(!field.required, |value| field.accepts(value))
                })
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) enum QuestionProtocol {
    Form,
    Cursor,
    Grok,
    Qwen,
    PermissionChoice,
}

impl QuestionProtocol {
    pub(crate) fn detect(method: &str, params: &Value) -> Option<Self> {
        match method {
            "elicitation/create" => Some(Self::Form),
            "cursor/ask_question" => Some(Self::Cursor),
            "_x.ai/ask_user_question" | "x.ai/ask_user_question" => Some(Self::Grok),
            "session/request_permission"
                if params
                    .pointer("/toolCall/_meta/qwenInteractionKind")
                    .and_then(Value::as_str)
                    == Some("user_question") =>
            {
                Some(Self::Qwen)
            }
            "session/request_permission"
                if params
                    .pointer("/toolCall/toolCallId")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.starts_with("interaction_"))
                    || params["options"].as_array().is_some_and(|options| {
                        options
                            .iter()
                            .any(|option| option["optionId"] == "__ask_question_skip__")
                    }) =>
            {
                Some(Self::PermissionChoice)
            }
            _ => None,
        }
    }

    pub(crate) fn parse(
        self,
        params: &Value,
        request_id: String,
        session_id: String,
        created_at: i64,
    ) -> Option<PendingPermission> {
        if matches!(self, Self::Form) {
            return parse_form(params, request_id, session_id, created_at);
        }
        let permission = &params["toolCall"];
        let title = params["title"]
            .as_str()
            .or_else(|| permission["title"].as_str())
            .unwrap_or("");
        let fields = if matches!(self, Self::PermissionChoice) {
            let description = permission["content"].as_array().and_then(|blocks| {
                blocks
                    .iter()
                    .find_map(|block| block.pointer("/content/text")?.as_str())
            });
            vec![choice_field(
                "choice",
                title,
                description,
                &params["options"],
                "optionId",
                "name",
                false,
                true,
            )?]
        } else {
            let questions = if matches!(self, Self::Qwen) {
                params
                    .pointer("/toolCall/_meta/qwenQuestions")?
                    .as_array()?
            } else {
                params["questions"].as_array()?
            };
            if questions.is_empty() || questions.len() > 12 {
                return None;
            }
            let mut fields = Vec::new();
            for (index, question) in questions.iter().enumerate() {
                let cursor = matches!(self, Self::Cursor);
                let prompt = question[if cursor { "prompt" } else { "question" }].as_str()?;
                let key = if cursor {
                    question["id"].as_str()?.to_owned()
                } else {
                    index.to_string()
                };
                if fields.iter().any(|field: &QuestionField| field.key == key) {
                    return None;
                }
                let required = cursor;
                let multiple = question[if cursor {
                    "allowMultiple"
                } else {
                    "multiSelect"
                }]
                .as_bool()
                .unwrap_or(false);
                if cursor
                    || question["options"]
                        .as_array()
                        .is_some_and(|options| !options.is_empty())
                {
                    fields.push(choice_field(
                        &key,
                        prompt,
                        None,
                        &question["options"],
                        if cursor { "id" } else { "label" },
                        "label",
                        multiple,
                        required,
                    )?);
                }
                if !cursor {
                    let mut custom = parse_field(
                        &format!("{key}_other"),
                        &json!({"type":"string", "title":prompt}),
                        false,
                    )?;
                    custom.description = question["header"].as_str().map(str::to_owned);
                    fields.push(custom);
                }
            }
            fields
        };
        let mut pending =
            pending_question(params, request_id, session_id, created_at, title, fields);
        if pending.tool_call_id.is_none() {
            pending.tool_call_id = permission["toolCallId"].as_str().map(str::to_owned);
        }
        Some(pending)
    }

    pub(crate) fn accept(self, question: &AgentQuestion, content: &Value) -> bool {
        question.accepts(content)
            && (!matches!(self, Self::Qwen)
                || question
                    .fields
                    .iter()
                    .filter(|field| field.key.ends_with("_other"))
                    .all(|field| {
                        let key = field.key.trim_end_matches("_other");
                        !answer_options(&content[key]).is_empty()
                            || content[&field.key]
                                .as_str()
                                .is_some_and(|text| !text.trim().is_empty())
                    }))
    }

    pub(crate) fn cancel_reply(self, withdrawn: bool) -> Value {
        match self {
            Self::Form => json!({ "action": if withdrawn { "cancel" } else { "decline" } }),
            Self::Grok => json!({ "outcome": "cancelled" }),
            _ => json!({ "outcome": { "outcome": "cancelled" } }),
        }
    }

    pub(crate) fn reply(
        self,
        request: &PendingPermission,
        decision: PermissionDecision,
        params: &Value,
    ) -> Value {
        let PermissionDecision::Answered { content } = decision else {
            return self.cancel_reply(false);
        };
        let fields = &request
            .question
            .as_ref()
            .expect("question request fields")
            .fields;
        match self {
            Self::Form => json!({ "action": "accept", "content": content }),
            Self::PermissionChoice => {
                json!({ "outcome": { "outcome": "selected", "optionId": content["choice"] } })
            }
            Self::Cursor => {
                let answers: Vec<_> = fields
                    .iter()
                    .map(|field| {
                        json!({
                            "questionId": field.key,
                            "selectedOptionIds": answer_options(&content[&field.key]),
                        })
                    })
                    .collect();
                json!({ "outcome": { "outcome": "answered", "answers": answers } })
            }
            Self::Qwen | Self::Grok => {
                let mut answers = serde_json::Map::new();
                let mut annotations = serde_json::Map::new();
                for custom in fields.iter().filter(|field| field.key.ends_with("_other")) {
                    let key = custom.key.trim_end_matches("_other");
                    let mut labels = answer_options(&content[key]);
                    let note = content[&custom.key]
                        .as_str()
                        .map(str::trim)
                        .filter(|text| !text.is_empty());
                    if matches!(self, Self::Qwen) {
                        labels.extend(note);
                        answers.insert(key.to_owned(), json!(labels.join(", ")));
                        continue;
                    }
                    if let Some(note) = note {
                        annotations.insert(custom.label.clone(), json!({ "notes": note }));
                        if labels.is_empty() {
                            labels.push("Other");
                        }
                    }
                    if !labels.is_empty() {
                        let multiple = key
                            .parse::<usize>()
                            .ok()
                            .is_some_and(|index| params["questions"][index]["multiSelect"] == true);
                        answers.insert(
                            custom.label.clone(),
                            if multiple {
                                json!(labels)
                            } else {
                                json!(labels[0])
                            },
                        );
                    }
                }
                match self {
                    Self::Qwen => {
                        json!({ "outcome": { "outcome": "selected", "optionId": "proceed_once" }, "answers": answers })
                    }
                    _ if annotations.is_empty() => {
                        json!({ "outcome": "accepted", "answers": answers })
                    }
                    _ => {
                        json!({ "outcome": "accepted", "answers": answers, "annotations": annotations })
                    }
                }
            }
        }
    }
}

fn answer_options(value: &Value) -> Vec<&str> {
    if let Some(values) = value.as_array() {
        values.iter().filter_map(Value::as_str).collect()
    } else {
        value.as_str().into_iter().collect()
    }
}

#[allow(clippy::too_many_arguments)]
fn choice_field(
    key: &str,
    label: &str,
    description: Option<&str>,
    options: &Value,
    value_key: &str,
    label_key: &str,
    multiple: bool,
    required: bool,
) -> Option<QuestionField> {
    let choices = options.as_array()?;
    if choices.is_empty() || choices.len() > 64 {
        return None;
    }
    let choices = choices
        .iter()
        .map(|choice| {
            Some(QuestionChoice {
                value: choice[value_key].as_str()?.to_owned(),
                label: choice[label_key].as_str()?.to_owned(),
                description: choice["description"].as_str().map(str::to_owned),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let mut field = parse_field(
        key,
        &json!({ "type": "string", "title": label, "description": description }),
        required,
    )?;
    field.kind = if multiple {
        QuestionFieldKind::Array
    } else {
        QuestionFieldKind::String
    };
    field.min_items = (multiple && required).then_some(1);
    field.choices = choices;
    Some(field)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendor_question_answers_keep_each_wire_format() {
        let cases = [
            (
                "cursor/ask_question",
                json!({"questions":[{"id":"checks","prompt":"Checks","allowMultiple":true,"options":[{"id":"unit","label":"Unit tests"}]}]}),
                json!({"checks":["unit"]}),
                json!({"outcome":{"outcome":"answered","answers":[{"questionId":"checks","selectedOptionIds":["unit"]}]}}),
            ),
            (
                "_x.ai/ask_user_question",
                json!({"questions":[{"question":"Checks","multiSelect":true,"options":[]}]}),
                json!({"0_other":"Custom suite"}),
                json!({"outcome":"accepted","answers":{"Checks":["Other"]},"annotations":{"Checks":{"notes":"Custom suite"}}}),
            ),
            (
                "session/request_permission",
                json!({"toolCall":{"toolCallId":"q-1","_meta":{"qwenInteractionKind":"user_question","qwenQuestions":[{"question":"Checks","options":[{"label":"Unit tests"}]}]}}}),
                json!({"0":"Unit tests","0_other":"Browser tests"}),
                json!({"outcome":{"outcome":"selected","optionId":"proceed_once"},"answers":{"0":"Unit tests, Browser tests"}}),
            ),
            (
                "session/request_permission",
                json!({"toolCall":{"toolCallId":"interaction_1","title":"Checks"},"options":[{"optionId":"unit","name":"Unit tests"}]}),
                json!({"choice":"unit"}),
                json!({"outcome":{"outcome":"selected","optionId":"unit"}}),
            ),
        ];
        for (method, params, content, expected) in cases {
            let protocol = QuestionProtocol::detect(method, &params).unwrap();
            let request = protocol
                .parse(&params, "request".into(), "session".into(), 0)
                .unwrap();
            assert!(protocol.accept(request.question.as_ref().unwrap(), &content));
            assert_eq!(
                protocol.reply(&request, PermissionDecision::Answered { content }, &params),
                expected,
            );
        }
    }
}
