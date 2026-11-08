use crate::chat::{ChatComponentObject, ChatObject};
use serde_json::Value;

const MAX_HTML_BYTES: usize = 64 * 1024;
const FALLBACK_TEXT_CHARS: usize = 2048;
const DEFAULT_COLOR: &str = "#FFFFFF";

pub fn parse_html(value: Value) -> String {
    let Ok(chat) = serde_json::from_value::<ChatObject>(value) else {
        return "<span></span>".to_string();
    };
    let mut html = String::new();
    render(&chat, &Style::default(), &mut html);
    if html.len() > MAX_HTML_BYTES {
        let plain: String = chat.get_motd().chars().take(FALLBACK_TEXT_CHARS).collect();
        return push_plain_span(&plain);
    }
    html
}

fn push_plain_span(text: &str) -> String {
    let mut html = String::new();
    push_span(&mut html, &Style::default(), text);
    html
}

fn html_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn mc_color(name: &str) -> Option<&'static str> {
    let hex = match name {
        "0" | "black" => "#000000",
        "1" | "dark_blue" => "#0000AA",
        "2" | "dark_green" => "#00AA00",
        "3" | "dark_aqua" => "#00AAAA",
        "4" | "dark_red" => "#AA0000",
        "5" | "dark_purple" => "#AA00AA",
        "6" | "gold" => "#FFAA00",
        "7" | "gray" => "#AAAAAA",
        "8" | "dark_gray" => "#555555",
        "9" | "blue" => "#5555FF",
        "a" | "green" => "#55FF55",
        "b" | "aqua" => "#55FFFF",
        "c" | "red" => "#FF5555",
        "d" | "light_purple" => "#FF55FF",
        "e" | "yellow" => "#FFFF55",
        "f" | "white" => "#FFFFFF",
        _ => return None,
    };
    Some(hex)
}

// The value lands in a style attribute, so anything but a palette name or hex is dropped.
fn resolve_color(name: &str) -> Option<String> {
    if let Some(hex) = mc_color(name) {
        return Some(hex.to_string());
    }
    let digits = name.strip_prefix('#')?;
    (matches!(digits.len(), 3 | 6) && digits.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| name.to_string())
}

#[derive(Clone, Default)]
struct Style {
    color: Option<String>,
    bold: bool,
    italic: bool,
    underline: bool,
    strikethrough: bool,
    obfuscated: bool,
}

impl Style {
    fn inherit(&self, c: &ChatComponentObject) -> Style {
        Style {
            color: c
                .color
                .as_deref()
                .and_then(resolve_color)
                .or_else(|| self.color.clone()),
            bold: c.bold.unwrap_or(self.bold),
            italic: c.italic.unwrap_or(self.italic),
            underline: c.underlined.unwrap_or(self.underline),
            strikethrough: c.strikethrough.unwrap_or(self.strikethrough),
            obfuscated: c.obfuscated.unwrap_or(self.obfuscated),
        }
    }

    fn css(&self) -> String {
        let mut style = String::new();
        if self.bold {
            style.push_str("font-weight: bold;");
        }
        if self.italic {
            style.push_str("font-style: italic;");
        }
        let decorations: Vec<&str> = [
            (self.underline, "underline"),
            (self.strikethrough, "line-through"),
            (self.obfuscated, "blink"),
        ]
        .into_iter()
        .filter_map(|(on, name)| on.then_some(name))
        .collect();
        if !decorations.is_empty() {
            style.push_str(&format!("text-decoration: {};", decorations.join(" ")));
        }
        let color = self.color.as_deref().unwrap_or(DEFAULT_COLOR);
        style.push_str(&format!("color: {color}; "));
        style
    }
}

fn push_span(html: &mut String, style: &Style, text: &str) {
    let text = html_escape(text).replace('\n', "<br>");
    html.push_str(&format!("<span style=\"{}\">{}</span>", style.css(), text));
}

fn legacy_to_html_with(input: &str, base: &Style, html: &mut String) {
    let start = html.len();
    let mut style = base.clone();
    let mut run = String::new();
    let mut chars = input.chars();
    while let Some(ch) = chars.next() {
        if ch != '\u{00a7}' {
            run.push(ch);
            continue;
        }
        let Some(code) = chars.next() else { break };
        if !run.is_empty() {
            push_span(html, &style, &run);
            run.clear();
        }
        match code.to_ascii_lowercase() {
            c @ ('0'..='9' | 'a'..='f') => {
                style = Style {
                    color: mc_color(&c.to_string()).map(str::to_string),
                    ..Style::default()
                };
            }
            'l' => style.bold = true,
            'o' => style.italic = true,
            'n' => style.underline = true,
            'm' => style.strikethrough = true,
            'k' => style.obfuscated = true,
            'r' => style = base.clone(),
            _ => {}
        }
    }
    if !run.is_empty() {
        push_span(html, &style, &run);
    }
    if html.len() == start {
        push_span(html, base, "");
    }
}

fn render(chat: &ChatObject, inherited: &Style, html: &mut String) {
    match chat {
        ChatObject::Object(component) => render_component(component, inherited, html),
        ChatObject::Array(items) => items.iter().for_each(|o| render(o, inherited, html)),
        ChatObject::JsonPrimitive(Value::String(s)) => legacy_to_html_with(s, inherited, html),
        ChatObject::JsonPrimitive(v @ (Value::Number(_) | Value::Bool(_))) => {
            html.push_str(&html_escape(&v.to_string()));
        }
        ChatObject::JsonPrimitive(_) => {}
    }
}

