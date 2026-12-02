use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum ChatObject {
    Object(Box<ChatComponentObject>),
    Array(Vec<ChatObject>),
    JsonPrimitive(Value),
}

impl<'de> Deserialize<'de> for ChatObject {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Value::deserialize(deserializer).map(Self::from_value)
    }
}

impl ChatObject {
    fn from_value(value: Value) -> Self {
        match value {
            Value::Array(items) => Self::Array(items.into_iter().map(Self::from_value).collect()),
            Value::Object(_) => match ChatComponentObject::deserialize(&value) {
                Ok(component) => Self::Object(Box::new(component)),
                Err(_) => Self::JsonPrimitive(value),
            },
            primitive => Self::JsonPrimitive(primitive),
        }
    }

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
    fn nested_arrays_keep_leaf_storage_at_different_scales() {
        for (depth, width) in [(1, 8), (16, 32), (60, 128)] {
            let leaves: Vec<_> = (0..width).map(|i| format!("§a[{i}]").repeat(16)).collect();
            let expected_motd = leaves
                .iter()
                .map(|leaf| leaf.replace("§a", ""))
                .collect::<String>();
            let original_storage: Vec<_> = leaves.iter().map(|leaf| leaf.as_ptr()).collect();
            let mut value = Value::Array(leaves.into_iter().map(Value::String).collect());
            for _ in 0..depth {
                value = Value::Array(vec![Value::Null, value, json!(false)]);
            }
            let chat: ChatObject = serde_json::from_value(value).unwrap();
            let mut current = &chat;
            for _ in 0..depth {
                let ChatObject::Array(children) = current else {
                    panic!("expected a nested array");
                };
                assert!(matches!(
                    children[0],
                    ChatObject::JsonPrimitive(Value::Null)
                ));
                assert!(matches!(
                    children[2],
                    ChatObject::JsonPrimitive(Value::Bool(false))
                ));
                current = &children[1];
            }
            let ChatObject::Array(children) = current else {
                panic!("expected an array of leaves");
            };
            assert_eq!(children.len(), width);
            for (i, (child, original)) in children.iter().zip(original_storage).enumerate() {
                let ChatObject::JsonPrimitive(Value::String(leaf)) = child else {
                    panic!("expected a string leaf");
                };
                assert_eq!(
                    leaf.as_ptr(),
                    original,
                    "leaf {i} was copied at depth {depth}"
                );
            }
            assert_eq!(chat.get_motd(), expected_motd);
        }
    }

    #[test]
    fn invalid_component_falls_back_to_primitive() {
        let value = json!({"text": 5, "extra": [["nested"]]});
        let chat: ChatObject = serde_json::from_value(value.clone()).unwrap();
        assert!(matches!(chat, ChatObject::JsonPrimitive(raw) if raw == value));
    }

    #[test]
    fn motd_handles_trailing_section_sign() {
        assert_eq!(motd(json!("end§")), "end");
    }
}
