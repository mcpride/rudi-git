//! Translation of the messages of the workflow.
//!
//! Every message is an English template with named placeholders (`The branch "{branch}" does not
//! exist on the server`). A program can install a [`Translator`] that returns the template in the
//! user's language (or with its own wording); the placeholders are filled in afterwards. Without a
//! translator the English text is used.
//!
//! ```
//! rudi_git::i18n::set_translator(|text| (text == "Up to date").then(|| "Aktuell".to_string()));
//! assert_eq!(rudi_git::i18n::t("Up to date"), "Aktuell");
//! # rudi_git::i18n::clear_translator();
//! ```

use std::sync::{Arc, RwLock};

/// Returns the translation of an English template, `None` to keep it.
pub type Translator = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

static TRANSLATOR: RwLock<Option<Translator>> = RwLock::new(None);

/// Installs the translator for all messages of the workflow (process-wide).
pub fn set_translator(f: impl Fn(&str) -> Option<String> + Send + Sync + 'static) {
    if let Ok(mut t) = TRANSLATOR.write() {
        *t = Some(Arc::new(f));
    }
}

/// Removes the translator: messages are English again.
pub fn clear_translator() {
    if let Ok(mut t) = TRANSLATOR.write() {
        *t = None;
    }
}

/// The translation of `text` (the text itself without translator or translation).
pub fn t(text: &str) -> String {
    let translator = TRANSLATOR.read().ok().and_then(|t| t.clone());
    translator.and_then(|f| f(text)).unwrap_or_else(|| text.to_string())
}

/// Replaces `{name}` placeholders in one pass (values are never scanned for placeholders).
pub fn fill(template: &str, vars: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let value = after.find('}').and_then(|end| vars.iter().find(|(k, _)| *k == &after[..end]).map(|(_, v)| (end, v)));
        match value {
            Some((end, v)) => {
                out.push_str(v);
                rest = &after[end + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Translated message with placeholders: `tf!("Branch {name} exists", name = b)`.
#[macro_export]
macro_rules! tf {
    ($template:literal $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::i18n::fill(&$crate::i18n::t($template), &[$((stringify!($name), ($value).to_string())),*])
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_placeholders_once() {
        assert_eq!(fill("a {x} b {y} {z}", &[("x", "{y}".into()), ("y", "2".into())]), "a {y} b 2 {z}");
        assert_eq!(fill("{", &[]), "{");
        assert_eq!(fill("Ä {x}", &[("x", "ü".into())]), "Ä ü");
    }
}
