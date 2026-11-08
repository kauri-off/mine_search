//! Minecraft chat-component model (server MOTD / disconnect reason).
//!
//! Shared between the worker (plaintext extraction via [`ChatObject::get_motd`]) and
//! the backend (HTML rendering). The data model lives here; renderers live with their
//! respective consumer so this crate stays presentation-free.

use serde::{Deserialize, Deserializer, Serialize, de::Error};
use serde_json::Value;

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum ChatObject {
    Object(Box<ChatComponentObject>),
    Array(Vec<ChatObject>),
    JsonPrimitive(Value),
}

// Dispatch on the JSON type so each nesting level is parsed once.
impl<'de> Deserialize<'de> for ChatObject {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        match &value {
            Value::Array(items) => items
                .iter()
                .map(ChatObject::deserialize)
                .collect::<Result<Vec<_>, _>>()
                .map(ChatObject::Array)
                .map_err(D::Error::custom),
            Value::Object(_) => Ok(ChatComponentObject::deserialize(&value)
                .map(|component| ChatObject::Object(Box::new(component)))
                .unwrap_or(ChatObject::JsonPrimitive(value))),
            _ => Ok(ChatObject::JsonPrimitive(value)),
        }
    }
}

impl ChatObject {
    pub fn get_motd(&self) -> String {
        let mut raw = String::new();
        self.push_text(&mut raw);
        strip_legacy_codes(&raw)
    }

    fn push_text(&self, out: &mut String) {
        match self {
            ChatObject::Object(component) => {
                if let Some(text) = &component.text {
                    out.push_str(text);
                }
                for object in component.extra.iter().flatten() {
                    object.push_text(out);
                }
            }
            ChatObject::Array(items) => items.iter().for_each(|o| o.push_text(out)),
            ChatObject::JsonPrimitive(value) => out.push_str(value.as_str().unwrap_or_default()),
        }
    }
}

fn strip_legacy_codes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars();
    while let Some(ch) = chars.next() {
        if ch == '\u{00a7}' {
            chars.next();
        } else {
            out.push(ch);
        }
    }
    out
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ChatComponentObject {
    pub text: Option<String>,
    pub translate: Option<String>,
    pub keybind: Option<String>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underlined: Option<bool>,
    pub strikethrough: Option<bool>,
    pub obfuscated: Option<bool>,
    pub font: Option<String>,
    pub color: Option<String>,
    pub insertion: Option<String>,
    #[serde(rename = "clickEvent")]
    pub click_event: Option<ChatClickEvent>,
    #[serde(rename = "hoverEvent")]
    pub hover_event: Option<ChatHoverEvent>,
    pub extra: Option<Vec<ChatObject>>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ChatClickEvent {
    pub open_url: Option<String>,
    pub run_command: Option<String>,
    pub suggest_command: Option<String>,
    pub copy_to_clipboard: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ChatHoverEvent {
    pub show_text: Option<Box<ChatObject>>,
    pub value: Option<Box<ChatObject>>,
    pub show_item: Option<String>,
    pub show_entity: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn motd(v: Value) -> String {
        serde_json::from_value::<ChatObject>(v).unwrap().get_motd()
    }

    #[test]
    fn motd_strips_legacy_codes_so_words_stay_searchable() {
        assert_eq!(motd(json!("§cM§eI§lL §rok")), "MIL ok");
    }

    #[test]
    fn motd_flattens_nested_components() {
        let v = json!({"text": "a", "extra": ["b", {"text": "§ac"}, [{"text": "d"}]]});
        assert_eq!(motd(v), "abcd");
    }

    #[test]
    fn deeply_nested_arrays_parse_in_linear_passes() {
        let mut value = json!(0);
        for _ in 0..60 {
            let mut level = vec![Value::Null; 13];
            level.push(value);
            level.push(json!(0));
            value = Value::Array(level);
        }
        let started = std::time::Instant::now();
        assert_eq!(motd(value), "");
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn invalid_component_falls_back_to_primitive() {
        let value = json!({"text": 5});
        assert!(matches!(
            serde_json::from_value::<ChatObject>(value).unwrap(),
            ChatObject::JsonPrimitive(_)
        ));
    }

    #[test]
    fn motd_handles_trailing_section_sign() {
        assert_eq!(motd(json!("end§")), "end");
    }
}