fn render_component(component: &ChatComponentObject, inherited: &Style, html: &mut String) {
    let style = inherited.inherit(component);
    if let Some(text) = &component.text {
        if text.contains('\u{00a7}') {
            legacy_to_html_with(text, &style, html);
        } else {
            push_span(html, &style, text);
        }
    }
    for child in component.extra.iter().flatten() {
        render(child, &style, html);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn legacy_to_html(input: &str) -> String {
        let mut html = String::new();
        legacy_to_html_with(input, &Style::default(), &mut html);
        html
    }

    #[test]
    fn legacy_string_motd_renders_colored_spans() {
        // The real MOTD stored for 37.34.57.166 (row 24691): legacy `§` codes
        // in a bare JSON string.
        let value = json!("§cM§eI§dL§5A§2N§e'§6S §1P§cI§aK§eS§cE§6L§dR§cIJ§eK §c:) §f:) §1:)");
        let html = parse_html(value);

        // No literal section signs survive into the output.
        assert!(!html.contains('\u{00a7}'), "raw § leaked into HTML: {html}");
        // Codes are translated to real colors (§c -> red, §6 -> gold).
        assert!(html.contains("color: #FF5555"), "missing red span: {html}");
        assert!(html.contains("color: #FFAA00"), "missing gold span: {html}");
        // Letters survive.
        assert!(html.contains(">M</span>"));
    }

    #[test]
    fn plain_string_renders_single_white_span() {
        let html = parse_html(json!("Just a plain MOTD"));
        assert_eq!(
            html,
            "<span style=\"color: #FFFFFF; \">Just a plain MOTD</span>"
        );
    }

    #[test]
    fn named_color_maps_to_hex() {
        let value = json!({ "text": "hi", "color": "dark_red" });
        let html = parse_html(value);
        assert!(html.contains("color: #AA0000"), "got: {html}");
        assert!(!html.contains("dark_red"), "named color leaked: {html}");
    }

    #[test]
    fn unknown_color_passes_through_escaped() {
        let value = json!({ "text": "hi", "color": "#123abc" });
        let html = parse_html(value);
        assert!(html.contains("color: #123abc"), "got: {html}");
    }

    #[test]
    fn legacy_reset_and_format_codes() {
        // §l bold, then §r resets back to plain white.
        let html = legacy_to_html("§lbold§rplain");
        assert!(html.contains("font-weight: bold;"));
        // The "plain" run after §r has no bold.
        let plain = html.rsplit("plain").next().unwrap_or("");
        assert!(!plain.contains("font-weight: bold;"));
        assert!(html.contains(">bold</span>") && html.contains(">plain</span>"));
    }

    #[test]
    fn legacy_color_resets_active_format() {
        // A color code clears prior formatting (vanilla behavior): §a after §l
        // should not stay bold.
        let html = legacy_to_html("§lX§aY");
        // The span containing Y must be green and not bold.
        let y_span = html
            .split("<span")
            .find(|s| s.contains(">Y</span>"))
            .unwrap_or("");
        assert!(y_span.contains("color: #55FF55"), "got: {html}");
        assert!(!y_span.contains("font-weight: bold;"), "got: {html}");
    }

    #[test]
    fn hostile_color_cannot_inject_css() {
        let html = parse_html(json!({
            "text": "x",
            "color": "red;background:url(https://evil.test/a);position:fixed"
        }));
        assert!(!html.contains("evil.test"), "got: {html}");
        assert!(!html.contains("position"), "got: {html}");
        assert!(html.contains("color: #FFFFFF"), "got: {html}");
    }

    #[test]
    fn html_in_text_is_escaped() {
        let html = parse_html(json!({"text": "<img src=x onerror='a'>"}));
        assert!(!html.contains("<img"), "got: {html}");
        assert!(!html.contains('\''), "got: {html}");
    }

    #[test]
    fn children_inherit_and_can_override_parent_style() {
        let html = parse_html(json!({
            "text": "",
            "color": "red",
            "bold": true,
            "extra": [{"text": "a"}, {"text": "b", "bold": false, "color": "blue"}]
        }));
        let span = |t: &str| {
            html.split("<span")
                .find(|s| s.contains(&format!(">{t}</span>")))
                .unwrap_or("")
                .to_string()
        };
        assert!(
            span("a").contains("color: #FF5555") && span("a").contains("bold"),
            "{html}"
        );
        assert!(
            span("b").contains("color: #5555FF") && !span("b").contains("bold"),
            "{html}"
        );
    }

    #[test]
    fn decorations_combine_instead_of_overwriting() {
        let html = parse_html(json!({"text": "x", "underlined": true, "strikethrough": true}));
        assert!(
            html.contains("text-decoration: underline line-through;"),
            "{html}"
        );
    }

    #[test]
    fn null_description_renders_nothing() {
        assert_eq!(parse_html(Value::Null), "");
    }

    #[test]
    fn amplified_output_falls_back_to_bounded_plain_text() {
        let html = parse_html(json!("§a§bx".repeat(40_000)));
        assert!(html.len() <= MAX_HTML_BYTES, "len {}", html.len());
    }
}
