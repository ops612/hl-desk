//! The words after recognition: Chinese is written in the script chosen in Settings (Traditional
//! or Simplified, with OpenCC), and line breaks become spaces, since a line break typed into a
//! chat would send the message. Other languages are left alone.

use std::sync::OnceLock;

use ferrous_opencc::{config::BuiltinConfig, OpenCC};

/// Language codes the model understands (src/voice/languages.ts holds their names). "auto" is
/// ours: the model detects the language.
pub const LANGUAGES: [&str; 30] = [
    "yue", "zh", "en", "ar", "cs", "da", "de", "el", "es", "fa", "fi", "fil", "fr", "hi", "hu", "id", "it", "ja",
    "ko", "mk", "ms", "nl", "pl", "pt", "ro", "ru", "sv", "th", "tr", "vi",
];

pub const SCRIPTS: [&str; 2] = ["traditional", "simplified"];

/// OpenCC's Hong Kong table writes these formal variants; people in Hong Kong type the second.
const EVERYDAY: [(char, char); 22] = [
    ('羣', '群'), ('衞', '衛'), ('説', '說'), ('悦', '悅'), ('閲', '閱'), ('鋭', '銳'), ('脱', '脫'), ('蜕', '蛻'),
    ('税', '稅'), ('兑', '兌'), ('温', '溫'), ('藴', '蘊'), ('啓', '啟'), ('衆', '眾'), ('敍', '敘'), ('葱', '蔥'),
    ('僞', '偽'), ('粧', '妝'), ('麪', '麵'), ('竈', '灶'), ('踊', '踴'), ('媪', '媼'),
];

/// CJK ideographs, the only characters the conversion rewrites.
fn is_han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3134F}')
}

/// Hiragana and katakana, without the middle dot (it can turn up in Chinese names).
fn is_kana(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{309F}' | '\u{30A0}'..='\u{30FA}' | '\u{30FC}'..='\u{30FF}')
}

/// Whether to treat `text` as Chinese. Decided from the text, not only the language: mixed
/// Chinese and English is often detected as English. Japanese and Korean keep their characters.
fn is_chinese(text: &str, language: Option<&str>) -> bool {
    !matches!(language, Some("ja" | "ko")) && text.chars().any(is_han) && !text.chars().any(is_kana)
}

/// The converter for a script; the tables are parsed on first use and kept.
fn converter(config: BuiltinConfig, cell: &'static OnceLock<Option<OpenCC>>) -> Option<&'static OpenCC> {
    cell.get_or_init(|| {
        OpenCC::from_config(config)
            .map_err(|e| crate::applog::error(&format!("voice: Chinese conversion could not start: {e}")))
            .ok()
    })
    .as_ref()
}

fn in_script(text: &str, language: Option<&str>, script: &str) -> String {
    static S2HK: OnceLock<Option<OpenCC>> = OnceLock::new();
    static HK2S: OnceLock<Option<OpenCC>> = OnceLock::new();
    static TW2SP: OnceLock<Option<OpenCC>> = OnceLock::new();
    let found = match (script, language) {
        ("simplified", Some("yue")) => converter(BuiltinConfig::Hk2s, &HK2S),
        ("simplified", _) => converter(BuiltinConfig::Tw2sp, &TW2SP),
        _ => converter(BuiltinConfig::S2hk, &S2HK),
    };
    // No converter: the text as the model wrote it is better than nothing.
    let Some(converter) = found else { return text.to_string() };
    let out = converter.convert(text);
    if script == "simplified" {
        return out;
    }
    out.chars()
        .map(|c| EVERYDAY.iter().find(|(formal, _)| *formal == c).map_or(c, |(_, usual)| *usual))
        .collect()
}

/// The recognised text, ready to type. `language`: the one chosen, or the one detected.
pub fn finish(text: &str, language: Option<&str>, script: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if is_chinese(&line, language) {
        in_script(&line, language, script)
    } else {
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traditional_uses_the_everyday_forms() {
        assert_eq!(finish("我们说卫生群组", Some("zh"), "traditional"), "我們說衛生群組");
        assert_eq!(finish("科學家説羣島的衞星", Some("yue"), "traditional"), "科學家說群島的衛星");
        assert_eq!(finish("今天開會", Some("yue"), "traditional"), "今天開會");
    }

    #[test]
    fn simplified_from_both_varieties() {
        assert_eq!(finish("今天開會討論", Some("yue"), "simplified"), "今天开会讨论");
        assert_eq!(finish("今天開會討論", Some("zh"), "simplified"), "今天开会讨论");
        assert_eq!(finish("今天开会讨论", None, "simplified"), "今天开会讨论");
    }

    #[test]
    fn mixed_text_is_converted_whatever_the_detected_language() {
        assert_eq!(finish("明天的meeting改到三点", Some("en"), "traditional"), "明天的meeting改到三點");
    }

    #[test]
    fn other_languages_are_left_alone() {
        assert_eq!(finish("Call the supplier.", Some("en"), "traditional"), "Call the supplier.");
        assert_eq!(finish("会議は3時です", Some("ja"), "traditional"), "会議は3時です");
        assert_eq!(finish("会議は3時です", None, "simplified"), "会議は3時です");
    }

    #[test]
    fn line_breaks_become_spaces() {
        assert_eq!(finish(" Hello\nthere \r\n you ", Some("en"), "traditional"), "Hello there you");
    }
}
